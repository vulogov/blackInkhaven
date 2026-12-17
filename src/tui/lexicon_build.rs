//! Build the multilingual entity-name lexicon from the current
//! project hierarchy + config, plus the `LexiconKind` enum that
//! routes the editor's meta chords (`P` / `C` / `G` / `Y`) to
//! the right system book for lexicon-RAG inference. Extracted
//! from `tui::app` in the 1.2.7 refactor.

use std::collections::HashMap;

use uuid::Uuid;

use crate::config::Config;
use crate::language_entry::{self, DictionaryEntry};
use crate::store::Store;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::NodeKind;

/// 1.2.13+ Phase B.2 — side-product of `build_lexicon`.
/// Maps a lowercased surface form (lemma or any inflection
/// value) to the `DictionaryEntry` it came from, so the
/// editor footer can render the
/// `[word · POS · translation]` chip when the cursor lands
/// on a Language hit.
#[derive(Debug, Default, Clone)]
pub(crate) struct LanguageEntryIndex {
    forms: HashMap<String, DictionaryEntry>,
}

impl LanguageEntryIndex {
    pub(crate) fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }

    /// Case-insensitive lookup.  The buffer-text under a
    /// Language hit may not exactly match the lemma — the
    /// user could have written it in a different case or
    /// hit an inflected form — so we lowercase both sides.
    pub(crate) fn lookup(&self, form: &str) -> Option<&DictionaryEntry> {
        self.forms.get(&form.to_lowercase())
    }
}

