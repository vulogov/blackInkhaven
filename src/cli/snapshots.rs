//! 3.22 — `inkhaven snapshots …`: the project-wide snapshot ledger from the
//! CLI. `list` prints every snapshot (or only the orphans); `prune` deletes
//! the orphans — snapshots whose paragraph no longer exists.
//!
//! `inkhaven delete` keeps a deleted paragraph's snapshots on purpose: the
//! Ctrl+F6 browser lists them under the stored title and is the last place
//! the text can be read back. Prune is the exit once they are no longer
//! wanted; `inkhaven doctor` names them as `orphan-snapshot` (info).

use std::fmt::Write as _;
use std::path::Path;

use crate::cli::SnapshotsCommand;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::{Snapshot, Store};

pub fn run(project: &Path, cmd: SnapshotsCommand) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let store = Store::open(layout.clone(), &cfg)?;
    let h = Hierarchy::load(&store)?;
    match cmd {
        SnapshotsCommand::List { orphans } => {
            print!("{}", render_list(&store, &h, orphans)?);
            Ok(())
        }
        SnapshotsCommand::Prune { yes } => prune(&store, &h, yes),
    }
}

/// Every snapshot with its stored paragraph title and whether its paragraph
/// is gone, newest first. `orphans_only` keeps the orphans.
pub(crate) fn collect(
    store: &Store,
    h: &Hierarchy,
    orphans_only: bool,
) -> Result<Vec<(String, Snapshot, bool)>> {
    let mut rows: Vec<(String, Snapshot, bool)> = store
        .list_all_snapshots()?
        .into_iter()
        .map(|(title, s)| {
            let orphan = h.get(s.parent_id).is_none();
            (title, s, orphan)
        })
        .filter(|(_, _, orphan)| *orphan || !orphans_only)
        .collect();
    rows.sort_by(|a, b| b.1.created_at.cmp(&a.1.created_at));
    Ok(rows)
}

/// The `list` output as one string (testable without stdout).
pub(crate) fn render_list(store: &Store, h: &Hierarchy, orphans_only: bool) -> Result<String> {
    let rows = collect(store, h, orphans_only)?;
    let mut out = String::new();
    if rows.is_empty() {
        out.push_str(if orphans_only { "(no orphan snapshots)\n" } else { "(no snapshots)\n" });
        return Ok(out);
    }
    for (title, s, orphan) in &rows {
        let _ = writeln!(
            out,
            "{}  {:>6} words  {}{}{}",
            s.created_at.format("%Y-%m-%d %H:%M"),
            s.word_count,
            title,
            if *orphan { "  [orphan]" } else { "" },
            if s.annotation.is_empty() { String::new() } else { format!("  — {}", s.annotation) },
        );
    }
    let orphans = rows.iter().filter(|r| r.2).count();
    let _ = writeln!(
        out,
        "\n{} snapshot(s), {orphans} orphan(s){}",
        rows.len(),
        if orphans > 0 { " — `inkhaven snapshots prune --yes` removes the orphans" } else { "" }
    );
    Ok(out)
}

/// Delete the orphan snapshots. Without `--yes`, list them and refuse — the
/// same shape as `inkhaven delete`.
fn prune(store: &Store, h: &Hierarchy, yes: bool) -> Result<()> {
    let orphans = collect(store, h, true)?;
    if orphans.is_empty() {
        println!("no orphan snapshots — nothing to prune");
        return Ok(());
    }
    if !yes {
        for (title, s, _) in &orphans {
            println!(
                "would delete: {} snapshot of `{title}` ({} words)",
                s.created_at.format("%Y-%m-%d %H:%M"),
                s.word_count
            );
        }
        return Err(Error::Store(format!(
            "would delete {} orphan snapshot(s); pass --yes to confirm",
            orphans.len()
        )));
    }
    let mut deleted = 0usize;
    for (title, s, _) in &orphans {
        store.delete_snapshot(s.id)?;
        deleted += 1;
        println!("deleted snapshot of `{title}` ({})", s.created_at.format("%Y-%m-%d %H:%M"));
    }
    println!("pruned {deleted} orphan snapshot(s)");
    Ok(())
}
