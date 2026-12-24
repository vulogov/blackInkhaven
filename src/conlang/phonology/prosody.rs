//! 3.26 LP-H — a word's prosody: where its stresses fall and which tone each
//! syllable carries, worked out from how the word was assembled.
//!
//! A word arrives as its surface segments plus its *pieces*: the stem and each
//! concatenative affix, as segment ranges. The stress rule reads them through
//! [`stress_eval::pattern_in`] (neutral, attracting and pre-stressing affixes,
//! a root's fixed stress, a cell's stress shift). Tone is autosegmental:
//!
//! - each piece's melody (`"H L"`) maps left to right onto its own syllables;
//!   a melody shorter than its syllables spreads its last tone (in a
//!   pitch-accent system the rest are unaccented instead), and a longer one
//!   crowds its extra tones onto the last syllable when the result is a
//!   declared contour (`H` + `L` → `HL`);
//! - a piece with no vowel carries a *floating* tone, which docks on the
//!   nearest syllable of the word: a suffix's on the syllable before it, a
//!   prefix's on the one after. It forms a contour with the host's tone when
//!   that contour is declared, and replaces it otherwise;
//! - sandhi then runs over the assembled word, not only over a typed melody.

use serde::Serialize;

use crate::conlang::phonology::stress_eval::{self, StressContext, StressPattern};
use crate::conlang::phonology::{syllable, tone_eval};
use crate::conlang::types::stress::{StressPlacement, StressRule};
use crate::conlang::types::tone::{ToneKind, ToneSystem};
use crate::conlang::Phonology;

/// Where a piece sits in the word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Prefix,
    Stem,
    Suffix,
}

/// One morpheme of an assembled word: a segment range of the surface.
#[derive(Debug, Clone)]
pub struct Piece {
    pub start: usize,
    pub end: usize,
    pub role: Role,
    /// The morpheme id (affixes), for stress exceptions.
    pub id: Option<String>,
    /// The piece's tone melody.
    pub tone: Option<String>,
}

/// What the root's entry and the paradigm cell say about prosody.
#[derive(Debug, Clone, Default)]
pub struct Lexical<'a> {
    /// The root's headword, for a `root` stress exception.
    pub word: Option<&'a str>,
    /// The entry's `stress` (1-based on the root).
    pub stress: Option<usize>,
    /// The entry's `tone`.
    pub tone: Option<&'a str>,
    /// A cell's stress shift.
    pub cell_stress: Option<StressPlacement>,
    /// A cell's tone replacement (it replaces the root's melody).
    pub cell_tone: Option<&'a str>,
}

/// A word's prosody, per syllable of its surface.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Prosody {
    pub stress: StressPattern,
    /// The tone each syllable carries before sandhi; `None` when toneless.
    pub lexical: Vec<Option<String>>,
    /// After sandhi.
    pub surface: Vec<Option<String>>,
    /// What could not be mapped (a melody too long, a second accent).
    pub notes: Vec<String>,
}

impl Prosody {
    pub fn has_tone(&self) -> bool {
        self.surface.iter().any(Option::is_some)
    }

    /// The tone line of the gloss card: `L L` or `L L → H L (sandhi)`.
    pub fn tone_line(&self) -> Option<String> {
        if !self.has_tone() {
            return None;
        }
        let show = |v: &[Option<String>]| v.iter().map(|t| t.as_deref().unwrap_or("·")).collect::<Vec<_>>().join(" ");
        let (lex, surf) = (show(&self.lexical), show(&self.surface));
        Some(if lex == surf { lex } else { format!("{lex} → {surf} (sandhi)") })
    }
}

