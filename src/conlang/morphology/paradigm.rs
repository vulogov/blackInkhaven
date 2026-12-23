//! Paradigm generation (LANG-1 P3.1).
//!
//! Realize a paradigm template against a root: per cell, assemble the
//! underlying form (prefixes + root + suffixes), run the phonology's
//! allophony rules across the affix boundaries (P1.3), and render the surface
//! form + a Leipzig-style gloss. Pure and deterministic.
//!
//! 3.26 LP-H — a `root_pattern` process interleaves a consonantal root with a
//! vocalic pattern; a cell may mark itself by a stress shift or a tone
//! replacement; and every row carries its [`Prosody`] (stress and tone from
//! how the word was assembled).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::conlang::phonology::prosody::{self, Piece, Prosody, Role};
use crate::conlang::phonology::{rewrite, syllable};
use crate::conlang::types::morphology::{AffixPosition, MorphProcess, Morphology, ParadigmTemplate};
use crate::conlang::types::phoneme::PhonemeKind;
use crate::conlang::types::Phonology;

/// Defensive cap on stem length during cell assembly. Stem-growing processes —
/// reduplication (`full` mode *doubles* the stem) and ablaut insertion rules
/// (each pass can multiply it) — compound as `2^N` / `64^N` when a cell lists
/// many such morphemes, so a crafted or careless morphology spec would OOM the
/// process the first time any paradigm is generated (which also drives glossing,
/// reverse lookup and translation over every lexicon entry). A natural
/// phonological word is a few dozen segments; past this bound the spec is
/// pathological, so we stop reshaping and let the outer affixes finish a bounded
/// row rather than explode. Generous enough that no real language is affected.
const MAX_STEM_SEGMENTS: usize = 256;

/// One morpheme of a segmented surface form: its surface piece (after allophony)
/// and its gloss. The stem — root plus any stem-internal (non-concatenative)
/// morphemes — is a single segment; concatenative affixes are separate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MorphSeg {
    pub surface: String,
    pub gloss: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParadigmRow {
    pub features: BTreeMap<String, String>,
    /// Surface form (after allophony), rendered in the language's graphemes.
    pub form: String,
    /// Leipzig-style gloss, e.g. `PL-stone-DAT`.
    pub gloss: String,
    /// Morpheme segmentation of `form`, aligned to `gloss`. Empty when allophony
    /// inserted or deleted segments and the boundaries could not be aligned.
    pub segments: Vec<MorphSeg>,
    /// LP-H — the row's stress and tone.
    pub prosody: Prosody,
}

/// LP-H — what the root's entry adds to generation: its `stress` and its
/// `tone`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RootLex<'a> {
    pub stress: Option<usize>,
    pub tone: Option<&'a str>,
}

impl<'a> RootLex<'a> {
    pub fn of(e: &'a crate::language_entry::DictionaryEntry) -> Self {
        Self { stress: e.stress, tone: e.tone.as_deref() }
    }
}

/// Generate the full paradigm of `root` (gloss `root_gloss`) under `template`.
/// Unknown morpheme ids are skipped. Concatenative affixes (prefix / suffix /
/// infix / circumfix) and non-concatenative processes (ablaut / reduplication)
/// are all applied; allophony runs across every boundary.
pub fn generate(
    phon: &Phonology,
    morph: &Morphology,
    template: &ParadigmTemplate,
    root: &str,
    root_gloss: &str,
) -> Vec<ParadigmRow> {
    generate_with(phon, morph, template, root, root_gloss, RootLex::default())
}

/// [`generate`] with the root entry's lexical stress and tone (LP-H).
pub fn generate_with(
    phon: &Phonology,
    morph: &Morphology,
    template: &ParadigmTemplate,
    root: &str,
    root_gloss: &str,
    lex: RootLex<'_>,
) -> Vec<ParadigmRow> {
    template.cells.iter().map(|cell| generate_cell(phon, morph, cell, root, root_gloss, lex)).collect()
}

