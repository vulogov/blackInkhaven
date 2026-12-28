//! 3.27 REVISE-SHIP RS-I — a Language appendix in every format, of the words
//! the book uses.
//!
//! `export.conlang.appendix`: `used` (default) collects the words inside the
//! prose's `#lang` spans, resolves each inflected form to its root, and lists
//! every headword once with its script form, `/IPA/`, gloss, part of speech
//! and the chapter it first appears in; `full` lists the whole dictionary;
//! `off` writes nothing.
//!
//! The same rows feed the assembled Typst book and the combined export
//! ([`render_typst`]), the EPUB chapter and the HTML appendix
//! ([`render_html`]), and — opt-in — Index Verborum
//! (`sources.index_verborum_conlang`) and the back-of-book index
//! (`docs.index.conlang`), under the language's name.

use std::collections::BTreeMap;

use unicode_segmentation::UnicodeSegmentation;

use super::span::{find_spans, unwrap, LangInfo, LangTable};
use super::span_notes::typst_escape;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

/// `export.conlang.appendix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendixMode {
    Used,
    Full,
    Off,
}

impl AppendixMode {
    /// `full` and `off` (any case, `none` too) as named; anything else `used`.
    pub fn from_config(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" | "all" => Self::Full,
            "off" | "none" => Self::Off,
            _ => Self::Used,
        }
    }
}

/// One headword of the appendix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// The headword (romanized, as the dictionary spells it).
    pub headword: String,
    /// The headword in the language's script, when it has one.
    pub script: Option<String>,
    /// `/underlying/` phonemes (empty when the word does not segment).
    pub ipa: String,
    pub gloss: String,
    pub pos: String,
    /// Chapters that use it, first-seen order (empty in `full` for an unused
    /// word).
    pub chapters: Vec<String>,
}

/// One language's part of the appendix.
#[derive(Debug, Clone)]
pub struct LangAppendix {
    pub info: LangInfo,
    pub rows: Vec<Row>,
}

/// The dictionary the appendix reads.
pub trait Dictionary {
    /// The headword row a written form resolves to (its root's entry).
    fn resolve(&mut self, lang: &LangInfo, word: &str) -> Option<Row>;
    /// Every entry, for `full`.
    fn all(&mut self, lang: &LangInfo) -> Vec<Row>;
}

/// The store-backed dictionary (the gloss card's lookup).
pub struct StoreDictionary<'a> {
    lex: super::span_notes::StoreLexicon<'a>,
    /// `(language book, lower-cased word)` → its row (audit 3.27 P3).
    rows: std::collections::HashMap<(uuid::Uuid, String), Option<Row>>,
}

impl<'a> StoreDictionary<'a> {
    pub fn new(store: &'a crate::store::Store, hierarchy: &'a Hierarchy) -> Self {
        Self { lex: super::span_notes::StoreLexicon::new(store, hierarchy), rows: Default::default() }
    }

    fn row_for(m: &crate::conlang::model::LanguageModel, lang: &LangInfo, word: &str) -> Option<Row> {
        let l = crate::conlang::hover::Lang {
            phon: m.phon(),
            morph: m.morph(),
            entries: &m.entries,
            analyzer: m.analyzer(),
            forms: m.forms(),
            font: lang.font.as_ref(),
            varieties: &m.varieties.varieties,
        };
        let card = crate::conlang::hover::explain(&l, word, true)?;
        let reading = card.readings.first()?;
        // The row describes the root, not the inflected form.
        let root_card = if reading.root.eq_ignore_ascii_case(word) {
            card.clone()
        } else {
            crate::conlang::hover::explain(&l, &reading.root, true).unwrap_or_else(|| card.clone())
        };
        Some(Row {
            headword: reading.entry.headword.clone(),
            script: root_card.script.clone().filter(|s| !s.trim().is_empty()),
            ipa: root_card.pronunciation.as_ref().map(|p| p.underlying.clone()).unwrap_or_default(),
            gloss: reading.entry.gloss.clone(),
            pos: reading.entry.pos.clone(),
            chapters: Vec::new(),
        })
    }
}

