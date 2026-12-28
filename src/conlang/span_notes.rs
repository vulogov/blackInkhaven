//! 3.27 REVISE-SHIP RS-H — the gloss and the pronunciation travel with the span.
//!
//! Two export-side pieces live here:
//!
//! * **First-use notes.** `export.conlang.first_use` (`footnote` by default,
//!   decision D6; `gloss`; `none`). The first time a conlang word appears in a
//!   chapter, the span it sits in gets a note: the word, its `[surface]`
//!   pronunciation, its gloss, and for an inflected form the root and the cell.
//!   `#lang("kel", gloss: "…")[…]` supplies the author's own gloss and
//!   `note: false` suppresses the note. [`Glosser`] keeps the per-chapter
//!   memory; the exporters call [`Glosser::reset`] at each chapter.
//! * **Interlinear blocks.** A `para:igt` body (`// igt: <language>` and a
//!   ```` ```text ```` block of surface, gloss and `'free'` lines) exports as an
//!   aligned interlinear: a Typst grid ([`igt_to_typst`]) or an HTML / XHTML
//!   table ([`IgtBlock::to_html`]) with `lang` on the source line.
//!
//! The dictionary side is behind [`Lexicon`] so the note logic is testable
//! without a store; [`StoreLexicon`] is the real one (the gloss card's
//! `hover::explain`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use super::span::{LangInfo, LangSpan, LangTable};

/// How a first use is presented (`export.conlang.first_use`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstUse {
    /// A footnote (Typst `#footnote`, EPUB popup, HTML note and tooltip).
    Footnote,
    /// A short gloss in parentheses after the span.
    Gloss,
    /// Nothing (the appendix only).
    None,
}

impl FirstUse {
    /// `gloss` and `none` (any case) as named; anything else is `footnote`.
    pub fn from_config(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "gloss" => Self::Gloss,
            "none" | "off" => Self::None,
            _ => Self::Footnote,
        }
    }
}

/// What the dictionary says about one word.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WordNote {
    /// The root's gloss (may be empty).
    pub gloss: String,
    /// The stressed, syllabified surface without brackets (may be empty).
    pub surface: String,
    /// The root headword, when the word is an inflected form of it.
    pub root: Option<String>,
    /// The paradigm cell (`3SG.PST`), when inflected.
    pub cell: Option<String>,
}

impl WordNote {
    fn is_empty(&self) -> bool {
        self.gloss.is_empty() && self.surface.is_empty()
    }
}

/// The dictionary a note is written from.
pub trait Lexicon {
    /// The note for `word` in `lang`; `None` when the language does not know it
    /// (and cannot pronounce it).
    fn word(&mut self, lang: &LangInfo, word: &str) -> Option<WordNote>;
}

/// The store-backed lexicon: each language's model, loaded once.
pub struct StoreLexicon<'a> {
    store: &'a crate::store::Store,
    hierarchy: &'a crate::store::hierarchy::Hierarchy,
    models: HashMap<uuid::Uuid, Option<Arc<crate::conlang::model::LanguageModel>>>,
    /// `(language book, lower-cased word)` → its note: the analyser runs once
    /// per word, not once per occurrence (audit 3.27 P3).
    words: HashMap<(uuid::Uuid, String), Option<WordNote>>,
}

impl<'a> StoreLexicon<'a> {
    pub fn new(store: &'a crate::store::Store, hierarchy: &'a crate::store::hierarchy::Hierarchy) -> Self {
        Self { store, hierarchy, models: HashMap::new(), words: HashMap::new() }
    }

    fn model(&mut self, lang: &LangInfo) -> Option<Arc<crate::conlang::model::LanguageModel>> {
        let id = lang.book?;
        let (store, h) = (self.store, self.hierarchy);
        self.models
            .entry(id)
            .or_insert_with(|| {
                let book = h.get(id)?;
                crate::conlang::model::cached(store, h, book).ok().map(|(m, _)| m)
            })
            .clone()
    }

    /// 3.27 RS-I — the language's model (the appendix reads its entries).
    pub fn model_of(&mut self, lang: &LangInfo) -> Option<Arc<crate::conlang::model::LanguageModel>> {
        self.model(lang)
    }
}

