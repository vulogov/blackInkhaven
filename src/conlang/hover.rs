//! 3.26 LANG-PROSE (LP-B) — the word under the cursor, explained.
//!
//! [`explain`] resolves one word of prose against one language and returns a
//! [`WordCard`]: the dictionary entry when the word is listed, every paradigm
//! cell (and every parse) that produces it when it is inflected, its
//! pronunciation (underlying, surface with stress, the LP-A variants), its
//! romanization and script form, and, for a word the lexicon does not know,
//! the phonotactic verdict. [`gloss_passage`] builds the aligned interlinear
//! for a selection from the same lookups. The TUI draws the card and inserts
//! the block (`tui/app/gloss_card.rs`); everything here is pure.
//!
//! [`FormIndex`] is the forward lookup: every entry's headword, its explicit
//! `inflection` forms, and every form its paradigm generates, keyed by the
//! lowercased surface and keeping *every* hit (the auto-gloss index keeps the
//! first). The language model builds it once per lexicon state.

use std::collections::HashMap;

use serde::Serialize;

use crate::conlang::igt::{Igt, IgtWord};
use crate::conlang::morphology::paradigm::{self, MorphSeg};
use crate::conlang::parse::Analyzer;
use crate::conlang::phonology::{allophony_eval, rewrite, stress_eval, syllable};
use crate::conlang::types::Phonology;
use crate::conlang::types::font::FontConfig;
use crate::conlang::types::morphology::Morphology;
use crate::language_entry::DictionaryEntry;

/// One surface form an entry produces.
#[derive(Debug, Clone, PartialEq)]
pub struct FormHit {
    /// Index into the language's `entries`.
    pub entry: usize,
    /// The paradigm cell (`3SG.PST`); empty for the headword itself.
    pub cell: String,
    /// The Leipzig gloss (`walk-3SG-PST`).
    pub gloss: String,
    /// Morpheme segmentation, aligned to the gloss; empty when unknown.
    pub segments: Vec<MorphSeg>,
    /// LP-D — the paradigm cell's features (`number: pl`); empty for the
    /// headword and for an `inflection` form.
    pub features: std::collections::BTreeMap<String, String>,
}

/// Lowercased surface → every entry form that produces it.
#[derive(Debug, Default)]
pub struct FormIndex {
    map: HashMap<String, Vec<FormHit>>,
    /// LP-C — per entry, every inflected form it produces (`inflection` and
    /// paradigm cells, not the headword) with its cell, in paradigm order.
    by_entry: Vec<Vec<(String, String)>>,
}

/// The cell of a paradigm row: its Leipzig gloss with the root's own gloss
/// taken out, the remaining tags joined with `.` (`walk-3SG-PST` → `3SG.PST`).
fn cell_of(gloss: &str, base: &str) -> String {
    let base = base.trim();
    let mut parts: Vec<&str> = gloss.split('-').map(str::trim).filter(|p| !p.is_empty()).collect();
    if let Some(i) = parts.iter().position(|p| *p == base) {
        parts.remove(i);
    }
    parts.join(".")
}

fn base_gloss(e: &DictionaryEntry) -> String {
    let t = e.translation.trim();
    if t.is_empty() { e.word.trim().to_string() } else { t.to_string() }
}

impl FormIndex {
    pub fn build(phon: &Phonology, morph: &Morphology, entries: &[DictionaryEntry]) -> Self {
        let mut map: HashMap<String, Vec<FormHit>> = HashMap::new();
        let mut by_entry: Vec<Vec<(String, String)>> = vec![Vec::new(); entries.len()];
        let mut push = |form: &str, hit: FormHit| {
            let key = form.trim().to_lowercase();
            if key.is_empty() {
                return;
            }
            if !hit.cell.is_empty() && !by_entry[hit.entry].iter().any(|(f, c)| *f == key && *c == hit.cell) {
                by_entry[hit.entry].push((key.clone(), hit.cell.clone()));
            }
            let v = map.entry(key).or_default();
            if !v.contains(&hit) {
                v.push(hit);
            }
        };
        for (i, e) in entries.iter().enumerate() {
            let word = e.word.trim();
            if word.is_empty() {
                continue;
            }
            let base = base_gloss(e);
            push(
                word,
                FormHit {
                    entry: i,
                    cell: String::new(),
                    gloss: base.clone(),
                    segments: vec![MorphSeg { surface: word.to_string(), gloss: base.clone() }],
                    features: Default::default(),
                },
            );
            for (cell, form) in &e.inflection {
                let tag = cell.trim().to_uppercase();
                push(
                    form,
                    FormHit {
                        entry: i,
                        cell: tag.clone(),
                        gloss: format!("{base}-{tag}"),
                        segments: Vec::new(),
                        features: Default::default(),
                    },
                );
            }
            if let Some(tmpl) = e.paradigm.as_deref().and_then(|p| morph.paradigm(p)) {
                for row in paradigm::generate(phon, morph, tmpl, word, &base) {
                    let cell = cell_of(&row.gloss, &base);
                    push(&row.form, FormHit { entry: i, cell, gloss: row.gloss, segments: row.segments, features: row.features });
                }
            }
        }
        Self { map, by_entry }
    }