/// LP-H — order a cell's outer affixes by closeness to the root, as the
/// generator places them (prefixes outermost first, suffixes innermost
/// first). `0` ("any") sorts outermost; the stable sort keeps declared order
/// among equals.
pub fn order_affixes(
    prefixes: &mut [&crate::conlang::types::morphology::MorphemeSpec],
    suffixes: &mut [&crate::conlang::types::morphology::MorphemeSpec],
) {
    let key = |p: u8| if p == 0 { u32::MAX } else { p as u32 };
    suffixes.sort_by_key(|m| key(m.precedence));
    prefixes.sort_by_key(|m| std::cmp::Reverse(key(m.precedence)));
}

/// LP-H — realise one paradigm cell of `root` (the analyser verifies a
/// candidate parse by generating only its cell).
pub fn generate_cell(
    phon: &Phonology,
    morph: &Morphology,
    cell: &crate::conlang::types::morphology::ParadigmCell,
    root: &str,
    root_gloss: &str,
    lex: RootLex<'_>,
) -> ParadigmRow {
    // The stem starts as the segmented root; stem-modifying morphemes
    // (ablaut, reduplication, infix, circumfix) reshape it in cell order,
    // and their glosses sit just after the root. Outer prefixes and
    // suffixes wrap the finished stem, ordered by `precedence`.
    let mut stem = phon.segment(root);
    let mut inner_gloss: Vec<String> = Vec::new();
    // LP-H — a stem-internal morpheme's melody replaces the root's.
    let mut inner_tone: Option<&str> = None;
    let mut prefixes = Vec::new();
    let mut suffixes = Vec::new();

    for mid in &cell.morphemes {
        let Some(m) = morph.morpheme(mid) else { continue };
        let gloss = (!m.gloss.is_empty()).then(|| m.gloss.clone());
        if m.position.is_none() || matches!(m.position, Some(AffixPosition::Infix | AffixPosition::Circumfix)) {
            inner_tone = m.tone.as_deref().or(inner_tone);
        }
        match m.process {
            Some(MorphProcess::Ablaut) => {
                stem = rewrite::apply_in(&stem, &m.rules, rewrite::Env::phonology(phon));
                inner_gloss.extend(gloss);
            }
            Some(MorphProcess::Reduplication) => {
                stem = reduplicate(phon, &stem, m.reduplicate.as_deref());
                inner_gloss.extend(gloss);
            }
            Some(MorphProcess::Template) => {
                if let Some(pat) = m.pattern.as_deref() {
                    stem = apply_template(phon, &stem, pat);
                }
                inner_gloss.extend(gloss);
            }
            None => match m.position {
                Some(AffixPosition::Prefix) => prefixes.push(m),
                Some(AffixPosition::Suffix) => suffixes.push(m),
                Some(AffixPosition::Infix) => {
                    stem = apply_infix(phon, &stem, &m.form, m.anchor.as_deref());
                    inner_gloss.extend(gloss);
                }
                Some(AffixPosition::Circumfix) => {
                    stem = apply_circumfix(phon, &stem, &m.form);
                    inner_gloss.extend(gloss);
                }
                None => {} // no position and no process — nothing to do.
            },
        }
        // Bail the moment a stem-growing process runs away (see
        // `MAX_STEM_SEGMENTS`). Truncating bounds the one extra doubling
        // that may have just happened before this check.
        if stem.len() > MAX_STEM_SEGMENTS {
            stem.truncate(MAX_STEM_SEGMENTS);
            break;
        }
    }

    order_affixes(&mut prefixes, &mut suffixes);

    // Assemble the underlying form, recording each morpheme chunk as a
    // `(segment count, gloss)` so the surface can be re-segmented after
    // allophony. The stem (root + any inner morphemes) is one chunk.
    let mut underlying: Vec<String> = Vec::new();
    let mut chunks: Vec<(usize, String)> = Vec::new();
    // LP-H — per chunk, its prosodic role, morpheme id and tone.
    let mut roles: Vec<(Role, Option<String>, Option<String>)> = Vec::new();
    for m in &prefixes {
        let segs = phon.segment(&m.form);
        if !segs.is_empty() {
            chunks.push((segs.len(), m.gloss.clone()));
            roles.push((Role::Prefix, Some(m.id.clone()), m.tone.clone()));
        }
        underlying.extend(segs);
    }
    let stem_gloss = std::iter::once(root_gloss.to_string())
        .chain(inner_gloss.iter().cloned())
        .filter(|g| !g.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    chunks.push((stem.len(), stem_gloss));
    roles.push((Role::Stem, None, None));
    underlying.extend(stem);
    for m in &suffixes {
        let segs = phon.segment(&m.form);
        if !segs.is_empty() {
            chunks.push((segs.len(), m.gloss.clone()));
            roles.push((Role::Suffix, Some(m.id.clone()), m.tone.clone()));
        }
        underlying.extend(segs);
    }

    // Morpheme boundaries between the chunks (LP-A `+`): rules can
    // condition on them, and they come back moved through every
    // insertion and deletion, so the surface re-segments even when
    // allophony changed its length.
    let mut bounds = vec![false; underlying.len() + 1];
    let mut at = 0usize;
    for (n, _) in chunks.iter().take(chunks.len().saturating_sub(1)) {
        at += n;
        bounds[at] = true;
    }
    let (surface, surface_bounds) =
        rewrite::apply_marked(&underlying, &bounds, &phon.allophony, rewrite::Env::phonology(phon));
    let form = render(phon, &surface);

    let mut parts: Vec<String> =
        prefixes.iter().filter(|m| !m.gloss.is_empty()).map(|m| m.gloss.clone()).collect();
    parts.push(root_gloss.to_string());
    parts.extend(inner_gloss);
    parts.extend(suffixes.iter().filter(|m| !m.gloss.is_empty()).map(|m| m.gloss.clone()));

    // Re-segment the surface at the carried boundaries. When a rule
    // rewrote a span across a boundary (`a + i > e`), the boundary is
    // gone, the pieces no longer line up with the glosses, and the
    // segmentation is left empty.
    let cuts: Vec<usize> = (1..surface.len()).filter(|&i| surface_bounds[i]).collect();
    let aligned = cuts.len() + 1 == chunks.len() && !chunks.is_empty();
    let pieces: Vec<Piece> = if aligned {
        let mut start = 0usize;
        roles
            .iter()
            .enumerate()
            .map(|(k, (role, id, tone))| {
                let end = cuts.get(k).copied().unwrap_or(surface.len());
                let p = Piece { start, end, role: *role, id: id.clone(), tone: tone.clone() };
                start = end;
                p
            })
            .collect()
    } else {
        Vec::new()
    };
    let plex = prosody::Lexical {
        word: Some(root),
        stress: lex.stress,
        tone: lex.tone,
        cell_stress: cell.stress,
        cell_tone: cell.tone.as_deref().or(inner_tone),
    };
    let prosody = prosody::word(phon, &surface, &pieces, &plex);
    let segments: Vec<MorphSeg> = if aligned {
        let mut segs = Vec::with_capacity(chunks.len());
        let mut start = 0usize;
        for (k, (_, gloss)) in chunks.iter().enumerate() {
            let end = cuts.get(k).copied().unwrap_or(surface.len());
            segs.push(MorphSeg { surface: render(phon, &surface[start..end]), gloss: gloss.clone() });
            start = end;
        }
        segs
    } else {
        Vec::new()
    };

    ParadigmRow { features: cell.features.clone(), form, gloss: parts.join("-"), segments, prosody }
}

/// Inflect `root` through `template` and return the cell whose features match
/// every `wanted` feature (case-insensitively). `None` if none matches.
pub fn realize_features(
    phon: &Phonology,
    morph: &Morphology,
    template: &ParadigmTemplate,
    root: &str,
    root_gloss: &str,
    wanted: &BTreeMap<String, String>,
) -> Option<ParadigmRow> {
    generate(phon, morph, template, root, root_gloss).into_iter().find(|r| {
        wanted
            .iter()
            .all(|(k, v)| r.features.get(k).is_some_and(|rv| rv.eq_ignore_ascii_case(v)))
    })
}

/// LP-H — one slot of a root-and-pattern template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternSlot {
    /// The n-th radical (0-based).
    Radical(usize),
    /// Literal segments (the pattern's vowels and affixal consonants).
    Literal(Vec<String>),
}

