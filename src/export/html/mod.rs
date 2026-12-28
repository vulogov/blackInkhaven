//! TDOC-4.1 — the HTML static-site exporter. A third consumer of the node tree:
//! one page per chapter + an index, rendered through overridable `minijinja`
//! templates (the `functional/` machinery vs `theme/` look split), localised to the
//! book's language, with images copied and TDOC-3 profiles/variables applied.

mod assets;
pub(crate) mod cites;
mod companions;
pub(crate) mod labels;
pub(crate) mod markdown_html;
mod math_html;
mod render;
mod search;
mod templates;
mod toc;
mod world_html;

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anyhow::{bail, Result};
use uuid::Uuid;

use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

use labels::Labels;

/// Write the bundled default templates to `dir` so a user can customise from them.
pub use templates::eject as eject_templates;

/// Export a user book as a self-contained HTML site into `out_dir`.
///
/// `templates_override` (from `--templates <dir>`) wins over the config
/// `docs.html.template_dir`; either may be absolute or project-relative.
#[allow(clippy::too_many_arguments)]
pub fn export_html(
    layout: &ProjectLayout,
    store: &crate::store::Store,
    h: &Hierarchy,
    cfg: &Config,
    root_id: Option<Uuid>,
    profiles: &[(String, String)],
    status_floor: Option<usize>,
    out_dir: &Path,
    templates_override: Option<&Path>,
    citations: &super::citations::CitationPlan,
) -> Result<()> {
    let book = resolve_book(h, root_id)?;
    let hcfg = &cfg.docs.html;

    let timeline_ids: HashSet<Uuid> = h
        .iter()
        .filter(|n| {
            n.kind == NodeKind::Chapter
                && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_BOOK_TIMELINE)
        })
        .map(|n| n.id)
        .collect();

    let model = toc::build(h, book.id, &timeline_ids);
    // `--templates <dir>` wins; else `<project>/<docs.html.template_dir>`. Both
    // resolve absolute paths as-is (Path::join replaces on an absolute rhs).
    let template_base = match templates_override {
        Some(p) => layout.root.join(p),
        None => layout.root.join(&hcfg.template_dir),
    };
    let tmpl = templates::load(&template_base)?;
    let site = load_site_vars(layout, &hcfg.variables_file);
    let labels = Labels::for_language(&cfg.language);
    let html_lang = Labels::html_lang(&cfg.language);
    let variables = &cfg.docs.variables;
    let book_title = hcfg.site_title.clone().unwrap_or_else(|| book.title.clone());
    let book_lang = cfg.language.clone();

    std::fs::create_dir_all(out_dir)?;
    std::fs::write(out_dir.join("theme.css"), &tmpl.css)?;

    // Assemble each page's content HTML first.
    struct Page {
        file: String,
        title: String,
        content: String,
        is_index: bool,
    }
    let mut pages: Vec<Page> = Vec::new();
    // 3.22 — STRUCT-1 `jinja` paragraphs render as the assembler renders them.
    let renderer = crate::assemble::ExportRenderer::new(layout, h);

    // 3.25 READ-F (K2) — `@key` resolves against the Sources book and links
    // to the generated bibliography page.
    // 3.27 RS-K — in `sources.bibliography_style`, the style Typst uses.
    let (mut linker, cite_notes) = cites::CiteLinker::for_project(super::bundle::collect_bib_entries(layout, h), cfg, &layout.root);
    for n in cite_notes {
        eprintln!("{n}");
    }
    // 3.26 LP-D — `#lang("…")[…]` spans become `<span lang="…">`.
    let lang_table = crate::conlang::span::LangTable::from_disk(layout, h);
    let mut lang_spans = crate::conlang::span::HtmlSpans::default();
    // 3.27 RS-H — first-use notes, once per page (a page is a chapter).
    let mut glosser = crate::conlang::span_notes::Glosser::for_store(cfg, store, h);

    // Index — book-level front matter.
    let mut index_html = String::new();
    let mut index_notes = super::citations::Endnotes::default();
    for id in &model.front_matter {
        let Some(node) = h.get(*id) else { continue };
        if !super::profile_matches(&node.tags, profiles) || below_floor(node, status_floor) {
            continue;
        }
        if let Some(body) = read_body(layout, h, cfg, &renderer, node)? {
            let body = cite_body(citations, node, &body, &mut index_notes);
            let body = link_cites(&mut linker, &node.tags, &body);
            let body = stash_lang_spans(&mut lang_spans, &lang_table, &mut glosser, &mut index_notes, &node.tags, &body);
            index_html.push_str(&render::render_body(&node.tags, &body, variables));
        }
    }
    index_html.push_str(&notes_section(&index_notes, labels.notes, &mut linker));
    pages.push(Page {
        file: "index.html".into(),
        title: labels.home.into(),
        content: index_html,
        is_index: true,
    });

    // Chapter pages.
    for ch in &model.chapters {
        let mut content = format!(
            "<h1 id=\"{}\">{}</h1>\n",
            markdown_html::slugify(&ch.title),
            markdown_html::escape_html(&ch.title)
        );
        let mut page_notes = super::citations::Endnotes::default();
        glosser.reset();
        for cnode in &ch.content {
            let Some(n) = h.get(cnode.id) else { continue };
            if !super::profile_matches(&n.tags, profiles) {
                continue;
            }
            match cnode.kind {
                NodeKind::Subchapter => {
                    let anchor = cnode.anchor.clone().unwrap_or_default();
                    content.push_str(&format!(
                        "<h2 id=\"{anchor}\">{}</h2>\n",
                        markdown_html::escape_html(&cnode.title)
                    ));
                }
                NodeKind::Paragraph => {
                    if below_floor(n, status_floor) {
                        continue;
                    }
                    if let Some(body) = read_body(layout, h, cfg, &renderer, n)? {
                        let body = cite_body(citations, n, &body, &mut page_notes);
                        let body = link_cites(&mut linker, &n.tags, &body);
                        let body = stash_lang_spans(&mut lang_spans, &lang_table, &mut glosser, &mut page_notes, &n.tags, &body);
                        content.push_str(&render::render_body(&n.tags, &body, variables));
                    }
                }
                _ => {}
            }
        }
        content.push_str(&notes_section(&page_notes, labels.notes, &mut linker));
        pages.push(Page {
            file: ch.file.clone(),
            title: ch.title.clone(),
            content,
            is_index: false,
        });
    }

    // TDOC-4.3 — enabled companion books (Sources, Glossary, Places, the Language,
    // the World, …) become appendix pages of the same site.
    let companion_pages = companions::build(layout, store, h, cfg, book.id);
    for cp in companion_pages {
        pages.push(Page {
            file: cp.file,
            title: cp.title,
            content: cp.content,
            is_index: false,
        });
    }

    // READ-F (K2) — the cites become links now that every page is assembled
    // (the numeric style numbers by the cited set), and the cited works get
    // their page.
    for p in pages.iter_mut() {
        // Spans and IGT blocks first: a cite inside one was stashed by the
        // linker before the block was, so the linker restores it after
        // (audit 3.27 C40).
        p.content = linker.restore(&lang_spans.restore(&p.content, false));
    }
    // 3.27 RS-G — the script fonts of the languages the prose uses ship with
    // the site: copied to `fonts/`, declared in `theme.css`.
    let fonts = crate::conlang::span::fonts_for(&layout.root, &lang_table, &lang_spans.languages());
    if !fonts.is_empty() {
        std::fs::create_dir_all(out_dir.join("fonts"))?;
        for f in &fonts {
            std::fs::copy(&f.path, out_dir.join("fonts").join(f.file_name()))?;
        }
        let css = format!("{}\n/* conlang fonts (inkhaven) */\n{}", tmpl.css, crate::conlang::span::font_css(&fonts, "fonts"));
        std::fs::write(out_dir.join("theme.css"), css)?;
    }
    if let Some(content) = linker.bibliography_page(labels.bibliography) {
        pages.push(Page {
            file: cites::FILE.into(),
            title: labels.bibliography.into(),
            content,
            is_index: false,
        });
    }

    // INDEX-1 — a back-of-book index page, with each location a real anchor link.
    if hcfg.include.index {
        if let Some(content) = build_index_page(layout, store, h, cfg, &model, book.id) {
            pages.push(Page {
                file: "appendix-index.html".into(),
                title: "Index".into(),
                content,
                is_index: false,
            });
        }
    }

    // The nav lists every page (chapters, with their subsection anchors, then the
    // companion appendices) — one website, one contents list.
    let mut base_nav: Vec<toc::NavItem> = toc::nav(&model.chapters, "");
    for p in pages.iter().skip(1 + model.chapters.len()) {
        base_nav.push(toc::NavItem {
            title: p.title.clone(),
            href: p.file.clone(),
            current: false,
            sections: Vec::new(),
        });
    }

    // Render each page through the template.
    let mut collected: BTreeMap<String, String> = BTreeMap::new();
    let mut search_docs: Vec<search::SearchDoc> = Vec::new();
    for i in 0..pages.len() {
        let content = assets::rewrite_images(&pages[i].content, &mut collected);
        if hcfg.search {
            search_docs.push(search::SearchDoc {
                title: pages[i].title.clone(),
                url: pages[i].file.clone(),
                text: search::strip_html(&content),
            });
        }
        let nav: Vec<toc::NavItem> = base_nav
            .iter()
            .map(|it| toc::NavItem { current: it.href == pages[i].file, ..it.clone() })
            .collect();
        let prev = if i > 0 {
            Some(minijinja::context! { title => pages[i - 1].title, href => pages[i - 1].file })
        } else {
            None
        };
        let next = pages.get(i + 1).map(|p| minijinja::context! { title => p.title, href => p.file });
        let ctx = minijinja::context! {
            lang => html_lang,
            book => minijinja::context! { title => book_title, language => book_lang },
            site => site,
            vars => variables,
            labels => labels,
            search => hcfg.search,
            nav => nav,
            page => minijinja::context! {
                title => pages[i].title,
                content => content,
                root => "",
                is_index => pages[i].is_index,
                prev => prev,
                next => next,
            },
        };
        let rendered = tmpl.render_page(ctx)?;
        std::fs::write(out_dir.join(&pages[i].file), rendered)?;
    }

    // TDOC-4.2 — the client-side search corpus + script (self-contained).
    if hcfg.search {
        std::fs::write(out_dir.join("search-index.js"), search::build_index_js(&search_docs))?;
        std::fs::write(out_dir.join("search.js"), search::SEARCH_JS)?;
    }

    assets::copy_assets(&layout.root, out_dir, &collected)?;
    Ok(())
}

