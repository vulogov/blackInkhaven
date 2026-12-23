//! LING-1 L-P0 — the Linguistic companion (`inkhaven linguistic`).
//!
//! A full-screen TUI, sibling to the Research companion, for developing,
//! verifying, analysing and researching a project's constructed languages. It
//! rides the shared [`crate::tui_host`] shell (terminal lifecycle + event loop)
//! and the shared [`crate::system_tree`] left-pane tree, scoped to the
//! `Language` system book.
//!
//! It opens the Languages book, shows the tree and previews the selected node.
//! The analysis verbs are in: metrics (L-P2) and the typology report (L-P3)
//! in the right pane, the Oracle as `/check` and `/clause` in the chat. The
//! AI chat is grounded in the selected language's model (3.26 LP-F: a
//! structured summary, every proposed form checked, one repair turn). The `/paradigm`, `/gloss`, `/sketch` … commands
//! run the `inkhaven language …` handlers in the Preview pane, and that CLI
//! family remains the non-interactive host for everything.

use std::path::Path;

use anyhow::Result;

use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::Store;

mod app;
mod grounding;
mod session;

pub use app::LinguisticApp;

/// Arguments for `inkhaven linguistic` (kept minimal for L-P0; grows with the
/// non-interactive paths in later waves).
#[derive(Debug, Default)]
pub struct LinguisticInvocation {
    /// `--language <name>`: open with this language selected. Without it, the
    /// tree opens at the Languages book root.
    pub language: Option<String>,
    /// `--session <name>`: open (or create) a named chat session. Defaults to
    /// `default`.
    pub session: Option<String>,
}

/// Entry point for the `linguistic` subcommand.
pub(crate) fn run(project: &Path, inv: LinguisticInvocation) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized().map_err(anyhow::Error::from)?;
    let cfg = Config::load_layered(&layout.config_path()).map_err(anyhow::Error::from)?;
    let store = Store::open(layout.clone(), &cfg).map_err(anyhow::Error::from)?;
    let hierarchy = Hierarchy::load(&store).map_err(anyhow::Error::from)?;

    launch_tui(layout, cfg, store, hierarchy, inv)
}

fn launch_tui(
    layout: ProjectLayout,
    cfg: Config,
    store: Store,
    hierarchy: Hierarchy,
    inv: LinguisticInvocation,
) -> Result<()> {
    // Shared lifecycle: raw mode + alternate screen + crash-restore, restored
    // however the body returns.
    crate::tui_host::with_terminal(|terminal| {
        let mut app = LinguisticApp::new(layout, cfg, store, hierarchy, inv)?;
        app.run(terminal)
    })
}
