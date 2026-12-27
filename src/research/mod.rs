//! RESRCH-1 — the Research Assistant (`inkhaven research`). A separate TUI
//! application screen for AI-assisted research that transfers verified findings
//! into the Facts (ground truth) or Notes (speculative) system books, with a
//! mandatory confirmation step. It shares the project's on-disk state (the
//! document store, the HNSW index, the Facts / Notes book files, `.inkhaven/`)
//! but has its own event loop, layout, and keymap — no shared Rust state with
//! the writing mode.
//!
//! Architecture (per the RESRCH-1 audit): the event loop is the same
//! **synchronous crossterm `poll()`/`read()`** loop the writing TUI uses;
//! streaming reuses `ai::stream::spawn_chat_stream` →
//! `tokio::sync::mpsc::UnboundedReceiver<StreamMsg>` drained with `try_recv()`
//! each tick. The tokio runtime Handle is already entered in `main()`, so the
//! stream task spawns cleanly. Facts live in the Facts *book* indexed by the
//! shared HNSW — there is no `facts.duckdb`.
//!
//! R-P1 — the entry point: terminal lifecycle, the minimum-width guard, the
//! outer layout skeleton (placeholder panes), and `q` / `Ctrl+C` exit.

// `factcheck` / `provenance` are `pub(crate)` so the read-only `ink.research.*`
// Bund words can reach their fact-inventory / provenance readers. Only the read
// paths inside them are `pub(crate)`; the write / LLM paths stay private.
// `app` stays private (it holds many `pub(crate)` TUI helpers); we re-export just
// the one read-only renderer the Bund report word needs, below.
mod app;
mod chat;
mod command;
pub(crate) mod deadlinks;
pub(crate) mod netguard;
mod extract;
pub(crate) mod factcheck;
mod facts_tree;
mod focus;
mod imports;
pub(crate) mod insert;
mod llm;
mod picker;
pub(crate) mod provenance;
pub(crate) mod rag;
mod render;
mod scholarly;
mod thread;
mod verdicts;
mod verify;
mod sync;
mod web;
mod wikidata;

mod agentic;
pub(crate) mod graph_link;
mod batch;
mod snowball;
pub(crate) mod claims;
pub(crate) mod fulltext;
pub(crate) mod zotero;
mod pages;
mod geonames;
mod gutenberg;
mod archive;
mod wikisource;
/// SCRIPTURE — the /bible · /quran · /bookofmormon adapters; `pub(crate)` so the
/// Index Locorum can reuse the Bible book-name canonicalizer for loci.
pub(crate) mod scripture;
/// The read-only SCHOLAR report renderer, re-exported for the `ink.research.report`
/// Bund word (keeps `app` itself private).
pub(crate) use app::report_render;
/// SCHOLAR — the contradiction/relation engine; `pub(crate)` so the manuscript
/// editor (`Ctrl+V ?` confront) can reuse the graded judge.
pub(crate) mod contradiction;
pub(crate) mod manuscript;
pub(crate) mod drift;
pub(crate) mod upgrade;
pub(crate) mod anachronism;
pub(crate) mod anachronism_deep;
pub(crate) mod anachronism_lang;
pub(crate) mod check;
pub(crate) mod health;
mod scholar_report;
mod socrates;

pub(crate) use focus::Focus;

/// RESRCH-UNDISPUTED — the tag marking a Facts paragraph as an authorial
/// ("undisputed") fact: glyphed in the tree, excluded from `/factcheck`, checked
/// by `/undisputed`. A `Node.tags` value; see the RESRCH-UNDISPUTED track.
pub(super) const UNDISPUTED_TAG: &str = "fact:undisputed";

/// RESRCH-6 (R6-P5) — the tag marking an agentic-emitted fact as *reviewed*: the
/// author has triaged it, so it leaves the `/review` queue and never reappears.
/// A `Node.tags` value; the queue = agentic facts without this tag.
pub(super) const REVIEWED_TAG: &str = "fact:reviewed";

