//! Multi-format book export.
//!
//! Phase 1 of the "more than PDF" track. Three pure-Rust converters
//! consume the same `combined` Typst source the existing
//! `cli::export::typst` path already builds:
//!
//! * `markdown` — typst-source → markdown converter
//!   ([`markdown::typst_to_markdown`]). Handles the subset inkhaven
//!   itself emits: `= Heading` levels, italics / bold, lists,
//!   `#image()`, `#raw(…)`, citations. Unknown Typst macros land
//!   verbatim inside fenced ``` ```typst ``` blocks so nothing
//!   silently disappears.
//! * `tex` — typst → LaTeX via the `tylax` crate
//!   ([`tex::typst_to_tex`]). Errors propagate as
//!   `anyhow::Error` so the CLI surfaces them at the call site.
//! * `epub` — all EPUB export (CLI, the Bund `ink.export.epub` word, and the
//!   TUI batch "extra formats" builder) goes through the rich, multi-chapter
//!   [`crate::cli::epub`] builder (`crate::epub`), which reads the book from the
//!   store and embeds images + footnote popups + a cover. The old single-chapter
//!   markdown→epub converter was retired in I-3 (`build_bytes` returns the same
//!   in-memory bytes the Bund/TUI callers need).
//!
//! Everything in this module is **deterministic** given the same
//! project state — used both from `inkhaven export <fmt>` and from
//! the TUI's "Ctrl+B O extra formats" + "Ctrl+V" handlers, so the
//! same source-of-truth produces every artefact regardless of how
//! the user triggered it.

pub mod bundle;
pub mod citations;
pub mod csl;
pub mod docx;
pub mod html;
pub mod markdown;
#[cfg(test)]
mod probe;
pub mod tex;

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

/// Concatenate every paragraph's `.typ` file under `root_id` (or
/// the entire hierarchy if `root_id` is `None`) in DFS preorder.
/// Identical assembly rule the legacy `cli::export::typst` path
/// uses — moved here so every exporter starts from one canonical
/// source string.
///
/// Branch nodes don't emit anything themselves: paragraphs carry
/// their headings via the `= Title` template `inkhaven add
/// paragraph` writes. The user controls document structure by
/// ordering paragraphs.
///
/// 3.24 — the TUI paths moved to [`assemble_typst_source_cited`] so
/// `export.citations` applies there; this stays as the plain entry point.
#[cfg_attr(not(test), allow(dead_code))]
pub fn assemble_typst_source(
    layout: &ProjectLayout,
    hierarchy: &Hierarchy,
    root_id: Option<uuid::Uuid>,
) -> Result<String> {
    assemble_typst_source_filtered(layout, hierarchy, root_id, None, None)
}

/// Same as [`assemble_typst_source`], but only emits paragraphs
/// whose status sits **at or above** `status_floor_idx` on the
/// canonical ladder `none → napkin → first → second → third →
/// final → ready` (0..=6). None means "no floor — include every
/// paragraph". A paragraph with no status set is treated as
/// index 0 (`none`); a `--status=napkin` floor still includes
/// them since 0 ≥ 0 is false → they're filtered out. Use
/// `--status=none` (or omit the flag) to include everything.
///
/// `tag_filter` (1.2.6+) is an additional predicate: when set,
/// only paragraphs carrying that tag (case-insensitive match)
/// are emitted. Combines with the status floor — both must
/// pass.
pub fn assemble_typst_source_filtered(
    layout: &ProjectLayout,
    hierarchy: &Hierarchy,
    root_id: Option<uuid::Uuid>,
    status_floor_idx: Option<usize>,
    tag_filter: Option<&str>,
) -> Result<String> {
    assemble_typst_source_profiled(layout, hierarchy, root_id, status_floor_idx, tag_filter, &[])
}

