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
    /// 3.27 RS-H — the author's own gloss (`#lang("kel", gloss: "…")[…]`).
    pub gloss: Option<String>,
    /// 3.27 RS-H — `note: false` keeps the export from adding a first-use note.
    pub note: Option<bool>,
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
        let Some(head) = parse_head(body, start + HEAD.len()) else { continue };
        let after_paren = head.after;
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
        out.push(LangSpan { key: head.key, start, inner_start, inner_end, end: inner_end + 1, gloss: head.gloss, note: head.note });
        from = inner_end + 1;
    }
    out
}

/// The parsed head of a span.
struct Head {
    key: String,
    gloss: Option<String>,
    note: Option<bool>,
    /// The offset past `)`.
    after: usize,
}

/// `"key")` from `at` (just past `#lang(`), or — 3.27 RS-H — `"key", gloss:
/// "…", note: false)`. Unknown named arguments are skipped (a string or a
/// boolean); anything else makes the head no span.
fn parse_head(body: &str, at: usize) -> Option<Head> {
    let rest = &body[at..];
    let q = rest.trim_start().strip_prefix('"')?;
    let close = q.find('"')?;
    let key = q[..close].trim().to_string();
    if key.is_empty() || key.contains('\n') {
        return None;
    }
    let mut tail = &q[close + 1..];
    let (mut gloss, mut note) = (None, None);
    loop {
        let t = tail.trim_start();
        if let Some(p) = t.strip_prefix(')') {
            tail = p;
            break;
        }
        let t = t.strip_prefix(',')?.trim_start();
        if let Some(p) = t.strip_prefix(')') {
            tail = p;
            break;
        }
        let colon = t.find(':')?;
        let name = t[..colon].trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return None;
        }
        let v = t[colon + 1..].trim_start();
        if let Some(sv) = v.strip_prefix('"') {
            let (text, after) = typst_string(sv)?;
            if name == "gloss" {
                gloss = Some(text).filter(|g: &String| !g.trim().is_empty());
            }
            tail = after;
        } else if let Some(after) = v.strip_prefix("true") {
            if name == "note" {
                note = Some(true);
            }
            tail = after;
        } else if let Some(after) = v.strip_prefix("false") {
            if name == "note" {
                note = Some(false);
            }
            tail = after;
        } else {
            return None;
        }
    }
    let consumed = rest.len() - tail.len();
    Some(Head { key, gloss, note, after: at + consumed })
}

/// A Typst string literal's text from just past its opening quote, and the
/// rest after its closing quote. `\"`, `\\`, `\n` and `\t` are unescaped.
fn typst_string(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
            '\n' => return None,
            '\\' => match chars.next()?.1 {
                'n' => out.push(' '),
                't' => out.push(' '),
                o => out.push(o),
            },
            o => out.push(o),
        }
    }
    None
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
    rewrite(body, false, &mut |_, _, inner| inner.to_string())
}