/// Back up an unreadable JSON sidecar as `<file>.corrupt-<unix ts>` (so it can be
/// recovered by hand) and warn — instead of letting the next save overwrite it
/// with a fresh, near-empty document. Returns the backup path when the rename
/// succeeded. Shared by the thread / provenance / sync sidecars (the verdict
/// sidecar has its own, older copy of the same discipline).
pub(super) fn backup_corrupt_sidecar(
    path: &Path,
    what: &str,
    err: &dyn std::fmt::Display,
) -> Option<std::path::PathBuf> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("sidecar.json");
    let backup = path.with_file_name(format!("{name}.corrupt-{}", chrono::Utc::now().timestamp()));
    match std::fs::rename(path, &backup) {
        Ok(()) => {
            tracing::warn!(
                target: "inkhaven::research",
                "{what} {} unreadable ({err}); backed up to {}",
                path.display(),
                backup.display()
            );
            Some(backup)
        }
        Err(re) => {
            tracing::warn!(
                target: "inkhaven::research",
                "{what} {} unreadable ({err}); backup failed too ({re})",
                path.display()
            );
            None
        }
    }
}

/// Read a JSON sidecar: absent → `T::default()`; present but unparsable → backed
/// up via [`backup_corrupt_sidecar`], then `T::default()`.
pub(super) fn load_sidecar<T: serde::de::DeserializeOwned + Default>(path: &Path, what: &str) -> T {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return T::default();
    };
    match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            backup_corrupt_sidecar(path, what, &e);
            T::default()
        }
    }
}

use std::path::Path;

use anyhow::Result;

use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::Store;
use crate::store::hierarchy::Hierarchy;

use app::ResearchApp;

