//! `inkhaven language doctor` — a health report for a language sub-book:
//! phonotactic/homophone/coverage checks over its dictionary + manuscript usage.
//! Split out of the flat handler.

use std::path::Path;

use crate::conlang::types::validate::{Finding, Severity};
use crate::error::{Error, Result};

use super::*;

/// LB-1: parse and validate every typed HJSON block under a chapter instead
/// of counting paragraphs. A body that does not look like HJSON (no fenced
/// block and no leading `{`) is prose and is skipped. Pure, so it is tested
/// without a store.
pub(crate) fn block_findings(chapter: &str, paragraph: &str, body: &str) -> Vec<Finding> {
    use crate::conlang::types::diachronic::Diachronics;
    use crate::conlang::types::grammar::GrammarSpec;
    use crate::conlang::types::morphology::Morphology;
    use crate::conlang::Phonology;

    let looks_like_hjson = crate::language_entry::extract_hjson_block(body).is_some()
        || body.trim_start().starts_with('{');
    if !looks_like_hjson {
        return Vec::new();
    }
    let loc = format!("{chapter}/{paragraph}");
    let err = |message: String| Finding { severity: Severity::Error, location: loc.clone(), message };
    let mut out = Vec::new();
    match chapter.to_lowercase().as_str() {
        "phonology" => {
            match Phonology::from_hjson(body) {
                Err(e) => out.push(err(e)),
                Ok(Some(p)) if !p.phonemes.is_empty() => {
                    for f in p.validate() {
                        out.push(Finding { location: format!("{loc}: {}", f.location), ..f });
                    }
                }
                Ok(_) => {}
            }
            if let Err(e) = Diachronics::from_hjson(body) {
                out.push(err(e));
            }
        }
        "grammar" | "morphology" => {
            match Morphology::from_hjson(body) {
                Err(e) => out.push(err(e)),
                Ok(Some(m)) => {
                    for (at, message) in m.validate() {
                        out.push(Finding { severity: Severity::Warning, location: format!("{loc}: {at}"), message });
                    }
                }
                Ok(None) => {}
            }
            if let Err(e) = GrammarSpec::from_hjson(body) {
                out.push(err(e));
            }
        }
        _ => {}
    }
    out
}

/// LP-G — the entries whose `tone` is wrong for the language: a tone on a
/// language with no tone system, an undeclared label, a count that does not
/// match the syllables, or a second pitch accent. Pure, for the tests.
pub(crate) fn entry_tone_findings(
    phon: &crate::conlang::Phonology,
    entries: &[(String, crate::language_entry::DictionaryEntry)],
) -> Vec<Finding> {
    let mut out = Vec::new();
    for (title, e) in entries {
        let Some(raw) = e.tone.as_deref() else { continue };
        let loc = format!("Dictionary/{title}: tone");
        match &phon.tone {
            None => out.push(Finding {
                severity: Severity::Warning,
                location: loc,
                message: "the entry has a tone, but the Phonology declares no `tone` system".into(),
            }),
            Some(system) => {
                for m in crate::conlang::phonology::tone_eval::lexical_problems(system, phon, e.word.trim(), raw) {
                    out.push(Finding { severity: Severity::Warning, location: loc.clone(), message: m });
                }
            }
        }
    }
    out
}

