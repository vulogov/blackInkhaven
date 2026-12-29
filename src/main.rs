mod ai;
mod assemble;
mod audiobook;
mod backup;
mod bonds;
mod cast;
mod cli;
mod book_rag;
mod graph_rag;
mod config;
mod config_tui;
#[cfg(test)]
mod probe_kit;
mod dayclock;
mod epub_import;
mod conlang;
mod continuity;
mod continuity_bible;
mod crash;
mod disk;
mod fsutil;
mod facts_scan;
mod health;
mod hjson_guard;
mod io_atomic;
mod path_safety;
mod pdf;
mod inner_poet;
mod poetry;
mod prompts_tui;
mod echo;
mod epub;
mod error;
mod export;
mod git;
mod grammar;
mod language_entry;
mod linguistic;
mod worldbuilder;
mod book_digest;
mod manuscript;
mod modal_fit;
mod pane;
mod world;
mod argue;
mod book_index;
mod index_locorum;
mod docs;
mod xref;
mod xml_text;
mod typst_universe;
mod intent;
mod inner_socrates;
mod inner_editor;
mod inner_grounding;
mod sources;
mod glossary;
mod planning;
mod editorial;
mod triage;
mod revision;
mod drift;
// NARR-1 — narrative-voice (`prose`) profiling (CLI / Bund / TUI).
mod prose;
// DIALOG-1 — dialogue quality & attribution engine.
mod dialogue;
mod chorus;
mod inner_stylist;
mod continuity_intel;
mod lector;
mod redline;
// CHRONICLE-1 (2.5) — the draft-history intelligence.
mod chronicle;
// KEN-1 (2.6) — epistemic continuity: who knows what, when.
mod ken;
// CANON-LEDGER-1 (CL-P0) — the story's development-history ledger, on smysl.
mod canon;
// CHAR-1 — character arc tracking.
mod character;
// HAIKU-1 — zero-AI startup / new-paragraph / on-demand haiku.
mod haiku;
// INNER-THEOLOGIAN-1 — tradition-neutral moral/theological reader.
mod inner_theologian;
mod inner_rigor;
mod index_verborum;
// MYTH-1 — mythological & symbolic pattern library. Built across M-P0…M-P15;
// gated until the store / scan / CLI consume the types.
mod myth;
#[allow(dead_code, unused_imports)]
mod research;
mod world_report;
mod speech;
mod progress;
mod replace;
mod submission_gen;
mod submissions;
mod project;
mod project_lock;
mod project_trust;
mod scripting;
mod scrivener;
mod storage;
mod story_view;
mod store;
mod tension;
mod system_tree;
mod text;
mod timeline;
mod tui;
mod tui_host;
mod typst_check;
mod wordnet;
mod typst_compile;
mod typst_inprocess;
mod typst_paragraph_render;
mod typst_prose;
mod typst_world;

use clap::Parser;

fn main() {
    // Install the crash-report panic hook before
    // anything else.  Catches panics in CLI
    // subcommands, TUI startup, runtime init — every
    // code path.  TUI later registers its terminal-
    // restore closure via crash::set_terminal_restore.
    crash::install_panic_hook();

    let cli = cli::Cli::parse();

    // Tracing routing depends on the subcommand. TUI sessions must NOT
    // write to stderr — any log line printed mid-frame corrupts ratatui's
    // back-buffer (we'd see ghost panes or stray text inside the rendered
    // grid). Route TUI logs to a per-project file and keep CLI logs on
    // stderr where they're useful.
    // `Command::Config` and `Command::PromptsEditor` are
    // also TUIs (standalone HJSON / prompts editors) —
    // same stderr-quiet logging requirement as the main
    // editor.
    let is_tui = matches!(
        &cli.command,
        None | Some(cli::Command::Tui)
            | Some(cli::Command::Config)
            | Some(cli::Command::PromptsEditor)
            // 1.5.0 RESRCH-1 — `inkhaven research` is a full-screen TUI too, so
            // its logs (and genai's) must go to the file, never stderr, or they
            // scribble over the alt-screen.
            | Some(cli::Command::Research { .. })
            // 1.7 LING-1 — `inkhaven linguistic` is a full-screen TUI too.
            | Some(cli::Command::Linguistic { .. })
            // WBLD-1 — `inkhaven worldbuilder` is a full-screen TUI too.
            | Some(cli::Command::Worldbuilder { .. })
    );
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("inkhaven=info,warn"));
    if is_tui {
        let log_path = tui_log_path(cli.project.as_deref());
        // Best-effort file open; fall back to stderr-less /dev/null if the
        // path can't be created (read-only project dir, full disk, etc.) —
        // logs are diagnostic, not load-bearing.
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok();
        if let Some(file) = file {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .init();
        } else {
            // Last resort: drop logs entirely. We don't want stderr writes
            // bleeding into the TUI.
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::sink)
                .init();
        }
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .init();
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("inkhaven: could not start tokio runtime: {e}");
            std::process::exit(1);
        }
    };
    let _guard = rt.enter();

    match cli.run() {
        Ok(()) => {}
        Err(e) => {
            // anyhow's `{:#}` chains causes without showing the backtrace.
            eprintln!("inkhaven: {e:#}");
            std::process::exit(1);
        }
    }
}

/// Where to write TUI session logs. Lives inside the project directory so
/// it's tied to the work being edited and easy to gitignore. Falls back to
/// the system temp dir if no `--project` was passed (the TUI will still try
/// to open `.` and may succeed).
fn tui_log_path(project: Option<&std::path::Path>) -> std::path::PathBuf {
    match project {
        Some(p) => p.join(".inkhaven.log"),
        None => std::env::current_dir()
            .unwrap_or_else(|_| std::env::temp_dir())
            .join(".inkhaven.log"),
    }
}
