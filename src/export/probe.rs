//! Export probe (3.22) — every export format against one seeded project,
//! checked for what it promises: every paragraph present in reading order,
//! the `--book-name`, `--status` and `--tag` scopes honoured, the EPUB
//! reimportable (and `--paragraph-headings` surfacing one `<h3>` per
//! paragraph), the HTML site complete, the DOCX readable. Runs the real CLI
//! entry points (`cli::export::run`, `cli::docx::run`,
//! `cli::import_epub::run`) over a temp project; the PDF step runs only when
//! `typst` is on `PATH` and is reported either way. `#[ignore]`d because it
//! opens real stores and shells out:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture export_probe
//! ```
#![cfg(test)]

use std::path::{Path, PathBuf};

use crate::cli::ExportFormat;
use crate::config::Config;
use crate::probe_kit::run_probe;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::Node;
use crate::store::{InsertPosition, NodeKind, Store};

/// A seeded paragraph: title, body sentinel (a word that appears nowhere
/// else), status, tags.
struct Para {
    title: &'static str,
    sentinel: &'static str,
    status: Option<&'static str>,
    tags: &'static [&'static str],
}

/// Reading order of the main book: Arrival / Quay, Ledger, Night / Lantern;
/// Thaw / March.
const MAIN: [Para; 4] = [
    Para { title: "Quay", sentinel: "QUAYSTONE", status: Some("ready"), tags: &["keep"] },
    Para { title: "Ledger", sentinel: "LEDGERLINE", status: Some("napkin"), tags: &[] },
    Para { title: "Lantern", sentinel: "LANTERNGLOW", status: None, tags: &[] },
    Para { title: "March", sentinel: "MARCHTHAW", status: Some("ready"), tags: &[] },
];
const OTHER_SENTINEL: &str = "BOOTSMUD";
/// 3.22 — the `jinja` paragraph's source. `JINJARENDERED` only exists once the
/// template has run; `{{ book.title }}` resolves to the book's title; the
/// `#image(…)` line is a directive no reader format may print; `_quiet_` and
/// `*loud*` must round-trip through EPUB and back.
const JINJA_BODY: &str = "= Sidebar\n\n{% set mark = \"JINJA\" ~ \"RENDERED\" %}{{ mark }} for {{ book.title }} stays _quiet_ and *loud*.\n\n#image(\"figs/map.png\", width: 80%)\n";
/// Template source that must appear in no export.
const JINJA_SOURCE: &str = "{{ book.title }}";
/// A valid 1×1 RGB PNG (the `#image("figs/map.png")` target), so `typst
/// compile` and the bundle's figure lookup both find a real file.
const MAP_PNG: [u8; 69] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82];
/// Body sentinel of the one timeline event (3.22): must appear in no export.
const TIMELINE_SENTINEL: &str = "TIMELINEEVENT";

fn body(title: &str, sentinel: &str) -> String {
    format!("= {title}\n\nThe {sentinel} sentence stands in for prose. A second sentence follows it.\n")
}

fn seed(store: &Store, cfg: &Config, root: &Path, parent: &Node, p: &Para) -> Node {
    let h = Hierarchy::load(store).unwrap();
    let mut node = store
        .create_paragraph_with_body(
            cfg,
            &h,
            p.title,
            Some(parent),
            InsertPosition::End,
            body(p.title, p.sentinel).as_bytes(),
            None,
        )
        .expect("create paragraph");
    if let Some(rel) = &node.file {
        std::fs::write(root.join(rel), body(p.title, p.sentinel)).unwrap();
    }
    if p.status.is_some() || !p.tags.is_empty() {
        node.status = p.status.map(String::from);
        node.tags = p.tags.iter().map(|t| t.to_string()).collect();
        store.raw().update_metadata(node.id, node.to_json()).expect("tags/status");
    }
    node
}

struct Project {
    #[allow(dead_code)] // keeps the TempDir alive for the probe's duration
    tmp: tempfile::TempDir,
    root: PathBuf,
}