/// Replace every span (outermost first, inner spans rewritten before their
/// parent sees them) by what `f(span, rewritten inner)` returns.
fn rewrite(body: &str, allow_blank_lines: bool, f: &mut dyn FnMut(&LangSpan, &str, &str) -> String) -> String {
    let spans = find(body, allow_blank_lines);
    if spans.is_empty() {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len());
    let mut last = 0;
    for s in &spans {
        out.push_str(&body[last..s.start]);
        let inner = rewrite(s.inner(body), allow_blank_lines, f);
        out.push_str(&f(s, s.inner(body), &inner));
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
    rewrite(body, false, &mut |_, _, _| " ".to_string())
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
    /// 3.27 RS-H — the language book (the exporters load its model for
    /// first-use notes and the appendix).
    pub book: Option<uuid::Uuid>,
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

    /// 3.27 RS-G — the Typst `lang:` / `region:` pair, when `iso_code` is a
    /// real ISO 639 code (two or three letters, optionally a two-letter
    /// region). A private-use language has none: Typst would treat `x-kel` as
    /// an unknown language anyway.
    pub fn typst_lang(&self) -> Option<(String, Option<String>)> {
        let iso = self.iso.trim();
        if !is_language_tag(iso) {
            return None;
        }
        let mut parts = iso.split('-');
        let lang = parts.next()?.to_ascii_lowercase();
        let region = parts
            .find(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic()))
            .map(|r| r.to_ascii_uppercase());
        Some((lang, region))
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
            langs.push(LangInfo { name: book.title.clone(), iso, font, book: Some(book.id) });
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
    expand_for_typst_with(body, table, None)
}

/// 3.27 RS-H — [`expand_for_typst`] with first-use notes (`glosser`) and the
/// `para:igt` blocks as Typst grids. The caller resets the glosser at each
/// chapter.
pub fn expand_for_typst_with(
    body: &str,
    table: &LangTable,
    mut glosser: Option<&mut crate::conlang::span_notes::Glosser<'_>>,
) -> String {
    let body = if body.contains("// igt:") {
        std::borrow::Cow::Owned(crate::conlang::span_notes::igt_to_typst(body, table))
    } else {
        std::borrow::Cow::Borrowed(body)
    };
    if !body.contains(HEAD) {
        return body.into_owned();
    }
    rewrite(&body, true, &mut |s, raw, inner| {
        let info = table.resolve(&s.key);
        let font = info
            .and_then(LangInfo::font_family)
            .map(|f| format!("font: (\"{}\",), fallback: true, ", typst_str(&f)))
            .unwrap_or_default();
        // 3.27 RS-G — a real ISO 639 code reaches Typst, so hyphenation and
        // quotes follow the language when a reader turns hyphenation back on.
        let lang = match info.and_then(LangInfo::typst_lang) {
            Some((l, Some(r))) => format!("lang: \"{l}\", region: \"{r}\", "),
            Some((l, None)) => format!("lang: \"{l}\", "),
            None => String::new(),
        };
        let note = glosser.as_deref_mut().and_then(|g| g.note(s, &unwrap(raw), table)).map(|n| n.typst).unwrap_or_default();
        format!("#text({font}{lang}hyphenate: false)[{inner}]{note}")
    })
}

/// 3.27 RS-H — a whole book's Typst source (the combined export): spans and
/// interlinears expanded, the glosser reset at every level-1 heading so a
/// word is noted once per chapter.
pub fn expand_book_for_typst(
    body: &str,
    table: &LangTable,
    glosser: &mut crate::conlang::span_notes::Glosser<'_>,
) -> String {
    let mut out = String::with_capacity(body.len() + 256);
    for chunk in chapter_chunks(body) {
        if chunk.starts_with("= ") {
            glosser.reset();
        }
        out.push_str(&expand_for_typst_with(chunk, table, Some(glosser)));
    }
    out
}

/// `body` cut before every line that starts a level-1 heading.
fn chapter_chunks(body: &str) -> Vec<&str> {
    let mut cuts = vec![0];
    let mut at = 0;
    for line in body.split_inclusive('\n') {
        if at > 0 && line.starts_with("= ") {
            cuts.push(at);
        }
        at += line.len();
    }
    cuts.push(body.len());
    cuts.windows(2).map(|w| &body[w[0]..w[1]]).filter(|c| !c.is_empty()).collect()
}

fn typst_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// 3.27 RS-G — how the submission manuscript (Typst and DOCX) shows a span:
/// its text in italics (the Shunn convention for foreign words) or as plain
/// prose. Either way the `#lang(…)` markup is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManuscriptStyle {
    Italic,
    Plain,
}

impl ManuscriptStyle {
    /// `manuscript.conlang`: `plain` (any case) is plain; anything else italic.
    pub fn from_config(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("plain") {
            Self::Plain
        } else {
            Self::Italic
        }
    }
}

/// The manuscript rewrite: every span becomes its inner text, wrapped in
/// `_…_` for [`ManuscriptStyle::Italic`]. Emphasis already inside the span is
/// dropped (italic inside italic would toggle back to roman).
pub fn for_manuscript(body: &str, style: ManuscriptStyle) -> String {
    if !body.contains(HEAD) {
        return body.to_string();
    }
    rewrite_outer(body, &mut |inner| {
        let text = unwrap(inner);
        match style {
            ManuscriptStyle::Plain => text,
            ManuscriptStyle::Italic => {
                let bare: String = text.chars().filter(|&c| c != '_').collect();
                let t = bare.trim();
                if t.is_empty() {
                    bare
                } else {
                    // Keep surrounding spaces outside the delimiters.
                    let lead = &bare[..bare.len() - bare.trim_start().len()];
                    let trail = &bare[bare.trim_end().len()..];
                    format!("{lead}_{t}_{trail}")
                }
            }
        }
    })
}