impl Lexicon for StoreLexicon<'_> {
    fn word(&mut self, lang: &LangInfo, word: &str) -> Option<WordNote> {
        let key = (lang.book?, word.to_lowercase());
        if let Some(hit) = self.words.get(&key) {
            return hit.clone();
        }
        let note = self.word_uncached(lang, word);
        self.words.insert(key, note.clone());
        note
    }
}

impl StoreLexicon<'_> {
    fn word_uncached(&mut self, lang: &LangInfo, word: &str) -> Option<WordNote> {
        let m = self.model(lang)?;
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
        let reading = card.readings.first();
        let note = WordNote {
            gloss: reading.map(|r| r.entry.gloss.clone()).unwrap_or_default(),
            surface: card.pronunciation.as_ref().map(|p| p.surface.clone()).unwrap_or_default(),
            root: reading.filter(|r| !r.cell.is_empty()).map(|r| r.root.clone()),
            cell: reading.filter(|r| !r.cell.is_empty()).map(|r| r.cell.clone()),
        };
        (!note.is_empty()).then_some(note)
    }
}

/// A note ready to be written: the Typst source and the plain text (the HTML
/// tooltip).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanNote {
    /// `#footnote[…]` or ` (…)`, as Typst markup.
    pub typst: String,
    /// The footnote's text as Typst markup (without `#footnote[…]`); `None`
    /// for an inline gloss.
    pub footnote: Option<String>,
    /// The note as plain text.
    pub plain: String,
}

/// The per-export note writer.
pub struct Glosser<'a> {
    mode: FirstUse,
    lexicon: Box<dyn Lexicon + 'a>,
    /// (language, lowercase word) already noted in this chapter.
    seen: HashSet<(String, String)>,
}

impl<'a> Glosser<'a> {
    pub fn new(mode: FirstUse, lexicon: Box<dyn Lexicon + 'a>) -> Self {
        Self { mode, lexicon, seen: HashSet::new() }
    }

    /// The store-backed glosser for `export.conlang.first_use`.
    pub fn for_store(
        cfg: &crate::config::Config,
        store: &'a crate::store::Store,
        hierarchy: &'a crate::store::hierarchy::Hierarchy,
    ) -> Self {
        Self::new(FirstUse::from_config(&cfg.export.conlang.first_use), Box::new(StoreLexicon::new(store, hierarchy)))
    }

    /// A new chapter: every word is new again.
    pub fn reset(&mut self) {
        self.seen.clear();
    }

    /// The note for one span (its inner text already unwrapped), or `None`
    /// when no word of it is new in this chapter, the span says `note: false`,
    /// or nothing is known about its words.
    pub fn note(&mut self, span: &LangSpan, inner_text: &str, table: &LangTable) -> Option<SpanNote> {
        if self.mode == FirstUse::None || span.note == Some(false) {
            return None;
        }
        let info = table.resolve(&span.key)?.clone();
        let lang_key = info.name.to_lowercase();
        let words: Vec<String> = inner_text.unicode_words().map(str::to_string).collect();
        let fresh: Vec<String> =
            words.iter().filter(|w| self.seen.insert((lang_key.clone(), w.to_lowercase()))).cloned().collect();
        if fresh.is_empty() {
            return None;
        }
        let notes: Vec<(String, WordNote)> =
            fresh.iter().filter_map(|w| self.lexicon.word(&info, w).map(|n| (w.clone(), n))).collect();
        match self.mode {
            FirstUse::None => None,
            FirstUse::Gloss => {
                let gloss = match &span.gloss {
                    Some(g) => g.trim().to_string(),
                    None => notes.iter().map(|(_, n)| n.gloss.trim()).filter(|g| !g.is_empty()).collect::<Vec<_>>().join(" "),
                };
                (!gloss.is_empty()).then(|| SpanNote { typst: format!(" ({})", typst_escape(&gloss)), footnote: None, plain: gloss })
            }
            FirstUse::Footnote => {
                let (typst, plain) = match &span.gloss {
                    Some(g) => {
                        let pron: Vec<&str> = notes.iter().map(|(_, n)| n.surface.as_str()).filter(|s| !s.is_empty()).collect();
                        let text = inner_text.trim();
                        let mut t = format!("_{}_ — “{}”", typst_escape(text), typst_escape(g.trim()));
                        let mut p = format!("{text} — “{}”", g.trim());
                        if !pron.is_empty() {
                            let joined = pron.join(" ");
                            t.push_str(&format!(" [{}]", typst_escape(&joined)));
                            p.push_str(&format!(" [{joined}]"));
                        }
                        (t, p)
                    }
                    None => {
                        if notes.is_empty() {
                            return None;
                        }
                        let parts: Vec<(String, String)> = notes.iter().map(|(w, n)| word_part(w, n)).collect();
                        (
                            parts.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("; "),
                            parts.iter().map(|(_, p)| p.as_str()).collect::<Vec<_>>().join("; "),
                        )
                    }
                };
                Some(SpanNote { typst: format!("#footnote[{typst}]"), footnote: Some(typst), plain })
            }
        }
    }