/// Locate the Places and Characters system books in the loaded hierarchy
/// and compile a fresh `Lexicon` from their nested paragraph titles. Called
/// at startup and after every successful save. Stemmer languages come from
/// `editor.stemming.languages` in the project config. Unknown language
/// names are skipped silently (with a tracing warning) so a typo doesn't
/// break the editor.
///
/// 1.2.13+ — also returns a `LanguageEntryIndex` covering every word in
/// every Language sub-book's Dictionary chapter.  The index is keyed by
/// the lowercased surface form (lemma + every inflection-paradigm form)
/// and lets the editor footer render a `[word · POS · translation]`
/// chip when the cursor lands on a Language hit.  Empty when the project
/// has no Language books or every entry's body is pre-Phase-B (no
/// fenced HJSON block).
pub(super) fn build_lexicon(
    hierarchy: &Hierarchy,
    cfg: &Config,
    store: &Store,
) -> (super::lexicon::Lexicon, LanguageEntryIndex) {
    use super::lexicon::LexCategory;
    let mut places: Option<Uuid> = None;
    let mut characters: Option<Uuid> = None;
    let mut notes: Option<Uuid> = None;
    let mut artefacts: Option<Uuid> = None;
    let mut languages: Option<Uuid> = None;
    for node in hierarchy.iter() {
        match node.system_tag.as_deref() {
            Some(crate::store::SYSTEM_TAG_PLACES) => places = Some(node.id),
            Some(crate::store::SYSTEM_TAG_CHARACTERS) => characters = Some(node.id),
            Some(crate::store::SYSTEM_TAG_NOTES) => notes = Some(node.id),
            Some(crate::store::SYSTEM_TAG_ARTEFACTS) => artefacts = Some(node.id),
            Some(crate::store::SYSTEM_TAG_LANGUAGES) => languages = Some(node.id),
            _ => {}
        }
    }
    // Precedence: top-level `language` (when non-empty) wins over the
    // legacy `editor.stemming.languages` list. The former is the one-knob
    // primary setting; the latter stays for power users who want to
    // stem across multiple languages simultaneously.
    let algos: Vec<rust_stemmers::Algorithm> = if !cfg.language.trim().is_empty() {
        match crate::config::parse_stemmer_language(&cfg.language) {
            Some(a) => vec![a],
            None => {
                tracing::warn!(
                    "language `{}` is not a known Snowball algorithm — \
                     stemmer disabled (falling back to exact-phrase matching)",
                    cfg.language
                );
                Vec::new()
            }
        }
    } else {
        cfg.editor
            .stemming
            .languages
            .iter()
            .filter_map(|name| match crate::config::parse_stemmer_language(name) {
                Some(a) => Some(a),
                None => {
                    tracing::warn!(
                        "editor.stemming.languages: unknown language `{name}` — skipped"
                    );
                    None
                }
            })
            .collect()
    };
    // Higher-priority first: Place > Character > Artefact > Note —
    // matches the renderer's overlap precedence so the build-time
    // dedupe and the per-column style picker agree.
    let mut books: Vec<(Uuid, LexCategory)> = Vec::new();
    if let Some(id) = places {
        books.push((id, LexCategory::Place));
    }
    if let Some(id) = characters {
        books.push((id, LexCategory::Character));
    }
    if let Some(id) = artefacts {
        books.push((id, LexCategory::Artefact));
    }
    if let Some(id) = notes {
        books.push((id, LexCategory::Note));
    }
    // 1.2.13+ — Language books.  Each per-language
    // sub-book contributes its `Dictionary` chapter's
    // subtree (skipping `Meta`, `Grammar`,
    // `Phonology`, `Sample texts`) so only the
    // dictionary entries become lexicon hits, not the
    // grammar exposition or sample-text bodies.
    // Dictionary chapter is located by exact title
    // match — the title is fixed by the
    // `inkhaven language init` scaffolder; renaming
    // it would silently lose the overlay (Phase D
    // adds `language doctor` to surface this kind of
    // drift).
    let mut dictionary_roots: Vec<Uuid> = Vec::new();
    if let Some(lang_root) = languages {
        for lang_book in hierarchy.children_of(Some(lang_root)) {
            for chapter in hierarchy.children_of(Some(lang_book.id)) {
                if chapter.title.eq_ignore_ascii_case("Dictionary") {
                    books.push((chapter.id, LexCategory::Language));
                    dictionary_roots.push(chapter.id);
                }
            }
        }
    }
    let mut lexicon = super::lexicon::Lexicon::build(hierarchy, &books, algos);

    // Phase B.2 — paradigm expansion + entry index.
    // Walk every Dictionary subtree's paragraphs, read
    // each body via the store, parse the fenced HJSON
    // block, and:
    //   * register every surface form (lemma + inflection
    //     values) in the LanguageEntryIndex,
    //   * feed every form OTHER THAN the lemma into the
    //     lexicon as an extra Language-category name
    //     (the lemma is already in the lexicon by virtue
    //     of being the paragraph title).
    let mut index = LanguageEntryIndex::default();
    let mut extras: Vec<(String, super::lexicon::LexCategory)> = Vec::new();
    for root in &dictionary_roots {
        for id in hierarchy.collect_subtree(*root) {
            if id == *root {
                continue;
            }
            let Some(node) = hierarchy.get(id) else {
                continue;
            };
            if node.kind != NodeKind::Paragraph {
                continue;
            }
            let body = match store.get_content(id) {
                Ok(Some(bytes)) => bytes,
                _ => continue,
            };
            let body_str = match std::str::from_utf8(&body) {
                Ok(s) => s,
                Err(_) => continue, // binary content shouldn't happen for dictionary entries
            };
            let entry = match language_entry::parse(body_str) {
                Ok(Some(e)) => e,
                Ok(None) => continue, // pre-Phase-B entry — title still in lexicon, just no index data
                Err(err) => {
                    tracing::warn!(
                        "language entry `{}` HJSON parse failed: {}",
                        node.title,
                        err
                    );
                    continue;
                }
            };
            let title_lc = node.title.trim().to_lowercase();
            // Insert under the title (the canonical lemma)
            // first so an entry whose `word` field
            // disagrees with its paragraph title still
            // looks up by the title the lexicon hit
            // matched.
            if !title_lc.is_empty() {
                index.forms.insert(title_lc, entry.clone());
            }
            for form in entry.surface_forms() {
                let key = form.to_lowercase();
                if key.is_empty() {
                    continue;
                }
                // Don't double-add the lemma — the
                // paragraph title already covers it.
                if key != node.title.trim().to_lowercase() {
                    extras.push((form.to_string(), super::lexicon::LexCategory::Language));
                }
                index.forms.entry(key).or_insert_with(|| entry.clone());
            }
        }
    }
    lexicon.add_extra_forms(extras);

    // MYTH-1 — declared symbol vocabulary highlights lavender. The tokens are
    // compiled into myth.duckdb on every Mythology-book save; add them as
    // Symbol-category surface forms (no-op if no Mythology book / no symbols).
    if let Some(book) = hierarchy
        .iter()
        .find(|n| n.kind == crate::store::node::NodeKind::Book && n.system_tag.is_none())
    {
        if let Ok(ms) = crate::myth::MythStore::open(store.project_root()) {
            // Rebuild the inventory + highlight vocab from the Mythology book so
            // the highlight is live the moment a symbol is declared/edited (this
            // runs on every save/open, like the rest of the lexicon build).
            let layout = crate::project::ProjectLayout::new(store.project_root());
            let _ = crate::myth::refresh_inventory(&ms, &layout, hierarchy, book);
            if let Ok(tokens) = ms.highlight_tokens(&book.slug) {
                lexicon.add_extra_forms(
                    tokens.into_iter().map(|t| (t, super::lexicon::LexCategory::Symbol)),
                );
            }
        }
    }

    (lexicon, index)
}

