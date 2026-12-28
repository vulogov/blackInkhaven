//! 1.2.18+ R.1 — `inkhaven epub` subcommand.
//!
//! Exports a user book to a standards-compliant EPUB 3
//! file.  Walks the book's chapters in display order,
//! gathers each chapter's prose (its descendant
//! paragraphs, in order), converts typst → XHTML, and
//! assembles the container via `crate::epub`.
//!
//! ```bash
//! $ inkhaven epub --book-name "My Novel" --output my-novel.epub
//! ```
//!
//! Author + title default sensibly (book title;
//! `editor.comment_author`); `--author` / `--title`
//! override.  Language is mapped from the project's
//! `language` field to an ISO code.
//!
//! 3.22 — `--paragraph-headings` keeps each paragraph's
//! leading `= title` as an `<h3>` scene heading under the
//! chapter (`<h1>`) and subchapter (`<h2>`) titles.  Off by
//! default: the reader sees flowing chapter prose.

use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::config::Config;
use crate::epub::{self, EpubChapter, EpubCover, EpubMeta};
use crate::error::{Error, Result};
use crate::project::ProjectLayout;
use crate::store::Store;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

pub fn run(
    project: &Path,
    book_name: Option<&str>,
    output: Option<&Path>,
    title: Option<&str>,
    author: Option<&str>,
    paragraph_headings: bool,
) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let store = Store::open(layout.clone(), &cfg)?;
    let h = Hierarchy::load(&store)?;
    let book = crate::cli::resolve_user_book(&h, book_name, "epub")
        .map_err(Error::Store)?
        .clone();

    let (chapters, fonts) = collect_chapters(&store, &h, &cfg, &book, paragraph_headings)?;
    if chapters.is_empty() {
        return Err(Error::Store(format!(
            "epub: `{}` has no chapters to export",
            book.title,
        )));
    }

    let cover = detect_cover(&layout.root);
    if let Some(c) = &cover {
        eprintln!("  embedding cover ({}, {} KB)", c.media_type, c.bytes.len() / 1024);
    }

    let meta = EpubMeta {
        title: title
            .map(str::to_string)
            .unwrap_or_else(|| book.title.clone()),
        author: author
            .map(str::to_string)
            .or_else(|| cfg.editor.comment_author.clone())
            .unwrap_or_else(|| "Unknown Author".to_string()),
        language: crate::ai::prompts::iso_from_long(&cfg.language).to_string(),
        identifier: format!("urn:uuid:{}", Uuid::now_v7()),
        cover,
        fonts,
    };

    let dest = output
        .map(PathBuf::from)
        .unwrap_or_else(|| layout.root.join(format!("{}.epub", book.slug)));

    eprintln!(
        "Exporting `{}` → EPUB ({} chapter{})…",
        book.title,
        chapters.len(),
        if chapters.len() == 1 { "" } else { "s" },
    );
    let report = epub::write_epub(&meta, &chapters, &dest)
        .map_err(|e| Error::Store(format!("epub write: {e:#}")))?;

    println!(
        "EPUB: {} ({} chapters · {} KB)",
        dest.display(),
        report.chapters,
        report.bytes / 1024,
    );
    Ok(())
}

/// I-3 — build a rich, multi-chapter EPUB in memory from an already-open store +
/// book (a `nav` entry per chapter, embedded images, footnote popups, cover),
/// returning the bytes. The bytes-returning sibling of [`run`] (which writes to
/// disk) — used by the Bund `ink.export.epub` word and the TUI batch exporter so
/// they no longer go through the retired single-chapter markdown→epub toy.
pub fn build_bytes(
    store: &Store,
    h: &Hierarchy,
    cfg: &Config,
    book: &Node,
    title: Option<&str>,
    author: Option<&str>,
    paragraph_headings: bool,
) -> Result<Vec<u8>> {
    let (chapters, fonts) = collect_chapters(store, h, cfg, book, paragraph_headings)?;
    if chapters.is_empty() {
        return Err(Error::Store(format!("epub: `{}` has no chapters to export", book.title)));
    }
    let meta = EpubMeta {
        title: title.map(str::to_string).unwrap_or_else(|| book.title.clone()),
        author: author
            .map(str::to_string)
            .or_else(|| cfg.editor.comment_author.clone())
            .unwrap_or_else(|| "Unknown Author".to_string()),
        language: crate::ai::prompts::iso_from_long(&cfg.language).to_string(),
        identifier: format!("urn:uuid:{}", Uuid::now_v7()),
        cover: detect_cover(store.project_root()),
        fonts,
    };
    epub::build_epub_bytes(&meta, &chapters).map_err(|e| Error::Store(format!("epub: {e:#}")))
}