    /// The tooltip for a span (every occurrence, not only the first): the
    /// author's gloss or the words' glosses. `None` with notes off.
    pub fn title(&mut self, span: &LangSpan, inner_text: &str, table: &LangTable) -> Option<String> {
        if self.mode == FirstUse::None || span.note == Some(false) {
            return None;
        }
        if let Some(g) = &span.gloss {
            return Some(g.trim().to_string());
        }
        let info = table.resolve(&span.key)?.clone();
        let glosses: Vec<String> = inner_text
            .unicode_words()
            .filter_map(|w| self.lexicon.word(&info, w))
            .map(|n| n.gloss.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect();
        (!glosses.is_empty()).then(|| glosses.join(" "))
    }
}

/// One word's piece of a footnote: Typst and plain.
fn word_part(word: &str, n: &WordNote) -> (String, String) {
    let mut t = format!("_{}_", typst_escape(word));
    let mut p = word.to_string();
    if !n.surface.is_empty() {
        t.push_str(&format!(" [{}]", typst_escape(&n.surface)));
        p.push_str(&format!(" [{}]", n.surface));
    }
    if !n.gloss.trim().is_empty() {
        t.push_str(&format!(" “{}”", typst_escape(n.gloss.trim())));
        p.push_str(&format!(" “{}”", n.gloss.trim()));
    }
    if let (Some(root), Some(cell)) = (&n.root, &n.cell) {
        t.push_str(&format!(" ({}, {})", typst_escape(root), typst_escape(cell)));
        p.push_str(&format!(" ({root}, {cell})"));
    }
    (t, p)
}

/// Escape text for inline Typst markup: the characters that start markup
/// anywhere in a line (`#`, `$`, `@`, `<`, `*`, `_`, `` ` ``, `~`, `\\`, a
/// `//` comment), and square brackets only when they do not balance (a
/// balanced pair is plain text in markup). Kept minimal on purpose: the
/// HTML and EPUB converters do not unescape, so every escape would show.
pub fn typst_escape(s: &str) -> String {
    let balanced = {
        let mut depth = 0i32;
        let mut ok = true;
        for c in s.chars() {
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth < 0 {
                        ok = false;
                    }
                }
                _ => {}
            }
        }
        ok && depth == 0
    };
    let mut out = String::with_capacity(s.len());
    let mut prev = '\0';
    for c in s.chars() {
        let esc = matches!(c, '\\' | '#' | '$' | '@' | '<' | '`' | '~' | '*' | '_')
            || (!balanced && matches!(c, '[' | ']'))
            || (c == '/' && prev == '/');
        if esc {
            out.push('\\');
        }
        out.push(c);
        prev = c;
    }
    out
}

// ── interlinear blocks ────────────────────────────────────────────────────

/// One `para:igt` block, parsed back from its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgtBlock {
    /// The language named on the `// igt:` line.
    pub language: String,
    /// The surface line's columns.
    pub source: Vec<String>,
    /// The gloss line's columns (padded to the source's length).
    pub gloss: Vec<String>,
    /// The free translation, without its quotes (may be empty).
    pub free: String,
}

