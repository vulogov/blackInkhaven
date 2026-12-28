//! 1.2.19+ X.1 — `inkhaven manuscript` subcommand.
//!
//! Exports a user book to a submission-ready
//! Shunn-standard-manuscript-format typst document.  The
//! finishing-line companion to the reader-facing ePub +
//! audiobook exports.
//!
//! ```bash
//! $ inkhaven manuscript --book-name "My Novel" \
//!     --author "Jane Author" \
//!     --contact "Jane Author\n12 Wharf Lane\njane@example.com" \
//!     --output my-novel-submission.typ
//! ```
//!
//! Compile to PDF with `typst compile <out>.typ` (the
//! document is self-contained — no project imports).

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::manuscript::{
    build_typst, ManuscriptChapter, ManuscriptMeta,
};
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
    contact: Option<&str>,
) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let store = Store::open(layout.clone(), &cfg)
        .map_err(|e| Error::Store(e.to_string()))?;
    let h = Hierarchy::load(&store).map_err(|e| Error::Store(e.to_string()))?;
    let book = crate::cli::resolve_user_book(&h, book_name, "manuscript")
        .map_err(Error::Store)?
        .clone();

    let (meta, chapters) =
        build_model(&layout, &cfg, &h, &book, title, author, contact)?;
    let typst = build_typst(&meta, &chapters);

    let dest = output.map(PathBuf::from).unwrap_or_else(|| {
        layout.root.join(format!("{}-manuscript.typ", book.slug))
    });
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(Error::Io)?;
    }
    crate::io_atomic::write(&dest, typst.as_bytes()).map_err(Error::Io)?;

    println!(
        "Manuscript: {} ({} chapters · {} words, ~{} rounded)\n\
         compile to PDF with: typst compile {}",
        dest.display(),
        chapters.len(),
        meta.word_count,
        crate::manuscript::round_word_count(meta.word_count),
        dest.display(),
    );
    Ok(())
}

/// Build the `(ManuscriptMeta, chapters)` model for a user book — shared by
/// `inkhaven manuscript` (typst), `inkhaven docx`, and the `docx`
/// book-take, so all three agree on chapters / word count / title-page
/// fields.  Errors if the book has no exportable chapters.
pub(crate) fn build_model(
    layout: &ProjectLayout,
    cfg: &Config,
    h: &Hierarchy,
    book: &Node,
    title: Option<&str>,
    author: Option<&str>,
    contact: Option<&str>,
) -> Result<(ManuscriptMeta, Vec<ManuscriptChapter>)> {
    let chapters = collect_chapters(layout, h, cfg, book)?;
    if chapters.is_empty() {
        return Err(Error::Store(format!(
            "manuscript: `{}` has no chapters to export",
            book.title,
        )));
    }
    // Word count across the prose (scene-break markers excluded).
    let word_count: usize = chapters
        .iter()
        .flat_map(|c| &c.paragraphs)
        .filter(|p| !crate::manuscript::is_scene_break(p))
        .map(|p| crate::progress::count_words(p).max(0) as usize)
        .sum();
    let author_name = author
        .map(str::to_string)
        .or_else(|| cfg.editor.comment_author.clone())
        .unwrap_or_else(|| "Author Name".to_string());
    let surname = author_name
        .split_whitespace()
        .last()
        .unwrap_or("Author")
        .to_string();
    let book_title = title
        .map(str::to_string)
        .unwrap_or_else(|| crate::cli::epub::clean_title(&book.title));
    let meta = ManuscriptMeta {
        title: book_title,
        contact: contact
            .map(|c| c.replace("\\n", "\n"))
            .unwrap_or_else(|| author_name.clone()),
        byline: author_name,
        surname,
        word_count,
    };
    Ok((meta, chapters))
}

pub(crate) fn collect_chapters(
    layout: &ProjectLayout,
    h: &Hierarchy,
    cfg: &Config,
    book: &Node,
) -> Result<Vec<ManuscriptChapter>> {
    // 3.22 — STRUCT-1 `jinja` paragraphs render as the assembler renders them;
    // every other paragraph is its raw source, as `book_walk` reads it.
    let renderer = crate::assemble::ExportRenderer::new(layout, h);
    let conlang = crate::conlang::span::ManuscriptStyle::from_config(&cfg.manuscript.conlang);
    let mut out = Vec::new();
    for chapter in h.children_of(Some(book.id)) {
        if chapter.kind != NodeKind::Chapter || crate::cli::book_walk::is_timeline_chapter(chapter) {
            continue;
        }
        let mut paragraphs: Vec<String> = Vec::new();
        for id in h.collect_subtree(chapter.id) {
            let Some(p) = h.get(id) else { continue };
            if p.kind != NodeKind::Paragraph || p.event.is_some() {
                continue;
            }
            // An unreadable file is skipped (as `book_walk` does); a template
            // that fails to render is an export error, as in the assembler.
            let text = match renderer.render_file(layout, h, cfg, p) {
                Ok(Some(t)) => t,
                Ok(None) | Err(Error::Io(_)) => continue,
                Err(e) => return Err(e),
            };
            let plain = crate::manuscript::flatten_prose_with(&text, conlang);
            if !plain.trim().is_empty() {
                paragraphs.push(plain.trim().to_string());
            }
        }
        if !paragraphs.is_empty() {
            out.push(ManuscriptChapter {
                title: crate::cli::epub::clean_title(&chapter.title),
                paragraphs,
            });
        }
    }
    Ok(out)
}

