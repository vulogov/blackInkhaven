//! 3.26 LANG-PROSE (LP-D) — a passage knows its language.
//!
//! Prose marks a span as being in a project language with a Typst call
//! (decision D1):
//!
//! ```text
//! The ferryman said #lang("kel")[katan sino] and pointed at the water.
//! ```
//!
//! The key is a language book's name or its `Meta/overview` `iso_code`, in any
//! case. This module is the one parser of that markup and everything the rest
//! of inkhaven does with it:
//!
//! * [`find_spans`] / [`span_at`] — the spans of a body, and the span under a
//!   byte offset (the gloss card, the script input, the editor badge);
//! * [`unwrap`] — the body with every span replaced by its inner text (the
//!   plain-text path, so `lang` and `kel` never become prose words);
//! * [`LangTable`] — the project's languages, with the BCP 47 tag each one
//!   exports under and the font of its writing system;
//! * [`expand_for_typst`] — the export rewrite: `#lang("kel")[…]` becomes
//!   `#text(font: …, hyphenate: false)[…]`, so the span compiles in the
//!   combined source and in every assembled file without a definition in scope;
//! * [`HtmlSpans`] — the HTML / EPUB path: spans are stashed as private-use
//!   markers before the Typst → Markdown → HTML chain and restored as
//!   `<span lang="…">` afterwards, the way the cite linker carries `@key`s.

use crate::conlang::types::font::FontConfig;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

/// The call head every span starts with.
const HEAD: &str = "#lang(";

/// One `#lang("key")[inner]` span, as byte offsets into its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LangSpan {
    /// The key as written (`kel`, `Kel`, `art-x-kel`).
    pub key: String,
    /// The `#` of the head.
    pub start: usize,
    /// The first byte of the inner text (just past `[`).
    pub inner_start: usize,
    /// The closing `]`.
    pub inner_end: usize,
    /// Just past the closing `]`.
    pub end: usize,
}

impl LangSpan {
    /// The inner text of the span in `body`.
    pub fn inner<'a>(&self, body: &'a str) -> &'a str {
        &body[self.inner_start..self.inner_end]
    }

    /// Is byte offset `at` inside the span (head and brackets included)?
    pub fn contains(&self, at: usize) -> bool {
        at >= self.start && at <= self.end
    }
}

/// Every top-level span of `body`, in order. A span whose inner text has a
/// blank line in it is not a span: spans are inline, and an HTML `<span>`
/// cannot cross paragraphs. A head without a quoted key, or brackets that never
/// close, is left alone.
pub fn find_spans(body: &str) -> Vec<LangSpan> {
    find(body, false)
}

fn find(body: &str, allow_blank_lines: bool) -> Vec<LangSpan> {
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = body[from..].find(HEAD) {
        let start = from + rel;
        from = start + HEAD.len();
        // An escaped `\#lang(` is literal text.
        if start > 0 && bytes[start - 1] == b'\\' {
            continue;
        }
        let Some((key, after_paren)) = parse_key(body, start + HEAD.len()) else { continue };
        let mut i = after_paren;
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'[' {
            continue;
        }
        let inner_start = i + 1;
        let Some(inner_end) = matching_bracket(body, inner_start) else { continue };
        let inner = &body[inner_start..inner_end];
        if !allow_blank_lines && has_blank_line(inner) {
            continue;
        }
        out.push(LangSpan { key, start, inner_start, inner_end, end: inner_end + 1 });
        from = inner_end + 1;
    }
    out
}

/// `"key")` from `at` (just past `#lang(`): the key and the offset past `)`.
fn parse_key(body: &str, at: usize) -> Option<(String, usize)> {
    let rest = &body[at..];
    let q = rest.trim_start().strip_prefix('"')?;
    let close = q.find('"')?;
    let key = q[..close].trim().to_string();
    if key.is_empty() || key.contains('\n') {
        return None;
    }
    let after_quote = &q[close + 1..];
    let after_trim = after_quote.trim_start();
    let paren = after_trim.strip_prefix(')')?;
    let consumed = rest.len() - paren.len();
    Some((key, at + consumed))
}