impl Dictionary for StoreDictionary<'_> {
    fn resolve(&mut self, lang: &LangInfo, word: &str) -> Option<Row> {
        let key = (lang.book?, word.to_lowercase());
        if let Some(hit) = self.rows.get(&key) {
            return hit.clone();
        }
        let m = self.lex.model_of(lang)?;
        let row = Self::row_for(&m, lang, word);
        self.rows.insert(key, row.clone());
        row
    }

    fn all(&mut self, lang: &LangInfo) -> Vec<Row> {
        let Some(m) = self.lex.model_of(lang) else { return Vec::new() };
        m.entries
            .iter()
            .filter(|e| !e.word.trim().is_empty())
            .map(|e| {
                Self::row_for(&m, lang, e.word.trim()).unwrap_or_else(|| Row {
                    headword: e.word.trim().to_string(),
                    gloss: e.translation.trim().to_string(),
                    pos: e.pos.trim().to_string(),
                    ..Default::default()
                })
            })
            .collect()
    }
}

/// The manuscript of `books` as (chapter title, paragraph body), in book
/// order. Timeline chapters and event paragraphs are not prose.
pub fn book_paragraphs(h: &Hierarchy, books: &[&Node], fetch: &dyn Fn(&Node) -> Option<String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for book in books {
        for chapter in h.children_of(Some(book.id)) {
            if chapter.kind != NodeKind::Chapter || crate::cli::book_walk::is_timeline_chapter(chapter) {
                continue;
            }
            for id in h.collect_subtree(chapter.id) {
                let Some(n) = h.get(id) else { continue };
                if n.kind != NodeKind::Paragraph || n.event.is_some() {
                    continue;
                }
                if let Some(body) = fetch(n) {
                    out.push((chapter.title.clone(), body));
                }
            }
        }
    }
    out
}

/// The user books (not system books), or the one named.
pub fn user_books<'h>(h: &'h Hierarchy, only: Option<uuid::Uuid>) -> Vec<&'h Node> {
    h.children_of(None)
        .into_iter()
        .filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
        .filter(|n| only.is_none_or(|id| n.id == id))
        .collect()
}

/// Build the appendix: per language (table order), its rows sorted by
/// headword. A language with no rows is left out.
pub fn build(
    mode: AppendixMode,
    paragraphs: &[(String, String)],
    table: &LangTable,
    dict: &mut dyn Dictionary,
) -> Vec<LangAppendix> {
    if mode == AppendixMode::Off {
        return Vec::new();
    }
    // language name → headword (lowercase) → row
    let mut used: BTreeMap<String, BTreeMap<String, Row>> = BTreeMap::new();
    for (chapter, body) in paragraphs {
        if !body.contains("#lang(") {
            continue;
        }
        for span in find_spans(body) {
            let Some(info) = table.resolve(&span.key) else { continue };
            let text = unwrap(span.inner(body));
            for w in text.unicode_words() {
                let Some(row) = dict.resolve(info, w) else { continue };
                let entry = used.entry(info.name.clone()).or_default().entry(row.headword.to_lowercase()).or_insert(row);
                if !entry.chapters.iter().any(|c| c == chapter) {
                    entry.chapters.push(chapter.clone());
                }
            }
        }
    }
    let mut out = Vec::new();
    for info in &table.langs {
        let mut rows: BTreeMap<String, Row> = used.remove(&info.name).unwrap_or_default();
        if mode == AppendixMode::Full {
            for r in dict.all(info) {
                rows.entry(r.headword.to_lowercase()).or_insert(r);
            }
        }
        if rows.is_empty() {
            continue;
        }
        out.push(LangAppendix { info: info.clone(), rows: rows.into_values().collect() });
    }
    out
}

