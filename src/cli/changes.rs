//! 3.27 RS-B — `inkhaven changes`: what changed in the manuscript since a
//! milestone, a date, a git ref or the last Editorial Pass.

use std::path::Path;

use crate::error::{Error, Result};
use crate::revision::{self, Baseline, ChangeSet};

/// Resolve `--since` (or the default: the latest milestone, else the last run).
pub fn resolve_baseline(project: &Path, since: Option<&str>, book_name: Option<&str>) -> Result<Baseline> {
    let book_slug = revision::book_slug(project, book_name)?;
    let chronicle = crate::chronicle::store::ChronicleStore::open_for_project(project).ok();
    let is_milestone = |l: &str| {
        chronicle
            .as_ref()
            .and_then(|c| c.by_label(l, book_slug.as_deref()).ok().flatten())
            .is_some()
    };
    match since {
        Some(s) => revision::parse_since(s, chrono::Utc::now(), is_milestone, |r| {
            revision::git_ref_exists(project, r)
        })
        .map_err(|e| Error::Store(format!("changes: {e}"))),
        None => {
            if let Some(m) = chronicle.as_ref().and_then(|c| c.latest(book_slug.as_deref()).ok().flatten()) {
                return Ok(Baseline::Milestone(m.label));
            }
            if revision::load_last_run(project).is_some() {
                return Ok(Baseline::LastRun);
            }
            Err(Error::Store(
                "changes: nothing to compare with yet — mark a milestone (`inkhaven chronicle mark <label>`), \
                 run `inkhaven edit`, or pass --since <date|git ref>"
                    .into(),
            ))
        }
    }
}

/// 3.27 RS-C — the scope a reader's `--since` run reports against, or `None`
/// without `--since`. Opens (and closes) its own store, so call it before the
/// reader opens one. Prints the run's header line to stderr.
pub fn delta_scope(
    project: &Path,
    since: Option<&str>,
    book_name: Option<&str>,
    reader: &str,
) -> Result<Option<revision::DeltaScope>> {
    let Some(since) = since else { return Ok(None) };
    let baseline = resolve_baseline(project, Some(since), book_name)?;
    let set = revision::changes_since(project, &baseline, book_name)?;
    let layout = crate::project::ProjectLayout::new(project);
    let cfg = crate::config::Config::load_layered(&layout.config_path())?;
    let store = crate::store::Store::open(layout.clone(), &cfg)?;
    let h = crate::store::hierarchy::Hierarchy::load(&store)?;
    let scope = revision::DeltaScope::build(&layout, &h, &set);
    if crate::pane::output::active().is_none() {
        eprintln!("{}", scope.header(reader));
    }
    Ok(Some(scope))
}

pub fn run(project: &Path, since: Option<&str>, book_name: Option<&str>, json: bool) -> Result<()> {
    let baseline = resolve_baseline(project, since, book_name)?;
    let set = revision::changes_since(project, &baseline, book_name)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&set).unwrap_or_default());
        return Ok(());
    }
    print_set(&set);
    Ok(())
}

fn words(c: &revision::Changed) -> String {
    match (c.words_before, c.words_after) {
        (Some(b), Some(a)) if a != b => format!("  {b}→{a} words"),
        (None, Some(a)) => format!("  {a} words"),
        (Some(b), None) => format!("  {b} words"),
        _ => String::new(),
    }
}

fn print_set(set: &ChangeSet) {
    println!("changes since {}", set.since);
    if !set.exact {
        println!("  (by edit time / file: added, removed and moved paragraphs may not all show)");
    }
    if set.is_empty() {
        println!("\n  nothing changed");
        return;
    }
    println!();
    for d in set.chapters.iter().filter(|d| d.added + d.edited + d.removed + d.moved > 0) {
        let delta = match d.words_before {
            Some(b) => {
                let diff = d.words_after as i64 - b as i64;
                format!("{b}→{} words ({diff:+})", d.words_after)
            }
            None => format!("{} words", d.words_after),
        };
        let mut parts = Vec::new();
        for (n, w) in [(d.added, "added"), (d.edited, "edited"), (d.removed, "removed"), (d.moved, "moved in")] {
            if n > 0 {
                parts.push(format!("{n} {w}"));
            }
        }
        println!("  {:<28} {:<26} {}", truncate(&d.chapter, 28), delta, parts.join(", "));
    }
    for (title, list) in [("added", &set.added), ("edited", &set.edited), ("removed", &set.removed), ("moved", &set.moved)] {
        if list.is_empty() {
            continue;
        }
        println!("\n  {title} ({}):", list.len());
        for c in list {
            let from = c.from_chapter.as_ref().map(|f| format!("  (from {f})")).unwrap_or_default();
            let chapter = if c.chapter.is_empty() { String::new() } else { format!("{} · ", c.chapter) };
            println!("    {chapter}{}{}{from}", c.title, words(c));
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    }
}