/// TDOC-3 — [`assemble_typst_source_filtered`] plus *single-sourcing*:
/// * **Profiles** — `profiles` is a list of `(dimension, value)` from `export
///   --profile`. A paragraph tagged `profile:<dim>:<v>` is emitted only when a
///   requested `(dim, value)` matches; a paragraph with no `profile:<dim>:*` tag
///   for a requested dimension is unconditional (always emitted). Dimensions not
///   requested are ignored (all their variants pass) — the DITA convention.
/// * **Variables** — `{{key}}` in a body is replaced by `docs.variables.key` from
///   config, in every export.
pub fn assemble_typst_source_profiled(
    layout: &ProjectLayout,
    hierarchy: &Hierarchy,
    root_id: Option<uuid::Uuid>,
    status_floor_idx: Option<usize>,
    tag_filter: Option<&str>,
    profiles: &[(String, String)],
) -> Result<String> {
    assemble_typst_source_cited(layout, hierarchy, root_id, status_floor_idx, tag_filter, profiles, &citations::CitationPlan::off())
}

/// 3.24 RESRCH-ANSWER-B — [`assemble_typst_source_profiled`] plus the cited
/// facts: each emitted paragraph gets its [`citations::CitationPlan`] notes
/// attached (footnotes, endnote markers or bare `@key`s), and in `endnotes`
/// mode a trailing `= Notes` section numbered per chapter closes the source.
/// `CitationPlan::off()` reproduces the un-cited output byte for byte.
#[allow(clippy::too_many_arguments)]
pub fn assemble_typst_source_cited(
    layout: &ProjectLayout,
    hierarchy: &Hierarchy,
    root_id: Option<uuid::Uuid>,
    status_floor_idx: Option<usize>,
    tag_filter: Option<&str>,
    profiles: &[(String, String)],
    citations: &citations::CitationPlan,
) -> Result<String> {
    // TDOC-3 variables — loaded once; applied to every emitted body. The same
    // config drives STRUCT-1 jinja rendering below.
    let cfg = crate::config::Config::load_layered(&layout.config_path()).unwrap_or_default();
    let mut endnotes = citations::Endnotes::default();
    let variables = &cfg.docs.variables;
    // 3.22 — `jinja` paragraphs render as the assembler renders them instead
    // of shipping their template source.
    let renderer = crate::assemble::ExportRenderer::new(layout, hierarchy);
    let tag_filter_norm =
        tag_filter.map(|t| t.trim().to_ascii_lowercase());
    let mut out = String::new();
    let candidates: Vec<&Node> = if let Some(root_id) = root_id {
        // Subtree mode — only the descendants of `root_id`, plus
        // the root itself if it carries content. `collect_subtree`
        // is DFS preorder, which matches our overall walk order.
        hierarchy
            .collect_subtree(root_id)
            .into_iter()
            .filter_map(|id| hierarchy.get(id))
            .collect()
    } else {
        hierarchy.flatten().into_iter().map(|(n, _)| n).collect()
    };

    // 1.2.6+: identify the Timeline chapter so its paragraphs
    // never land in the exported prose. The chapter carries the
    // `book_timeline` system_tag; we also belt-and-brace by
    // filtering individual event paragraphs (those with
    // `node.event.is_some()`) in case a stray event lives
    // elsewhere.
    let timeline_chapter_ids: std::collections::HashSet<uuid::Uuid> = hierarchy
        .iter()
        .filter(|n| {
            n.kind == NodeKind::Chapter
                && n.system_tag.as_deref()
                    == Some(crate::store::SYSTEM_TAG_BOOK_TIMELINE)
        })
        .map(|n| n.id)
        .collect();

    for node in candidates {
        if node.kind != NodeKind::Paragraph {
            continue;
        }
        // 3.22 — whole-project mode (no user book to scope to) used to walk
        // every book, so Help, the Typst skeleton, Snippets and the
        // companions' books came out as "the manuscript". System books are
        // never manuscript prose.
        if root_id.is_none()
            && hierarchy
                .ancestors(node)
                .iter()
                .any(|a| a.kind == NodeKind::Book && a.system_tag.is_some())
        {
            continue;
        }
        // 1.2.6+: skip event paragraphs AND any paragraph whose
        // parent is the Timeline chapter — timeline data is
        // metadata about the manuscript, not manuscript prose.
        if node.event.is_some() {
            continue;
        }
        if let Some(parent_id) = node.parent_id {
            if timeline_chapter_ids.contains(&parent_id) {
                continue;
            }
        }
        if let Some(floor) = status_floor_idx {
            let idx = status_ladder_index(node.status.as_deref());
            if idx < floor {
                continue;
            }
        }
        if let Some(needle) = tag_filter_norm.as_deref() {
            let has = node
                .tags
                .iter()
                .any(|t| t.to_ascii_lowercase() == needle);
            if !has {
                continue;
            }
        }
        // TDOC-3 — conditional (profiled) content.
        if !profile_matches(&node.tags, profiles) {
            continue;
        }
        let Some(mut body) = renderer.render_file(layout, hierarchy, &cfg, node)? else {
            continue;
        };
        // TDOC-3 — resolve single-sourcing variables.
        if !variables.is_empty() {
            for (k, v) in variables {
                body = body.replace(&format!("{{{{{k}}}}}"), v);
            }
        }
        // ANSWER-B — the paragraph's cited facts ride along.
        if citations.is_on() {
            let notes = citations.notes_for(node.id);
            if !notes.is_empty() {
                let chapter = citations::note_chapter_of(hierarchy, node);
                body = citations::annotate_typst(&body, notes, citations.mode, &chapter, &mut endnotes);
            }
        }
        if !out.is_empty() && !out.ends_with("\n\n") {
            if out.ends_with('\n') {
                out.push('\n');
            } else {
                out.push_str("\n\n");
            }
        }
        out.push_str(&body);
        if !body.ends_with('\n') {
            out.push('\n');
        }
    }
    if citations.mode == citations::CitationMode::Endnotes && !endnotes.is_empty() {
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(&endnotes.render_typst(&citations.notes_heading));
    }
    Ok(out)
}