/// Two user books: the main one (two chapters, a subchapter) and a one-paragraph
/// second book that must never leak into a scoped export.
fn project() -> Project {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = Config::default();
    cfg.images.preview_enabled = false;
    cfg.sync_interval_seconds = 0;
    cfg.timeline.enabled = true;
    let layout = ProjectLayout::new(tmp.path());
    layout.create_layout().unwrap();
    cfg.save(&layout.config_path()).unwrap();
    let store = Store::open(layout.clone(), &cfg).expect("open store");
    let mk = |kind: NodeKind, title: &str, parent: Option<&Node>| -> Node {
        let h = Hierarchy::load(&store).unwrap();
        store.create_node(&cfg, &h, kind, title, parent, None, InsertPosition::End).unwrap()
    };
    let book = mk(NodeKind::Book, "Harbor Lights", None);
    let arrival = mk(NodeKind::Chapter, "Arrival", Some(&book));
    seed(&store, &cfg, tmp.path(), &arrival, &MAIN[0]);
    seed(&store, &cfg, tmp.path(), &arrival, &MAIN[1]);
    let night = mk(NodeKind::Subchapter, "Night", Some(&arrival));
    seed(&store, &cfg, tmp.path(), &night, &MAIN[2]);
    let thaw = mk(NodeKind::Chapter, "Thaw", Some(&book));
    seed(&store, &cfg, tmp.path(), &thaw, &MAIN[3]);
    // 3.22 — a STRUCT-1 `jinja` paragraph: every export must carry its
    // rendering, never its template source. It also carries Typst
    // directives and inline markup so the EPUB fidelity step has material.
    {
        let h = Hierarchy::load(&store).unwrap();
        let mut j = store
            .create_paragraph_with_body(&cfg, &h, "Sidebar", Some(&thaw), InsertPosition::End, JINJA_BODY.as_bytes(), None)
            .expect("jinja paragraph");
        if let Some(rel) = &j.file {
            std::fs::write(tmp.path().join(rel), JINJA_BODY).unwrap();
        }
        j.content_type = Some("jinja".into());
        store.raw().update_metadata(j.id, j.to_json()).expect("content_type");
    }
    // 3.22 — a Timeline chapter with one event. Events are metadata about the
    // manuscript, never prose: no export may carry the sentinel.
    let tl_id = store.ensure_timeline_chapter(&cfg, book.id).expect("timeline chapter");
    let h = Hierarchy::load(&store).unwrap();
    let tl = h.get(tl_id).cloned().expect("timeline node");
    let mut ev = store
        .create_paragraph_with_body(
            &cfg,
            &h,
            "Storm",
            Some(&tl),
            InsertPosition::End,
            body("Storm", TIMELINE_SENTINEL).as_bytes(),
            None,
        )
        .expect("event paragraph");
    ev.event = Some(crate::store::node::EventData {
        start_ticks: 86_400,
        end_ticks: None,
        precision: Default::default(),
        characters: vec![],
        places: vec![],
        track: None,
    });
    store.raw().update_metadata(ev.id, ev.to_json()).expect("event metadata");
    let other = mk(NodeKind::Book, "Field Notes", None);
    let walk = mk(NodeKind::Chapter, "Walk", Some(&other));
    seed(
        &store,
        &cfg,
        tmp.path(),
        &walk,
        &Para { title: "Boots", sentinel: OTHER_SENTINEL, status: None, tags: &[] },
    );
    drop(store);
    Project { root: tmp.path().to_path_buf(), tmp }
}

#[allow(clippy::too_many_arguments)]
fn export(
    root: &Path,
    format: ExportFormat,
    output: &Path,
    book: Option<&str>,
    status: Option<&str>,
    tag: Option<&str>,
    bundle: Option<&Path>,
) -> Result<(), String> {
    crate::cli::export::run(root, format, Some(output), book, status, tag, &[], None, None, false, bundle, None, false)
        .map_err(|e| format!("{e}"))
}

/// `export` with the 3.24 citation flags.
fn export_cited(
    root: &Path,
    format: ExportFormat,
    output: &Path,
    book: Option<&str>,
    citations: Option<&str>,
    strict: bool,
) -> Result<(), String> {
    crate::cli::export::run(root, format, Some(output), book, None, None, &[], None, None, false, None, citations, strict)
        .map_err(|e| format!("{e}"))
}