/// The prosody of `seq` (surface segments) assembled from `pieces`. With no
/// pieces the whole word is one stem.
pub fn word(phon: &Phonology, seq: &[String], pieces: &[Piece], lex: &Lexical<'_>) -> Prosody {
    let sylls = syllable::syllabify(phon, seq);
    let n = sylls.len();
    let whole = [Piece { start: 0, end: seq.len(), role: Role::Stem, id: None, tone: None }];
    let pieces: &[Piece] = if pieces.is_empty() { &whole } else { pieces };

    // Each syllable's piece: the one holding its nucleus (or first segment).
    let mut piece_of = Vec::with_capacity(n);
    let mut at = 0usize;
    for s in &sylls {
        let key = at + s.onset.len();
        let idx = pieces.iter().position(|p| key >= p.start && key < p.end).unwrap_or_else(|| {
            pieces.iter().rposition(|p| p.start <= key).unwrap_or(0)
        });
        piece_of.push(idx);
        at += s.onset.len() + s.nucleus.len() + s.coda.len();
    }

    // Stress.
    let stress = match (&phon.stress, lex.cell_stress) {
        (None, None) => StressPattern::default(),
        (rule, _) => {
            let default_rule;
            let rule = match rule {
                Some(r) => r,
                None => {
                    default_rule = StressRule::default();
                    &default_rule
                }
            };
            let root_start = piece_of.iter().position(|&i| pieces[i].role == Role::Stem).unwrap_or(0);
            let lexical = lex.stress.or_else(|| lex.word.and_then(|w| rule.root(w)));
            let cx = StressContext {
                affix_of: piece_of
                    .iter()
                    .map(|&i| (pieces[i].role != Role::Stem).then(|| pieces[i].id.clone()).flatten())
                    .collect(),
                lexical,
                root_start,
                cell: lex.cell_stress,
            };
            stress_eval::pattern_in(rule, &sylls, &cx)
        }
    };

    let mut out = Prosody { stress, ..Default::default() };
    let Some(system) = phon.tone.as_ref() else { return out };
    let mut tones: Vec<Option<String>> = vec![None; n];
    let tbu = |i: usize| !sylls[i].nucleus.is_empty();

    // The stem first, then suffixes inward-out, then prefixes inward-out, so
    // a floating affix tone docks on a stem that already has its melody.
    let stem_tone = lex.cell_tone.or(lex.tone);
    let mut order: Vec<usize> = (0..pieces.len()).filter(|&i| pieces[i].role == Role::Stem).collect();
    order.extend((0..pieces.len()).filter(|&i| pieces[i].role == Role::Suffix));
    order.extend((0..pieces.len()).filter(|&i| pieces[i].role == Role::Prefix).rev());
    for pi in order {
        let p = &pieces[pi];
        let raw = if p.role == Role::Stem { stem_tone } else { p.tone.as_deref() };
        let Some(raw) = raw.map(str::trim).filter(|r| !r.is_empty()) else { continue };
        let melody = tone_eval::parse_lexical(system, raw);
        if melody.is_empty() {
            continue;
        }
        let own: Vec<usize> = (0..n).filter(|&i| piece_of[i] == pi && tbu(i)).collect();
        if !own.is_empty() {
            map_melody(system, &melody, &own, &mut tones, &mut out.notes);
            continue;
        }
        // Floating: dock on the nearest syllable outside the piece.
        let host = match p.role {
            Role::Prefix => (0..n).find(|&i| piece_of[i] > pi && tbu(i)),
            _ => (0..n).rev().find(|&i| piece_of[i] < pi && tbu(i)),
        };
        let Some(h) = host else {
            out.notes.push(format!("the floating tone `{raw}` has no syllable to dock on"));
            continue;
        };
        for t in &melody {
            tones[h] = Some(dock(system, tones[h].as_deref(), t, p.role == Role::Prefix));
        }
    }

    if system.kind == ToneKind::PitchAccent && tones.iter().any(Option::is_some) {
        if let Some(rest) = system.tones.get(1) {
            for (i, t) in tones.iter_mut().enumerate() {
                if t.is_none() && tbu(i) {
                    *t = Some(rest.clone());
                }
            }
        }
        if let Some(accent) = system.tones.first() {
            let k = tones.iter().filter(|t| t.as_deref() == Some(accent.as_str())).count();
            if k > 1 {
                out.notes.push(format!("the assembled word carries {k} accents (`{accent}`); a pitch-accent word has one"));
            }
        }
    }

    // Sandhi over the toned syllables, in order.
    let toned: Vec<usize> = (0..n).filter(|&i| tones[i].is_some()).collect();
    let labels: Vec<String> = toned.iter().filter_map(|&i| tones[i].clone()).collect();
    let after = tone_eval::apply_sandhi(system, &labels);
    let mut surface = tones.clone();
    if after.len() == labels.len() {
        for (k, &i) in toned.iter().enumerate() {
            surface[i] = Some(after[k].clone());
        }
    }
    out.lexical = tones;
    out.surface = surface;
    out
}