fn has_script(app: &LangAppendix) -> bool {
    app.rows.iter().any(|r| r.script.is_some())
}

/// The appendix as one Typst chapter (`= Language`, `== <name>` and a table
/// per language). Headwords carry the language (`lang:` for a real ISO code)
/// and the script column its font. Empty when there is nothing to list.
pub fn render_typst(apps: &[LangAppendix], heading: &str) -> String {
    if apps.is_empty() {
        return String::new();
    }
    let mut s = format!("= {}\n\n", typst_escape(heading));
    for app in apps {
        let font = app
            .info
            .font_family()
            .map(|f| format!("font: (\"{}\",), fallback: true, ", f.replace('\\', "\\\\").replace('"', "\\\"")))
            .unwrap_or_default();
        let lang = match app.info.typst_lang() {
            Some((l, Some(r))) => format!("lang: \"{l}\", region: \"{r}\", "),
            Some((l, None)) => format!("lang: \"{l}\", "),
            None => String::new(),
        };
        let script = has_script(app);
        let heads: Vec<&str> = if script {
            vec!["Word", "Script", "IPA", "Meaning", "Part of speech", "First use"]
        } else {
            vec!["Word", "IPA", "Meaning", "Part of speech", "First use"]
        };
        s.push_str(&format!("== {}\n\n", typst_escape(&app.info.name)));
        s.push_str(&format!(
            "#table(\n  columns: {},\n  stroke: none,\n  table.header({}),\n",
            heads.len(),
            heads.iter().map(|h| format!("[*{h}*]")).collect::<Vec<_>>().join(", ")
        ));
        for r in &app.rows {
            let mut cells = vec![format!("text({lang}style: \"italic\", hyphenate: false)[{}]", typst_escape(&r.headword))];
            if script {
                cells.push(format!(
                    "text({font}{lang}hyphenate: false)[{}]",
                    typst_escape(r.script.as_deref().unwrap_or(""))
                ));
            }
            // Escaped delimiters: an IPA string starting or ending in `/`
            // made `//`, a line comment that ate the row (audit 3.27 C14).
            cells.push(if r.ipa.is_empty() { "[]".into() } else { format!("[\\/{}\\/]", typst_escape(&r.ipa)) });
            cells.push(format!("[{}]", typst_escape(&r.gloss)));
            cells.push(format!("[{}]", typst_escape(&r.pos)));
            cells.push(format!("[{}]", typst_escape(r.chapters.first().map(String::as_str).unwrap_or(""))));
            s.push_str(&format!("  {},\n", cells.join(", ")));
        }
        s.push_str(")\n\n");
    }
    s
}

/// The appendix as HTML (or XHTML): a table per language, `lang` (and
/// `xml:lang`) on the headword and script cells. The tables use the site's
/// `lexicon` class, so its sort and filter script applies (`filter` adds the
/// site's filter box before each table; the EPUB has none).
pub fn render_html(apps: &[LangAppendix], xhtml: bool, filter: bool) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let mut s = String::new();
    for app in apps {
        let tag = app.info.bcp47();
        let xml = if xhtml { format!(" xml:lang=\"{}\"", esc(&tag)) } else { String::new() };
        let script = has_script(app);
        let id: String = format!("{}-language", app.info.name)
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        s.push_str(&format!("<h2 id=\"{}\">{}</h2>\n", esc(&id), esc(&app.info.name)));
        if filter {
            s.push_str("<input type=\"search\" class=\"lexicon-filter\" placeholder=\"Filter…\" aria-label=\"Filter the words\">\n");
        }
        s.push_str("<table class=\"lexicon conlang-appendix\"><thead><tr>");
        let heads: &[&str] = if script {
            &["Word", "Script", "IPA", "Meaning", "Part of speech", "First use"]
        } else {
            &["Word", "IPA", "Meaning", "Part of speech", "First use"]
        };
        for h in heads {
            s.push_str(&format!("<th>{h}</th>"));
        }
        s.push_str("</tr></thead><tbody>\n");
        for r in &app.rows {
            s.push_str(&format!("<tr><td lang=\"{}\"{xml} class=\"conlang\"><i>{}</i></td>", esc(&tag), esc(&r.headword)));
            if script {
                s.push_str(&format!(
                    "<td lang=\"{}\"{xml} class=\"conlang script\" data-language=\"{}\">{}</td>",
                    esc(&tag),
                    esc(&app.info.name),
                    esc(r.script.as_deref().unwrap_or(""))
                ));
            }
            let ipa = if r.ipa.is_empty() { String::new() } else { format!("/{}/", r.ipa) };
            s.push_str(&format!(
                "<td class=\"ipa\">{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
                esc(&ipa),
                esc(&r.gloss),
                esc(&r.pos),
                esc(r.chapters.first().map(String::as_str).unwrap_or(""))
            ));
        }
        s.push_str("</tbody></table>\n");
    }
    s
}