/// Replace only the outermost spans by `f(inner)` (inner spans are left for
/// `f` to handle).
fn rewrite_outer(body: &str, f: &mut dyn FnMut(&str) -> String) -> String {
    let spans = find(body, false);
    let mut out = String::with_capacity(body.len());
    let mut last = 0;
    for s in &spans {
        out.push_str(&body[last..s.start]);
        out.push_str(&f(s.inner(body)));
        last = s.end;
    }
    out.push_str(&body[last..]);
    out
}

// ── fonts that ship with an export ────────────────────────────────────────

/// 3.27 RS-G — a built conlang font found on disk, ready to be copied into an
/// HTML site or packaged into an EPUB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShippedFont {
    /// The language book's title (matches `data-language`).
    pub language: String,
    /// The font family the stylesheet names.
    pub family: String,
    /// The font file on disk.
    pub path: std::path::PathBuf,
    /// The name it ships under: the file's own, made unique across the
    /// languages of one export (audit 3.27 C12 — two fonts called
    /// `kel-script.ttf` failed the whole EPUB on a duplicate zip entry).
    pub name: String,
}

impl ShippedFont {
    /// The file name the export writes (`kel-script.ttf`).
    pub fn file_name(&self) -> String {
        self.name.clone()
    }

    /// `truetype` / `opentype` for `@font-face`'s `format()`.
    fn css_format(&self) -> &'static str {
        if self.is_otf() { "opentype" } else { "truetype" }
    }

    fn is_otf(&self) -> bool {
        self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("otf"))
    }

    /// The OPF media type.
    pub fn media_type(&self) -> &'static str {
        if self.is_otf() { "font/otf" } else { "font/ttf" }
    }
}

/// Where `inkhaven language font-build` writes fonts: `exports/<lang>/fonts/`
/// for every language, and `exports/fonts/` for loose glyph builds. Only the
/// directories that exist.
pub fn font_dirs(project_root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let exports = project_root.join("exports");
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&exports) else { return out };
    let mut subs: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    subs.sort();
    for sub in subs {
        if sub.file_name().is_some_and(|n| n == "fonts") {
            out.push(sub);
        } else if sub.join("fonts").is_dir() {
            out.push(sub.join("fonts"));
        }
    }
    out
}

fn is_font_file(p: &std::path::Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf")) && is_plain_file(p)
}

/// A regular file, not a symlink: a cloned project's
/// `exports/kel/fonts/x.ttf → ~/.ssh/id_ed25519` must not be published
/// (audit 3.27 S9).
fn is_plain_file(p: &std::path::Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
}

/// The built font of `info`'s writing system: `<family-slug>.ttf|.otf` in the
/// language's own `exports/<name|iso>/fonts/` (else in `exports/fonts/`), or
/// the only font file in the language's own directory. `None` for a language
/// without glyphs or without a built font.
pub fn font_for(project_root: &std::path::Path, info: &LangInfo) -> Option<ShippedFont> {
    let family = info.font_family()?;
    let slug = crate::cli::language::writing::lang_slug;
    let exports = project_root.join("exports");
    let mut own: Vec<std::path::PathBuf> = vec![exports.join(slug(&info.name)).join("fonts")];
    if !info.iso.trim().is_empty() {
        own.push(exports.join(slug(info.iso.trim())).join("fonts"));
    }
    let stem = slug(&family);
    let named = |dir: &std::path::Path| {
        ["ttf", "otf"].iter().map(|e| dir.join(format!("{stem}.{e}"))).find(|p| is_plain_file(p))
    };
    let found = own
        .iter()
        .find_map(|d| named(d))
        .or_else(|| named(&exports.join("fonts")))
        .or_else(|| {
            own.iter().find_map(|d| {
                let mut files: Vec<_> = std::fs::read_dir(d).ok()?.flatten().map(|e| e.path()).filter(|p| is_font_file(p)).collect();
                files.sort();
                (files.len() == 1).then(|| files.remove(0))
            })
        })?;
    let name = found.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "font.ttf".into());
    Some(ShippedFont { language: info.name.clone(), family, path: found, name })
}