    /// LP-C — every inflected form entry `i` produces, with its cell.
    pub fn forms_of(&self, entry: usize) -> &[(String, String)] {
        self.by_entry.get(entry).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Every lowercased surface the lexicon produces.
    pub fn surfaces(&self) -> impl Iterator<Item = &str> {
        self.map.keys().map(String::as_str)
    }

    /// LP-C — the entry whose headword is `word` (any case).
    pub fn headword_entry(&self, word: &str) -> Option<usize> {
        self.lookup(word).iter().find(|h| h.cell.is_empty()).map(|h| h.entry)
    }

    /// Every form hit for `word` (any case).
    pub fn lookup(&self, word: &str) -> &[FormHit] {
        self.map.get(&word.trim().to_lowercase()).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Is `word` a form some entry produces?
    pub fn contains(&self, word: &str) -> bool {
        !self.lookup(word).is_empty()
    }
}

/// The dictionary side of the card.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct EntryInfo {
    pub headword: String,
    pub pos: String,
    pub gloss: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub era: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etymology: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub registers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domain: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub example: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The paradigm template the entry inflects by, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paradigm: Option<String>,
}

impl EntryInfo {
    fn of(e: &DictionaryEntry) -> Self {
        let opt = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        Self {
            headword: e.word.trim().to_string(),
            pos: e.pos.trim().to_string(),
            gloss: e.translation.trim().to_string(),
            era: opt(&e.era),
            etymology: opt(&e.etymology),
            registers: e.registers.clone(),
            domain: e.domain.clone(),
            example: e.example.trim().to_string(),
            notes: opt(&e.notes),
            paradigm: opt(&e.paradigm),
        }
    }
}

/// How the word was reached.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The headword itself.
    Headword,
    /// A paradigm cell (or an explicit `inflection` form) of a listed root.
    Paradigm,
    /// The parser stripped known affixes down to a listed root.
    Parser,
}

/// One reading of the word: a root plus the morphology that produces it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Reading {
    pub source: Source,
    /// The root's headword.
    pub root: String,
    /// The paradigm cell (`3SG.PST`); empty for the bare headword.
    pub cell: String,
    /// The Leipzig gloss line (`walk-3SG-PST`).
    pub leipzig: String,
    /// The morpheme-segmented surface (`walk-s-ed`); empty when unknown.
    pub segmented: String,
    /// The root's dictionary entry.
    pub entry: EntryInfo,
}

/// The pronunciation lines.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Pronunciation {
    /// `/…/` — the phonemes as segmented.
    pub underlying: String,
    /// `[…]` — after allophony, syllabified, `ˈ` before the stressed syllable
    /// when the language declares a stress rule.
    pub surface: String,
    /// The surface forms the optional allophony rules produce (LP-A).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<String>,
    /// The romanized surface, when it differs from the word as written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub romanized: Option<String>,
    /// LP-G — the lexical tone and, when sandhi changed it, the surface tone
    /// (`3 3 → 2 3`). The surface line carries the marks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

/// A paradigm row for the `p` view.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ParadigmCell {
    pub cell: String,
    pub form: String,
    pub gloss: String,
}

/// Everything the card shows for one word in one language.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WordCard {
    pub word: String,
    /// Every reading, headword first, then paradigm cells, then parses.
    pub readings: Vec<Reading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pronunciation: Option<Pronunciation>,
    /// The word in the language's script (the `font` block's codepoints).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// For a word no reading explains: the phonotactic findings (empty means
    /// the word is well-formed but simply not in the lexicon).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phonotactics: Option<Vec<String>>,
    /// The full paradigm of the first reading's root, for the `p` view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paradigm: Vec<ParadigmCell>,
    /// LP-C — the parsed form is no form its listed root produces.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form_check: Option<crate::conlang::oracle::FormFinding>,
    /// LP-E — the form older / younger speakers use (`axis: age` varieties).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub by_age: Vec<(String, String)>,
}