/// How `inkhaven research` was invoked (parsed from the CLI flags).
pub(crate) struct ResearchInvocation {
    pub thread: Option<String>,
    pub list_threads: bool,
    pub export_thread: Option<String>,
    pub format: Option<String>,
    pub out: Option<String>,
    /// RESRCH-2 (R2-B) — `--import <path>`: ingest a document non-interactively.
    pub import: Option<String>,
    /// RESRCH-3 (R3-D) — `--sync <folder>`: register a folder for
    /// re-import-on-change and import it now.
    pub sync: Option<String>,
    /// RESRCH-2 (R2-F) — `--batch <file>`: research a question list headlessly.
    pub batch: Option<String>,
    /// RESRCH-6 — `--agentic <topic>`: autonomously decompose a topic and emit
    /// the findings as Facts into the Facts book (gated by `research.agentic`).
    pub agentic: Option<String>,
    /// RESRCH-6 (snowball) — `--snowball <seed>`: follow a seed paper's citations
    /// (backward references + forward citers) on OpenAlex and report the
    /// neighborhood.
    pub snowball: Option<String>,
    /// 3.25 READ-A — `--fulltext <doi|W-id|arXiv|title>`: fetch and ingest a
    /// paper's open-access text. READ-F — bare (`Some("")`) with `--snowball`:
    /// read the neighbours too.
    pub fulltext: Option<String>,
    /// 3.25 READ-D — `--zotero [path]` (+ `--collection`, `--dry-run`,
    /// `--json`): read the Zotero library read-only into Sources and the corpus.
    pub zotero: Option<String>,
    pub collection: Option<String>,
    /// 3.27 RS-L — `--update` with `--zotero`: refresh matched entries.
    pub zotero_update: bool,
    /// 3.25 READ-C — `--claims <source>` (+ `--section`, `--max`, `--dry-run`, `--json`).
    pub claims: Option<String>,
    pub section: Option<String>,
    /// R2-F — `--auto-confirm`: insert facts clearing the confidence threshold.
    pub auto_confirm: bool,
    /// R2-F — `--confidence <0..1>`: the auto-insert threshold (default 0.7).
    pub confidence: Option<f64>,
    /// RESRCH-5 (R5-D) — `--bibliography`: emit the Sources Research chapter as
    /// BibTeX (`--out` file, else stdout) and exit.
    pub bibliography: bool,
    /// RESRCH-GUTENBERG (PG-P2) — `--gutenberg <query|PG#>`: ingest a public-domain
    /// Project Gutenberg book non-interactively and exit.
    pub gutenberg: Option<String>,
    /// RESRCH-ARCHIVE — `--archive <query>`: ingest a public-domain Internet Archive
    /// text non-interactively and exit.
    pub archive: Option<String>,
    /// RESRCH-WIKISOURCE — `--wikisource <query>`: ingest a public-domain Wikisource
    /// page (book language) non-interactively and exit.
    pub wikisource: Option<String>,
    /// RESRCH-SCRIPTURE — `--bible <ref>`: ingest a public-domain Bible passage
    /// (by project language) non-interactively and exit.
    pub bible: Option<String>,
    /// RESRCH-SCRIPTURE — `--quran <surah>`: ingest a public-domain Qur'an surah.
    pub quran: Option<String>,
    /// RESRCH-SCRIPTURE — `--bookofmormon <ref>`: ingest a public-domain Book of
    /// Mormon passage.
    pub bookofmormon: Option<String>,
    /// SCHOLAR P1 — `--contradict`: scan the Facts book for source-attributed
    /// contradictions non-interactively and exit.
    pub contradict: bool,
    /// SCHOLAR — `--converge`: scan the Facts book for converging (triangulated)
    /// evidence non-interactively and exit.
    pub converge: bool,
    /// SCHOLAR — `--socrates [topic]`: the Dialectician's Socratic questions over
    /// the Facts corpus, non-interactively.
    pub socrates: Option<String>,
    /// SCHOLAR P3 — `--report`: print the persisted, topic-clustered report of the
    /// accumulated contradiction / convergence / relation findings, and exit.
    pub report: bool,
    /// 3.23 RESRCH-LOOP — `--cite <paragraph> <fact>` / `--uncite <paragraph> <fact>`.
    pub cite: Option<Vec<String>>,
    pub uncite: Option<Vec<String>>,
    /// 3.23 RESRCH-LOOP — `--used <fact>`, `--unsupported <book|chapter|all>`, `--json`.
    pub used: Option<String>,
    pub unsupported: Option<String>,
    pub json: bool,
    /// 3.23 RESRCH-LOOP (LOOP-D) — `--stale [DAYS]`: both halves of `/stale`.
    pub stale: Option<i64>,
    /// 3.23 RESRCH-LOOP (LOOP-C) — `--questions-from <scope>` (+ `--rewrite`, `-o`).
    pub questions_from: Option<String>,
    pub rewrite: bool,
    /// 3.23 RESRCH-LOOP (LOOP-E) — `--event <fact>` with `--book`, `--track`, `--start`.
    pub event: Option<String>,
    pub book: Option<String>,
    pub track: Option<String>,
    pub start: Option<String>,
    /// 3.23 RESRCH-LOOP (LOOP-F) — `--about <name>` (+ `--json`), `--reindex-mentions`.
    pub about: Option<String>,
    pub reindex_mentions: bool,
    /// 3.23 (RESRCH-5 R5-F twin) — `--deadsources [--json]`: the headless `/deadsources`.
    pub deadsources: bool,
    /// 3.24 RESRCH-ANSWER (ANSWER-C) — `--drift [scope]` (+ `--auto-clear`, `--dry-run`, `--json`).
    pub drift: Option<String>,
    pub auto_clear: bool,
    pub dry_run: bool,
    /// 3.24 RESRCH-ANSWER-D — `--anachronism [scope]`: the headless `/anachronism`.
    pub anachronism: Option<String>,
    /// 3.25 READ-E — `--deep` with `--anachronism`: the per-chapter provider pass.
    pub deep: bool,
    /// 3.26 LP-E — `--language` with `--anachronism`: the project languages' stage.
    pub language_stage: bool,
    /// 3.24 RESRCH-ANSWER-F — `--check`: the health gate and its knobs.
    pub check: bool,
    pub probe: bool,
    pub aging_days: Option<i64>,
    pub max_unsupported: Option<usize>,
    pub max_stale: Option<usize>,
    pub max_dead: Option<usize>,
    pub max_contradictions: Option<usize>,
    /// 3.27 RS-L — `--max-retracted` with `--check`.
    pub max_retracted: Option<usize>,
    /// 3.24 RESRCH-ANSWER-E — `--upgrade [all|PATH]` (+ `--max N`, `--dry-run`, `--json`).
    pub upgrade: Option<String>,
    pub max: Option<usize>,
}