/// 3.24 ANSWER-B — two facts under `facts/harbor` (one whose provenance DOI
/// resolves to a Sources entry `harbor1847`, one manual) cited from `Quay`.
fn cite_seed(root: &Path) {
    use crate::research::manuscript as ms;
    use crate::store::SYSTEM_TAG_SOURCES;
    let layout = ProjectLayout::new(root);
    let cfg = Config::load_layered(&layout.config_path()).expect("config");
    let store = Store::open(layout.clone(), &cfg).expect("open store");
    let mut h = Hierarchy::load(&store).unwrap();
    let facts_book = ms::facts_book(&h).expect("Facts book");
    let chapter = ms::ensure_facts_target(&store, &cfg, &mut h, "facts/harbor").expect("facts/harbor");
    let h = Hierarchy::load(&store).unwrap();
    let keyed = crate::research::insert::insert_paragraph(
        &store, &cfg, &h, facts_book, Some(chapter), "Forty ships",
        "Forty ships wintered in the harbour in 1847.",
    ).expect("keyed fact");
    let h = Hierarchy::load(&store).unwrap();
    let manual = crate::research::insert::insert_paragraph(
        &store, &cfg, &h, facts_book, Some(chapter), "Harbour freeze",
        "The harbour froze for six weeks that winter.",
    ).expect("manual fact");
    let prov = serde_json::json!({ "facts": { keyed.to_string(): {
        "origin": "openalex", "detail": "doi:10.1000/harbor", "query": "", "thread": "", "created_at": "2026-12-19T00:00:00Z" } } });
    std::fs::create_dir_all(root.join(".inkhaven")).unwrap();
    std::fs::write(root.join(".inkhaven/fact-sources.json"), prov.to_string()).unwrap();
    let h = Hierarchy::load(&store).unwrap();
    let sources = h
        .iter()
        .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(SYSTEM_TAG_SOURCES))
        .cloned()
        .expect("Sources book");
    let entry = "= harbor1847\n\n{\n  key: harbor1847\n  type: book\n  title: The Harbour Ledger\n  author: Mara Quill\n  year: 1848\n  doi: 10.1000/harbor\n}\n";
    store
        .create_paragraph_with_body(&cfg, &h, "harbor1847", Some(&sources), InsertPosition::End, entry.as_bytes(), None)
        .expect("sources entry");
    let h = Hierarchy::load(&store).unwrap();
    let quay = h.iter().find(|n| n.kind == NodeKind::Paragraph && n.title == "Quay").cloned().expect("Quay");
    let fp = ms::fingerprint_body(&body("Quay", "QUAYSTONE"));
    ms::cite(&store, quay.id, keyed, fp, ms::VIA_CLI).expect("cite keyed");
    ms::cite(&store, quay.id, manual, fp, ms::VIA_CLI).expect("cite manual");
}

/// Read every file under `dir` (recursively) with one of `exts` and join
/// their text in path order.
fn read_tree(dir: &Path, exts: &[&str]) -> String {
    let mut files: Vec<PathBuf> = Vec::new();
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
    }
    walk(dir, &mut files);
    files.sort();
    files
        .iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.contains(&e)))
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every text entry of a zip (EPUB / DOCX), concatenated, plus the entry names.
fn zip_text(path: &Path) -> Result<(Vec<String>, String), String> {
    let f = std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("zip {}: {e}", path.display()))?;
    let mut names = Vec::new();
    let mut text = String::new();
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| format!("entry {i}: {e}"))?;
        names.push(e.name().map_err(|e| format!("entry {i}: {e}"))?.into_owned());
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut e, &mut buf).map_err(|e| format!("read entry {i}: {e}"))?;
        if let Ok(s) = String::from_utf8(buf) {
            text.push_str(&s);
            text.push('\n');
        }
    }
    Ok((names, text))
}

/// Positions of each sentinel in `text`, in MAIN order; `None` when absent.
fn positions(text: &str) -> Vec<Option<usize>> {
    MAIN.iter().map(|p| text.find(p.sentinel)).collect()
}