/// LP-H — compile a pattern: `C` is the next radical, a digit names one by
/// number (`Ca22aC` → 1, 2, 2, 3), and everything else is literal.
pub fn compile_pattern(phon: &Phonology, pattern: &str) -> Vec<PatternSlot> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut next = 0usize;
    let flush = |lit: &mut String, out: &mut Vec<PatternSlot>| {
        if !lit.is_empty() {
            out.push(PatternSlot::Literal(phon.segment(lit)));
            lit.clear();
        }
    };
    for c in pattern.trim().chars() {
        if c == 'C' {
            flush(&mut lit, &mut out);
            out.push(PatternSlot::Radical(next));
            next += 1;
        } else if let Some(d) = c.to_digit(10).filter(|&d| d > 0) {
            flush(&mut lit, &mut out);
            out.push(PatternSlot::Radical(d as usize - 1));
            next = d as usize;
        } else if !c.is_whitespace() {
            lit.push(c);
        }
    }
    flush(&mut lit, &mut out);
    out
}

/// LP-H — the radicals of a root: its consonants, in order.
pub fn radicals(phon: &Phonology, stem: &[String]) -> Vec<String> {
    stem.iter().filter(|s| !matches!(phon.kind_of(s), Some(PhonemeKind::Vowel))).cloned().collect()
}

