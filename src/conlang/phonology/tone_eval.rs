//! Tone-sandhi evaluation (LANG-1 P1.6).
//!
//! Apply a tone system's ordered sandhi rules to a sequence of tone labels,
//! reusing the generic ordered-rewrite engine shared with allophony. Pure
//! and deterministic.

use crate::conlang::phonology::{rewrite, syllable};
use crate::conlang::types::tone::{ToneKind, ToneSystem};
use crate::conlang::Phonology;

/// Rewrite a tone sequence by the system's sandhi rules.
pub fn apply_sandhi(system: &ToneSystem, tones: &[String]) -> Vec<String> {
    rewrite::apply_ordered(tones, &system.sandhi, &system.classes)
}

/// LP-G — an entry's lexical tone (`DictionaryEntry.tone`) as labels, one per
/// tone-bearing unit (a syllable). Labels are separated by spaces, dots or
/// hyphens (`"H L"`, `"3.3"`); a single run whose every character is a
/// declared tone (`"HL"`) splits per character.
pub fn parse_lexical(system: &ToneSystem, raw: &str) -> Vec<String> {
    let parts: Vec<String> = raw
        .split(|c: char| c.is_whitespace() || c == '.' || c == '-')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    if let [one] = parts.as_slice()
        && !system.tones.contains(one)
        && one.chars().count() > 1
        && one.chars().all(|c| system.tones.iter().any(|t| *t == c.to_string()))
    {
        return one.chars().map(|c| c.to_string()).collect();
    }
    parts
}

/// The tone-bearing units of a word: its syllables (a nucleus each).
pub fn tbu_count(phon: &Phonology, word: &str) -> usize {
    let seq = phon.segment(word);
    syllable::syllabify(phon, &seq).iter().filter(|s| !s.nucleus.is_empty()).count()
}

/// LP-G — what is wrong with `raw` as the lexical tone of `word`: an
/// undeclared label, more tones than syllables (LP-H: unless they form a
/// declared contour; fewer spread), or (in a pitch-accent system) more than
/// one accent. The accent is the first label
/// in `tones`. Empty when the tone is fine.
pub fn lexical_problems(system: &ToneSystem, phon: &Phonology, word: &str, raw: &str) -> Vec<String> {
    let tones = parse_lexical(system, raw);
    let mut out = Vec::new();
    if tones.is_empty() {
        out.push("the tone is empty".to_string());
        return out;
    }
    if !system.tones.is_empty() {
        for t in &tones {
            if !system.tones.contains(t) {
                out.push(format!("tone `{t}` is not in `tone.tones` ({})", system.tones.join(" ")));
            }
        }
    }
    // LP-H — a shorter melody spreads (or, in a pitch-accent system, leaves
    // the rest unaccented); a longer one is legal only when its extra tones
    // form a declared contour on the last syllable.
    let tbus = tbu_count(phon, word);
    if tbus > 0 && tones.len() > tbus {
        let contour = tones[tbus - 1..].concat();
        if system.kind == ToneKind::PitchAccent || !system.tones.contains(&contour) {
            out.push(format!(
                "{} tone(s) for {tbus} tone-bearing syllable(s), and `{contour}` is not a declared contour — \
                 give at most one tone per syllable",
                tones.len()
            ));
        }
    }
    if system.kind == ToneKind::PitchAccent
        && let Some(accent) = system.tones.first()
    {
        let n = tones.iter().filter(|t| *t == accent).count();
        if n > 1 {
            out.push(format!("a pitch-accent word carries at most one accent (`{accent}`), this has {n}"));
        }
    }
    out
}

/// LP-G — the tones `word` surfaces with: its lexical tone after sandhi.
/// `None` when the language has no tone system or the entry no tone.
#[cfg(test)]
pub fn surface_tones(phon: &Phonology, raw: Option<&str>) -> Option<(Vec<String>, Vec<String>)> {
    let system = phon.tone.as_ref()?;
    let lexical = parse_lexical(system, raw?.trim());
    if lexical.is_empty() {
        return None;
    }
    let surface = apply_sandhi(system, &lexical);
    Some((lexical, surface))
}