impl WordCard {
    /// Is the word in the lexicon (as a headword, a form, or a parse)?
    pub fn is_known(&self) -> bool {
        !self.readings.is_empty()
    }

    /// The headword the card's `Enter` opens: the first reading's root.
    pub fn root(&self) -> Option<&str> {
        self.readings.first().map(|r| r.root.as_str())
    }
}

/// The language a card is built against.
pub struct Lang<'a> {
    pub phon: &'a Phonology,
    pub morph: &'a Morphology,
    pub entries: &'a [DictionaryEntry],
    pub analyzer: &'a Analyzer,
    pub forms: &'a FormIndex,
    pub font: Option<&'a FontConfig>,
    /// LP-E — the language's varieties (the `axis: age` ones feed `by_age`).
    pub varieties: &'a [crate::conlang::types::variety::Variety],
}

impl Lang<'_> {
    fn has_phonology(&self) -> bool {
        !self.phon.phonemes.is_empty()
    }

    /// Does the word read as this language — at least two segments, every one
    /// of them in the inventory?
    fn looks_native(&self, word: &str) -> bool {
        let seq = self.phon.segment(word);
        seq.len() >= 2 && seq.iter().all(|s| self.phon.phoneme(s).is_some())
    }

    /// Is `word` a known surface (headword, form or parse)?
    pub fn knows(&self, word: &str) -> bool {
        self.forms.contains(word)
            || self.analyzer.is_known_surface(&word.to_lowercase())
            || (self.has_phonology() && self.analyzer.analyze(self.phon, word).parses.iter().any(|p| !p.affixes.is_empty()))
    }

    fn entry_by_root(&self, root: &str) -> Option<&DictionaryEntry> {
        let lc = root.to_lowercase();
        self.entries.iter().find(|e| e.word.trim().to_lowercase() == lc).or_else(|| {
            let segs = self.phon.segment(root);
            self.entries.iter().find(|e| self.phon.segment(e.word.trim()) == segs)
        })
    }
}