/// The `]` that closes the `[` just before `from`: nesting, backslash escapes
/// and raw (backtick) runs honoured — the shared Typst-aware matcher (3.27,
/// audit C22: a `]` inside backticks used to end the span).
fn matching_bracket(body: &str, from: usize) -> Option<usize> {
    crate::manuscript::matching_bracket(&body[from..]).map(|r| from + r)
}

fn has_blank_line(s: &str) -> bool {
    let mut lines = s.split('\n');
    lines.next();
    // A line after the first that is empty and is followed by another line.
    let rest: Vec<&str> = lines.collect();
    rest.len() > 1 && rest[..rest.len() - 1].iter().any(|l| l.trim().is_empty())
}

/// The span under byte offset `at`, if any.
pub fn span_at(body: &str, at: usize) -> Option<LangSpan> {
    find_spans(body).into_iter().find(|s| s.contains(at))
}

/// `body` with every span replaced by its inner text (recursively).
pub fn unwrap(body: &str) -> String {
    rewrite(body, false, &mut |_, inner| inner.to_string())
}

/// Replace every span (outermost first, inner spans rewritten before their
/// parent sees them) by what `f(span, rewritten inner)` returns.
fn rewrite(body: &str, allow_blank_lines: bool, f: &mut dyn FnMut(&LangSpan, &str) -> String) -> String {
    let spans = find(body, allow_blank_lines);
    if spans.is_empty() {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len());
    let mut last = 0;
    for s in &spans {
        out.push_str(&body[last..s.start]);
        let inner = rewrite(s.inner(body), allow_blank_lines, f);
        out.push_str(&f(s, &inner));
        last = s.end;
    }
    out.push_str(&body[last..]);
    out
}

/// The inner text of every span of `body`, unwrapped, with its key — for the
/// prose scans and the dialogue mix.
pub fn texts(body: &str) -> Vec<(String, String)> {
    find_spans(body).into_iter().map(|s| (s.key.clone(), unwrap(s.inner(body)))).collect()
}

/// `body` with every span's text blanked out (the markup and the inner text
/// both), so what remains is the prose *outside* the spans.
pub fn outside(body: &str) -> String {
    rewrite(body, false, &mut |_, _| " ".to_string())
}

/// LP-E — a key may name a variety after a `/` (`kel/lowland`): the language
/// part and the variety part.
pub fn split_key(key: &str) -> (&str, Option<&str>) {
    match key.split_once('/') {
        Some((l, v)) if !v.trim().is_empty() => (l.trim(), Some(v.trim())),
        Some((l, _)) => (l.trim(), None),
        None => (key.trim(), None),
    }
}

// ── the project's languages ───────────────────────────────────────────────

/// One project language, as the spans and the exporters see it.
#[derive(Debug, Clone, Default)]
pub struct LangInfo {
    /// The language book's title.
    pub name: String,
    /// The `Meta/overview` `iso_code` (may be empty).
    pub iso: String,
    /// The writing system's font block, when the language has one.
    pub font: Option<FontConfig>,
}

impl LangInfo {
    /// The BCP 47 tag the export writes: the `iso_code` when it is a
    /// well-formed tag, else the private-use `x-<name>`.
    pub fn bcp47(&self) -> String {
        let iso = self.iso.trim();
        if is_language_tag(iso) {
            return iso.to_ascii_lowercase();
        }
        let mut sub: String = self.name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        sub.make_ascii_lowercase();
        sub.truncate(8);
        if sub.is_empty() {
            sub = "conlang".into();
        }
        format!("x-{sub}")
    }

    /// The font family of the writing system, when it has glyphs.
    pub fn font_family(&self) -> Option<String> {
        let f = self.font.as_ref()?;
        if f.glyphs.is_empty() {
            return None;
        }
        Some(f.family.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| self.name.clone()))
    }
}