/// Launch the Research Assistant, or run a non-interactive thread operation.
pub(crate) fn run(project: &Path, inv: ResearchInvocation) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized().map_err(anyhow::Error::from)?;
    let cfg = Config::load_layered(&layout.config_path()).map_err(anyhow::Error::from)?;

    // Non-interactive paths (R-P19 fleshes these out over the thread store).
    if let Some(path) = inv.import.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::import_cli(&layout, &cfg, &store, path);
    }
    if let Some(folder) = inv.sync.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return sync_cli(&layout, &cfg, &store, folder);
    }
    if let Some(target) = inv.fulltext.as_deref().filter(|_| inv.snowball.is_none()) {
        if target.trim().is_empty() {
            anyhow::bail!(
                "--fulltext needs a paper (a DOI, OpenAlex W-id, arXiv id or title), \
                 or --snowball <seed> to read the seed's open-access neighbours"
            );
        }
        if inv.max.is_some() {
            anyhow::bail!("--max with --fulltext applies to --snowball <seed> --fulltext only");
        }
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return fulltext::fulltext_cli(&layout, &cfg, &store, target, inv.json);
    }
    if let Some(source) = inv.claims.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return claims::claims_cli(&layout, &cfg, &store, source, inv.section.as_deref(), inv.max, inv.dry_run, inv.json);
    }
    if let Some(path) = inv.zotero.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return zotero::zotero_cli(&layout, &cfg, &store, path, inv.collection.as_deref(), inv.dry_run, inv.zotero_update, inv.json);
    }
    if let Some(query) = inv.gutenberg.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::gutenberg_cli(&layout, &cfg, &store, query);
    }
    if let Some(query) = inv.archive.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::archive_cli(&layout, &cfg, &store, query);
    }
    if let Some(query) = inv.wikisource.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::wikisource_cli(&layout, &cfg, &store, query);
    }
    if let Some(query) = inv.bible.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::scripture_cli(&layout, &cfg, &store, scripture::Work::Bible, query);
    }
    if let Some(query) = inv.quran.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::scripture_cli(&layout, &cfg, &store, scripture::Work::Quran, query);
    }
    if let Some(query) = inv.bookofmormon.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::scripture_cli(&layout, &cfg, &store, scripture::Work::BookOfMormon, query);
    }
    if inv.contradict {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::contradict_cli(&layout, &cfg, &store, false);
    }
    if inv.converge {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::contradict_cli(&layout, &cfg, &store, true);
    }
    // 3.23 RESRCH-LOOP — the paragraph → fact link from the shell.
    if let Some(pair) = inv.cite.as_deref() {
        let [para, fact] = pair else { anyhow::bail!("--cite takes exactly two values: <paragraph> <fact>") };
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::cite_cli(&layout, &store, para, fact);
    }
    if let Some(pair) = inv.uncite.as_deref() {
        let [para, fact] = pair else { anyhow::bail!("--uncite takes exactly two values: <paragraph> <fact>") };
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::uncite_cli(&layout, &store, para, fact);
    }
    if let Some(fact) = inv.used.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::used_cli(&layout, &store, fact, inv.json);
    }
    if inv.reindex_mentions {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::reindex_cli(&layout, &store);
    }
    if let Some(name) = inv.about.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::about_cli(&layout, &store, name, inv.json);
    }
    if let Some(fact) = inv.event.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        let opts = manuscript::EventOptions {
            book: inv.book.as_deref(),
            track: inv.track.as_deref(),
            start: inv.start.as_deref(),
        };
        return manuscript::event_cli(&layout, &cfg, &store, fact, opts);
    }
    if let Some(scope) = inv.questions_from.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::questions_cli(&layout, &cfg, &store, scope, inv.out.as_deref(), inv.rewrite);
    }
    if let Some(days) = inv.stale {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::stale_cli(&layout, &store, days);
    }
    if let Some(scope) = inv.drift.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return drift::drift_cli(&layout, &cfg, &store, scope, inv.auto_clear, inv.dry_run, inv.json);
    }
    if let Some(scope) = inv.anachronism.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        if inv.language_stage {
            return anachronism_lang::cli(&layout, &cfg, &store, scope, inv.json);
        }
        return anachronism::anachronism_cli(&layout, &cfg, &store, scope, inv.deep, inv.max, inv.dry_run, inv.json);
    }
    if let Some(target) = inv.upgrade.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return upgrade::upgrade_cli(&layout, &cfg, &store, target, inv.max.unwrap_or(upgrade::DEFAULT_MAX), inv.dry_run, inv.json);
    }
    if inv.check {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        let thresholds = check::Thresholds {
            unsupported: inv.max_unsupported,
            stale: inv.max_stale,
            dead: inv.max_dead,
            contradictions: inv.max_contradictions,
            retracted: inv.max_retracted,
        };
        return check::check_cli(&layout, &cfg, &store, inv.probe, inv.aging_days.unwrap_or(check::DEFAULT_AGING_DAYS), thresholds, inv.json);
    }
    if let Some(scope) = inv.unsupported.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return manuscript::unsupported_cli(&layout, &cfg, &store, scope, inv.json);
    }
    if inv.deadsources {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return deadlinks::deadsources_cli(&layout, &store, inv.json);
    }
    if let Some(topic) = inv.socrates.as_deref() {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::socrates_cli(&layout, &cfg, &store, topic);
    }
    if inv.report {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return app::report_cli(&layout, &cfg, &store);
    }
    if inv.bibliography {
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        let hierarchy = Hierarchy::load(&store).map_err(anyhow::Error::from)?;
        let entries = app::collect_research_bibentries(&store, &hierarchy);
        let (bibtex, n) = crate::sources::compile_bibtex(&entries);
        match inv.out.as_deref() {
            Some(p) => {
                std::fs::write(p, &bibtex).map_err(|e| anyhow::anyhow!("write {p}: {e}"))?;
                eprintln!("wrote {n} entr{} → {p}", if n == 1 { "y" } else { "ies" });
            }
            None => print!("{bibtex}"),
        }
        return Ok(());
    }
    // `--confidence` is shared by `--batch` (default 0.7) and `--agentic`
    // (default 0.6; audit C9 — it used to be ignored there).
    if let Some(t) = inv.confidence {
        if !t.is_finite() || !(0.0..=1.0).contains(&t) {
            return Err(anyhow::anyhow!("--confidence must be a number between 0.0 and 1.0 (got {t})"));
        }
    }
    if let Some(bpath) = inv.batch.as_deref() {
        let threshold = inv.confidence.unwrap_or(0.7);
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return batch::run(&layout, &cfg, &store, bpath, inv.auto_confirm, threshold, inv.out.as_deref());
    }
    // RESRCH-6 — `--agentic <topic>`: autonomous deep research → Facts book.
    if let Some(topic) = inv.agentic.as_deref() {
        let threshold = inv.confidence.unwrap_or(agentic::CONFIDENCE_THRESHOLD);
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return agentic::run(&layout, &cfg, &store, topic, threshold, inv.out.as_deref());
    }
    // RESRCH-6 (snowball) — `--snowball <seed>`: follow a paper's citations.
    if let Some(seed) = inv.snowball.as_deref() {
        // READ-F — `--fulltext` here is a bare switch: the seed is the paper.
        let read = match inv.fulltext.as_deref() {
            None => None,
            Some(t) if t.trim().is_empty() => Some(inv.max.unwrap_or(snowball::DEFAULT_READ_MAX)),
            Some(t) => anyhow::bail!(
                "with --snowball, --fulltext takes no value (got `{t}`): it reads the seed's open-access \
                 neighbours — run `--fulltext {t}` on its own to read one paper"
            ),
        };
        let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
        return snowball::run(&layout, &cfg, &store, seed, inv.out.as_deref(), read);
    }
    if inv.list_threads {
        return app::list_threads_cli(&layout, inv.format.as_deref());
    }
    if let Some(name) = inv.export_thread.as_deref() {
        return app::export_thread_cli(&layout, name, inv.format.as_deref(), inv.out.as_deref());
    }

    let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
    let hierarchy = Hierarchy::load(&store).map_err(anyhow::Error::from)?;

    // R3-D — re-import any synced folder whose newest file changed since last sync.
    let sync_notice = reimport_changed_folders(&layout, &cfg, &store);

    launch_tui(layout, cfg, store, hierarchy, inv.thread, sync_notice)
}