fn check_full_book(label: &str, text: &str, problems: &mut Vec<String>, out: &mut Vec<String>) {
    let pos = positions(text);
    for (p, at) in MAIN.iter().zip(&pos) {
        if at.is_none() {
            problems.push(format!("[{label}] paragraph `{}` ({}) is missing", p.title, p.sentinel));
        }
    }
    let present: Vec<usize> = pos.iter().flatten().copied().collect();
    if present.len() == MAIN.len() && present.windows(2).any(|w| w[0] > w[1]) {
        problems.push(format!("[{label}] paragraphs are out of reading order: {pos:?}"));
    }
    if text.contains(OTHER_SENTINEL) {
        problems.push(format!("[{label}] the other book's paragraph leaked into a `--book-name` export"));
    }
    if text.contains(TIMELINE_SENTINEL) {
        problems.push(format!("[{label}] the timeline event leaked into the export"));
    }
    if matches!(label, "EPUB" | "DOCX") && text.to_uppercase().contains("TIMELINE") {
        problems.push(format!("[{label}] the Timeline chapter itself appears in the export"));
    }
    // Two documented structures: the flat exports (Typst/Markdown/TeX/bundle)
    // emit paragraphs only — branch nodes carry no text and the paragraphs'
    // `= Title` headings shape the document (`assemble_typst_source`); the
    // chapter-built ones (EPUB/DOCX/HTML) use the chapter titles as headings
    // and strip each paragraph's leading `= Title` (`epub.rs`).
    if label == "EPUB" {
        for p in MAIN {
            if text.contains(&format!("<h3>{}</h3>", p.title)) {
                problems.push(format!("[{label}] paragraph heading `{}` emitted without --paragraph-headings", p.title));
            }
        }
    }
    if matches!(label, "EPUB" | "DOCX" | "HTML") {
        // Standard manuscript format (DOCX) sets chapter headings in capitals.
        let haystack = if label == "DOCX" { text.to_uppercase() } else { text.to_string() };
        for title in ["Arrival", "Thaw"] {
            let needle = if label == "DOCX" { title.to_uppercase() } else { title.to_string() };
            if !haystack.contains(&needle) {
                problems.push(format!("[{label}] chapter title `{title}` is missing"));
            }
        }
    } else {
        for p in MAIN {
            if !text.contains(p.title) {
                problems.push(format!("[{label}] paragraph heading `{}` is missing", p.title));
            }
        }
    }
    // 3.22 — the jinja paragraph ships rendered (STRUCT-1), in every format.
    let haystack = if label == "DOCX" { text.to_uppercase() } else { text.to_string() };
    if !haystack.contains("JINJARENDERED") {
        problems.push(format!("[{label}] the jinja paragraph's rendering is missing"));
    }
    let title_needle = if label == "DOCX" { "FOR HARBOR LIGHTS" } else { "for Harbor Lights" };
    if !haystack.contains(title_needle) && label != "PDF" {
        problems.push(format!("[{label}] `{{{{ book.title }}}}` did not resolve"));
    }
    if text.contains(JINJA_SOURCE) || text.contains("{% set") {
        problems.push(format!("[{label}] jinja template source leaked into the export"));
    }
    // 3.22 — a `#image(…)` directive is layout, never reader text.
    if matches!(label, "EPUB" | "EPUB+H" | "DOCX" | "HTML") && text.contains("#image(") {
        problems.push(format!("[{label}] a `#image(` directive is printed as text"));
    }
    out.push(format!("  [{label}] {} chars, every paragraph present and in order, jinja rendered", text.len()));
}