/// 3.23 (audit P1) — a fingerprint of everything [`build_lexicon`] reads, so
/// `reload_hierarchy` can skip the rebuild when none of it changed.
///
/// Inputs: the stemmer settings; every node under the Places, Characters,
/// Notes, Artefacts, Languages and Mythology system books (identity, title,
/// placement, `modified_at`, stored word count, tags — the lexicon stems the
/// titles, the dictionary index and the myth inventory parse the bodies, and
/// a save bumps `modified_at`); and the first user book, whose slug keys the
/// myth inventory. A save anywhere else in the manuscript leaves the
/// fingerprint alone, which is the common case for every Ctrl+S.
///
/// Bodies edited outside the editor (no store write) do not move the
/// fingerprint; the next save or tree change inside those books does.
pub(super) fn lexicon_fingerprint(hierarchy: &Hierarchy, cfg: &Config) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    cfg.language.hash(&mut h);
    cfg.editor.stemming.languages.hash(&mut h);
    const TAGS: [&str; 6] = [
        crate::store::SYSTEM_TAG_PLACES,
        crate::store::SYSTEM_TAG_CHARACTERS,
        crate::store::SYSTEM_TAG_NOTES,
        crate::store::SYSTEM_TAG_ARTEFACTS,
        crate::store::SYSTEM_TAG_LANGUAGES,
        crate::store::SYSTEM_TAG_MYTHOLOGY,
    ];
    let mut roots: Vec<Uuid> = Vec::new();
    for node in hierarchy.iter() {
        if node.kind == NodeKind::Book {
            match node.system_tag.as_deref() {
                Some(t) if TAGS.contains(&t) => roots.push(node.id),
                _ => {}
            }
        }
    }
    // The myth inventory is keyed by the first user book's slug.
    if let Some(book) = hierarchy
        .iter()
        .find(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
    {
        book.id.hash(&mut h);
        book.slug.hash(&mut h);
    }
    for root in roots {
        for id in hierarchy.collect_subtree(root) {
            let Some(n) = hierarchy.get(id) else { continue };
            n.id.hash(&mut h);
            n.kind.hash(&mut h);
            n.title.hash(&mut h);
            n.parent_id.hash(&mut h);
            n.order.hash(&mut h);
            n.modified_at.timestamp_micros().hash(&mut h);
            n.word_count.hash(&mut h);
            n.tags.hash(&mut h);
        }
    }
    h.finish()
}

/// Which system book a lexicon-RAG inference draws context from.
/// Picked by the editor-meta chords (`P` Places, `C` Characters,
/// `G` Notes, `Y` Artefacts).
#[derive(Debug, Clone, Copy)]
pub(super) enum LexiconKind {
    Places,
    Characters,
    Notes,
    Artefacts,
}