/// The fonts of the named languages (as [`HtmlSpans::languages`] reports
/// them), one per language, in name order.
pub fn fonts_for(project_root: &std::path::Path, table: &LangTable, names: &std::collections::BTreeSet<String>) -> Vec<ShippedFont> {
    let mut fonts: Vec<ShippedFont> =
        names.iter().filter_map(|n| table.resolve(n)).filter_map(|l| font_for(project_root, l)).collect();
    // One file per path; a name another path already uses gets the
    // language's slug in front.
    let mut taken: std::collections::HashMap<String, std::path::PathBuf> = std::collections::HashMap::new();
    for f in fonts.iter_mut() {
        let real = std::fs::canonicalize(&f.path).unwrap_or_else(|_| f.path.clone());
        let mut name = f.name.clone();
        let mut n = 1;
        while taken.get(&name).is_some_and(|p| *p != real) {
            n += 1;
            let slug = crate::cli::language::writing::lang_slug(&f.language);
            name = if n == 2 { format!("{slug}-{}", f.name) } else { format!("{slug}-{n}-{}", f.name) };
        }
        taken.insert(name.clone(), real);
        f.name = name;
    }
    fonts
}

/// `@font-face` for each font (served from `<dir>/<file>`), plus the rule
/// that puts a language's spans in its script, for HTML and EPUB.
pub fn font_css(fonts: &[ShippedFont], dir: &str) -> String {
    // Control characters out: a newline in a family or language name ended
    // the CSS string and what followed parsed as new rules (audit 3.27 S8).
    let q = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>().replace('\\', "\\\\").replace('"', "\\\"");
    let mut css = String::new();
    for f in fonts {
        css.push_str(&format!(
            "@font-face {{ font-family: \"{fam}\"; src: url(\"{dir}/{file}\") format(\"{fmt}\"); }}\n\
             span.conlang[data-language=\"{lang}\"] {{ font-family: \"{fam}\", serif; }}\n",
            fam = q(&f.family),
            file = q(&f.file_name()),
            fmt = f.css_format(),
            lang = q(&f.language),
        ));
    }
    css
}

const H_OPEN: char = '\u{E010}';
const H_MID: char = '\u{E011}';
const H_CLOSE: char = '\u{E012}';
/// 3.27 RS-H — an interlinear block's marker (`H_BLOCK n H_BLOCK_END`).
const H_BLOCK: char = '\u{E013}';
const H_BLOCK_END: char = '\u{E014}';

/// The HTML / EPUB carrier: [`HtmlSpans::stash`] before the Typst → HTML
/// chain, [`HtmlSpans::restore`] after it.
#[derive(Debug, Default)]
pub struct HtmlSpans {
    /// (BCP 47 tag, language name, tooltip).
    tags: Vec<(String, String, Option<String>)>,
    /// 3.27 RS-H — interlinear blocks: (language name, HTML table, XHTML table).
    blocks: Vec<(String, String, String)>,
}

impl HtmlSpans {
    /// 3.27 RS-G — the language names stashed so far (the ones whose fonts
    /// the export ships).
    pub fn languages(&self) -> std::collections::BTreeSet<String> {
        self.tags.iter().map(|(_, n, _)| n.clone()).chain(self.blocks.iter().map(|(n, _, _)| n.clone())).collect()
    }

    /// Replace every span's head with an open marker and its `]` with a close
    /// marker; the inner text stays in place for the converters.
    #[cfg(test)]
    pub fn stash(&mut self, body: &str, table: &LangTable) -> String {
        self.stash_with(body, table, None)
    }

    /// 3.27 RS-H — [`Self::stash`] with first-use notes: the note's
    /// `#footnote[…]` (or ` (gloss)`) follows the span for the converters, and
    /// the span's gloss becomes its `title`. Interlinear blocks are stashed
    /// whole and come back as tables.
    pub fn stash_with(
        &mut self,
        body: &str,
        table: &LangTable,
        glosser: Option<&mut crate::conlang::span_notes::Glosser<'_>>,
    ) -> String {
        self.stash_noted(body, table, glosser, &mut |n| n.typst.clone())
    }

    /// [`Self::stash_with`], with `sink` deciding what follows a noted span
    /// (the HTML site turns a footnote into a page endnote and its marker).
    pub fn stash_noted(
        &mut self,
        body: &str,
        table: &LangTable,
        mut glosser: Option<&mut crate::conlang::span_notes::Glosser<'_>>,
        sink: &mut dyn FnMut(&crate::conlang::span_notes::SpanNote) -> String,
    ) -> String {
        let body = self.stash_igt(body, table);
        if !body.contains(HEAD) {
            return body;
        }
        rewrite(&body, false, &mut |s, raw, inner| {
            let (tag, name) = match table.resolve(&s.key) {
                Some(l) => (l.bcp47(), l.name.clone()),
                None => (LangInfo { name: s.key.clone(), ..Default::default() }.bcp47(), s.key.clone()),
            };
            let plain = unwrap(raw);
            let (title, note) = match glosser.as_deref_mut() {
                Some(g) => (g.title(s, &plain, table), g.note(s, &plain, table).map(|n| sink(&n)).unwrap_or_default()),
                None => (None, String::new()),
            };
            let n = self.tags.len();
            self.tags.push((tag, name, title));
            format!("{H_OPEN}{n}{H_MID}{inner}{H_CLOSE}{note}")
        })
    }