/// health report for a language
/// sub-book.  Walks every chapter, counts entries +
/// rules + samples, computes coverage metrics, and
/// emits a human-readable summary on stdout.  Exit
/// code 0 always — informational, not a gate.
///
/// Coverage gap analysis (§13 of the proposal):
///   * count manuscript words (working language) that
///     don't appear as translations in this language's
///     dictionary.  Surfaces vocabulary the author has
///     written in prose but hasn't yet defined a
///     translation for.
///   * count dictionary entries that lack examples —
///     half-finished work.
///   * count entries that lack inflection paradigms —
///     hint that the lexicon overlay won't catch
///     inflected forms for those words.
pub(crate) fn doctor(project: &Path, language: &str, json: bool) -> Result<()> {
    use crate::store::node::NodeKind;
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let store = Store::open(layout, &cfg)?;
    let hierarchy = Hierarchy::load(&store)?;

    let lang_root = hierarchy
        .iter()
        .find(|n| {
            n.kind == NodeKind::Book
                && n.system_tag.as_deref() == Some(SYSTEM_TAG_LANGUAGES)
        })
        .cloned()
        .ok_or_else(|| {
            Error::Store(
                "Language system book missing — re-open the project to seed it".into(),
            )
        })?;
    let lang_book = hierarchy
        .children_of(Some(lang_root.id))
        .into_iter()
        .find(|n| {
            n.kind == NodeKind::Book && n.title.eq_ignore_ascii_case(language)
        })
        .cloned()
        .ok_or_else(|| super::wording::language_not_found(language))?;

    // Walk each chapter's paragraphs.  We don't reach
    // for the in-memory TUI helpers because doctor /
    // export need to run from a headless CLI process.
    let chapters = hierarchy.children_of(Some(lang_book.id));
    let mut dict_entries: Vec<(String, crate::language_entry::DictionaryEntry)> =
        Vec::new();
    let mut dict_unparseable = 0usize;
    let mut grammar_count = 0usize;
    let mut phonology_count = 0usize;
    let mut sample_count = 0usize;
    let mut findings: Vec<Finding> = Vec::new();
    let mut meta: Option<crate::language_entry::MetaOverview> = None;
    for chapter in &chapters {
        let title_lc = chapter.title.to_lowercase();
        let paragraphs: Vec<_> = hierarchy
            .collect_subtree(chapter.id)
            .into_iter()
            .filter_map(|id| hierarchy.get(id))
            .filter(|n| n.kind == NodeKind::Paragraph)
            .cloned()
            .collect();
        match title_lc.as_str() {
            "dictionary" => {
                for p in &paragraphs {
                    let Ok(Some(bytes)) = store.get_content(p.id) else {
                        continue;
                    };
                    let Ok(body) = std::str::from_utf8(&bytes) else {
                        continue;
                    };
                    match crate::language_entry::parse(body) {
                        Ok(Some(e)) => dict_entries.push((p.title.clone(), e)),
                        Ok(None) => dict_unparseable += 1,
                        Err(_) => dict_unparseable += 1,
                    }
                }
            }
            "grammar" | "morphology" | "phonology" => {
                if title_lc == "phonology" {
                    phonology_count = paragraphs.len();
                } else {
                    grammar_count += paragraphs.len();
                }
                for p in &paragraphs {
                    let Ok(Some(bytes)) = store.get_content(p.id) else {
                        continue;
                    };
                    let Ok(body) = std::str::from_utf8(&bytes) else {
                        continue;
                    };
                    findings.extend(block_findings(&chapter.title, &p.title, body));
                }
            }
            "sample texts" => sample_count = paragraphs.len(),
            "meta" => {
                for p in &paragraphs {
                    if p.title.eq_ignore_ascii_case("overview") {
                        let Ok(Some(bytes)) = store.get_content(p.id) else {
                            continue;
                        };
                        if let Ok(body) = std::str::from_utf8(&bytes) {
                            if let Ok(Some(m)) =
                                crate::language_entry::parse_meta_overview(body)
                            {
                                meta = Some(m);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // LP-G — each entry's lexical tone against the tone system and its
    // syllables.
    if let Ok(Some(phon)) = load_phonology(&store, &hierarchy, &lang_book) {
        findings.extend(entry_tone_findings(&phon, &dict_entries));
    }

    let total_entries = dict_entries.len();
    let with_examples = dict_entries
        .iter()
        .filter(|(_, e)| !e.example.trim().is_empty())
        .count();
    let with_inflection = dict_entries
        .iter()
        .filter(|(_, e)| !e.inflection.is_empty())
        .count();
    let missing_examples = total_entries.saturating_sub(with_examples);
    let missing_inflection = total_entries.saturating_sub(with_inflection);

    // Coverage-gap analysis: which working-language
    // words in the manuscript have no dictionary
    // translation?  Walk every paragraph in user
    // books (skip system books — Notes / Places /
    // Characters / Artefacts / Prompts / Language /
    // Typst are reference material, not manuscript
    // prose) and collect their words.
    use unicode_segmentation::UnicodeSegmentation;
    let dictionary_translations: std::collections::HashSet<String> = dict_entries
        .iter()
        .filter_map(|(_, e)| {
            let t = e.translation.trim().to_lowercase();
            if t.is_empty() { None } else { Some(t) }
        })
        .collect();
    let mut manuscript_words: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    for node in hierarchy.iter() {
        if node.kind != NodeKind::Paragraph {
            continue;
        }
        // Skip system-book content.
        let mut cursor = Some(node.id);
        let mut is_system = false;
        while let Some(id) = cursor {
            if let Some(n) = hierarchy.get(id) {
                if n.system_tag.is_some() {
                    is_system = true;
                    break;
                }
                cursor = n.parent_id;
            } else {
                break;
            }
        }
        if is_system {
            continue;
        }
        if let Ok(Some(bytes)) = store.get_content(node.id) {
            if let Ok(body) = std::str::from_utf8(&bytes) {
                for w in UnicodeSegmentation::unicode_words(body) {
                    let lc = w.to_lowercase();
                    // Stop-word-ish filter: drop
                    // 1-letter "words" (a, I) — most
                    // are noise; the rest are too
                    // common to be worth flagging.
                    if lc.chars().count() < 2 {
                        continue;
                    }
                    manuscript_words.insert(lc);
                }
            }
        }
    }
    let manuscript_word_count = manuscript_words.len();
    let undefined_words: Vec<String> = manuscript_words
        .difference(&dictionary_translations)
        .cloned()
        .collect();

    // 1.2.13+ Phase D.1 — JSON mode emits the same
    // numbers in a structured form so CI pipelines
    // can gate on `coverage.with_example_pct < 80`
    // etc.  Returns early; the text render below
    // stays unchanged.
    if json {
        use serde_json::{json, Map, Value};
        let mut sorted_undefined: Vec<String> =
            undefined_words.iter().take(50).cloned().collect();
        sorted_undefined.sort();
        let example_pct = if total_entries > 0 {
            with_examples * 100 / total_entries
        } else {
            0
        };
        let inflection_pct = if total_entries > 0 {
            with_inflection * 100 / total_entries
        } else {
            0
        };
        let coverage_pct = if manuscript_word_count > 0 {
            manuscript_word_count.saturating_sub(undefined_words.len()) * 100
                / manuscript_word_count
        } else {
            0
        };
        let mut report = Map::new();
        report.insert("language".into(), Value::String(lang_book.title.clone()));
        report.insert(
            "meta".into(),
            meta.as_ref()
                .map(|m| json!({
                    "name": m.name,
                    "language_kind": m.language_kind,
                    "family": m.family,
                    "iso_code": m.iso_code,
                    "alphabet_count": m.alphabet.len(),
                    "reading_direction": m.reading_direction,
                }))
                .unwrap_or(Value::Null),
        );
        report.insert(
            "chapters".into(),
            json!({
                "dictionary_parseable": total_entries,
                "dictionary_unparseable": dict_unparseable,
                "grammar": grammar_count,
                "phonology": phonology_count,
                "sample_texts": sample_count,
            }),
        );
        report.insert(
            "blocks".into(),
            json!({
                "errors": findings.iter().filter(|f| f.severity == Severity::Error).count(),
                "warnings": findings.iter().filter(|f| f.severity == Severity::Warning).count(),
                "findings": findings
                    .iter()
                    .map(|f| json!({
                        "severity": f.severity.as_str(),
                        "location": f.location,
                        "message": f.message,
                    }))
                    .collect::<Vec<_>>(),
            }),
        );
        report.insert(
            "coverage".into(),
            json!({
                "with_example": with_examples,
                "with_example_pct": example_pct,
                "with_paradigm": with_inflection,
                "with_paradigm_pct": inflection_pct,
                "missing_example": missing_examples,
                "missing_paradigm": missing_inflection,
            }),
        );
        report.insert(
            "manuscript_gap".into(),
            json!({
                "unique_words": manuscript_word_count,
                "uncovered_count": undefined_words.len(),
                "coverage_pct": coverage_pct,
                "uncovered_sample": sorted_undefined,
            }),
        );
        let s = serde_json::to_string_pretty(&Value::Object(report))
            .map_err(|e| Error::Config(format!("serialising json: {e}")))?;
        println!("{s}");
        return Ok(());
    }

    // Emit the human-readable report.
    println!("Language doctor — `{}`", lang_book.title);
    println!();
    if let Some(m) = meta.as_ref() {
        if !m.name.is_empty() {
            println!("  name           : {}", m.name);
        }
        if !m.language_kind.is_empty() {
            println!("  kind           : {}", m.language_kind);
        }
        if !m.family.is_empty() {
            println!("  family         : {}", m.family);
        }
        if !m.iso_code.is_empty() {
            println!("  iso_code       : {}", m.iso_code);
        }
        if !m.alphabet.is_empty() {
            println!("  alphabet       : {} entries", m.alphabet.len());
        }
        if !m.reading_direction.is_empty() {
            println!("  direction      : {}", m.reading_direction);
        }
        println!();
    } else {
        println!("  Meta/overview  : MISSING or unparseable");
        println!();
    }
    println!("Chapters");
    println!("  Dictionary     : {total_entries} parseable entries");
    if dict_unparseable > 0 {
        println!(
            "                   {dict_unparseable} unparseable (no HJSON block — pre-Phase-B authoring)"
        );
    }
    println!("  Grammar        : {grammar_count} rules");
    println!("  Phonology      : {phonology_count} rules");
    println!("  Sample texts   : {sample_count} samples");
    println!();
    println!("Blocks (Phonology / Grammar HJSON)");
    if findings.is_empty() {
        println!("  every block parses and validates");
    } else {
        let errors = findings.iter().filter(|f| f.severity == Severity::Error).count();
        let warnings = findings.len() - errors;
        println!("  {errors} error(s), {warnings} warning(s)");
        for f in &findings {
            println!("  · {f}");
        }
    }
    println!();
    println!("Dictionary coverage");
    if total_entries > 0 {
        let example_pct = with_examples * 100 / total_entries;
        let inflection_pct = with_inflection * 100 / total_entries;
        println!(
            "  with example   : {with_examples}/{total_entries} ({example_pct}%)"
        );
        println!(
            "  with paradigm  : {with_inflection}/{total_entries} ({inflection_pct}%)"
        );
        if missing_examples > 0 {
            println!("  missing example: {missing_examples}");
        }
        if missing_inflection > 0 {
            println!(
                "  missing paradigm: {missing_inflection} (overlay won't catch inflected forms)"
            );
        }
    } else {
        println!("  no dictionary entries yet — try `inkhaven language add-word`");
    }
    println!();
    println!("Manuscript gap analysis");
    println!("  unique words (≥2 chars) in manuscript prose: {manuscript_word_count}");
    let undefined_count = undefined_words.len();
    if total_entries > 0 {
        let covered = manuscript_word_count.saturating_sub(undefined_count);
        let pct = if manuscript_word_count > 0 {
            covered * 100 / manuscript_word_count
        } else {
            0
        };
        println!("  covered by dictionary: {covered}/{manuscript_word_count} ({pct}%)");
        if undefined_count > 0 {
            println!("  uncovered words (sample, max 15):");
            let mut sample: Vec<&String> = undefined_words.iter().take(15).collect();
            sample.sort();
            for w in sample {
                println!("    · {w}");
            }
            if undefined_count > 15 {
                println!("    ... and {} more", undefined_count - 15);
            }
        }
    } else {
        println!("  (skipping — no dictionary entries to compare against)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_paragraphs_are_not_blocks() {
        assert!(block_findings("Phonology", "notes", "The language favours open syllables.").is_empty());
        // LP-G: entry tones.
        let phon = crate::conlang::Phonology::from_hjson(
            r#"{ phonemes: [ { ipa: "m", kind: "consonant" }, { ipa: "a", kind: "vowel" } ], tone: { kind: "register", tones: ["H", "L"] } }"#,
        )
        .unwrap()
        .unwrap();
        let e = |w: &str, t: &str| {
            (w.to_string(), crate::language_entry::DictionaryEntry { word: w.into(), tone: Some(t.into()), ..Default::default() })
        };
        let f = entry_tone_findings(&phon, &[e("mama", "HL"), e("ma", "H L")]);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].location == "Dictionary/ma: tone" && f[0].message.contains("2 tone(s) for 1"), "{f:?}");
        assert!(block_findings("Grammar", "notes", "").is_empty());
    }

    #[test]
    fn a_phonology_block_with_a_typo_is_reported_by_location() {
        // LB-1: the unknown kind no longer fails parsing; doctor names it.
        let body = r#"{
            phonemes: [ { ipa: "t", kind: "consonant" }, { ipa: "a", kind: "vowel" } ],
            classes: { C: ["t"] },
            constraints: [ { kind: "bogus_kind_typo" }, { kind: "forbid_in_coda", classes: ["NoSuchClass"] } ]
        }"#;
        let f = block_findings("Phonology", "inventory", body);
        assert_eq!(f.len(), 2, "{f:?}");
        assert_eq!(f[0].severity, Severity::Error);
        assert_eq!(f[0].location, "Phonology/inventory: constraints[0]");
        assert!(f[0].message.contains("bogus_kind_typo"));
        assert_eq!(f[1].location, "Phonology/inventory: constraints[1]");
    }

    #[test]
    fn a_malformed_block_is_a_parse_error_finding() {
        let f = block_findings("Phonology", "inventory", "{ phonemes: [ { ipa: \"t\", kind: \"stop\" } ] }");
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].location, "Phonology/inventory");
        assert!(f[0].message.starts_with("phonology HJSON parse failed"), "{}", f[0].message);

        let g = block_findings("Grammar", "affixes", "{ morphemes: [ { id: 1 } ] }");
        assert!(!g.is_empty(), "a morphology block with a wrong field type is reported");
        assert!(g[0].message.starts_with("morphology HJSON parse failed"), "{}", g[0].message);
    }

    #[test]
    fn clean_blocks_produce_nothing() {
        let phon = r#"{ phonemes: [ { ipa: "t", kind: "consonant" }, { ipa: "a", kind: "vowel" } ], classes: { C: ["t"], V: ["a"] }, templates: { root: [ { pattern: "C V" } ] } }"#;
        assert!(block_findings("Phonology", "inventory", phon).is_empty());
        let morph = r#"{ morphemes: [ { id: "pl", gloss: "PL", form: "i", position: "suffix" } ] }"#;
        assert!(block_findings("Grammar", "affixes", morph).is_empty());
    }
}