/// Explain `word` against one language. `None` when the language has nothing
/// to say: the word is not in its lexicon and either does not read as the
/// language at all or the paragraph is not a conlang context (so an ordinary
/// word of the working language is not judged by a conlang's phonotactics).
pub fn explain(lang: &Lang<'_>, word: &str, conlang_context: bool) -> Option<WordCard> {
    let word = word.trim();
    if word.is_empty() {
        return None;
    }
    let mut readings: Vec<Reading> = Vec::new();
    for hit in lang.forms.lookup(word) {
        let Some(e) = lang.entries.get(hit.entry) else { continue };
        let segmented = if hit.segments.len() > 1 {
            hit.segments.iter().map(|s| s.surface.as_str()).collect::<Vec<_>>().join("-")
        } else {
            String::new()
        };
        readings.push(Reading {
            source: if hit.cell.is_empty() { Source::Headword } else { Source::Paradigm },
            root: e.word.trim().to_string(),
            cell: hit.cell.clone(),
            leipzig: hit.gloss.clone(),
            segmented,
            entry: EntryInfo::of(e),
        });
    }
    // The parser reaches forms no paradigm lists (affixes stacked freely);
    // its analyses are added when they say something the forms did not.
    if lang.has_phonology() {
        for p in lang.analyzer.analyze(lang.phon, word).parses {
            if p.affixes.is_empty() {
                continue;
            }
            let Some(e) = lang.entry_by_root(&p.root) else { continue };
            let tags: Vec<&str> = p.affixes.iter().rev().map(String::as_str).collect();
            let cell = tags.join(".");
            let root = e.word.trim().to_string();
            if readings.iter().any(|r| r.root == root && r.cell == cell) {
                continue;
            }
            readings.push(Reading {
                source: Source::Parser,
                root,
                cell,
                leipzig: format!("{}-{}", base_gloss(e), tags.join("-")),
                segmented: String::new(),
                entry: EntryInfo::of(e),
            });
        }
    }
    // Headword first, then paradigm cells, then parses (stable within each);
    // one reading per root and cell (a bare paradigm cell is the headword).
    readings.sort_by_key(|r| r.source as u8);
    let mut seen = std::collections::HashSet::new();
    readings.retain(|r| seen.insert((r.root.clone(), r.cell.clone())));

    let known = !readings.is_empty();
    let judged = conlang_context && lang.has_phonology() && lang.looks_native(word);
    if !(known || judged) {
        return None;
    }

    let phonotactics = (!known).then(|| {
        crate::conlang::oracle::check_word_with(lang.phon, lang.analyzer, &word.to_lowercase())
            .findings
            .into_iter()
            .filter(|f| f.level == "phonotactics")
            .map(|f| f.message)
            .collect()
    });

    let paradigm = readings
        .first()
        .and_then(|r| lang.entry_by_root(&r.root))
        .and_then(|e| {
            let tmpl = lang.morph.paradigm(e.paradigm.as_deref()?)?;
            let base = base_gloss(e);
            Some(
                paradigm::generate(lang.phon, lang.morph, tmpl, e.word.trim(), &base)
                    .into_iter()
                    .map(|row| ParadigmCell { cell: cell_of(&row.gloss, &base), form: row.form, gloss: row.gloss })
                    .collect::<Vec<_>>(),
            )
        })
        .unwrap_or_default();

    // LP-G — the root's lexical tone, mapped left to right onto the form's
    // syllables. An inflected form keeps the melody on its root syllables
    // when it starts with the root; affix tone is LP-H's.
    let tone = readings.first().and_then(|r| {
        let e = lang.entry_by_root(&r.root)?;
        let starts = word.to_lowercase().starts_with(&e.word.trim().to_lowercase());
        starts.then_some(e.tone.as_deref()).flatten()
    });
    let pronunciation = lang.has_phonology().then(|| pronounce_toned(lang.phon, word, tone)).flatten();
    let script = lang
        .font
        .map(|f| crate::conlang::writing::input::to_script(f, word))
        .filter(|o| o.mapped > 0)
        .map(|o| o.script);

    let form_check = crate::conlang::oracle::check_form(lang.phon, lang.analyzer, lang.forms, &word.to_lowercase());

    let by_age = if lang.has_phonology() { crate::conlang::history::by_age(lang.phon, lang.varieties, word) } else { Vec::new() };

    Some(WordCard { word: word.to_string(), readings, pronunciation, script, phonotactics, paradigm, form_check, by_age })
}

/// The pronunciation lines of `word`; `None` when it does not segment.
/// LP-G — with the entry's lexical `tone`, sandhi runs over it and each
/// syllable of the surface line carries its tone mark.
pub fn pronounce_toned(phon: &Phonology, word: &str, tone: Option<&str>) -> Option<Pronunciation> {
    let underlying = phon.segment(word);
    if underlying.is_empty() {
        return None;
    }
    let surface = allophony_eval::surface_form(phon, &underlying);
    let tones = crate::conlang::phonology::tone_eval::surface_tones(phon, tone);
    let mark = |seq: &[String]| -> String {
        let sylls = syllable::syllabify(phon, seq);
        if sylls.is_empty() {
            return seq.join("");
        }
        let stressed = phon.stress.as_ref().and_then(|r| stress_eval::primary_stress(r, &sylls));
        sylls
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (on, nu, co) = (s.onset.concat(), s.nucleus.concat(), s.coda.concat());
                let body = match tones.as_ref().and_then(|(_, t)| t.get(i)) {
                    Some(t) if !nu.is_empty() => crate::conlang::phonology::tone_eval::mark_syllable(&on, &nu, &co, t),
                    _ => format!("{on}{nu}{co}"),
                };
                if Some(i) == stressed && sylls.len() > 1 { format!("ˈ{body}") } else { body }
            })
            .collect::<Vec<_>>()
            .join(".")
    };
    let tone = tones.as_ref().map(|(lex, surf)| {
        if lex == surf { lex.join(" ") } else { format!("{} → {} (sandhi)", lex.join(" "), surf.join(" ")) }
    });
    let variants = rewrite::variants(&underlying, &phon.allophony, rewrite::Env::phonology(phon))
        .iter()
        .map(|v| mark(v))
        .collect();
    let romanized = match phon.scheme(None) {
        Some(scheme) => crate::conlang::phonology::romanize::romanize(scheme, phon, &surface),
        None => surface
            .iter()
            .map(|ipa| phon.phoneme(ipa).map(|p| p.grapheme().to_string()).unwrap_or_else(|| ipa.clone()))
            .collect(),
    };
    let romanized = (romanized.to_lowercase() != word.to_lowercase()).then_some(romanized);
    Some(Pronunciation { underlying: underlying.join(""), surface: mark(&surface), variants, romanized, tone })
}

