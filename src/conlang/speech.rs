//! 3.26 LANG-PROSE (LP-D) — who speaks what.
//!
//! A `#lang("kel")[…]` span inside a line of dialogue that the dialogue
//! engine attributes to a character with certainty (`dialogue::attribute`)
//! counts toward that character's language mix. The mix feeds the ConLang hub
//! and `inkhaven language speakers`; a character who has declared proficiencies
//! but none in the language they are heard speaking is reported once per
//! chapter (the review pass and `language speakers`).
//!
//! This is LANG-2's deferred code-switching, cut to what the prose needs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use uuid::Uuid;

use crate::conlang::links::ConlangLinks;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::NodeKind;
use crate::store::Store;

/// One language span heard in one attributed line.
#[derive(Debug, Clone, PartialEq)]
pub struct Utterance {
    pub character: String,
    /// The language book's title.
    pub language: String,
    pub chapter_ord: u32,
    pub words: usize,
    pub para_id: Option<Uuid>,
}

/// One character's share of a language.
#[derive(Debug, Clone, PartialEq)]
pub struct MixRow {
    pub character: String,
    pub spans: usize,
    pub words: usize,
    pub chapters: BTreeSet<u32>,
}

/// A character heard speaking a language they declare no proficiency in.
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    pub character: String,
    pub language: String,
    pub chapter_ord: u32,
    pub words: usize,
    /// The first paragraph it happens in, in that chapter.
    pub para_id: Option<Uuid>,
}

/// Every language span heard in attributed dialogue.
#[derive(Debug, Clone, Default)]
pub struct SpeakerMix {
    pub utterances: Vec<Utterance>,
}

impl SpeakerMix {
    /// Who speaks `language`, most words first.
    pub fn of_language(&self, language: &str) -> Vec<MixRow> {
        let mut by: BTreeMap<String, MixRow> = BTreeMap::new();
        for u in self.utterances.iter().filter(|u| u.language.eq_ignore_ascii_case(language)) {
            let row = by.entry(u.character.clone()).or_insert_with(|| MixRow {
                character: u.character.clone(),
                spans: 0,
                words: 0,
                chapters: BTreeSet::new(),
            });
            row.spans += 1;
            row.words += u.words;
            row.chapters.insert(u.chapter_ord);
        }
        let mut rows: Vec<MixRow> = by.into_values().collect();
        rows.sort_by(|a, b| b.words.cmp(&a.words).then_with(|| a.character.cmp(&b.character)));
        rows
    }

    /// Characters heard speaking a language they declare nothing in, once
    /// per (character, language, chapter). Only a character with at least one
    /// declared proficiency is judged: an undeclared character is unprofiled,
    /// not "none".
    pub fn mismatches(&self, links: &ConlangLinks) -> Vec<Mismatch> {
        let declared = |character: &str| {
            links.characters.iter().find(|(name, _)| name.eq_ignore_ascii_case(character)).map(|(_, l)| &l.languages)
        };
        let mut out: Vec<Mismatch> = Vec::new();
        for u in &self.utterances {
            let Some(langs) = declared(&u.character) else { continue };
            if langs.is_empty() || langs.iter().any(|p| p.language.eq_ignore_ascii_case(&u.language)) {
                continue;
            }
            match out.iter_mut().find(|m| {
                m.character == u.character && m.language == u.language && m.chapter_ord == u.chapter_ord
            }) {
                Some(m) => m.words += u.words,
                None => out.push(Mismatch {
                    character: u.character.clone(),
                    language: u.language.clone(),
                    chapter_ord: u.chapter_ord,
                    words: u.words,
                    para_id: u.para_id,
                }),
            }
        }
        out
    }
}

/// The language spans of `body` heard in the attributed line `speech`, as
/// (language key, words).
pub fn spans_in_speech(body: &str, speech: &str) -> Vec<(String, usize)> {
    crate::conlang::span::texts(body)
        .into_iter()
        .filter_map(|(key, inner)| {
            let plain = crate::audiobook::typst_to_plain(&inner);
            let plain = plain.trim();
            (!plain.is_empty() && speech.contains(plain)).then(|| (key, plain.split_whitespace().count()))
        })
        .collect()
}