/// Gather one `EpubChapter` per top-level Chapter under
/// `book`, in display order.  Each chapter's body is the
/// concatenated XHTML of its descendant paragraphs (in
/// pre-order), with subchapter titles surfaced as `<h2>` and,
/// when `paragraph_headings` is set, paragraph titles as `<h3>`.
fn collect_chapters(
    store: &Store,
    h: &Hierarchy,
    cfg: &Config,
    book: &Node,
    paragraph_headings: bool,
) -> Result<(Vec<EpubChapter>, epub::EpubFonts)> {
    // 3.22 — STRUCT-1 `jinja` paragraphs render as the assembler renders them
    // instead of shipping their template source to the reader.
    let prose = ProseCtx {
        store,
        h,
        cfg,
        renderer: crate::assemble::ExportRenderer::new(store.layout(), h),
        langs: crate::conlang::span::LangTable::load(store, h),
        used_langs: Default::default(),
        glosser: std::cell::RefCell::new(crate::conlang::span_notes::Glosser::for_store(cfg, store, h)),
        plan: citation_plan(store, h, cfg, book),
        linker: std::cell::RefCell::new({
            let entries = crate::export::bundle::collect_bib_entries(store.layout(), h);
            let (l, notes) = crate::export::html::cites::CiteLinker::for_project(entries, cfg, store.project_root());
            for n in notes {
                eprintln!("{n}");
            }
            l
        }),
    };
    let mut chapters = Vec::new();
    for chapter in h.children_of(Some(book.id)) {
        if chapter.kind != NodeKind::Chapter || crate::cli::book_walk::is_timeline_chapter(chapter) {
            continue;
        }
        let mut body = String::new();
        let mut images = Vec::new();
        prose.glosser.borrow_mut().reset();
        append_branch_prose(&prose, chapter, &mut body, &mut images, false, paragraph_headings)?;
        // A3 — promote all footnote placeholders in one pass so ids are unique
        // across the whole chapter and the notes collect into a single section.
        let body = epub::finalize_footnotes(&body);
        chapters.push(EpubChapter {
            title: clean_title(&chapter.title),
            body_xhtml: body,
            images,
        });
    }
    // 3.27 RS-K — the cites become citations linked to a closing
    // Bibliography chapter, once every chapter is assembled (a numeric style
    // numbers by the cited set).
    let mut linker = prose.linker.into_inner();
    let bibliography = linker.bibliography_body();
    if bibliography.is_some() {
        linker.set_target(&epub::chapter_filename(chapters.len()));
    }
    // Always restore: with no Bibliography chapter the placeholders would
    // otherwise stay in the XHTML (audit 3.27 C11).
    for ch in chapters.iter_mut() {
        ch.body_xhtml = linker.restore(&ch.body_xhtml);
    }
    if let Some(body) = bibliography {
        chapters.push(EpubChapter {
            title: crate::export::html::labels::Labels::for_language(&cfg.language).bibliography.to_string(),
            body_xhtml: body,
            images: Vec::new(),
        });
    }
    // 3.27 RS-I — the Language appendix (`export.conlang.appendix`) as the
    // last chapter; a language with a script ships its font.
    let apps = crate::conlang::appendix::for_store(cfg, store, h, Some(book.id));
    if !apps.is_empty() {
        let title = crate::export::html::labels::Labels::for_language(&cfg.language).language.to_string();
        let body = format!("<h1>{}</h1>\n{}", epub::escape_xml(&title), crate::conlang::appendix::render_html(&apps, true, false));
        prose.used_langs.borrow_mut().extend(apps.iter().filter(|a| a.rows.iter().any(|r| r.script.is_some())).map(|a| a.info.name.clone()));
        chapters.push(EpubChapter { title, body_xhtml: body, images: Vec::new() });
    }
    let fonts = epub_fonts(store.project_root(), &prose.langs, &prose.used_langs.borrow());
    Ok((chapters, fonts))
}

/// 3.27 RS-K — the ANSWER-B citation plan for the EPUB (`export.citations`,
/// `export.strict_citations`). A plan that fails to build exports without
/// citations, with a note.
fn citation_plan(store: &Store, h: &Hierarchy, cfg: &Config, book: &Node) -> crate::export::citations::CitationPlan {
    match crate::export::citations::CitationPlan::from_config(store, store.layout(), h, cfg, Some(book.id)) {
        Ok(p) => {
            if p.is_on() {
                eprintln!("{}", p.summary());
            }
            p
        }
        Err(e) => {
            eprintln!("note: citations not added to the EPUB: {e:#}");
            crate::export::citations::CitationPlan::off()
        }
    }
}