/// R3-D — `--sync <folder>`: import the folder now and, only once that succeeded,
/// register it as synced-now. (Registering first would stamp a folder whose
/// import failed as up to date, so the launch-time re-import would skip it.)
fn sync_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, folder: &str) -> Result<()> {
    let abs = sync::canonical_folder(folder);
    // Stamp before the import so a file touched mid-import still counts as changed.
    let now = chrono::Utc::now().timestamp();
    app::import_cli(layout, cfg, store, &abs)?;
    sync::SyncManifest::register(layout, &abs, now)?;
    println!("synced folder registered — re-imported on change at each launch");
    Ok(())
}

/// R3-D — on launch, re-import registered folders whose newest importable file is
/// newer than the last sync (idempotent; folder import refreshes same-named
/// sources). Best-effort — never blocks launch.
///
/// 3.23 (audit S4) — the manifest is a sidecar that travels with the project,
/// so in a project that is not trusted (`inkhaven trust`) only folders inside
/// the project tree are re-imported automatically; a folder elsewhere on the
/// machine is skipped and reported, and `inkhaven research --sync <folder>`
/// imports it again on request. A trusted project re-imports every folder.
/// Returns a status line for the TUI when something was skipped.
fn reimport_changed_folders(layout: &ProjectLayout, cfg: &Config, store: &Store) -> Option<String> {
    let manifest = sync::SyncManifest::load(layout);
    let trusted = crate::project_trust::is_trusted(&layout.root);
    let root = layout.root.canonicalize().unwrap_or_else(|_| layout.root.clone());
    let mut skipped: Vec<String> = Vec::new();
    for (abs, last_sync) in &manifest.folders {
        let path = std::path::Path::new(abs);
        if !path.is_dir() {
            continue;
        }
        if sync::newest_mtime(path) <= *last_sync {
            continue;
        }
        if !trusted && !sync::folder_is_inside(path, &root) {
            tracing::warn!(
                target: "inkhaven::security",
                "research sync: `{abs}` changed but lies outside an untrusted project — not re-imported \
                 (run `inkhaven research --sync {abs:?}` or `inkhaven trust --grant`)"
            );
            skipped.push(abs.clone());
            continue;
        }
        if app::import_cli(layout, cfg, store, abs).is_ok() {
            sync::SyncManifest::mark_synced(layout, abs, chrono::Utc::now().timestamp());
        }
    }
    if skipped.is_empty() {
        None
    } else {
        Some(format!(
            "{} synced folder(s) outside this untrusted project changed and were not re-imported — \
             `inkhaven research --sync <folder>` to import, or `inkhaven trust --grant`",
            skipped.len()
        ))
    }
}

/// Set up the terminal, run the event loop, and restore the terminal on exit
/// (or panic). Mirrors the writing TUI's lifecycle, minus mouse capture (the
/// research mode is keyboard-only).
fn launch_tui(
    layout: ProjectLayout,
    cfg: Config,
    store: Store,
    hierarchy: Hierarchy,
    thread: Option<String>,
    initial_status: Option<String>,
) -> Result<()> {
    // The raw-mode / alternate-screen lifecycle + crash-restore hook are shared
    // with the other companion TUIs; only the picker + app wiring is ours.
    crate::tui_host::with_terminal(|terminal| {
        // R-P3: resolve which thread to open (the picker fires for >1 thread when
        // no --thread was given). `None` → the user cancelled; exit cleanly.
        match picker::resolve_thread(terminal, &layout, thread)? {
            Some(name) => {
                let mut app = ResearchApp::new(layout, cfg, store, hierarchy, Some(name))?;
                if initial_status.is_some() {
                    app.status_message = initial_status;
                }
                app.run(terminal)
            }
            None => Ok(()),
        }
    })
}