/// TDOC-3 — whether a node passes the requested profiles. For each requested
/// `(dimension, value)`: if the node carries any `profile:<dimension>:*` tag, at
/// least one must equal `value`; a node with no tag for that dimension is
/// unconditional. Dimensions not requested never exclude.
fn profile_matches(tags: &[String], profiles: &[(String, String)]) -> bool {
    for (dim, want) in profiles {
        let prefix = format!("profile:{}:", dim.to_ascii_lowercase());
        let vals: Vec<String> = tags
            .iter()
            .filter_map(|t| t.to_ascii_lowercase().strip_prefix(&prefix).map(str::to_string))
            .collect();
        if vals.is_empty() {
            continue; // unconditional for this dimension
        }
        if !vals.iter().any(|v| v == &want.to_ascii_lowercase()) {
            return false; // tagged for this dimension, but not the requested value
        }
    }
    true
}

/// Map a paragraph's `status` field to its ladder index. Unknown
/// values + None both collapse to 0 (`none`).
pub(crate) fn status_ladder_index(s: Option<&str>) -> usize {
    let Some(s) = s else { return 0 };
    match s.trim().to_ascii_lowercase().as_str() {
        "none" | "" => 0,
        "napkin" => 1,
        "first" => 2,
        "second" => 3,
        "third" => 4,
        "final" => 5,
        "ready" => 6,
        _ => 0,
    }
}

/// Format-tagged output bundle. The CLI writes whichever
/// variant matches the requested `--format`; the TUI's Ctrl+B O
/// extra-formats path writes all configured variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Artefact {
    Markdown(String),
    Tex(String),
    /// Pre-zipped EPUB bytes.
    Epub(Vec<u8>),
}

impl Artefact {
    /// File extension to append when the caller didn't supply
    /// one. Lowercase, dotless.
    pub fn extension(&self) -> &'static str {
        match self {
            Artefact::Markdown(_) => "md",
            Artefact::Tex(_) => "tex",
            Artefact::Epub(_) => "epub",
        }
    }

    /// Write to `path`, using the format-appropriate byte
    /// encoding (UTF-8 text for markdown/tex, raw bytes for epub).
    pub fn write_to(&self, path: &Path) -> Result<()> {
        // Atomically (temp + rename) so an interrupted export can't replace the
        // author's previous good file with a truncated one — worst for the epub,
        // where a partial binary is unopenable.
        match self {
            Artefact::Markdown(s) | Artefact::Tex(s) => {
                crate::io_atomic::write(path, s.as_bytes())?;
            }
            Artefact::Epub(bytes) => {
                crate::io_atomic::write(path, bytes)?;
            }
        }
        Ok(())
    }
}