/// The prosody of a headword: the whole word is the root.
pub fn headword(phon: &Phonology, e: &crate::language_entry::DictionaryEntry) -> Prosody {
    let seq = crate::conlang::phonology::allophony_eval::surface_form(phon, &phon.segment(e.word.trim()));
    let lex = Lexical { word: Some(e.word.trim()), stress: e.stress, tone: e.tone.as_deref(), ..Default::default() };
    word(phon, &seq, &[], &lex)
}

/// Map `melody` left to right onto the syllables `tbus`.
fn map_melody(system: &ToneSystem, melody: &[String], tbus: &[usize], tones: &mut [Option<String>], notes: &mut Vec<String>) {
    let accentual = system.kind == ToneKind::PitchAccent;
    for (j, &i) in tbus.iter().enumerate() {
        tones[i] = match melody.get(j) {
            Some(t) => Some(t.clone()),
            // A shorter melody spreads its last tone; an accent does not spread.
            None if accentual => None,
            None => melody.last().cloned(),
        };
    }
    if melody.len() > tbus.len() {
        let last = *tbus.last().expect("tbus is not empty");
        let contour: String = melody[tbus.len() - 1..].concat();
        if !accentual && system.tones.iter().any(|t| *t == contour) {
            tones[last] = Some(contour);
        } else {
            notes.push(format!(
                "the melody `{}` has {} tones for {} syllable(s); `{}` is not a declared contour",
                melody.join(" "),
                melody.len(),
                tbus.len(),
                contour
            ));
        }
    }
}