impl LexiconKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            LexiconKind::Places => "Place",
            LexiconKind::Characters => "Character",
            LexiconKind::Notes => "Note",
            LexiconKind::Artefacts => "Artefact",
        }
    }
    pub(super) fn system_tag(self) -> &'static str {
        match self {
            LexiconKind::Places => crate::store::SYSTEM_TAG_PLACES,
            LexiconKind::Characters => crate::store::SYSTEM_TAG_CHARACTERS,
            LexiconKind::Notes => crate::store::SYSTEM_TAG_NOTES,
            LexiconKind::Artefacts => crate::store::SYSTEM_TAG_ARTEFACTS,
        }
    }
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;
    use crate::store::node::Node;

    fn node(id: Uuid, kind: &str, title: &str, parent: Option<Uuid>, system_tag: Option<&str>) -> Node {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "kind": kind,
            "title": title,
            "slug": title.to_lowercase(),
            "path": [],
            "parent_id": parent,
            "order": 1,
            "file": null,
            "system_tag": system_tag,
            "modified_at": "2026-01-01T00:00:00Z",
        }))
        .expect("test node deserialises")
    }

    fn fixture() -> (Hierarchy, Uuid, Uuid) {
        let (book, p, places, pl) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let h = Hierarchy::from_nodes_for_test(vec![
            node(book, "book", "Novel", None, None),
            node(p, "paragraph", "Scene", Some(book), None),
            node(places, "book", "Places", None, Some(crate::store::SYSTEM_TAG_PLACES)),
            node(pl, "paragraph", "Harbor", Some(places), None),
        ]);
        (h, p, pl)
    }

    fn bump(h: &mut Hierarchy, id: Uuid, f: impl FnOnce(&mut Node)) {
        let mut n = h.get(id).cloned().unwrap();
        f(&mut n);
        h.insert(n);
    }

    #[test]
    fn a_manuscript_save_leaves_the_fingerprint_alone() {
        let (mut h, p, _) = fixture();
        let cfg = Config::default();
        let before = lexicon_fingerprint(&h, &cfg);
        assert_eq!(before, lexicon_fingerprint(&h, &cfg), "stable across calls");
        bump(&mut h, p, |n| {
            n.word_count = 500;
            n.modified_at = chrono::Utc::now();
            n.title = "Scene, revised".into();
        });
        assert_eq!(before, lexicon_fingerprint(&h, &cfg));
    }

    #[test]
    fn a_change_inside_a_lexicon_book_or_the_stemmer_settings_moves_it() {
        let (mut h, _, pl) = fixture();
        let cfg = Config::default();
        let before = lexicon_fingerprint(&h, &cfg);
        bump(&mut h, pl, |n| n.modified_at = chrono::Utc::now());
        let saved = lexicon_fingerprint(&h, &cfg);
        assert_ne!(before, saved, "a save in Places rebuilds");
        bump(&mut h, pl, |n| n.title = "Harbour".into());
        assert_ne!(saved, lexicon_fingerprint(&h, &cfg), "a rename in Places rebuilds");
        let mut cfg2 = Config::default();
        cfg2.language = "german".into();
        assert_ne!(lexicon_fingerprint(&h, &cfg), lexicon_fingerprint(&h, &cfg2));
        // A new Mythology book with a tagged entry is an input too.
        let (myth, sym) = (Uuid::now_v7(), Uuid::now_v7());
        h.insert(node(myth, "book", "Mythology", None, Some(crate::store::SYSTEM_TAG_MYTHOLOGY)));
        let with_myth = lexicon_fingerprint(&h, &cfg);
        assert_ne!(with_myth, lexicon_fingerprint(&fixture().0, &cfg));
        let mut s = node(sym, "paragraph", "Raven", Some(myth), None);
        s.tags = vec!["para:myth-symbol".into()];
        h.insert(s);
        assert_ne!(with_myth, lexicon_fingerprint(&h, &cfg));
    }
}