/// Index Verborum entries for the used headwords: the headword, the
/// language's name as its original-form line, one sense (the gloss) and the
/// chapters.
pub fn verborum_entries(apps: &[LangAppendix]) -> Vec<crate::index_verborum::VerbumEntry> {
    let mut out = Vec::new();
    for app in apps {
        for r in app.rows.iter().filter(|r| !r.chapters.is_empty()) {
            out.push(crate::index_verborum::VerbumEntry {
                term: r.headword.clone(),
                original_forms: vec![app.info.name.clone()],
                senses: vec![crate::index_verborum::SenseRow {
                    label: String::new(),
                    gloss: r.gloss.clone(),
                    chapters: Vec::new(),
                }],
                chapters: r.chapters.clone(),
            });
        }
    }
    out
}

/// Back-of-book index entries: `<Language> — <headword>` (so a language's
/// words sort together under its name), located at the chapters that use them.
/// `anchor` maps a chapter title to its link target.
pub fn index_entries(apps: &[LangAppendix], anchor: &dyn Fn(&str) -> String) -> Vec<crate::book_index::IndexEntry> {
    let mut out = Vec::new();
    for app in apps {
        for r in app.rows.iter().filter(|r| !r.chapters.is_empty()) {
            out.push(crate::book_index::IndexEntry {
                term: format!("{} — {}", app.info.name, r.headword),
                locations: r
                    .chapters
                    .iter()
                    .map(|c| crate::book_index::IndexLocation { chapter: c.clone(), anchor: anchor(c) })
                    .collect(),
                see: None,
            });
        }
    }
    out
}

/// Merge `extra` into a sorted index (case-insensitive by term).
pub fn merge_index(entries: &mut Vec<crate::book_index::IndexEntry>, extra: Vec<crate::book_index::IndexEntry>) {
    entries.extend(extra);
    entries.sort_by(|a, b| a.term.to_lowercase().cmp(&b.term.to_lowercase()));
}

/// The store-backed appendix of `books` (all user books when `only` is
/// `None`) for `export.conlang.appendix`.
pub fn for_store(
    cfg: &crate::config::Config,
    store: &crate::store::Store,
    h: &Hierarchy,
    only: Option<uuid::Uuid>,
) -> Vec<LangAppendix> {
    for_store_mode(AppendixMode::from_config(&cfg.export.conlang.appendix), store, h, only)
}