/// The passage's interlinear in one language: a column per word (punctuation
/// is not a column), the first reading's segmentation and Leipzig gloss, and
/// an empty free-translation line for the author.
pub fn gloss_passage(lang: &Lang<'_>, text: &str) -> Igt {
    use unicode_segmentation::UnicodeSegmentation;
    let mut words = Vec::new();
    let mut recognised = 0;
    for w in text.unicode_words() {
        let card = explain(lang, w, false);
        let reading = card.as_ref().and_then(|c| c.readings.first());
        match reading {
            Some(r) => {
                recognised += 1;
                let segments = if r.segmented.is_empty() {
                    Vec::new()
                } else {
                    r.segmented
                        .split('-')
                        .zip(r.leipzig.split('-').chain(std::iter::repeat("")))
                        .map(|(s, g)| MorphSeg { surface: s.to_string(), gloss: g.to_string() })
                        .collect()
                };
                words.push(IgtWord {
                    surface: w.to_string(),
                    root: Some(r.root.clone()),
                    gloss: Some(r.leipzig.clone()),
                    segments,
                });
            }
            None => words.push(IgtWord { surface: w.to_string(), root: None, gloss: None, segments: Vec::new() }),
        }
    }
    Igt { text: text.trim().to_string(), words, translation: String::new(), recognised }
}