/// Every interlinear block of `body`: (start, end, block), byte offsets of
/// the `// igt:` line through the closing fence.
pub fn find_igt(body: &str) -> Vec<(usize, usize, IgtBlock)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = body[from..].find("// igt:") {
        let start = from + rel;
        from = start + 7;
        if start > 0 && body.as_bytes()[start - 1] != b'\n' {
            continue;
        }
        let line_end = body[start..].find('\n').map(|i| start + i).unwrap_or(body.len());
        let language = body[start + 7..line_end].trim().to_string();
        let rest = &body[(line_end + 1).min(body.len())..];
        let lead = rest.len() - rest.trim_start_matches(['\n', ' ', '\t']).len();
        let after_lead = &rest[lead..];
        if language.is_empty() || !after_lead.starts_with("```") {
            continue;
        }
        let open_end = after_lead.find('\n').map(|i| i + 1).unwrap_or(after_lead.len());
        let inner = &after_lead[open_end..];
        let Some(close) = inner.find("\n```").map(|i| i + 1).or_else(|| inner.starts_with("```").then_some(0)) else {
            continue;
        };
        let lines: Vec<&str> = inner[..close].lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.len() < 2 {
            continue;
        }
        let source: Vec<String> = lines[0].split_whitespace().map(str::to_string).collect();
        let mut gloss: Vec<String> = lines[1].split_whitespace().map(str::to_string).collect();
        if source.is_empty() {
            continue;
        }
        gloss.resize(source.len().max(gloss.len()), String::new());
        let free = lines
            .get(2)
            .map(|l| l.trim().trim_start_matches(['\'', '‘']).trim_end_matches(['\'', '’']).trim().to_string())
            .unwrap_or_default();
        let fence_end_rel = inner[close..].find('\n').map(|i| close + i + 1).unwrap_or(inner.len());
        let end = (line_end + 1).min(body.len()) + lead + open_end + fence_end_rel;
        out.push((start, end, IgtBlock { language, source, gloss, free }));
        from = end;
    }
    out
}

impl IgtBlock {
    fn columns(&self) -> usize {
        self.source.len().max(self.gloss.len())
    }

    /// The Typst grid: the source line in the language's font (and `lang:`
    /// for a real ISO code), the gloss line, then the free line across.
    pub fn to_typst(&self, table: &LangTable) -> String {
        let info = table.resolve(&self.language);
        let font = info
            .and_then(LangInfo::font_family)
            .map(|f| format!("font: (\"{}\",), fallback: true, ", f.replace('\\', "\\\\").replace('"', "\\\"")))
            .unwrap_or_default();
        let lang = match info.and_then(LangInfo::typst_lang) {
            Some((l, Some(r))) => format!("lang: \"{l}\", region: \"{r}\", "),
            Some((l, None)) => format!("lang: \"{l}\", "),
            None => String::new(),
        };
        let n = self.columns();
        let mut cells: Vec<String> = Vec::new();
        for i in 0..n {
            let w = self.source.get(i).map(String::as_str).unwrap_or("");
            cells.push(format!("text({font}{lang}style: \"italic\", hyphenate: false)[{}]", typst_escape(w)));
        }
        for i in 0..n {
            cells.push(format!("[{}]", typst_escape(self.gloss.get(i).map(String::as_str).unwrap_or(""))));
        }
        if !self.free.is_empty() {
            cells.push(format!("grid.cell(colspan: {n})[‘{}’]", typst_escape(&self.free)));
        }
        format!(
            "#block(breakable: false, inset: (y: 0.4em))[#grid(columns: {n}, column-gutter: 0.9em, row-gutter: 0.45em,\n  {},\n)]\n",
            cells.join(",\n  ")
        )
    }

    /// The HTML / XHTML table, `lang` (and `xml:lang`) on the source row.
    pub fn to_html(&self, table: &LangTable, xhtml: bool) -> String {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        let (tag, name) = match table.resolve(&self.language) {
            Some(l) => (l.bcp47(), l.name.clone()),
            None => (LangInfo { name: self.language.clone(), ..Default::default() }.bcp47(), self.language.clone()),
        };
        let xml = if xhtml { format!(" xml:lang=\"{}\"", esc(&tag)) } else { String::new() };
        let n = self.columns();
        let row = |cells: &[String]| -> String {
            (0..n).map(|i| format!("<td>{}</td>", esc(cells.get(i).map(String::as_str).unwrap_or("")))).collect()
        };
        let mut out = format!(
            "<table class=\"igt\" data-language=\"{}\"><tbody>\n<tr class=\"igt-source conlang\" lang=\"{}\"{xml}>{}</tr>\n<tr class=\"igt-gloss\">{}</tr>\n",
            esc(&name),
            esc(&tag),
            row(&self.source),
            row(&self.gloss)
        );
        if !self.free.is_empty() {
            out.push_str(&format!("<tr class=\"igt-free\"><td colspan=\"{n}\">‘{}’</td></tr>\n", esc(&self.free)));
        }
        out.push_str("</tbody></table>");
        out
    }
}