    fn stash_igt(&mut self, body: &str, table: &LangTable) -> String {
        if !body.contains("// igt:") {
            return body.to_string();
        }
        let blocks = crate::conlang::span_notes::find_igt(body);
        if blocks.is_empty() {
            return body.to_string();
        }
        let mut out = String::with_capacity(body.len());
        let mut last = 0;
        for (start, end, b) in blocks {
            out.push_str(&body[last..start]);
            let n = self.blocks.len();
            let name = table.resolve(&b.language).map(|l| l.name.clone()).unwrap_or_else(|| b.language.clone());
            self.blocks.push((name, b.to_html(table, false), b.to_html(table, true)));
            out.push_str(&format!("\n{H_BLOCK}{n}{H_BLOCK_END}\n\n"));
            last = end;
        }
        out.push_str(&body[last..]);
        out
    }

    /// Put `<span lang="…">` (and `xml:lang` for XHTML) in place of the
    /// markers of a rendered page, and the interlinear tables in place of
    /// their markers (dropping the `<p>` a converter wrapped them in).
    pub fn restore(&self, html: &str, xhtml: bool) -> String {
        let html = self.restore_blocks(html, xhtml);
        if !html.contains(H_OPEN) {
            return html;
        }
        let mut out = String::with_capacity(html.len() + 64);
        let mut rest = html.as_str();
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
            let (tag, name, title) = idx.and_then(|n| self.tags.get(n)).cloned().unwrap_or_default();
            let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
            let xml = if xhtml { format!(" xml:lang=\"{}\"", esc(&tag)) } else { String::new() };
            let title = title.map(|t| format!(" title=\"{}\"", esc(&t))).unwrap_or_default();
            out.push_str(&format!(
                "<span lang=\"{}\"{xml} class=\"conlang\" data-language=\"{}\"{title}>",
                esc(&tag),
                esc(&name)
            ));
        }
        out
    }

    /// One scan of the page (audit 3.27 P4: three whole-page `replace`s per
    /// block of the book, per page, grew with the book squared). A marker is
    /// replaced only where it stands — a table already put in is never
    /// rescanned (C22) — and a `<p>` that holds nothing but the marker gives
    /// way to the table.
    fn restore_blocks(&self, html: &str, xhtml: bool) -> String {
        if !html.contains(H_BLOCK) {
            return html.to_string();
        }
        let mut out = String::with_capacity(html.len() + 256);
        let mut rest = html;
        while let Some(i) = rest.find(H_BLOCK) {
            let after = &rest[i + H_BLOCK.len_utf8()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            let table = after[digits.len()..]
                .strip_prefix(H_BLOCK_END)
                .and_then(|_| digits.parse::<usize>().ok())
                .and_then(|n| self.blocks.get(n))
                .map(|(_, plain, x)| if xhtml { x.as_str() } else { plain.as_str() });
            let Some(table) = table else {
                // Not one of ours: keep the character and go on.
                out.push_str(&rest[..i + H_BLOCK.len_utf8()]);
                rest = after;
                continue;
            };
            let end = i + H_BLOCK.len_utf8() + digits.len() + H_BLOCK_END.len_utf8();
            let mut head = &rest[..i];
            let mut tail = &rest[end..];
            if let Some(h) = head.strip_suffix("<p>") {
                if let Some(t) = tail.strip_prefix("</p>").or_else(|| tail.strip_prefix("\n</p>")) {
                    head = h;
                    tail = t;
                }
            }
            out.push_str(head);
            out.push_str(table);
            rest = tail;
        }
        out.push_str(rest);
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
                LangInfo { name: "Kel".into(), iso: String::new(), font: Some(font), book: None },
                LangInfo { name: "Quenya".into(), iso: "qya".into(), font: None, book: None },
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
        assert_eq!(LangInfo { name: "Old Kel 2".into(), iso: "not a tag!".into(), font: None, book: None }.bcp47(), "x-oldkel2");
    }

    #[test]
    fn typst_expansion_carries_the_font_and_turns_hyphenation_off() {
        let t = table();
        let out = expand_for_typst(BODY, &t);
        assert!(out.contains("#text(font: (\"Kel Script\",), fallback: true, hyphenate: false)[katan *sino*]"), "{out}");
        assert!(out.contains("#text(lang: \"qya\", hyphenate: false)[nai]"), "{out}");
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

    #[test]
    fn a_real_iso_code_reaches_typst_and_a_private_one_does_not() {
        let mut t = table();
        t.langs.push(LangInfo { name: "Sindarin".into(), iso: "sjn-GB".into(), font: None, book: None });
        let out = expand_for_typst("#lang(\"qya\")[nai] #lang(\"Sindarin\")[mae] #lang(\"kel\")[ka]", &t);
        assert!(out.contains("#text(lang: \"qya\", hyphenate: false)[nai]"), "{out}");
        assert!(out.contains("#text(lang: \"sjn\", region: \"GB\", hyphenate: false)[mae]"), "{out}");
        assert!(out.contains("fallback: true, hyphenate: false)[ka]"), "private-use: no lang: {out}");
        assert!(!out.contains("x-kel"), "{out}");
    }

    #[test]
    fn the_manuscript_reads_a_span_as_italic_or_plain_text() {
        let body = "He said #lang(\"kel\")[katan _sino_] and #lang(\"kel\")[ nai ] went.";
        assert_eq!(for_manuscript(body, ManuscriptStyle::Italic), "He said _katan sino_ and  _nai_  went.");
        assert_eq!(for_manuscript(body, ManuscriptStyle::Plain), "He said katan _sino_ and  nai  went.");
        assert_eq!(for_manuscript("#lang(\"a\")[x #lang(\"b\")[y] z]", ManuscriptStyle::Italic), "_x y z_");
        assert_eq!(ManuscriptStyle::from_config("PLAIN"), ManuscriptStyle::Plain);
        assert_eq!(ManuscriptStyle::from_config(""), ManuscriptStyle::Italic);
        assert_eq!(for_manuscript("no spans", ManuscriptStyle::Italic), "no spans");
    }

    #[test]
    fn built_fonts_are_found_per_language_and_declared_in_css() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let t = table();
        let kel = t.resolve("kel").unwrap();
        assert!(font_for(root, kel).is_none(), "nothing built yet");
        std::fs::create_dir_all(root.join("exports/kel/fonts")).unwrap();
        std::fs::write(root.join("exports/kel/fonts/kel-script.ttf"), b"ttf").unwrap();
        std::fs::create_dir_all(root.join("exports/other")).unwrap();
        let f = font_for(root, kel).expect("found by family slug");
        assert_eq!(f.family, "Kel Script");
        assert_eq!(f.file_name(), "kel-script.ttf");
        assert_eq!(f.media_type(), "font/ttf");
        // A language without glyphs ships nothing.
        assert!(font_for(root, t.resolve("qya").unwrap()).is_none());
        assert_eq!(font_dirs(root), vec![root.join("exports/kel/fonts")]);
        let used: std::collections::BTreeSet<String> = ["Kel".to_string(), "Quenya".into(), "Nope".into()].into();
        let fonts = fonts_for(root, &t, &used);
        assert_eq!(fonts.len(), 1);
        let css = font_css(&fonts, "fonts");
        assert!(css.contains("@font-face { font-family: \"Kel Script\"; src: url(\"fonts/kel-script.ttf\") format(\"truetype\"); }"), "{css}");
        assert!(css.contains("span.conlang[data-language=\"Kel\"] { font-family: \"Kel Script\", serif; }"), "{css}");
        // The only font in a language's own folder is found under another name.
        std::fs::remove_file(root.join("exports/kel/fonts/kel-script.ttf")).unwrap();
        std::fs::write(root.join("exports/kel/fonts/kelfont.otf"), b"otf").unwrap();
        assert_eq!(font_for(root, kel).map(|f| f.file_name()), Some("kelfont.otf".into()));
    }

    #[test]
    fn html_spans_report_the_languages_they_used() {
        let t = table();
        let mut h = HtmlSpans::default();
        h.stash(BODY, &t);
        assert_eq!(h.languages().into_iter().collect::<Vec<_>>(), vec!["Kel".to_string(), "Quenya".into()]);
    }
}
