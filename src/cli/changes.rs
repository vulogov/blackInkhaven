//! 3.27 RS-B — `inkhaven changes`: what changed in the manuscript since a
//! milestone, a date, a git ref or the last Editorial Pass.

use std::path::Path;

use crate::error::{Error, Result};
use crate::revision::{self, Baseline, ChangeSet};

/// Resolve `--since` (or the default: the latest milestone, else the last run).
pub fn resolve_baseline(project: &Path, since: Option<&str>, book_name: Option<&str>) -> Result<Baseline> {
    let book_slug = revision::book_slug(project, book_name)?;
    let chronicle = crate::chronicle::store::ChronicleStore::open_for_project(project).ok();
    // A label marked in any scope parses as a milestone; resolving it then
    // insists on this scope and names the right one (audit 3.27 C5).
    let is_milestone = |l: &str| chronicle.as_ref().and_then(|c| c.by_label(l, None).ok().flatten()).is_some();
    match since {
        Some(s) => revision::parse_since(s, chrono::Utc::now(), is_milestone, |r| {
            revision::git_ref_exists(project, r)
        })
        .map_err(|e| Error::Store(format!("changes: {e}"))),
        None => {
            if let Some(m) = chronicle.as_ref().and_then(|c| c.latest_in(book_slug.as_deref()).ok().flatten()) {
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

/// 3.27 RS-D — `inkhaven changes --report`: what the revision did to the
/// readers' verdict. With `fail_on`, exits 1 when a finding at or above that
/// severity was introduced.
pub fn report(
    project: &Path,
    since: Option<&str>,
    book_name: Option<&str>,
    json: bool,
    fail_on: Option<&str>,
) -> Result<()> {
    let baseline = resolve_baseline(project, since, book_name)?;
    let r = revision::report::build(project, &baseline, book_name)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
    } else {
        for line in report_lines(&r) {
            println!("{line}");
        }
    }
    if let Some(sev) = fail_on {
        // Audit 3.27 C7: no recorded findings means nothing was compared —
        // a gate must not pass on that.
        if r.findings_from.is_none() {
            return Err(Error::Store(format!(
                "changes: --fail-on-introduced has nothing to compare: {} recorded no findings — \
                 mark a milestone (`inkhaven chronicle mark <label>`) or run a full `inkhaven edit` first",
                r.since
            )));
        }
        let n = r.introduced_at_least(sev);
        if n > 0 {
            return Err(Error::Store(format!("changes: {n} finding(s) at or above `{sev}` introduced since {}", r.since)));
        }
    }
    Ok(())
}

fn sev_icon(s: &str) -> &'static str {
    match s {
        "error" => "\u{2717}",
        "warn" => "\u{26a0}",
        _ => "\u{b7}",
    }
}

/// The report as text lines (shared with the TUI's CHRONICLE view).
pub fn report_lines(r: &revision::report::Report) -> Vec<String> {
    let mut out = vec![format!("Regression report \u{2014} since {}", r.since)];
    match &r.findings_from {
        None => {
            out.push("  no findings were recorded at that point \u{2014} mark a milestone (`inkhaven chronicle mark`)".into());
            out.push("  or run `inkhaven edit` to have something to compare with next time".into());
        }
        Some(from) => {
            if !from.starts_with("milestone \"") || from.contains("(the latest mark") {
                out.push(format!("  findings compared with {from}"));
            }
            let by = |rows: &[revision::report::Row]| rows.iter().filter(|x| x.by_edits).count();
            out.push(String::new());
            out.push(format!(
                "  \u{25b2} {} introduced ({} by your edits)   \u{2713} {} cleared ({} by your edits)   \u{b7} {} persist",
                r.introduced.len(),
                by(&r.introduced),
                r.cleared.len(),
                by(&r.cleared),
                r.persisted
            ));
            for (title, rows) in [("introduced", &r.introduced), ("cleared", &r.cleared)] {
                if rows.is_empty() {
                    continue;
                }
                out.push(String::new());
                out.push(format!("  {title}:"));
                for x in rows.iter() {
                    let who = if x.by_edits { "by your edits" } else { "elsewhere" };
                    let loc = x.location.as_deref().unwrap_or("\u{2014}");
                    out.push(format!("    {} {:<12} {:<12} {:<13} {}", sev_icon(&x.severity), x.category, loc, who, x.message));
                }
            }
        }
    }
    if let Some(t) = &r.threads {
        if !t.opened.is_empty() || !t.closed.is_empty() {
            out.push(String::new());
            out.push("  threads:".into());
            for th in &t.opened {
                out.push(format!("    + opened  {th}"));
            }
            for th in &t.closed {
                out.push(format!("    \u{2713} closed  {th}"));
            }
        }
    }
    if let Some(v) = &r.voices {
        if !v.is_empty() {
            out.push(String::new());
            out.push("  voices that moved:".into());
            for s in v {
                let axes: Vec<String> =
                    s.axes.iter().map(|a| format!("{} {:.2}\u{2192}{:.2}", a.axis, a.before, a.after)).collect();
                out.push(format!("    {} ({:.0}% off their voice at the baseline): {}", s.character, s.shift * 100.0, axes.join(", ")));
                if s.chapters.is_empty() {
                    out.push("      no changed chapter has enough of their dialogue to say where".into());
                } else {
                    let ch: Vec<String> = s.chapters.iter().map(|b| format!("ch.{} {}", b.chapter, b.title)).collect();
                    out.push(format!("      most changed in: {}", ch.join(", ")));
                }
            }
        }
    }
    let moved: Vec<&revision::ChapterDelta> =
        r.chapters.iter().filter(|d| d.added + d.edited + d.removed + d.moved > 0).collect();
    if !moved.is_empty() {
        out.push(String::new());
        out.push("  words:".into());
        for d in moved {
            let w = match d.words_before {
                Some(b) => format!("{b}\u{2192}{} ({:+})", d.words_after, d.words_after as i64 - b as i64),
                None => format!("{} now", d.words_after),
            };
            out.push(format!("    {:<28} {w}", d.chapter));
        }
    }
    if r.threads.is_none() && r.voices.is_none() && r.findings_from.is_some() {
        out.push(String::new());
        out.push("  (threads and voices are recorded by `chronicle mark` from 3.27 on)".into());
    }
    out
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