/// LP-G — write a tone onto a syllable. The usual five letters (or names)
/// become a combining mark on the nucleus — `H` acute, `L` grave, `M`
/// macron, `R` (rising) caron, `F` (falling) circumflex; a numeric label
/// (Chao-style `3`, `214`) is appended in superscript; anything else is
/// appended as `^label`.
pub fn mark_syllable(onset: &str, nucleus: &str, coda: &str, label: &str) -> String {
    let diacritic = match label.to_ascii_lowercase().as_str() {
        "h" | "high" => Some('\u{0301}'),
        "l" | "low" => Some('\u{0300}'),
        "m" | "mid" => Some('\u{0304}'),
        "r" | "rising" => Some('\u{030C}'),
        "f" | "falling" => Some('\u{0302}'),
        _ => None,
    };
    if let Some(d) = diacritic
        && let Some(first) = nucleus.chars().next()
    {
        let rest = &nucleus[first.len_utf8()..];
        return format!("{onset}{first}{d}{rest}{coda}");
    }
    if !label.is_empty() && label.chars().all(|c| c.is_ascii_digit()) {
        let sup: String = label
            .chars()
            .map(|c| match c {
                '0' => '⁰',
                '1' => '¹',
                '2' => '²',
                '3' => '³',
                '4' => '⁴',
                '5' => '⁵',
                '6' => '⁶',
                '7' => '⁷',
                '8' => '⁸',
                _ => '⁹',
            })
            .collect();
        return format!("{onset}{nucleus}{coda}{sup}");
    }
    format!("{onset}{nucleus}{coda}^{label}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conlang::types::tone::ToneKind;

    fn system(sandhi: &[&str]) -> ToneSystem {
        let rules = sandhi
            .iter()
            .map(|r| {
                crate::hjson_guard::from_str(&format!("{{ rule: \"{r}\" }}")).unwrap()
            })
            .collect();
        ToneSystem {
            kind: ToneKind::Contour,
            tones: vec!["1".into(), "2".into(), "3".into(), "4".into()],
            classes: Default::default(),
            sandhi: rules,
        }
    }

    fn seq(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn mandarin_third_tone_sandhi() {
        // A third tone before another third tone becomes a second tone.
        let s = system(&["3 > 2 / _ 3"]);
        assert_eq!(apply_sandhi(&s, &seq(&["3", "3"])), seq(&["2", "3"]));
        assert_eq!(apply_sandhi(&s, &seq(&["3", "1"])), seq(&["3", "1"])); // unchanged
        // 3-3-3 → only the non-final low tones raise (single L→R pass).
        assert_eq!(apply_sandhi(&s, &seq(&["3", "3", "3"])), seq(&["2", "2", "3"]));
    }

    #[test]
    fn a_two_tone_target_rewrites_the_pair() {
        // LI-4: a sequence target over tone labels — a 3-3 pair becomes 2-3 as a unit.
        let s = system(&["3 3 > 2 3 / _ #"]);
        assert_eq!(apply_sandhi(&s, &seq(&["3", "3"])), seq(&["2", "3"]));
        assert_eq!(apply_sandhi(&s, &seq(&["3", "3", "1"])), seq(&["3", "3", "1"])); // not final
    }

    #[test]
    fn tone_classes_in_context() {
        // A H tone lowers to L after any non-high tone (class NonHigh).
        let mut s = system(&["H > L / NonHigh _"]);
        s.tones = vec!["H".into(), "L".into(), "R".into()];
        s.classes = [("NonHigh".to_string(), vec!["L".to_string(), "R".to_string()])]
            .into_iter()
            .collect();
        assert_eq!(apply_sandhi(&s, &seq(&["L", "H"])), seq(&["L", "L"]));
        assert_eq!(apply_sandhi(&s, &seq(&["H", "H"])), seq(&["H", "H"])); // H not in NonHigh
    }

    #[test]
    fn no_sandhi_is_identity() {
        let s = system(&[]);
        assert_eq!(apply_sandhi(&s, &seq(&["1", "2", "3"])), seq(&["1", "2", "3"]));
    }

    fn phon(kind: &str, tones: &str, sandhi: &str) -> Phonology {
        Phonology::from_hjson(&format!(
            r#"{{
              phonemes: [
                {{ ipa: "m", kind: "consonant" }}, {{ ipa: "r", kind: "consonant" }},
                {{ ipa: "a", kind: "vowel" }}, {{ ipa: "o", kind: "vowel" }}
              ]
              tone: {{ kind: "{kind}", tones: [{tones}], sandhi: [{sandhi}] }}
            }}"#
        ))
        .unwrap()
        .unwrap()
    }

    #[test]
    fn lexical_tone_parses_per_syllable() {
        let p = phon("register", r#""H","L""#, "");
        let t = p.tone.as_ref().unwrap();
        assert_eq!(parse_lexical(t, "H L"), seq(&["H", "L"]));
        assert_eq!(parse_lexical(t, "H.L"), seq(&["H", "L"]));
        assert_eq!(parse_lexical(t, "HL"), seq(&["H", "L"]));
        assert_eq!(tbu_count(&p, "mara"), 2);
        assert!(lexical_problems(t, &p, "mara", "HL").is_empty());
        // LP-H: a shorter melody spreads; a longer one needs a declared contour.
        assert!(lexical_problems(t, &p, "mara", "H").is_empty());
        let m = lexical_problems(t, &p, "mara", "H L H");
        assert!(m[0].contains("3 tone(s) for 2") && m[0].contains("`LH` is not a declared contour"), "{m:?}");
        let m = lexical_problems(t, &p, "mara", "H X");
        assert!(m[0].contains("`X` is not in"), "{m:?}");
    }

    #[test]
    fn pitch_accent_allows_one_accent() {
        let p = phon("pitch_accent", r#""H","L""#, "");
        let t = p.tone.as_ref().unwrap();
        assert!(lexical_problems(t, &p, "maramo", "L H L").is_empty());
        let m = lexical_problems(t, &p, "maramo", "H H L");
        assert!(m.iter().any(|x| x.contains("at most one accent")), "{m:?}");
    }

    #[test]
    fn surface_tones_run_sandhi_and_marks_land_on_the_nucleus() {
        let p = phon("contour", r#""1","2","3","4""#, r#"{ rule: "3 > 2 / _ 3" }"#);
        let (lex, surf) = surface_tones(&p, Some("3 3")).unwrap();
        assert_eq!((lex, surf), (seq(&["3", "3"]), seq(&["2", "3"])));
        assert_eq!(surface_tones(&p, None), None);
        assert_eq!(mark_syllable("m", "a", "", "H"), "ma\u{0301}");
        assert_eq!(mark_syllable("r", "ao", "n", "falling"), "ra\u{0302}on");
        assert_eq!(mark_syllable("m", "a", "", "214"), "ma²¹⁴");
        assert_eq!(mark_syllable("m", "a", "", "X"), "ma^X");
    }
}