/// LP-H — interleave the root's radicals with `pattern`. A slot whose radical
/// the root lacks stays empty.
fn apply_template(phon: &Phonology, stem: &[String], pattern: &str) -> Vec<String> {
    let rad = radicals(phon, stem);
    let mut out = Vec::new();
    for slot in compile_pattern(phon, pattern) {
        match slot {
            PatternSlot::Radical(i) => out.extend(rad.get(i).cloned()),
            PatternSlot::Literal(segs) => out.extend(segs),
        }
    }
    out
}

/// LP-H — undo a pattern: the radicals `segs` was built from, when it fits.
pub fn match_pattern(phon: &Phonology, segs: &[String], slots: &[PatternSlot]) -> Option<Vec<String>> {
    let n = slots.iter().filter_map(|s| if let PatternSlot::Radical(i) = s { Some(*i + 1) } else { None }).max()?;
    let mut rad: Vec<Option<String>> = vec![None; n];
    let mut at = 0usize;
    for slot in slots {
        match slot {
            PatternSlot::Literal(lit) => {
                if segs.get(at..at + lit.len())? != lit.as_slice() {
                    return None;
                }
                at += lit.len();
            }
            PatternSlot::Radical(i) => {
                let s = segs.get(at)?;
                if matches!(phon.kind_of(s), Some(PhonemeKind::Vowel)) {
                    return None;
                }
                match &rad[*i] {
                    Some(r) if r != s => return None,
                    Some(_) => {}
                    None => rad[*i] = Some(s.clone()),
                }
                at += 1;
            }
        }
    }
    (at == segs.len()).then_some(())?;
    rad.into_iter().collect()
}