#[test]
#[ignore = "probe: opens real stores, writes every export format, shells out to typst; run with --ignored --nocapture"]
fn export_probe() {
    run_probe("export", |out| {
        let mut problems: Vec<String> = Vec::new();
        let proj = project();
        let root = proj.root.clone();
        let outdir = root.join("exports-probe");
        std::fs::create_dir_all(&outdir).unwrap();
        // The jinja paragraph's `#image("figs/map.png")`: Typst resolves it
        // beside the compiled `.typ` (the out dir), the bundle beside the project.
        for dir in [&root, &outdir] {
            std::fs::create_dir_all(dir.join("figs")).unwrap();
            std::fs::write(dir.join("figs/map.png"), MAP_PNG).unwrap();
        }
        let book = Some("Harbor Lights");

        // ---- Refusals the CLI promises -----------------------------------
        match export(&root, ExportFormat::Typst, &outdir.join("x.typ"), None, None, None, None) {
            Ok(()) => problems.push("[SCOPE] two user books and no --book-name was accepted".into()),
            Err(e) if e.contains("--book-name") && e.contains("Harbor Lights") && e.contains("Field Notes") => {
                out.push("  [SCOPE] two books without --book-name refused, both listed".into())
            }
            Err(e) => problems.push(format!("[SCOPE] refusal does not list the books: {e}")),
        }
        match export(&root, ExportFormat::Typst, &outdir.join("x.typ"), Some("Nope"), None, None, None) {
            Err(e) if e.contains("no book matches") => out.push("  [SCOPE] unknown --book-name refused".into()),
            other => problems.push(format!("[SCOPE] unknown --book-name: {other:?}")),
        }
        match export(&root, ExportFormat::Typst, &outdir.join("x.typ"), book, Some("polished"), None, None) {
            Err(e) if e.contains("unknown --status") => out.push("  [SCOPE] unknown --status refused".into()),
            other => problems.push(format!("[SCOPE] unknown --status: {other:?}")),
        }

        // ---- Typst / Markdown / TeX: the combined pipeline ------------------
        for (fmt, name, label) in [
            (ExportFormat::Typst, "book.typ", "TYPST"),
            (ExportFormat::Markdown, "book.md", "MARKDOWN"),
            (ExportFormat::Tex, "book.tex", "TEX"),
        ] {
            let path = outdir.join(name);
            match export(&root, fmt, &path, book, None, None, None) {
                Err(e) => problems.push(format!("[{label}] export failed: {e}")),
                Ok(()) => match std::fs::read_to_string(&path) {
                    Err(e) => problems.push(format!("[{label}] {} not written: {e}", path.display())),
                    Ok(text) => check_full_book(label, &text, &mut problems, out),
                },
            }
        }
        // The typst source keeps the headings as Typst headings; the markdown
        // turns them into `#` headings; the TeX into sectioning commands.
        if let Ok(t) = std::fs::read_to_string(outdir.join("book.md")) {
            if !t.lines().any(|l| l.starts_with('#') && l.contains("Quay")) {
                problems.push("[MARKDOWN] `Quay` is not a markdown heading".into());
            }
        }
        if let Ok(t) = std::fs::read_to_string(outdir.join("book.tex")) {
            if !(t.contains("\\chapter") || t.contains("\\section")) {
                problems.push("[TEX] no sectioning command in the LaTeX".into());
            }
        }

        // ---- --status and --tag scopes -----------------------------------
        let scoped = outdir.join("ready.typ");
        match export(&root, ExportFormat::Typst, &scoped, book, Some("ready"), None, None) {
            Err(e) => problems.push(format!("[STATUS] export failed: {e}")),
            Ok(()) => {
                let t = std::fs::read_to_string(&scoped).unwrap_or_default();
                let pos = positions(&t);
                // ready: Quay and March; napkin and unset are below the floor.
                let want = [true, false, false, true];
                for ((p, at), w) in MAIN.iter().zip(&pos).zip(want) {
                    if at.is_some() != w {
                        problems.push(format!(
                            "[STATUS] --status ready: `{}` ({:?}) {}",
                            p.title,
                            p.status,
                            if w { "missing" } else { "present" }
                        ));
                    }
                }
                out.push(format!("  [STATUS] --status ready keeps {} of {} paragraphs", pos.iter().flatten().count(), MAIN.len()));
            }
        }
        let tagged = outdir.join("keep.typ");
        match export(&root, ExportFormat::Typst, &tagged, book, None, Some("keep"), None) {
            Err(e) => problems.push(format!("[TAG] export failed: {e}")),
            Ok(()) => {
                let t = std::fs::read_to_string(&tagged).unwrap_or_default();
                let pos = positions(&t);
                if pos[0].is_none() || pos[1..].iter().any(|p| p.is_some()) {
                    problems.push(format!("[TAG] --tag keep should keep only `Quay`: {pos:?}"));
                } else {
                    out.push("  [TAG] --tag keep keeps only the tagged paragraph".into());
                }
            }
        }

        // ---- PDF (typst on PATH) -------------------------------------------
        let have_typst = std::process::Command::new("typst")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if have_typst {
            let pdf = outdir.join("book.pdf");
            match export(&root, ExportFormat::Pdf, &pdf, book, None, None, None) {
                Err(e) => problems.push(format!("[PDF] export failed: {e}")),
                Ok(()) => match std::fs::read(&pdf) {
                    Ok(bytes) if bytes.starts_with(b"%PDF") && bytes.len() > 1024 => {
                        out.push(format!("  [PDF] {} bytes, %PDF header", bytes.len()))
                    }
                    Ok(bytes) => problems.push(format!("[PDF] not a PDF ({} bytes)", bytes.len())),
                    Err(e) => problems.push(format!("[PDF] not written: {e}")),
                },
            }
        } else {
            out.push("  [PDF] skipped — `typst` is not on PATH".into());
        }

        // ---- EPUB: build, inspect, reimport --------------------------------
        let epub = outdir.join("book.epub");
        match export(&root, ExportFormat::Epub, &epub, book, None, None, None) {
            Err(e) => problems.push(format!("[EPUB] export failed: {e}")),
            Ok(()) => match zip_text(&epub) {
                Err(e) => problems.push(format!("[EPUB] {e}")),
                Ok((names, text)) => {
                    if names.first().map(String::as_str) != Some("mimetype") {
                        problems.push(format!("[EPUB] first entry must be `mimetype`, got {:?}", names.first()));
                    }
                    if !names.iter().any(|n| n.ends_with(".opf")) {
                        problems.push("[EPUB] no .opf package document".into());
                    }
                    if !names.iter().any(|n| n.contains("nav") || n.contains("toc")) {
                        problems.push(format!("[EPUB] no nav/toc entry in {names:?}"));
                    }
                    check_full_book("EPUB", &text, &mut problems, out);
                    out.push(format!("  [EPUB] {} entries", names.len()));
                }
            },
        }
        // ---- EPUB --paragraph-headings (3.22): scene titles as <h3> ----------
        // The flag is `inkhaven epub` only; `export epub` and the Bund word keep
        // the default. The "EPUB+H" label takes the flat-export branch of
        // `check_full_book`, which wants every paragraph title present.
        let epub_h = outdir.join("book-headings.epub");
        match crate::cli::epub::run(&root, book, Some(&epub_h), None, None, true) {
            Err(e) => problems.push(format!("[EPUB+H] export failed: {e}")),
            Ok(()) => match zip_text(&epub_h) {
                Err(e) => problems.push(format!("[EPUB+H] {e}")),
                Ok((_names, text)) => {
                    check_full_book("EPUB+H", &text, &mut problems, out);
                    for p in MAIN {
                        let h3 = format!("<h3>{}</h3>", p.title);
                        match text.matches(&h3).count() {
                            1 => {}
                            n => problems.push(format!("[EPUB+H] `{h3}` appears {n} times, want 1")),
                        }
                    }
                    // Night is a subchapter: its <h2> precedes Lantern's <h3>.
                    let night = text.find("<h2>Night</h2>");
                    let lantern = text.find("<h3>Lantern</h3>");
                    if !matches!((night, lantern), (Some(a), Some(b)) if a < b) {
                        problems.push(format!("[EPUB+H] subchapter <h2> must precede its paragraph <h3> ({night:?} vs {lantern:?})"));
                    }
                    out.push("  [EPUB+H] --paragraph-headings: one <h3> per paragraph, under the branch headings".into());
                }
            },
        }
        if epub.exists() {
            let tmp2 = tempfile::tempdir().unwrap();
            let layout2 = ProjectLayout::new(tmp2.path());
            layout2.create_layout().unwrap();
            let mut cfg2 = Config::default();
            cfg2.images.preview_enabled = false;
            cfg2.sync_interval_seconds = 0;
            cfg2.save(&layout2.config_path()).unwrap();
            match crate::cli::import_epub::run(tmp2.path(), &epub, None, false) {
                Err(e) => problems.push(format!("[REIMPORT] import-epub failed: {e}")),
                Ok(()) => {
                    let store2 = Store::open(layout2.clone(), &cfg2).unwrap();
                    let h2 = Hierarchy::load(&store2).unwrap();
                    let books: Vec<&Node> = h2
                        .children_of(None)
                        .into_iter()
                        .filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
                        .collect();
                    match books.as_slice() {
                        [b] => {
                            if b.title != "Harbor Lights" {
                                problems.push(format!("[REIMPORT] book title `{}`", b.title));
                            }
                            let chapters: Vec<String> = h2
                                .children_of(Some(b.id))
                                .into_iter()
                                .filter(|n| n.kind == NodeKind::Chapter)
                                .map(|n| n.title.clone())
                                .collect();
                            for want in ["Arrival", "Thaw"] {
                                if !chapters.iter().any(|c| c == want) {
                                    problems.push(format!("[REIMPORT] chapter `{want}` missing from {chapters:?}"));
                                }
                            }
                            // Every sentinel comes back as paragraph text.
                            let mut text = String::new();
                            for id in h2.collect_subtree(b.id) {
                                if let Some(n) = h2.get(id) {
                                    if n.kind == NodeKind::Paragraph {
                                        if let Some(rel) = &n.file {
                                            text.push_str(&std::fs::read_to_string(tmp2.path().join(rel)).unwrap_or_default());
                                        }
                                    }
                                }
                            }
                            // 3.22 — inline markup survives EPUB → import as Typst.
                            for want in ["_quiet_", "*loud*", "JINJARENDERED for Harbor Lights"] {
                                if !text.contains(want) {
                                    problems.push(format!("[REIMPORT] `{want}` did not survive the EPUB round trip"));
                                }
                            }
                            if text.contains("#image(") {
                                problems.push("[REIMPORT] the dropped `#image(` directive came back".into());
                            }
                            let pos = positions(&text);
                            for (p, at) in MAIN.iter().zip(&pos) {
                                if at.is_none() {
                                    problems.push(format!("[REIMPORT] `{}` ({}) did not survive the round trip", p.title, p.sentinel));
                                }
                            }
                            let present: Vec<usize> = pos.iter().flatten().copied().collect();
                            if present.windows(2).any(|w| w[0] > w[1]) {
                                problems.push(format!("[REIMPORT] reading order changed: {pos:?}"));
                            }
                            out.push(format!("  [REIMPORT] book `{}`, chapters {chapters:?}, every paragraph back", b.title));
                        }
                        other => problems.push(format!("[REIMPORT] expected one user book, found {}", other.len())),
                    }
                }
            }
        }

        // ---- HTML site -----------------------------------------------------
        let site = outdir.join("site");
        match export(&root, ExportFormat::Html, &site, book, None, None, None) {
            Err(e) => problems.push(format!("[HTML] export failed: {e}")),
            Ok(()) => {
                for f in ["index.html", "theme.css"] {
                    if !site.join(f).exists() {
                        problems.push(format!("[HTML] {f} missing"));
                    }
                }
                let text = read_tree(&site, &["html"]);
                check_full_book("HTML", &text, &mut problems, out);
                let n = std::fs::read_dir(&site).map(|d| d.count()).unwrap_or(0);
                out.push(format!("  [HTML] {n} files in the site"));
            }
        }

        // ---- DOCX ------------------------------------------------------------
        let docx = outdir.join("book.docx");
        match crate::cli::docx::run(&root, book, Some(&docx), None, Some("Probe Author"), None, None) {
            Err(e) => problems.push(format!("[DOCX] export failed: {e}")),
            Ok(()) => match zip_text(&docx) {
                Err(e) => problems.push(format!("[DOCX] {e}")),
                Ok((names, text)) => {
                    if !names.iter().any(|n| n == "word/document.xml") {
                        problems.push(format!("[DOCX] no word/document.xml in {names:?}"));
                    }
                    check_full_book("DOCX", &text, &mut problems, out);
                    if !text.contains("Probe Author") {
                        problems.push("[DOCX] --author did not reach the document".into());
                    }
                }
            },
        }

        // ---- arXiv bundle ----------------------------------------------------
        let bundle = outdir.join("bundle");
        match export(&root, ExportFormat::Tex, &outdir.join("bundle.tex"), book, None, None, Some(&bundle)) {
            Err(e) => problems.push(format!("[BUNDLE] export failed: {e}")),
            Ok(()) => {
                let text = read_tree(&bundle, &["tex", "bib"]);
                if text.is_empty() && !bundle.with_extension("zip").exists() {
                    problems.push(format!("[BUNDLE] nothing written under {}", bundle.display()));
                } else if !text.is_empty() {
                    check_full_book("BUNDLE", &text, &mut problems, out);
                } else {
                    out.push("  [BUNDLE] zipped bundle written".into());
                }
            }
        }

        // ---- 3.24 ANSWER-B: cited facts leave with the prose ----------------
        // Seed two facts (one keyed through a Sources DOI) and cite them from
        // `Quay`; `off` must reproduce book.typ byte for byte, each mode attach
        // what Tutorial 15 promises, through the real CLI entry point.
        cite_seed(&root);
        let plain_typ = std::fs::read_to_string(outdir.join("book.typ")).unwrap_or_default();
        let again = outdir.join("book-again.typ");
        match export_cited(&root, ExportFormat::Typst, &again, book, Some("off"), false) {
            Err(e) => problems.push(format!("[CITE] off export failed: {e}")),
            Ok(()) => {
                if std::fs::read_to_string(&again).unwrap_or_default() == plain_typ {
                    out.push("  [CITE] --citations off is byte-identical to the plain export".into());
                } else {
                    problems.push("[CITE] --citations off changed the Typst".into());
                }
            }
        }
        let md_fn = outdir.join("cited.md");
        match export_cited(&root, ExportFormat::Markdown, &md_fn, book, Some("footnotes"), false) {
            Err(e) => problems.push(format!("[CITE] markdown footnotes failed: {e}")),
            Ok(()) => {
                let t = std::fs::read_to_string(&md_fn).unwrap_or_default();
                let marker = t.contains("QUAYSTONE sentence stands in for prose. A second sentence follows it.[^1][^2]");
                let defs = t.contains("[^1]: [@harbor1847]") && t.contains("[^2]: The harbour froze");
                if marker && defs {
                    out.push("  [CITE] markdown: [^1][^2] on Quay, both definitions (@key, sentence + provenance)".into());
                } else {
                    problems.push(format!("[CITE] markdown footnotes: marker={marker} defs={defs}\n{t}"));
                }
            }
        }
        let keys_typ = outdir.join("keys").join("cited.typ");
        match export_cited(&root, ExportFormat::Typst, &keys_typ, book, Some("keys"), false) {
            Err(e) => problems.push(format!("[CITE] typst keys failed: {e}")),
            Ok(()) => {
                let t = std::fs::read_to_string(&keys_typ).unwrap_or_default();
                let bib = outdir.join("keys").join("sources.bib");
                let bib_text = std::fs::read_to_string(&bib).unwrap_or_default();
                let once = t.matches("@harbor1847").count() == 1;
                let closed = t.contains("#bibliography(\"sources.bib\"");
                let entry = bib_text.contains("harbor1847");
                if once && closed && entry {
                    out.push("  [CITE] typst keys: @harbor1847 once, sources.bib beside it, #bibliography appended".into());
                } else {
                    problems.push(format!("[CITE] typst keys: once={once} closed={closed} bib_entry={entry}"));
                }
            }
        }
        let strict_typ = outdir.join("strict.typ");
        match export_cited(&root, ExportFormat::Typst, &strict_typ, book, Some("footnotes"), true) {
            Err(e) => problems.push(format!("[CITE] strict failed: {e}")),
            Ok(()) => {
                let t = std::fs::read_to_string(&strict_typ).unwrap_or_default();
                if t.contains("#footnote[@harbor1847]") && !t.contains("harbour froze") {
                    out.push("  [CITE] strict keeps the keyed note and drops the sourceless one".into());
                } else {
                    problems.push("[CITE] strict did not drop the sourceless note".into());
                }
            }
        }
        let cited_site = outdir.join("cited-site");
        match export_cited(&root, ExportFormat::Html, &cited_site, book, Some("endnotes"), false) {
            Err(e) => problems.push(format!("[CITE] html endnotes failed: {e}")),
            Ok(()) => {
                let text = read_tree(&cited_site, &["html"]);
                let marked = text.contains("follows it.¹,²");
                let section = text.contains("class=\"endnotes\"") && text.contains("<li>");
                if marked && section {
                    out.push("  [CITE] html: superscript markers on Quay and a Notes section on its page".into());
                } else {
                    problems.push(format!("[CITE] html endnotes: marked={marked} section={section}"));
                }
            }
        }
        match export_cited(&root, ExportFormat::Typst, &outdir.join("bad.typ"), book, Some("sidenotes"), false) {
            Err(e) if e.contains("unknown --citations") && e.contains("footnotes") => {
                out.push("  [CITE] unknown mode refused, valid list shown".into())
            }
            other => problems.push(format!("[CITE] unknown mode: {other:?}")),
        }

        // ---- Re-export overwrites ------------------------------------------
        let md = outdir.join("book.md");
        let before = std::fs::metadata(&md).map(|m| m.len()).unwrap_or(0);
        if export(&root, ExportFormat::Markdown, &md, book, None, None, None).is_ok() {
            let after = std::fs::metadata(&md).map(|m| m.len()).unwrap_or(0);
            if before != after {
                problems.push(format!("[REEXPORT] markdown size changed on an unchanged project: {before} → {after}"));
            } else {
                out.push("  [REEXPORT] a second export reproduces the file".into());
            }
        }

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} export problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