/// The `para:igt` paragraph body for `igt` in `language`: a Typst comment
/// naming the language, then the aligned block as a raw block, so Typst and
/// the PDF keep the columns.
pub fn igt_block(language: &str, igt: &Igt) -> String {
    format!("// igt: {language}\n```text\n{}\n```\n", igt.render())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phon() -> Phonology {
        let body = r#"{
            phonemes: [
                { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" },
                { ipa: "s", kind: "consonant" }, { ipa: "n", kind: "consonant" },
                { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }, { ipa: "o", kind: "vowel" }
            ],
            classes: { C: ["k", "t", "s", "n"], V: ["a", "i", "o"] },
            stress: "penultimate",
            allophony: [ { rule: "t > s / _ i" } ]
        }"#;
        Phonology::from_hjson(body).unwrap().unwrap()
    }

    fn morph() -> Morphology {
        let body = r#"{
            morphemes: [
                { id: "pl", form: "n", gloss: "PL", position: "suffix" },
                { id: "dat", form: "ki", gloss: "DAT", position: "suffix" }
            ],
            paradigms: [
                { name: "noun", cells: [
                    { features: { number: "pl" }, morphemes: ["pl"] },
                    { features: { case: "dat" }, morphemes: ["dat"] }
                ] }
            ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    fn entry(word: &str, gloss: &str, paradigm: Option<&str>) -> DictionaryEntry {
        serde_json::from_value(serde_json::json!({
            "word": word, "type": "noun", "translation": gloss,
            "era": "third_age", "etymology": "from *kat", "paradigm": paradigm,
        }))
        .expect("entry")
    }

    struct Fixture {
        phon: Phonology,
        morph: Morphology,
        entries: Vec<DictionaryEntry>,
        analyzer: Analyzer,
        forms: FormIndex,
    }

    fn fixture() -> Fixture {
        let phon = phon();
        let morph = morph();
        let entries = vec![entry("kata", "stone", Some("noun")), entry("sino", "river", None)];
        let analyzer = Analyzer::new(&phon, &morph, &entries);
        let forms = FormIndex::build(&phon, &morph, &entries);
        Fixture { phon, morph, entries, analyzer, forms }
    }

    fn lang(f: &Fixture) -> Lang<'_> {
        Lang { phon: &f.phon, morph: &f.morph, entries: &f.entries, analyzer: &f.analyzer, forms: &f.forms, font: None, varieties: &[] }
    }

    #[test]
    fn a_listed_word_shows_its_entry_and_pronunciation() {
        let f = fixture();
        let card = explain(&lang(&f), "Kata", false).expect("card");
        assert_eq!(card.readings.len(), 1);
        let r = &card.readings[0];
        assert_eq!(r.source, Source::Headword);
        assert_eq!(r.entry.gloss, "stone");
        assert_eq!(r.entry.era.as_deref(), Some("third_age"));
        assert_eq!(r.entry.etymology.as_deref(), Some("from *kat"));
        let p = card.pronunciation.expect("pronunciation");
        assert_eq!(p.underlying, "kata");
        assert_eq!(p.surface, "ˈka.ta");
        assert!(card.phonotactics.is_none());
        // The paradigm view lists both cells.
        let cells: Vec<&str> = card.paradigm.iter().map(|c| c.cell.as_str()).collect();
        assert_eq!(cells, ["PL", "DAT"]);
    }

    #[test]
    fn a_lexical_tone_reaches_the_surface_and_the_card() {
        // LP-G: tone on the entry, sandhi over it, a mark per syllable; an
        // inflected form keeps the melody on its root syllables.
        let mut f = fixture();
        f.phon.tone = Some(
            serde_hjson::from_str(r#"{ kind: "register", tones: ["H", "L"], sandhi: [ { rule: "L > H / _ L" } ] }"#).unwrap(),
        );
        f.entries[0].tone = Some("L L".into());
        f.entries[1].tone = Some("HL".into());
        let card = explain(&lang(&f), "sino", false).expect("card");
        let p = card.pronunciation.expect("pronunciation");
        assert_eq!(p.surface, "ˈsi\u{0301}.no\u{0300}");
        assert_eq!(p.tone.as_deref(), Some("H L"));
        let card = explain(&lang(&f), "kata", false).expect("card");
        let p = card.pronunciation.expect("pronunciation");
        assert_eq!(p.tone.as_deref(), Some("L L → H L (sandhi)"));
        assert_eq!(p.surface, "ˈka\u{0301}.ta\u{0300}");
        let p = explain(&lang(&f), "kataki", false).expect("card").pronunciation.unwrap();
        assert_eq!(p.surface, "ka\u{0301}.ˈta\u{0300}.ki");
        // No tone system → no marks.
        f.phon.tone = None;
        let p = explain(&lang(&f), "sino", false).expect("card").pronunciation.unwrap();
        assert_eq!((p.surface.as_str(), p.tone.as_deref()), ("ˈsi.no", None));
    }

    #[test]
    fn an_inflected_word_names_its_root_cell_and_gloss() {
        let f = fixture();
        let card = explain(&lang(&f), "katan", false).expect("card");
        let r = &card.readings[0];
        assert_eq!(r.source, Source::Paradigm);
        assert_eq!(r.root, "kata");
        assert_eq!(r.cell, "PL");
        assert_eq!(r.leipzig, "stone-PL");
        assert_eq!(r.segmented, "kata-n");
    }

    #[test]
    fn the_parser_reaches_a_stacked_form_no_paradigm_lists() {
        let f = fixture();
        // kata-n-ki: no single cell has both PL and DAT.
        let card = explain(&lang(&f), "katanki", false).expect("card");
        let r = card.readings.iter().find(|r| r.source == Source::Parser).expect("parse");
        assert_eq!(r.root, "kata");
        assert_eq!(r.cell, "PL.DAT");
        assert_eq!(r.leipzig, "stone-PL-DAT");
    }

    #[test]
    fn an_unlisted_word_gets_the_phonotactic_verdict_only_in_a_conlang_context() {
        let f = fixture();
        assert!(explain(&lang(&f), "tosa", false).is_none(), "outside a conlang context: no card");
        let card = explain(&lang(&f), "tosa", true).expect("card");
        assert!(!card.is_known());
        assert_eq!(card.phonotactics.as_deref(), Some(&[][..]), "well-formed, just unlisted");
        // A word that does not read as the language never gets a card.
        assert!(explain(&lang(&f), "xyzzy", true).is_none());
    }

    #[test]
    fn a_passage_glosses_word_by_word_with_an_empty_free_line() {
        let f = fixture();
        let igt = gloss_passage(&lang(&f), "Katan sino, tosa.");
        assert_eq!(igt.words.len(), 3);
        assert_eq!(igt.recognised, 2);
        let out = igt.render();
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("kata-n"), "{out}");
        assert!(lines[1].starts_with("stone-PL"), "{out}");
        assert!(lines[1].contains("river"), "{out}");
        assert!(lines[1].contains("tosa"), "unknown words pass through: {out}");
        assert_eq!(lines[2], "''");
        let block = igt_block("Kel", &igt);
        assert!(block.starts_with("// igt: Kel\n```text\n"));
        assert!(block.ends_with("```\n"));
    }
}