/// Insert an infix's segments into the stem. The default anchor
/// `before_first_vowel` places it after the first consonant (the Tagalog
/// pattern, `sulat` → `s-um-ulat`); `after_first_vowel` places it just past it.
fn apply_infix(phon: &Phonology, stem: &[String], form: &str, anchor: Option<&str>) -> Vec<String> {
    let infix = phon.segment(form);
    let first_vowel = stem
        .iter()
        .position(|s| matches!(phon.kind_of(s), Some(PhonemeKind::Vowel)));
    let at = match (anchor.unwrap_or("before_first_vowel"), first_vowel) {
        ("after_first_vowel", Some(i)) => i + 1,
        (_, Some(i)) => i,           // before the first vowel
        (_, None) => stem.len(),     // all consonants — append
    };
    let at = at.min(stem.len());
    let mut out = stem[..at].to_vec();
    out.extend(infix);
    out.extend_from_slice(&stem[at..]);
    out
}

/// Wrap the stem in a circumfix. The `form` uses `_` to mark the stem position
/// (`ge_t` → `ge` + stem + `t`); with no `_` the whole form is treated as a
/// prefixing half.
fn apply_circumfix(phon: &Phonology, stem: &[String], form: &str) -> Vec<String> {
    let (pre, post) = form.split_once('_').unwrap_or((form, ""));
    let mut out = phon.segment(pre);
    out.extend_from_slice(stem);
    out.extend(phon.segment(post));
    out
}

/// Copy part (or all) of the stem. Modes: `full` (the whole stem doubled),
/// `initial_cv` (the first consonant + vowel prefixed), `initial_syllable`
/// (the first syllable prefixed), `final_syllable` (the last syllable suffixed).
fn reduplicate(phon: &Phonology, stem: &[String], mode: Option<&str>) -> Vec<String> {
    let copy_syllable = |idx_from_end: bool| -> Vec<String> {
        let sylls = syllable::syllabify(phon, stem);
        let syl = if idx_from_end { sylls.last() } else { sylls.first() };
        syl.map(|s| [s.onset.clone(), s.nucleus.clone(), s.coda.clone()].concat())
            .unwrap_or_default()
    };
    match mode.unwrap_or("full") {
        "initial_cv" => {
            // The onset + nucleus of the first syllable.
            let first_vowel = stem
                .iter()
                .position(|s| matches!(phon.kind_of(s), Some(PhonemeKind::Vowel)));
            let cv: Vec<String> = match first_vowel {
                Some(i) => stem[..=i].to_vec(),
                None => stem.to_vec(),
            };
            [cv, stem.to_vec()].concat()
        }
        "initial_syllable" => [copy_syllable(false), stem.to_vec()].concat(),
        "final_syllable" => [stem.to_vec(), copy_syllable(true)].concat(),
        // "full" (and any unknown mode): the whole stem, doubled.
        _ => [stem.to_vec(), stem.to_vec()].concat(),
    }
}