/// `body` with every interlinear block replaced by its Typst grid.
pub fn igt_to_typst(body: &str, table: &LangTable) -> String {
    let blocks = find_igt(body);
    if blocks.is_empty() {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len() + 256);
    let mut last = 0;
    for (start, end, b) in &blocks {
        out.push_str(&body[last..*start]);
        out.push_str(&b.to_typst(table));
        last = *end;
    }
    out.push_str(&body[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conlang::span::find_spans;

    struct Fake;
    impl Lexicon for Fake {
        fn word(&mut self, _lang: &LangInfo, word: &str) -> Option<WordNote> {
            match word {
                "katan" => Some(WordNote { gloss: "river".into(), surface: "ˈka.tan".into(), root: None, cell: None }),
                "sinoi" => Some(WordNote {
                    gloss: "stone".into(),
                    surface: "ˈsi.noi".into(),
                    root: Some("sino".into()),
                    cell: Some("PL".into()),
                }),
                _ => None,
            }
        }
    }

    fn table() -> LangTable {
        LangTable { langs: vec![LangInfo { name: "Kel".into(), ..Default::default() }] }
    }

    #[test]
    fn the_first_use_in_a_chapter_gets_a_footnote_and_the_second_does_not() {
        let t = table();
        let mut g = Glosser::new(FirstUse::Footnote, Box::new(Fake));
        let body = "A #lang(\"kel\")[katan sinoi] and #lang(\"kel\")[katan] again.";
        let spans = find_spans(body);
        let first = g.note(&spans[0], "katan sinoi", &t).expect("first use");
        assert!(first.typst.starts_with("#footnote["), "{first:?}");
        assert!(first.typst.contains("_katan_ [ˈka.tan] “river”"), "{first:?}");
        assert!(first.plain.contains("sinoi [ˈsi.noi] “stone” (sino, PL)"), "{first:?}");
        assert!(g.note(&spans[1], "katan", &t).is_none(), "already noted this chapter");
        g.reset();
        assert!(g.note(&spans[1], "katan", &t).is_some(), "a new chapter notes it again");
    }

    #[test]
    fn the_authors_gloss_wins_and_note_false_suppresses() {
        let t = table();
        let mut g = Glosser::new(FirstUse::Footnote, Box::new(Fake));
        let body = "#lang(\"kel\", gloss: \"the low river\")[katan] #lang(\"kel\", note: false)[sinoi]";
        let spans = find_spans(body);
        assert_eq!(spans[0].gloss.as_deref(), Some("the low river"));
        assert_eq!(spans[1].note, Some(false));
        let n = g.note(&spans[0], "katan", &t).unwrap();
        assert_eq!(n.plain, "katan — “the low river” [ˈka.tan]");
        assert!(g.note(&spans[1], "sinoi", &t).is_none());

        let mut gl = Glosser::new(FirstUse::Gloss, Box::new(Fake));
        let s = find_spans("#lang(\"kel\")[katan sinoi]");
        assert_eq!(gl.note(&s[0], "katan sinoi", &t).unwrap().typst, " (river stone)");
        let mut none = Glosser::new(FirstUse::None, Box::new(Fake));
        assert!(none.note(&s[0], "katan sinoi", &t).is_none());
        assert_eq!(FirstUse::from_config(""), FirstUse::Footnote);
        assert_eq!(FirstUse::from_config("GLOSS"), FirstUse::Gloss);
    }

    #[test]
    fn an_unknown_word_or_language_gets_no_note() {
        let t = table();
        let mut g = Glosser::new(FirstUse::Footnote, Box::new(Fake));
        let s = find_spans("#lang(\"kel\")[zzz] #lang(\"elvish\")[katan]");
        assert!(g.note(&s[0], "zzz", &t).is_none());
        assert!(g.note(&s[1], "katan", &t).is_none());
    }

    const IGT: &str = "Before.\n\n// igt: Kel\n```text\nkata-n    sino\nstone-PL  river\n'the stones of the river'\n```\nAfter.\n";

    #[test]
    fn an_interlinear_block_parses_and_renders_as_a_grid_and_a_table() {
        let blocks = find_igt(IGT);
        assert_eq!(blocks.len(), 1);
        let (start, end, b) = &blocks[0];
        assert_eq!(&IGT[*start..*start + 11], "// igt: Kel");
        assert_eq!(&IGT[*end..], "After.\n");
        assert_eq!(b.source, vec!["kata-n", "sino"]);
        assert_eq!(b.gloss, vec!["stone-PL", "river"]);
        assert_eq!(b.free, "the stones of the river");

        let typ = igt_to_typst(IGT, &table());
        assert!(typ.contains("#grid(columns: 2"), "{typ}");
        assert!(typ.contains("[stone-PL]"), "{typ}");
        assert!(typ.contains("grid.cell(colspan: 2)[‘the stones of the river’]"), "{typ}");
        assert!(!typ.contains("```"), "{typ}");
        assert!(typ.starts_with("Before.") && typ.ends_with("After.\n"));

        let html = b.to_html(&table(), true);
        assert!(html.contains("<tr class=\"igt-source conlang\" lang=\"x-kel\" xml:lang=\"x-kel\"><td>kata-n</td><td>sino</td></tr>"), "{html}");
        assert!(html.contains("<td colspan=\"2\">‘the stones of the river’</td>"), "{html}");
    }

    #[test]
    fn a_note_survives_the_typst_to_html_chain_unescaped() {
        let t = table();
        let mut g = Glosser::new(FirstUse::Footnote, Box::new(Fake));
        let body = "The #lang(\"kel\")[katan sinoi] ran.";
        // Typst: the footnote follows the span.
        let typ = crate::conlang::span::expand_for_typst_with(body, &t, Some(&mut g));
        assert!(typ.contains("hyphenate: false)[katan sinoi]#footnote[_katan_"), "{typ}");
        // HTML site: the note text goes through Typst → Markdown → HTML.
        g.reset();
        let note = g.note(&find_spans(body)[0], "katan sinoi", &t).unwrap();
        let html = crate::export::html::markdown_html::markdown_to_html(&crate::export::markdown::typst_to_markdown(
            note.footnote.as_deref().unwrap(),
        ));
        assert!(html.contains("[ˈka.tan]"), "{html}");
        assert!(html.contains("(sino, PL)"), "{html}");
        assert!(!html.contains('\\'), "no escape left: {html}");
        // HTML / EPUB spans: tooltip and the inline footnote for the converters.
        g.reset();
        let mut hs = crate::conlang::span::HtmlSpans::default();
        let stashed = hs.stash_with(body, &t, Some(&mut g));
        assert!(stashed.contains("#footnote["), "{stashed}");
        let restored = hs.restore(&stashed, false);
        assert!(restored.contains("title=\"river stone\""), "{restored}");
    }

    #[test]
    fn an_interlinear_comes_back_as_a_table_from_the_html_chain() {
        let t = table();
        let mut hs = crate::conlang::span::HtmlSpans::default();
        let stashed = hs.stash(IGT, &t);
        let html = crate::export::html::markdown_html::markdown_to_html(&crate::export::markdown::typst_to_markdown(&stashed));
        let out = hs.restore(&html, false);
        assert!(out.contains("<table class=\"igt\""), "{out}");
        assert!(!out.contains("<p><table"), "the paragraph wrapper is dropped: {out}");
        assert!(out.contains("Before.") && out.contains("After."), "{out}");
        assert!(hs.languages().contains("Kel"));
    }

    #[test]
    fn a_book_resets_its_notes_at_each_chapter_heading() {
        let t = table();
        let mut g = Glosser::new(FirstUse::Gloss, Box::new(Fake));
        let book = "= One\n#lang(\"kel\")[katan] #lang(\"kel\")[katan]\n= Two\n#lang(\"kel\")[katan]\n";
        let out = crate::conlang::span::expand_book_for_typst(book, &t, &mut g);
        assert_eq!(out.matches(" (river)").count(), 2, "{out}");
    }

    #[test]
    fn escaping_is_minimal_and_brackets_only_when_unbalanced() {
        assert_eq!(typst_escape("[ˈka.tan] a-b = c/d"), "[ˈka.tan] a-b = c/d");
        assert_eq!(typst_escape("x] #y *z* //c"), "x\\] \\#y \\*z\\* /\\/c");
    }

    #[test]
    fn a_comment_that_is_not_an_interlinear_is_left_alone() {
        assert!(find_igt("text // igt: kel\n```text\na\nb\n```\n").is_empty(), "not at a line start");
        assert!(find_igt("// igt: kel\nno fence\n").is_empty());
        assert!(find_igt("// igt: kel\n```text\nonly one line\n```\n").is_empty());
    }
}