/// Resolve the user book to export: the scope root if it is a book, else the sole
/// user book.
fn resolve_book(h: &Hierarchy, root_id: Option<Uuid>) -> Result<&Node> {
    if let Some(id) = root_id {
        if let Some(n) = h.get(id) {
            if n.kind == NodeKind::Book {
                return Ok(n);
            }
        }
    }
    let books: Vec<&Node> = h
        .children_of(None)
        .into_iter()
        .filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
        .collect();
    match books.len() {
        1 => Ok(books[0]),
        0 => bail!("export html: no user book to export"),
        _ => bail!("export html: multiple user books — pass --book-name"),
    }
}

/// A paragraph's body for the site: `None` when the node has no file or it
/// cannot be read (the page simply omits it, as before). A `jinja` paragraph
/// that fails to render is an export error, exactly as it is in the assembler.
fn read_body(
    layout: &ProjectLayout,
    h: &Hierarchy,
    cfg: &Config,
    renderer: &crate::assemble::ExportRenderer,
    node: &Node,
) -> crate::error::Result<Option<String>> {
    match renderer.render_file(layout, h, cfg, node) {
        Ok(body) => Ok(body),
        Err(crate::error::Error::Io(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// 3.24 ANSWER-B — attach a paragraph's cited facts for the site. The site
/// has no footnote renderer, so `footnotes` and `endnotes` both become a
/// superscript marker and a numbered notes section at the end of the page;
/// `keys` puts the bare `@key` into the prose as the other exporters do.
fn cite_body(
    plan: &super::citations::CitationPlan,
    node: &Node,
    body: &str,
    page_notes: &mut super::citations::Endnotes,
) -> String {
    use super::citations::CitationMode;
    if !plan.is_on() {
        return body.to_string();
    }
    let notes = plan.notes_for(node.id);
    if notes.is_empty() {
        return body.to_string();
    }
    let mode = match plan.mode {
        CitationMode::Footnotes => CitationMode::Endnotes,
        m => m,
    };
    super::citations::annotate_typst(body, notes, mode, &super::citations::NoteChapter::default(), page_notes)
}

/// READ-F (K2) — stash a paragraph's resolvable cites before rendering; code
/// and math paragraphs are left as written.
/// 3.26 LP-D — a paragraph's `#lang` spans, stashed for the `<span lang>`
/// restore. Code and math paragraphs are left as written, like the cites.
/// 3.27 RS-H — a first-use footnote becomes a page endnote (the site has no
/// footnote renderer), with its superscript marker after the span; the span's
/// gloss becomes its tooltip.
fn stash_lang_spans(
    spans: &mut crate::conlang::span::HtmlSpans,
    table: &crate::conlang::span::LangTable,
    glosser: &mut crate::conlang::span_notes::Glosser<'_>,
    page_notes: &mut super::citations::Endnotes,
    tags: &[String],
    body: &str,
) -> String {
    if tags.iter().any(|t| t == "para:code" || t == "para:math") {
        return body.to_string();
    }
    spans.stash_noted(body, table, Some(glosser), &mut |n| match &n.footnote {
        Some(text) => super::citations::superscript(page_notes.push(&super::citations::NoteChapter::default(), text)),
        None => n.typst.clone(),
    })
}

fn link_cites(linker: &mut cites::CiteLinker, tags: &[String], body: &str) -> String {
    if tags.iter().any(|t| t == "para:code" || t == "para:math") {
        return body.to_string();
    }
    linker.stash(body)
}

/// The page's notes as an `<section class="endnotes">` with an ordered list,
/// or nothing when the page cited nothing. Each note is Typst prose (a `@key`
/// or a sentence + provenance) rendered through the same chain as the body.
fn notes_section(notes: &super::citations::Endnotes, heading: &str, linker: &mut cites::CiteLinker) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "<section class=\"endnotes\" id=\"notes\">\n<h2>{}</h2>\n<ol>\n",
        markdown_html::escape_html(heading)
    );
    for (_, items) in notes.sections() {
        for n in items {
            let html = markdown_html::markdown_to_html(&super::markdown::typst_to_markdown(&linker.stash(n)));
            out.push_str(&format!("<li>{}</li>\n", html.trim()));
        }
    }
    out.push_str("</ol>\n</section>\n");
    out
}

/// Whether a paragraph sits below the `--status` floor (so the export skips it).
fn below_floor(node: &Node, floor: Option<usize>) -> bool {
    match floor {
        Some(f) => super::status_ladder_index(node.status.as_deref()) < f,
        None => false,
    }
}

/// INDEX-1 — build the back-of-book index page HTML (each location an anchor link),
/// or `None` when there are no terms or no matches.
fn build_index_page(
    layout: &ProjectLayout,
    store: &crate::store::Store,
    h: &Hierarchy,
    cfg: &Config,
    model: &toc::SiteModel,
    book_id: Uuid,
) -> Option<String> {
    let icfg = &cfg.docs.index;
    let mut terms: Vec<String> = Vec::new();
    let mut see_refs: Vec<(String, String)> = Vec::new();
    if icfg.from_glossary {
        for e in crate::glossary::glossary_entries_from_store(store, h, None) {
            for syn in &e.synonyms {
                see_refs.push((syn.clone(), e.term.clone()));
            }
            terms.push(e.term);
        }
    }
    terms.extend(icfg.terms.iter().cloned());
    // 3.27 RS-I — `docs.index.conlang`: the conlang headwords the prose uses.
    let conlang = if icfg.conlang {
        let apps = crate::conlang::appendix::for_store_mode(crate::conlang::appendix::AppendixMode::Used, store, h, Some(book_id));
        crate::conlang::appendix::index_entries(&apps, &|chapter| {
            model.chapters.iter().find(|c| c.title == chapter).map(|c| c.file.clone()).unwrap_or_default()
        })
    } else {
        Vec::new()
    };
    if terms.is_empty() && conlang.is_empty() {
        return None;
    }

    let mut units: Vec<crate::book_index::IndexUnit> = Vec::new();
    // The index reads the same rendered text the pages show (a jinja template
    // that fails to render has already failed the export above).
    let renderer = crate::assemble::ExportRenderer::new(layout, h);
    for ch in &model.chapters {
        for cnode in &ch.content {
            if cnode.kind != NodeKind::Paragraph {
                continue;
            }
            let Some(n) = h.get(cnode.id) else { continue };
            if let Some(body) = read_body(layout, h, cfg, &renderer, n).ok().flatten() {
                units.push(crate::book_index::IndexUnit {
                    chapter: ch.title.clone(),
                    anchor: ch.file.clone(),
                    text: crate::audiobook::typst_to_plain(&body),
                });
            }
        }
    }
    let mut entries = crate::book_index::build(&terms, &see_refs, &units);
    crate::conlang::appendix::merge_index(&mut entries, conlang);
    if entries.is_empty() {
        return None;
    }

    let mut s = String::from("<h1>Index</h1>\n<div class=\"book-index\">\n");
    for e in &entries {
        s.push_str(&format!(
            "<p class=\"idx\"><span class=\"idx-term\">{}</span> — ",
            markdown_html::escape_html(&e.term)
        ));
        if let Some(canonical) = &e.see {
            s.push_str(&format!("<em>see</em> {}", markdown_html::escape_html(canonical)));
        } else {
            let links: Vec<String> = e
                .locations
                .iter()
                .map(|l| {
                    format!(
                        "<a href=\"{}\">{}</a>",
                        markdown_html::escape_html(&l.anchor),
                        markdown_html::escape_html(&l.chapter)
                    )
                })
                .collect();
            s.push_str(&links.join(", "));
        }
        s.push_str("</p>\n");
    }
    s.push_str("</div>\n");
    Some(s)
}

/// Parse the site variables file (`html.hjson`) into a JSON value for templates.
fn load_site_vars(layout: &ProjectLayout, file: &str) -> serde_json::Value {
    let path = layout.root.join(file);
    match std::fs::read_to_string(&path) {
        Ok(raw) => crate::hjson_guard::from_str::<serde_json::Value>(&raw).unwrap_or_else(|e| {
            tracing::warn!(target: "inkhaven::html", "html: `{file}` did not parse ({e}) — ignored");
            serde_json::json!({})
        }),
        Err(_) => serde_json::json!({}),
    }
}