/// Gather the mix over every user book from the dialogue store. With
/// `refresh`, the dialogue engine is brought up to date first (hash-cached:
/// only changed chapters are re-detected); without it the stored spans are
/// read as they are.
pub fn collect(
    store: &Store,
    hierarchy: &Hierarchy,
    refresh: Option<(&crate::project::ProjectLayout, &crate::config::Config)>,
) -> SpeakerMix {
    let mut mix = SpeakerMix::default();
    let table = crate::conlang::span::LangTable::load(store, hierarchy);
    if table.langs.is_empty() {
        return mix;
    }
    let Ok(ds) = crate::dialogue::DialogueStore::open(store.project_root()) else { return mix };
    let books: Vec<_> = hierarchy
        .iter()
        .filter(|n| n.kind == NodeKind::Book && n.parent_id.is_none() && n.system_tag.is_none())
        .cloned()
        .collect();
    let now = chrono::Utc::now().to_rfc3339();
    let mut bodies: HashMap<Uuid, Option<String>> = HashMap::new();
    for book in &books {
        if let Some((layout, cfg)) = refresh {
            let _ = crate::dialogue::refresh_book(&ds, layout, hierarchy, cfg, book, None, &now);
        }
        let Ok(spans) = ds.certain_spans(&book.slug) else { continue };
        for (ord, span) in spans {
            let Some(character) = span.attribution_name.clone() else { continue };
            let Ok(pid) = Uuid::parse_str(&span.para_id) else { continue };
            let body = bodies
                .entry(pid)
                .or_insert_with(|| store.get_content(pid).ok().flatten().map(|b| String::from_utf8_lossy(&b).into_owned()));
            let Some(body) = body.as_deref() else { continue };
            if !body.contains("#lang(") {
                continue;
            }
            for (key, words) in spans_in_speech(body, &span.speech_text) {
                let Some(lang) = table.resolve(&key) else { continue };
                mix.utterances.push(Utterance {
                    character: character.clone(),
                    language: lang.name.clone(),
                    chapter_ord: ord,
                    words,
                    para_id: Some(pid),
                });
            }
        }
    }
    mix
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conlang::links::Level;

    fn u(c: &str, l: &str, ch: u32, w: usize) -> Utterance {
        Utterance { character: c.into(), language: l.into(), chapter_ord: ch, words: w, para_id: None }
    }

    #[test]
    fn a_span_counts_only_when_it_is_in_the_attributed_line() {
        let body = "\"Go #lang(\"kel\")[katan sino],\" Mara said. #lang(\"kel\")[tosa] was carved above.";
        let speech = "Go katan sino,";
        assert_eq!(spans_in_speech(body, speech), vec![("kel".to_string(), 2)]);
    }

    #[test]
    fn the_mix_and_the_mismatches() {
        let mix = SpeakerMix { utterances: vec![u("Mara", "Kel", 1, 2), u("Mara", "Kel", 3, 4), u("Tam", "Kel", 3, 1), u("Tam", "Kel", 3, 2), u("Ilse", "Kel", 2, 1)] };
        let rows = mix.of_language("kel");
        assert_eq!(rows[0].character, "Mara");
        assert_eq!((rows[0].spans, rows[0].words, rows[0].chapters.len()), (2, 6, 2));

        let mut links = ConlangLinks::default();
        links.set_character_proficiency("Mara", "Kel", Level::Fluent);
        links.set_character_proficiency("Tam", "Quenya", Level::Native);
        // Ilse declares nothing: unprofiled, not judged.
        let m = mix.mismatches(&links);
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!((m[0].character.as_str(), m[0].chapter_ord, m[0].words), ("Tam", 3, 3));
    }
}