/// 3.27 RS-G — the script fonts of the languages the prose used, packaged
/// under `OEBPS/fonts/`. A font that cannot be read is skipped with a note.
fn epub_fonts(
    root: &Path,
    langs: &crate::conlang::span::LangTable,
    used: &std::collections::BTreeSet<String>,
) -> epub::EpubFonts {
    let found = crate::conlang::span::fonts_for(root, langs, used);
    let mut files = Vec::new();
    let mut shipped = Vec::new();
    let mut written: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (i, f) in found.into_iter().enumerate() {
        // Two languages sharing one font file ship it once.
        if !written.insert(f.file_name()) {
            shipped.push(f);
            continue;
        }
        match std::fs::read(&f.path) {
            Ok(bytes) => {
                files.push(epub::EpubFont {
                    id: format!("font{:02}", i + 1),
                    href: format!("fonts/{}", f.file_name()),
                    media_type: f.media_type().to_string(),
                    bytes,
                });
                shipped.push(f);
            }
            Err(e) => eprintln!("  font {} not packaged: {e}", f.path.display()),
        }
    }
    let css = crate::conlang::span::font_css(&shipped, "fonts");
    epub::EpubFonts { files, css }
}

/// Walk a chapter/subchapter's children in display
/// order, appending paragraph prose + subheadings to
/// `body`.  `is_sub` adds the subchapter's own title as
/// an `<h2>` before recursing.
///
/// 1.2.22 D.3.b — kept separate from
/// `cli::audiobook::append_branch_prose` (xhtml + `<h2>` vs
/// plain text); see the rationale there.
/// What the chapter walk needs to turn a stored paragraph into prose.
struct ProseCtx<'a> {
    store: &'a Store,
    h: &'a Hierarchy,
    cfg: &'a Config,
    renderer: crate::assemble::ExportRenderer,
    /// 3.26 LP-D — the languages `#lang` spans resolve against.
    langs: crate::conlang::span::LangTable,
    /// 3.27 RS-G — the languages the spans used (their fonts ship).
    used_langs: std::cell::RefCell<std::collections::BTreeSet<String>>,
    /// 3.27 RS-K — cited facts that ride along (`export.citations`).
    plan: crate::export::citations::CitationPlan,
    /// 3.27 RS-K — `@key` → citation, linked to the Bibliography chapter.
    linker: std::cell::RefCell<crate::export::html::cites::CiteLinker>,
    /// 3.27 RS-H — first-use notes (the EPUB's popup footnotes), reset per
    /// chapter.
    glosser: std::cell::RefCell<crate::conlang::span_notes::Glosser<'a>>,
}

impl ProseCtx<'_> {
    /// The paragraph's source as the reader should see it: stored content,
    /// with a `jinja` template rendered to Typst.
    fn paragraph_source(&self, node: &Node) -> Result<String> {
        let raw = read_paragraph(self.store, node)?;
        self.renderer.render(self.store.layout(), self.h, self.cfg, node, &raw)
    }

    /// 3.27 RS-K — attach the paragraph's cited facts (footnotes and endnotes
    /// both become the EPUB's popup footnotes; `keys` adds `@key`s) and stash
    /// its cites. Code and math paragraphs are left as written.
    fn cite(&self, node: &Node, body: &str) -> String {
        use crate::export::citations::{annotate_typst, note_chapter_of, CitationMode, Endnotes};
        if node.tags.iter().any(|t| t == "para:code" || t == "para:math") {
            return body.to_string();
        }
        let notes = self.plan.notes_for(node.id);
        let body = if self.plan.is_on() && !notes.is_empty() {
            let mode = match self.plan.mode {
                CitationMode::Endnotes => CitationMode::Footnotes,
                m => m,
            };
            annotate_typst(body, notes, mode, &note_chapter_of(self.h, node), &mut Endnotes::default())
        } else {
            body.to_string()
        };
        self.linker.borrow_mut().stash(&body)
    }
}