/// [`for_store`] with an explicit mode (the indexes want the used words even
/// when the appendix is off).
pub fn for_store_mode(
    mode: AppendixMode,
    store: &crate::store::Store,
    h: &Hierarchy,
    only: Option<uuid::Uuid>,
) -> Vec<LangAppendix> {
    if mode == AppendixMode::Off {
        return Vec::new();
    }
    let table = LangTable::load(store, h);
    if table.langs.is_empty() {
        return Vec::new();
    }
    let books = user_books(h, only);
    let layout = store.layout();
    let paragraphs = book_paragraphs(h, &books, &|n| n.file.as_ref().and_then(|rel| std::fs::read_to_string(layout.root.join(rel)).ok()));
    let mut dict = StoreDictionary::new(store, h);
    build(mode, &paragraphs, &table, &mut dict)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    impl Dictionary for Fake {
        fn resolve(&mut self, _lang: &LangInfo, word: &str) -> Option<Row> {
            let (hw, gloss) = match word {
                "katan" => ("katan", "river"),
                "sinoi" | "sino" => ("sino", "stone"),
                _ => return None,
            };
            Some(Row { headword: hw.into(), ipa: hw.into(), gloss: gloss.into(), pos: "n".into(), ..Default::default() })
        }
        fn all(&mut self, _lang: &LangInfo) -> Vec<Row> {
            vec![
                Row { headword: "talo".into(), gloss: "house".into(), ..Default::default() },
                Row { headword: "katan".into(), gloss: "river".into(), ..Default::default() },
            ]
        }
    }

    fn table() -> LangTable {
        LangTable { langs: vec![LangInfo { name: "Kel".into(), ..Default::default() }] }
    }

    fn prose() -> Vec<(String, String)> {
        vec![
            ("One".into(), "He said #lang(\"kel\")[katan sinoi] and zzz.".into()),
            ("Two".into(), "Again #lang(\"kel\")[sino katan] and #lang(\"elvish\")[katan].".into()),
        ]
    }

    #[test]
    fn used_lists_each_root_once_with_its_first_chapter() {
        let apps = build(AppendixMode::Used, &prose(), &table(), &mut Fake);
        assert_eq!(apps.len(), 1);
        let rows = &apps[0].rows;
        assert_eq!(rows.iter().map(|r| r.headword.as_str()).collect::<Vec<_>>(), vec!["katan", "sino"]);
        assert_eq!(rows[1].chapters, vec!["One", "Two"], "the inflected form counts for its root");
        assert!(build(AppendixMode::Off, &prose(), &table(), &mut Fake).is_empty());
        let full = build(AppendixMode::Full, &prose(), &table(), &mut Fake);
        assert_eq!(full[0].rows.len(), 3, "full adds the unused talo");
        assert_eq!(AppendixMode::from_config(""), AppendixMode::Used);
        assert_eq!(AppendixMode::from_config("Full"), AppendixMode::Full);
    }

    #[test]
    fn the_appendix_renders_for_typst_and_html_and_feeds_the_indexes() {
        let apps = build(AppendixMode::Used, &prose(), &table(), &mut Fake);
        let typ = render_typst(&apps, "Language");
        assert!(typ.starts_with("= Language\n\n== Kel\n"), "{typ}");
        assert!(typ.contains("[\\/katan\\/]") && typ.contains("[river]") && typ.contains("[One]"), "{typ}");
        assert!(!typ.contains("Script"), "no script column without a script: {typ}");
        // Audit 3.27 C14: a slash at either end of the IPA cannot open a comment.
        assert!(!typ.contains("//"), "{typ}");
        let html = render_html(&apps, true, false);
        assert!(render_html(&apps, false, true).contains("lexicon-filter"));
        assert!(html.contains("<td lang=\"x-kel\" xml:lang=\"x-kel\" class=\"conlang\"><i>katan</i></td>"), "{html}");
        assert!(html.contains("<td class=\"ipa\">/sino/</td>"), "{html}");
        let v = verborum_entries(&apps);
        assert_eq!(v[1].term, "sino");
        assert_eq!(v[1].original_forms, vec!["Kel"]);
        let ix = index_entries(&apps, &|c| format!("{c}.html"));
        assert_eq!(ix[0].term, "Kel — katan");
        assert_eq!(ix[1].locations[1].anchor, "Two.html");
        assert!(render_typst(&[], "Language").is_empty());
    }
}