/// Build `Artefact::Markdown` from a Typst source string.
pub fn build_markdown(combined: &str) -> Artefact {
    Artefact::Markdown(markdown::typst_to_markdown(combined))
}

/// 3.27 RS-K — the Markdown export as `export.markdown.citations` asks:
/// `pandoc` (default) is [`build_markdown`]; `rendered` formats each `@key` in
/// `sources.bibliography_style` (as Typst and the HTML site do) and closes
/// with the cited works. Notes for the user (a retired or unloadable style)
/// come back beside the artefact.
pub fn build_markdown_for(
    combined: &str,
    layout: &crate::project::ProjectLayout,
    h: &crate::store::hierarchy::Hierarchy,
    cfg: &crate::config::Config,
) -> (Artefact, Vec<String>) {
    if !cfg.export.markdown.citations.trim().eq_ignore_ascii_case("rendered") {
        return (build_markdown(combined), Vec::new());
    }
    let entries = bundle::collect_bib_entries(layout, h);
    let (mut linker, notes) = html::cites::CiteLinker::for_project(entries, cfg, &layout.root);
    let stashed = linker.stash(combined);
    let mut md = linker.restore_as(&markdown::typst_to_markdown(&stashed), csl::Out::Markdown);
    let heading = html::labels::Labels::for_language(&cfg.language).bibliography;
    if let Some(bib) = linker.bibliography_markdown(heading) {
        if !md.ends_with('\n') {
            md.push('\n');
        }
        md.push_str(&bib);
    }
    (Artefact::Markdown(md), notes)
}

/// Build `Artefact::Tex` from a Typst source string. The tylax
/// converter is best-effort: it returns whatever LaTeX it could
/// emit; unknown macros land verbatim. We don't second-guess —
/// the caller writes the bytes out and moves on.
pub fn build_tex(combined: &str, tex_cfg: &crate::config::TexExportConfig) -> Artefact {
    // 3.26 LP-D — a `#lang("…")[…]` span is its inner text in LaTeX.
    Artefact::Tex(tex::typst_to_tex(&crate::conlang::span::unwrap(combined), tex_cfg))
}

/// Replace the file extension on `path` with the artefact's
/// canonical extension. Used by the Ctrl+B O extra-formats path
/// so every output lands next to the PDF with the same stem.
pub fn with_artefact_extension(path: &Path, artefact: &Artefact) -> PathBuf {
    path.with_extension(artefact.extension())
}

#[cfg(test)]
mod profile_tests {
    use super::profile_matches;

    fn tags(ts: &[&str]) -> Vec<String> {
        ts.iter().map(|s| s.to_string()).collect()
    }
    fn prof(ps: &[(&str, &str)]) -> Vec<(String, String)> {
        ps.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn tdoc3_profile_matching() {
        // No profiles requested → everything passes.
        assert!(profile_matches(&tags(&["profile:edition:enterprise"]), &[]));
        // Untagged for a requested dimension → unconditional (passes).
        assert!(profile_matches(&tags(&["para:code"]), &prof(&[("edition", "enterprise")])));
        // Tagged with the requested value → passes (case-insensitive).
        assert!(profile_matches(&tags(&["profile:edition:enterprise"]), &prof(&[("edition", "Enterprise")])));
        // Tagged for the dimension but a different value → excluded.
        assert!(!profile_matches(&tags(&["profile:edition:community"]), &prof(&[("edition", "enterprise")])));
        // Multiple values on one dimension → any match passes.
        assert!(profile_matches(
            &tags(&["profile:audience:beginner", "profile:audience:expert"]),
            &prof(&[("audience", "expert")])
        ));
        // A dimension the node isn't tagged for never excludes, even if another is checked.
        assert!(profile_matches(
            &tags(&["profile:edition:enterprise"]),
            &prof(&[("edition", "enterprise"), ("audience", "expert")])
        ));
    }
}