/// Render a phoneme sequence to graphemes (romanization when present).
fn render(phon: &Phonology, seq: &[String]) -> String {
    seq.iter()
        .map(|ipa| phon.phoneme(ipa).map(|p| p.grapheme()).unwrap_or(ipa.as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inventory + a final-devoicing allophony rule (d → t / _ #).
    fn phon() -> Phonology {
        let body = r#"{
            phonemes: [
                { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" },
                { ipa: "d", kind: "consonant" }, { ipa: "n", kind: "consonant" },
                { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }
            ],
            allophony: [ { rule: "d > t / _ #" } ]
        }"#;
        Phonology::from_hjson(body).unwrap().unwrap()
    }

    fn morph() -> Morphology {
        let body = r#"{
            kind: "agglutinative"
            morphemes: [
                { id: "pl",  gloss: "PL",  form: "i",  position: "suffix" }
                { id: "dat", gloss: "DAT", form: "d",  position: "suffix" }
                { id: "def", gloss: "DEF", form: "na", position: "prefix" }
            ]
            paradigms: [ { name: "noun", cells: [
                { features: { number: "sg", case: "nom" }, morphemes: [] }
                { features: { number: "pl", case: "nom" }, morphemes: ["pl"] }
                { features: { number: "sg", case: "dat" }, morphemes: ["dat"] }
                { features: { number: "sg", case: "nom", def: "yes" }, morphemes: ["def"] }
            ] } ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    #[test]
    fn generates_forms_and_glosses() {
        let p = phon();
        let m = morph();
        let t = m.paradigm("noun").unwrap();
        let rows = generate(&p, &m, t, "kata", "stone");
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].form, "kata"); // bare root
        assert_eq!(rows[0].gloss, "stone");
        assert_eq!(rows[1].form, "katai"); // + PL suffix
        assert_eq!(rows[1].gloss, "stone-PL");
        assert_eq!(rows[3].form, "nakata"); // DEF prefix
        assert_eq!(rows[3].gloss, "DEF-stone");
    }

    #[test]
    fn runaway_reduplication_is_capped_not_exponential() {
        // A cell that lists a `full`-reduplication morpheme many times doubles the
        // stem each pass (2^N). Without MAX_STEM_SEGMENTS this OOMs the process the
        // first time any paradigm generates — which also drives glossing, reverse
        // lookup and translation over every lexicon entry. The cap must bound it so
        // generation stays fast and finite. (If this test hangs, the guard is gone.)
        let p = phon();
        let ids = vec!["\"dbl\""; 40].join(",");
        let body = r#"{
            morphemes: [ { id: "dbl", gloss: "DBL", process: "reduplication", reduplicate: "full" } ]
            paradigms: [ { name: "n", cells: [ { features: {}, morphemes: [IDS] } ] } ]
        }"#
        .replace("IDS", &ids);
        let m = Morphology::from_hjson(&body).unwrap().unwrap();
        let rows = generate(&p, &m, m.paradigm("n").unwrap(), "kata", "stone");
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].form.is_empty());
        // Bounded: 2^40 segments uncapped; the cap keeps the rendered form small
        // (≤ MAX_STEM_SEGMENTS segments, each a few graphemes).
        assert!(
            rows[0].form.chars().count() <= MAX_STEM_SEGMENTS * 4,
            "reduplication runaway not capped: form is {} chars",
            rows[0].form.chars().count(),
        );
    }

    #[test]
    fn allophony_applies_across_the_affix_boundary() {
        // root "kata" + DAT "d" → "katad" → final devoicing → "katat".
        let p = phon();
        let m = morph();
        let t = m.paradigm("noun").unwrap();
        let rows = generate(&p, &m, t, "kata", "stone");
        let dat = rows.iter().find(|r| r.gloss == "stone-DAT").unwrap();
        assert_eq!(dat.form, "katat");
    }

    #[test]
    fn precedence_orders_stacked_suffixes() {
        // Two suffixes stacked; precedence puts the case suffix (1) next to the
        // root and the number suffix (2) outside it, regardless of cell order.
        let p = phon();
        let body = r#"{
            morphemes: [
                { id: "pl",  gloss: "PL",  form: "i", position: "suffix", precedence: 2 }
                { id: "dat", gloss: "DAT", form: "n", position: "suffix", precedence: 1 }
            ]
            paradigms: [ { name: "noun", cells: [
                { features: {}, morphemes: ["pl", "dat"] }
            ] } ]
        }"#;
        let m = Morphology::from_hjson(body).unwrap().unwrap();
        let rows = generate(&p, &m, m.paradigm("noun").unwrap(), "kata", "stone");
        // DAT (prec 1) hugs the root, PL (prec 2) sits outside it.
        assert_eq!(rows[0].form, "katani");
        assert_eq!(rows[0].gloss, "stone-DAT-PL");
    }

    #[test]
    fn no_precedence_keeps_declared_order() {
        // Backward compatibility: without precedence, declared cell order wins.
        let p = phon();
        let m = morph();
        let t = ParadigmTemplate {
            name: "x".into(),
            cells: vec![crate::conlang::types::morphology::ParadigmCell {
                features: BTreeMap::new(),
                morphemes: vec!["dat".into(), "pl".into()],
                stress: None,
                tone: None,
            }],
        };
        let rows = generate(&p, &m, &t, "kata", "stone");
        // declared dat, pl → "kata" + "d" + "i" = "katadi", gloss stone-DAT-PL.
        assert_eq!(rows[0].gloss, "stone-DAT-PL");
        assert_eq!(rows[0].form, "katadi");
    }

    #[test]
    fn infix_lands_after_the_first_consonant() {
        // Tagalog-style: "sulat" + infix "um" before the first vowel → "sumulat".
        let p = phon();
        let body = r#"{
            morphemes: [ { id: "ag", gloss: "AG", form: "um", position: "infix" } ]
            paradigms: [ { name: "v", cells: [ { features: {}, morphemes: ["ag"] } ] } ]
        }"#;
        let m = Morphology::from_hjson(body).unwrap().unwrap();
        let rows = generate(&p, &m, m.paradigm("v").unwrap(), "tanik", "write");
        // "tanik" → first vowel at index 1 → "t" + "um" + "anik" = "tumanik".
        assert_eq!(rows[0].form, "tumanik");
        assert_eq!(rows[0].gloss, "write-AG");
    }

    #[test]
    fn circumfix_wraps_the_stem() {
        // German-style ge-…-t: form "ka_t" → "ka" + stem + "t".
        let p = phon();
        let body = r#"{
            morphemes: [ { id: "pp", gloss: "PTCP", form: "ka_t", position: "circumfix" } ]
            paradigms: [ { name: "v", cells: [ { features: {}, morphemes: ["pp"] } ] } ]
        }"#;
        let m = Morphology::from_hjson(body).unwrap().unwrap();
        let rows = generate(&p, &m, m.paradigm("v").unwrap(), "tana", "do");
        assert_eq!(rows[0].form, "katanat");
        assert_eq!(rows[0].gloss, "do-PTCP");
    }

    #[test]
    fn ablaut_changes_the_stem_vowel() {
        // A vowel swap inside the stem (i → a), like sing → sang.
        let p = phon();
        let body = r#"{
            morphemes: [ { id: "pst", gloss: "PST", process: "ablaut", rules: [ { rule: "i > a" } ] } ]
            paradigms: [ { name: "v", cells: [ { features: {}, morphemes: ["pst"] } ] } ]
        }"#;
        let m = Morphology::from_hjson(body).unwrap().unwrap();
        let rows = generate(&p, &m, m.paradigm("v").unwrap(), "kit", "sing");
        assert_eq!(rows[0].form, "kat");
        assert_eq!(rows[0].gloss, "sing-PST");
    }

    #[test]
    fn reduplication_copies_the_stem() {
        let p = phon();
        let body = r#"{
            morphemes: [
                { id: "intens", gloss: "INTENS", process: "reduplication", reduplicate: "full" }
                { id: "plr", gloss: "PL", process: "reduplication", reduplicate: "initial_cv" }
            ]
            paradigms: [ { name: "n", cells: [
                { features: { kind: "full" }, morphemes: ["intens"] }
                { features: { kind: "cv" },   morphemes: ["plr"] }
            ] } ]
        }"#;
        let m = Morphology::from_hjson(body).unwrap().unwrap();
        let rows = generate(&p, &m, m.paradigm("n").unwrap(), "kata", "stone");
        assert_eq!(rows[0].form, "katakata"); // full doubling
        assert_eq!(rows[0].gloss, "stone-INTENS");
        assert_eq!(rows[1].form, "kakata");   // initial CV "ka" prefixed
        assert_eq!(rows[1].gloss, "stone-PL");
    }

    #[test]
    fn unknown_morpheme_id_is_skipped() {
        let p = phon();
        let m = morph();
        let t = ParadigmTemplate {
            name: "x".into(),
            cells: vec![crate::conlang::types::morphology::ParadigmCell {
                features: BTreeMap::new(),
                morphemes: vec!["nope".into()],
                stress: None,
                tone: None,
            }],
        };
        let rows = generate(&p, &m, &t, "kata", "stone");
        assert_eq!(rows[0].form, "kata");
    }
}