/// `xx`, `xxx`, then `-` subtags of 1–8 alphanumerics.
fn is_language_tag(s: &str) -> bool {
    let mut parts = s.split('-');
    let Some(first) = parts.next() else { return false };
    if !(2..=3).contains(&first.len()) || !first.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    parts.all(|p| (1..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Every language book under the Language system book.
#[derive(Debug, Clone, Default)]
pub struct LangTable {
    pub langs: Vec<LangInfo>,
}

impl LangTable {
    /// Build from the hierarchy, reading paragraph bodies through `fetch`.
    pub fn build(hierarchy: &Hierarchy, fetch: &dyn Fn(&Node) -> Option<String>) -> Self {
        let Some(root) = hierarchy
            .iter()
            .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_LANGUAGES))
        else {
            return Self::default();
        };
        let mut langs = Vec::new();
        for book in hierarchy.children_of(Some(root.id)) {
            if book.kind != NodeKind::Book {
                continue;
            }
            let chapter = |title: &str| {
                hierarchy
                    .children_of(Some(book.id))
                    .into_iter()
                    .find(|n| n.kind == NodeKind::Chapter && n.title.eq_ignore_ascii_case(title))
            };
            let paragraphs = |ch: Option<&Node>| -> Vec<&Node> {
                ch.map(|c| hierarchy.children_of(Some(c.id)).into_iter().filter(|n| n.kind == NodeKind::Paragraph).collect())
                    .unwrap_or_default()
            };
            let iso = paragraphs(chapter("Meta"))
                .into_iter()
                .find(|n| n.title.eq_ignore_ascii_case("overview"))
                .and_then(fetch)
                .and_then(|b| crate::language_entry::parse_meta_overview(&b).ok().flatten())
                .map(|o| o.iso_code)
                .unwrap_or_default();
            let font = paragraphs(chapter("Phonology"))
                .into_iter()
                .filter_map(fetch)
                .find_map(|b| FontConfig::from_hjson(&b).ok().flatten());
            langs.push(LangInfo { name: book.title.clone(), iso, font });
        }
        Self { langs }
    }

    /// Build from the store.
    pub fn load(store: &crate::store::Store, hierarchy: &Hierarchy) -> Self {
        Self::build(hierarchy, &|n| {
            store.get_content(n.id).ok().flatten().map(|b| String::from_utf8_lossy(&b).into_owned())
        })
    }

    /// Build from the paragraph files on disk (the exporters have a layout,
    /// not a store).
    pub fn from_disk(layout: &crate::project::ProjectLayout, hierarchy: &Hierarchy) -> Self {
        Self::build(hierarchy, &|n| n.file.as_ref().and_then(|rel| std::fs::read_to_string(layout.root.join(rel)).ok()))
    }

    /// The language a span key names: a book title or an `iso_code`, any case.
    pub fn resolve(&self, key: &str) -> Option<&LangInfo> {
        let k = split_key(key).0;
        self.langs
            .iter()
            .find(|l| l.name.eq_ignore_ascii_case(k))
            .or_else(|| self.langs.iter().find(|l| !l.iso.trim().is_empty() && l.iso.trim().eq_ignore_ascii_case(k)))
    }
}

// ── export ────────────────────────────────────────────────────────────────

/// The Typst export rewrite: every span becomes a `#text(…)[…]` call, with the
/// language's script font (glyph fallback on, so romanized text still renders)
/// and hyphenation off. An unknown key still compiles (hyphenation off only).
pub fn expand_for_typst(body: &str, table: &LangTable) -> String {
    if !body.contains(HEAD) {
        return body.to_string();
    }
    rewrite(body, true, &mut |s, inner| {
        let font = table
            .resolve(&s.key)
            .and_then(LangInfo::font_family)
            .map(|f| format!("font: (\"{}\",), fallback: true, ", f.replace('\\', "\\\\").replace('"', "\\\"")))
            .unwrap_or_default();
        format!("#text({font}hyphenate: false)[{inner}]")
    })
}

const H_OPEN: char = '\u{E010}';
const H_MID: char = '\u{E011}';
const H_CLOSE: char = '\u{E012}';

/// The HTML / EPUB carrier: [`HtmlSpans::stash`] before the Typst → HTML
/// chain, [`HtmlSpans::restore`] after it.
#[derive(Debug, Default)]
pub struct HtmlSpans {
    tags: Vec<(String, String)>,
}

impl HtmlSpans {
    /// Replace every span's head with an open marker and its `]` with a close
    /// marker; the inner text stays in place for the converters.
    pub fn stash(&mut self, body: &str, table: &LangTable) -> String {
        if !body.contains(HEAD) {
            return body.to_string();
        }
        rewrite(body, false, &mut |s, inner| {
            let (tag, name) = match table.resolve(&s.key) {
                Some(l) => (l.bcp47(), l.name.clone()),
                None => (LangInfo { name: s.key.clone(), ..Default::default() }.bcp47(), s.key.clone()),
            };
            let n = self.tags.len();
            self.tags.push((tag, name));
            format!("{H_OPEN}{n}{H_MID}{inner}{H_CLOSE}")
        })
    }

    /// Put `<span lang="…">` (and `xml:lang` for XHTML) in place of the
    /// markers of a rendered page.
    pub fn restore(&self, html: &str, xhtml: bool) -> String {
        if !html.contains(H_OPEN) {
            return html.to_string();
        }
        let mut out = String::with_capacity(html.len() + 64);
        let mut rest = html;
        loop {
            let Some(i) = rest.find([H_OPEN, H_CLOSE]) else {
                out.push_str(rest);
                break;
            };
            out.push_str(&rest[..i]);
            let c = rest[i..].chars().next().unwrap_or(H_CLOSE);
            rest = &rest[i + c.len_utf8()..];
            if c == H_CLOSE {
                out.push_str("</span>");
                continue;
            }
            let Some(m) = rest.find(H_MID) else {
                out.push_str(rest);
                break;
            };
            let idx: Option<usize> = rest[..m].parse().ok();
            rest = &rest[m + H_MID.len_utf8()..];
            let (tag, name) = idx.and_then(|n| self.tags.get(n)).cloned().unwrap_or_default();
            let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
            let xml = if xhtml { format!(" xml:lang=\"{}\"", esc(&tag)) } else { String::new() };
            out.push_str(&format!(
                "<span lang=\"{}\"{xml} class=\"conlang\" data-language=\"{}\">",
                esc(&tag),
                esc(&name)
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "He said #lang(\"kel\")[katan *sino*] and #lang( \"Qya\" ) [nai] went.";

    #[test]
    fn a_bracket_inside_raw_text_does_not_end_the_span() {
        let body = "Say #lang(\"kel\")[katan `a]b` sino] now.";
        let spans = find_spans(body);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].inner(body), "katan `a]b` sino");
        let body = "Say #lang(\"kel\")[katan \\] sino] now.";
        assert_eq!(find_spans(body)[0].inner(body), "katan \\] sino");
    }

    #[test]
    fn spans_are_found_with_their_keys_and_offsets() {
        let spans = find_spans(BODY);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].key, "kel");
        assert_eq!(spans[0].inner(BODY), "katan *sino*");
        assert_eq!(&BODY[spans[0].start..spans[0].end], "#lang(\"kel\")[katan *sino*]");
        assert_eq!(spans[1].key, "Qya");
        assert_eq!(spans[1].inner(BODY), "nai");
        let at = BODY.find("sino").unwrap();
        assert_eq!(span_at(BODY, at).map(|s| s.key), Some("kel".into()));
        assert!(span_at(BODY, 2).is_none());
    }

    #[test]
    fn nesting_escapes_and_broken_markup() {
        let b = "#lang(\"kel\")[a [b] \\] c] tail";
        assert_eq!(find_spans(b)[0].inner(b), "a [b] \\] c");
        assert!(find_spans("#lang(kel)[x]").is_empty(), "unquoted key");
        assert!(find_spans("#lang(\"kel\")[never closes").is_empty());
        assert!(find_spans("\\#lang(\"kel\")[x]").is_empty(), "escaped head");
        assert!(find_spans("#lang(\"kel\")[one\n\ntwo]").is_empty(), "a span does not cross paragraphs");
        assert_eq!(find_spans("#lang(\"kel\")[one\ntwo]").len(), 1, "a line break is fine");
    }

    #[test]
    fn unwrap_texts_and_outside() {
        assert_eq!(unwrap(BODY), "He said katan *sino* and nai went.");
        assert_eq!(texts(BODY), vec![("kel".into(), "katan *sino*".into()), ("Qya".into(), "nai".into())]);
        let o = outside(BODY);
        assert!(!o.contains("katan") && !o.contains("lang") && o.contains("He said") && o.contains("went"), "{o}");
        assert_eq!(unwrap("#lang(\"a\")[x #lang(\"b\")[y] z]"), "x y z");
    }

    fn table() -> LangTable {
        let font = FontConfig {
            family: Some("Kel Script".into()),
            glyphs: vec![crate::conlang::types::font::FontGlyph {
                name: "ka".into(),
                codepoint: Some('\u{E100}'),
                phoneme: Some("ka".into()),
            }],
            ..Default::default()
        };
        LangTable {
            langs: vec![
                LangInfo { name: "Kel".into(), iso: String::new(), font: Some(font) },
                LangInfo { name: "Quenya".into(), iso: "qya".into(), font: None },
            ],
        }
    }

    #[test]
    fn keys_resolve_by_name_or_iso_and_tag_as_bcp47() {
        let t = table();
        assert_eq!(t.resolve("KEL").map(|l| l.bcp47()), Some("x-kel".into()));
        assert_eq!(t.resolve("qya").map(|l| l.name.as_str()), Some("Quenya"));
        assert_eq!(t.resolve("Quenya").map(|l| l.bcp47()), Some("qya".into()));
        assert!(t.resolve("sjn").is_none());
        assert_eq!(LangInfo { name: "Old Kel 2".into(), iso: "not a tag!".into(), font: None }.bcp47(), "x-oldkel2");
    }

    #[test]
    fn typst_expansion_carries_the_font_and_turns_hyphenation_off() {
        let t = table();
        let out = expand_for_typst(BODY, &t);
        assert!(out.contains("#text(font: (\"Kel Script\",), fallback: true, hyphenate: false)[katan *sino*]"), "{out}");
        assert!(out.contains("#text(hyphenate: false)[nai]"), "{out}");
        assert!(!out.contains("#lang("), "{out}");
        // Spans across a blank line still compile in Typst.
        let multi = expand_for_typst("#lang(\"kel\")[a\n\nb]", &t);
        assert!(multi.starts_with("#text("), "{multi}");
    }

    #[test]
    fn html_spans_survive_the_converters_and_restore_as_lang_spans() {
        let t = table();
        let mut h = HtmlSpans::default();
        let stashed = h.stash(BODY, &t);
        assert!(!stashed.contains("#lang("));
        let html = crate::epub::typst_to_xhtml_pending(&stashed);
        let restored = h.restore(&html, true);
        assert!(
            restored.contains("<span lang=\"x-kel\" xml:lang=\"x-kel\" class=\"conlang\" data-language=\"Kel\">katan <strong>sino</strong></span>"),
            "{restored}"
        );
        assert!(restored.contains("<span lang=\"qya\" xml:lang=\"qya\" class=\"conlang\" data-language=\"Quenya\">nai</span>"), "{restored}");
        let md = crate::export::markdown::typst_to_markdown(&stashed);
        assert!(h.restore(&md, false).contains("<span lang=\"x-kel\" class=\"conlang\""), "{md}");
    }
}