fn append_branch_prose(
    ctx: &ProseCtx<'_>,
    branch: &Node,
    body: &mut String,
    images: &mut Vec<epub::EpubImage>,
    is_sub: bool,
    paragraph_headings: bool,
) -> Result<()> {
    let (store, h) = (ctx.store, ctx.h);
    if is_sub {
        body.push_str(&format!(
            "<h2>{}</h2>\n",
            epub::escape_xml(&clean_title(&branch.title)),
        ));
    }
    for child in h.children_of(Some(branch.id)) {
        match child.kind {
            // 3.22 — a stray timeline event outside the Timeline chapter is
            // still metadata, not prose.
            NodeKind::Paragraph if child.event.is_some() => {}
            NodeKind::Paragraph => {
                let raw = ctx.paragraph_source(child)?;
                if paragraph_headings {
                    body.push_str(&paragraph_heading_xhtml(&raw, &child.title));
                }
                // A3 — footnotes are finalized once per chapter (see
                // collect_chapters), so ids stay unique across paragraphs.
                // 3.26 LP-D — `#lang` spans carry `lang` / `xml:lang`.
                let cited = ctx.cite(child, &raw);
                let mut spans = crate::conlang::span::HtmlSpans::default();
                let stashed = spans.stash_with(&cited, &ctx.langs, Some(&mut ctx.glosser.borrow_mut()));
                let xhtml = spans.restore(&epub::typst_to_xhtml_pending(&stashed), true);
                ctx.used_langs.borrow_mut().extend(spans.languages());
                body.push_str(&xhtml);
            }
            NodeKind::Subchapter => {
                append_branch_prose(ctx, child, body, images, true, paragraph_headings)?;
            }
            // Inline figure (R-images) — embed the bytes as
            // a `<figure>`. Mirrors the R.1.b cover path,
            // but per-node and collected into the manifest.
            NodeKind::Image => {
                append_image(store, child, body, images)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Embed one `NodeKind::Image` as an EPUB inline figure:
/// read its bytes from bdslib, register an `EpubImage`
/// resource keyed by the node id (unique → no cross-chapter
/// filename collisions), and append a `<figure>` referencing
/// it. A missing-bytes image logs a warning and is skipped
/// rather than failing the whole export (matches the
/// best-effort cover behaviour).
fn append_image(
    store: &Store,
    node: &Node,
    body: &mut String,
    images: &mut Vec<epub::EpubImage>,
) -> Result<()> {
    let bytes = match store.image_bytes(node.id)? {
        Some(b) => b,
        None => {
            eprintln!(
                "epub: image `{}` has no bytes in bdslib — skipping",
                node.title
            );
            return Ok(());
        }
    };
    let ext = node.image_ext.as_deref().unwrap_or("png");
    let href = format!("img-{}.{}", node.id, ext);
    let alt = node
        .image_alt
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&node.title);
    body.push_str(&format!(
        "<figure><img src=\"{href}\" alt=\"{alt}\"/>",
        href = epub::escape_xml(&href),
        alt = epub::escape_xml(alt),
    ));
    if let Some(cap) = node.image_caption.as_deref().filter(|s| !s.trim().is_empty()) {
        body.push_str(&format!(
            "<figcaption>{}</figcaption>",
            epub::escape_xml(cap),
        ));
    }
    body.push_str("</figure>\n");
    images.push(epub::EpubImage {
        id: format!("img-{}", node.id),
        href,
        media_type: epub::image_media_type(ext).to_string(),
        bytes,
    });
    Ok(())
}

/// 1.2.20+ R.1.b — find a cover image in the project
/// root by convention.  Checks `cover.png`, `cover.jpg`,
/// `cover.jpeg` in that order; the first that exists +
/// reads becomes the EPUB cover.  Zero-config: drop a
/// `cover.png` next to `inkhaven.hjson` and it ships.
/// A read error logs a warning and is treated as
/// "no cover" rather than failing the whole export.
fn detect_cover(root: &Path) -> Option<EpubCover> {
    for (name, ext, mt) in [
        ("cover.png", "png", "image/png"),
        ("cover.jpg", "jpg", "image/jpeg"),
        ("cover.jpeg", "jpg", "image/jpeg"),
    ] {
        let path = root.join(name);
        if !path.is_file() {
            continue;
        }
        match std::fs::read(&path) {
            Ok(bytes) if !bytes.is_empty() => {
                return Some(EpubCover {
                    bytes,
                    media_type: mt.to_string(),
                    file_ext: ext.to_string(),
                });
            }
            Ok(_) => {
                tracing::warn!(
                    target: "inkhaven::epub",
                    "cover `{}` is empty — skipping",
                    path.display(),
                );
            }
            Err(e) => {
                tracing::warn!(
                    target: "inkhaven::epub",
                    "cover `{}` unreadable ({e}) — skipping",
                    path.display(),
                );
            }
        }
    }
    None
}

fn read_paragraph(store: &Store, node: &Node) -> Result<String> {
    let bytes = store
        .get_content(node.id)
        .map_err(|e| Error::Store(format!("epub: read paragraph {}: {e}", node.id)))?
        .unwrap_or_default();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Strip a leading `NN. ` ordinal prefix from a node
/// title (gen-fixture + many real projects prefix chapter
/// titles with their order).  `Chapter 3: The Box` →
/// `The Box`; `001. Approach` → `Approach`.  Best-effort
/// + conservative — only strips recognised patterns.
/// Shared with `cli::audiobook` (R.2).
/// 3.22 `--paragraph-headings` — the `<h3>` a paragraph
/// contributes above its prose: the body's own leading `= …`
/// title when it has one, else the node title (both through
/// `clean_title`, so `001. Approach` reads `Approach`). The
/// body conversion still strips the heading line, so the title
/// is never emitted twice.
pub(crate) fn paragraph_heading_xhtml(raw_body: &str, node_title: &str) -> String {
    let title = crate::typst_prose::leading_heading(raw_body).unwrap_or(node_title);
    let title = clean_title(title);
    if title.is_empty() {
        return String::new();
    }
    format!("<h3>{}</h3>\n", epub::escape_xml(&title))
}

pub(crate) fn clean_title(title: &str) -> String {
    let t = title.trim();
    // `Chapter N: Rest` → `Rest`.
    if let Some(idx) = t.find(": ") {
        let head = &t[..idx];
        if head
            .to_ascii_lowercase()
            .starts_with("chapter")
        {
            return t[idx + 2..].trim().to_string();
        }
    }
    // `NNN. Rest` → `Rest`.
    if let Some(idx) = t.find(". ") {
        let head = &t[..idx];
        if !head.is_empty() && head.chars().all(|c| c.is_ascii_digit()) {
            return t[idx + 2..].trim().to_string();
        }
    }
    t.to_string()
}

/// Resolve the user book to export.  Mirrors
/// `cli::build::resolve_user_book`.
#[cfg(test)]
mod tests {
    use super::*;

    // ── paragraph_heading_xhtml (3.22 --paragraph-headings) ──

    #[test]
    fn paragraph_heading_prefers_the_body_title() {
        let got = paragraph_heading_xhtml("= 001. Approach\n\nProse.\n", "Stale Node Title");
        assert_eq!(got, "<h3>Approach</h3>\n");
    }

    #[test]
    fn paragraph_heading_falls_back_to_the_node_title_and_escapes() {
        let got = paragraph_heading_xhtml("Prose without a heading.\n", "Fish & Chips");
        assert_eq!(got, "<h3>Fish &amp; Chips</h3>\n");
        assert_eq!(paragraph_heading_xhtml("Prose.\n", "   "), "");
    }

    #[test]
    fn clean_title_strips_chapter_prefix() {
        assert_eq!(clean_title("Chapter 3: The Lacquered Box"), "The Lacquered Box");
        assert_eq!(clean_title("Chapter 12: Crossing"), "Crossing");
    }

    #[test]
    fn clean_title_strips_numeric_prefix() {
        assert_eq!(clean_title("001. Approach"), "Approach");
        assert_eq!(clean_title("42. Reverie"), "Reverie");
    }

    #[test]
    fn clean_title_leaves_plain_titles() {
        assert_eq!(clean_title("The Wharf"), "The Wharf");
        // A colon that isn't a chapter prefix stays.
        assert_eq!(clean_title("A Tale: Continued"), "A Tale: Continued");
    }

    #[test]
    fn clean_title_trims_whitespace() {
        assert_eq!(clean_title("  Padded  "), "Padded");
    }

    // ── detect_cover (R.1.b) ──────────────────────────

    #[test]
    fn detect_cover_none_when_absent() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(detect_cover(tmp.path()).is_none());
    }

    #[test]
    fn detect_cover_finds_png() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("cover.png"), b"\x89PNG fake").unwrap();
        let cover = detect_cover(tmp.path()).expect("cover detected");
        assert_eq!(cover.media_type, "image/png");
        assert_eq!(cover.file_ext, "png");
        assert_eq!(cover.bytes, b"\x89PNG fake");
    }

    #[test]
    fn detect_cover_prefers_png_over_jpg() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("cover.png"), b"png").unwrap();
        std::fs::write(tmp.path().join("cover.jpg"), b"jpg").unwrap();
        assert_eq!(detect_cover(tmp.path()).unwrap().media_type, "image/png");
    }

    #[test]
    fn detect_cover_jpeg_maps_to_jpeg_mime() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("cover.jpeg"), b"jpegbytes").unwrap();
        let cover = detect_cover(tmp.path()).unwrap();
        assert_eq!(cover.media_type, "image/jpeg");
        assert_eq!(cover.file_ext, "jpg");
    }

    #[test]
    fn detect_cover_skips_empty_file() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("cover.png"), b"").unwrap();
        assert!(detect_cover(tmp.path()).is_none());
    }
}