/// A floating tone `t` docking on a host syllable that carries `host`.
fn dock(system: &ToneSystem, host: Option<&str>, t: &str, before: bool) -> String {
    let Some(h) = host else { return t.to_string() };
    let contour = if before { format!("{t}{h}") } else { format!("{h}{t}") };
    if system.kind != ToneKind::PitchAccent && system.tones.iter().any(|x| *x == contour) {
        return contour;
    }
    if system.kind == ToneKind::PitchAccent && system.tones.get(1).is_some_and(|rest| rest == t) {
        // An unaccented float leaves an accented host alone.
        return h.to_string();
    }
    t.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phon(kind: &str, tones: &str) -> Phonology {
        Phonology::from_hjson(&format!(
            r#"{{
              phonemes: [
                {{ ipa: "k", kind: "consonant" }}, {{ ipa: "t", kind: "consonant" }},
                {{ ipa: "n", kind: "consonant" }}, {{ ipa: "m", kind: "consonant" }},
                {{ ipa: "a", kind: "vowel" }}, {{ ipa: "i", kind: "vowel" }}, {{ ipa: "u", kind: "vowel" }}
              ]
              stress: "penultimate"
              tone: {{ kind: "{kind}", tones: [{tones}], sandhi: [ {{ rule: "H > L / H _" }} ] }}
            }}"#
        ))
        .unwrap()
        .unwrap()
    }

    fn seg(p: &Phonology, w: &str) -> Vec<String> {
        p.segment(w)
    }

    fn t(v: &[Option<String>]) -> Vec<&str> {
        v.iter().map(|x| x.as_deref().unwrap_or("·")).collect()
    }

    #[test]
    fn a_melody_maps_left_to_right_and_spreads() {
        let p = phon("register", r#""H","L","HL""#);
        let lex = Lexical { tone: Some("L"), ..Default::default() };
        let r = word(&p, &seg(&p, "katami"), &[], &lex);
        assert_eq!(t(&r.lexical), ["L", "L", "L"], "a one-tone melody spreads");
        let lex = Lexical { tone: Some("L H"), ..Default::default() };
        let r = word(&p, &seg(&p, "katami"), &[], &lex);
        assert_eq!(t(&r.lexical), ["L", "H", "H"]);
        assert_eq!(t(&r.surface), ["L", "H", "L"], "sandhi runs over the assembled word");
        assert_eq!(r.tone_line().unwrap(), "L H H → L H L (sandhi)");
        // Too many tones crowd onto the last syllable as a declared contour.
        let lex = Lexical { tone: Some("L H L"), ..Default::default() };
        let r = word(&p, &seg(&p, "kata"), &[], &lex);
        assert_eq!(t(&r.lexical), ["L", "HL"]);
        assert!(r.notes.is_empty());
        let lex = Lexical { tone: Some("H L H"), ..Default::default() };
        assert!(!word(&p, &seg(&p, "kata"), &[], &lex).notes.is_empty(), "LH is not declared");
    }

    #[test]
    fn a_floating_affix_tone_docks_on_the_stem() {
        let p = phon("register", r#""H","L","HL""#);
        // kata (H) + suffix "n" with a floating L: it docks on "ta" → HL.
        let seq = seg(&p, "katan");
        let pieces = [
            Piece { start: 0, end: 4, role: Role::Stem, id: None, tone: None },
            Piece { start: 4, end: 5, role: Role::Suffix, id: Some("pst".into()), tone: Some("L".into()) },
        ];
        let lex = Lexical { tone: Some("H"), ..Default::default() };
        let r = word(&p, &seq, &pieces, &lex);
        assert_eq!(t(&r.lexical), ["H", "HL"]);
        // A toned syllabic suffix takes its own tone.
        let seq = seg(&p, "katami");
        let pieces = [
            Piece { start: 0, end: 4, role: Role::Stem, id: None, tone: None },
            Piece { start: 4, end: 6, role: Role::Suffix, id: Some("pl".into()), tone: Some("L".into()) },
        ];
        let r = word(&p, &seq, &pieces, &lex);
        assert_eq!(t(&r.lexical), ["H", "H", "L"]);
        // A cell's tone replaces the root melody.
        let lex = Lexical { tone: Some("H"), cell_tone: Some("L"), ..Default::default() };
        let r = word(&p, &seq, &pieces, &lex);
        assert_eq!(t(&r.lexical), ["L", "L", "L"]);
    }

    #[test]
    fn a_pitch_accent_does_not_spread() {
        let p = phon("pitch_accent", r#""H","L""#);
        let lex = Lexical { tone: Some("H"), ..Default::default() };
        let r = word(&p, &seg(&p, "katami"), &[], &lex);
        assert_eq!(t(&r.lexical), ["H", "L", "L"]);
    }

    #[test]
    fn stress_reads_the_pieces_and_the_cell() {
        let p = phon("register", r#""H","L""#);
        let seq = seg(&p, "katami");
        let r = word(&p, &seq, &[], &Lexical::default());
        assert_eq!(r.stress.primary, Some(1));
        let lex = Lexical { cell_stress: Some(StressPlacement::Final), ..Default::default() };
        assert_eq!(word(&p, &seq, &[], &lex).stress.primary, Some(2));
        let lex = Lexical { stress: Some(1), ..Default::default() };
        assert_eq!(word(&p, &seq, &[], &lex).stress.primary, Some(0));
        assert!(!r.has_tone());
    }
}
