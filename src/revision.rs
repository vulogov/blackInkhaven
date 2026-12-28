//! 3.27 RS-B — the change set: what changed in the manuscript since a point.
//!
//! A point (a *baseline*) is one of:
//! - a CHRONICLE milestone — exact, from the paragraph hashes recorded at
//!   `chronicle mark` (3.27+). A milestone marked before 3.27 has none, and
//!   falls back to edit times against the milestone's time (D2);
//! - a date or a duration (`2026-12-20`, `3d`, `12h`, `2w`) — by each
//!   paragraph's `modified_at`, so it can name edited paragraphs but not
//!   removed or moved ones;
//! - a git ref — by `git diff --name-status` over the paragraph files plus
//!   untracked ones;
//! - `last-run` — exact, from the paragraph hashes saved by the previous
//!   Editorial Pass (`inkhaven edit` or `Ctrl+V Shift+R`).
//!
//! The comparison works on [`Stamp`]s: one per user-book paragraph, holding
//! the FNV-1a hash of its text ([`crate::editorial::text_fp`]), its words, and
//! its top-level chapter. Pure functions do the diffing; the IO lives in
//! [`current`], [`save_last_run_with`] / [`load_last_run`] and [`git_changes`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

pub mod delta;
pub mod report;
pub use delta::DeltaScope;

/// One paragraph's identity and content hash at a point in time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub id: Uuid,
    /// The paragraph's title (a short label for reports).
    pub title: String,
    /// The top-level chapter it sits in (`None` = directly under the book).
    pub chapter: Option<Uuid>,
    pub chapter_title: String,
    pub hash: u64,
    pub words: u64,
}

/// A paragraph now: its stamp plus what the time and git baselines need.
#[derive(Debug, Clone)]
pub struct Current {
    pub stamp: Stamp,
    pub file: Option<String>,
    pub modified_at: DateTime<Utc>,
}

/// Where a change set is measured from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Baseline {
    LastRun,
    Milestone(String),
    Time(DateTime<Utc>),
    Git(String),
}

/// One changed paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Changed {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    pub title: String,
    pub chapter: String,
    /// For a moved paragraph, the chapter it came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_chapter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words_before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words_after: Option<u64>,
}

/// Per-chapter totals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ChapterDelta {
    pub chapter: String,
    /// `None` when the baseline does not know the old text (date, git).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words_before: Option<u64>,
    pub words_after: u64,
    pub added: usize,
    pub edited: usize,
    pub removed: usize,
    pub moved: usize,
}

/// What changed since a baseline.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ChangeSet {
    /// Human description of the baseline (`milestone "draft-2"`, `since 3d`, …).
    pub since: String,
    /// `milestone` | `last-run` | `date` | `git`.
    pub basis: String,
    /// True when added / removed / moved are known, not just edits.
    pub exact: bool,
    pub added: Vec<Changed>,
    pub edited: Vec<Changed>,
    pub removed: Vec<Changed>,
    pub moved: Vec<Changed>,
    pub chapters: Vec<ChapterDelta>,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.edited.is_empty() && self.removed.is_empty() && self.moved.is_empty()
    }

    /// Paragraphs that exist now and changed (added, edited or moved) — the
    /// set RS-C's delta runs report against.
    pub fn touched(&self) -> HashSet<Uuid> {
        self.added.iter().chain(&self.edited).chain(&self.moved).filter_map(|c| c.id).collect()
    }
}

fn changed(s: &Stamp, before: Option<&Stamp>, after: Option<&Stamp>) -> Changed {
    Changed {
        id: Some(s.id),
        title: s.title.clone(),
        chapter: s.chapter_title.clone(),
        from_chapter: None,
        words_before: before.map(|b| b.words),
        words_after: after.map(|a| a.words),
    }
}

/// Per-chapter totals, in the order chapters appear now (removed-only chapters last).
fn chapter_deltas(set: &ChangeSet, before: Option<&[Stamp]>, now: &[Stamp]) -> Vec<ChapterDelta> {
    let mut order: Vec<String> = Vec::new();
    let mut map: BTreeMap<String, ChapterDelta> = BTreeMap::new();
    let slot = |title: &str, order: &mut Vec<String>| -> String {
        if !order.iter().any(|t| t == title) {
            order.push(title.to_string());
        }
        title.to_string()
    };
    for s in now {
        let k = slot(&s.chapter_title, &mut order);
        let d = map.entry(k.clone()).or_insert_with(|| ChapterDelta { chapter: k, ..Default::default() });
        d.words_after += s.words;
    }
    if let Some(before) = before {
        for s in before {
            let k = slot(&s.chapter_title, &mut order);
            let d = map.entry(k.clone()).or_insert_with(|| ChapterDelta { chapter: k, ..Default::default() });
            *d.words_before.get_or_insert(0) += s.words;
        }
        for d in map.values_mut() {
            d.words_before.get_or_insert(0);
        }
    }
    for (list, f) in [
        (&set.added, 0usize),
        (&set.edited, 1),
        (&set.removed, 2),
        (&set.moved, 3),
    ] {
        for c in list {
            let k = slot(&c.chapter, &mut order);
            let d = map.entry(k.clone()).or_insert_with(|| ChapterDelta { chapter: k, ..Default::default() });
            match f {
                0 => d.added += 1,
                1 => d.edited += 1,
                2 => d.removed += 1,
                _ => d.moved += 1,
            }
        }
    }
    order.into_iter().filter_map(|k| map.remove(&k)).collect()
}

/// Exact diff between two stamp sets. Pure.
pub fn diff_exact(before: &[Stamp], now: &[Stamp], since: &str, basis: &str) -> ChangeSet {
    let old: HashMap<Uuid, &Stamp> = before.iter().map(|s| (s.id, s)).collect();
    let new_ids: HashSet<Uuid> = now.iter().map(|s| s.id).collect();
    let mut set = ChangeSet { since: since.into(), basis: basis.into(), exact: true, ..Default::default() };
    for s in now {
        match old.get(&s.id) {
            None => set.added.push(changed(s, None, Some(s))),
            Some(b) => {
                if b.chapter != s.chapter {
                    let mut c = changed(s, Some(b), Some(s));
                    c.from_chapter = Some(b.chapter_title.clone());
                    set.moved.push(c);
                }
                if b.hash != s.hash {
                    set.edited.push(changed(s, Some(b), Some(s)));
                }
            }
        }
    }
    for b in before.iter().filter(|b| !new_ids.contains(&b.id)) {
        set.removed.push(changed(b, Some(b), None));
    }
    set.chapters = chapter_deltas(&set, Some(before), &now.iter().map(|c| c.clone()).collect::<Vec<_>>());
    set
}

/// Edits since a moment, by `modified_at`. Cannot see removals or moves. Pure.
pub fn diff_since_time(now: &[Current], t: DateTime<Utc>, since: &str) -> ChangeSet {
    let mut set = ChangeSet { since: since.into(), basis: "date".into(), exact: false, ..Default::default() };
    for c in now.iter().filter(|c| c.modified_at > t) {
        set.edited.push(changed(&c.stamp, None, Some(&c.stamp)));
    }
    let stamps: Vec<Stamp> = now.iter().map(|c| c.stamp.clone()).collect();
    set.chapters = chapter_deltas(&set, None, &stamps);
    set
}

/// One line of `git diff --name-status` (or an untracked file, as `A`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChange {
    pub status: char,
    pub path: String,
    /// For a rename, the old path.
    pub from: Option<String>,
}

/// Changes since a git ref, over the paragraph files. Pure.
pub fn diff_git(now: &[Current], changes: &[GitChange], since: &str) -> ChangeSet {
    let by_file: HashMap<&str, &Current> =
        now.iter().filter_map(|c| c.file.as_deref().map(|f| (f, c))).collect();
    let mut set = ChangeSet { since: since.into(), basis: "git".into(), exact: false, ..Default::default() };
    // The chapter a path's directory holds now, by any paragraph still there
    // (a renamed paragraph's old chapter; audit 3.27 C35 put the old *path*
    // where a chapter title belongs).
    let chapter_of_dir = |path: &str| -> Option<String> {
        let dir = std::path::Path::new(path).parent()?;
        now.iter()
            .find(|c| c.file.as_deref().and_then(|f| std::path::Path::new(f).parent()) == Some(dir))
            .map(|c| c.stamp.chapter_title.clone())
    };
    for ch in changes {
        match (ch.status, by_file.get(ch.path.as_str())) {
            // Only a paragraph file counts as a removed paragraph, not any
            // tracked file (research notes, the config).
            ('D', _) if !is_paragraph_path(&ch.path) => {}
            ('D', _) => set.removed.push(Changed {
                id: None,
                title: ch.path.clone(),
                chapter: chapter_of_dir(&ch.path).unwrap_or_default(),
                from_chapter: None,
                words_before: None,
                words_after: None,
            }),
            ('A', Some(c)) => set.added.push(changed(&c.stamp, None, Some(&c.stamp))),
            ('R', Some(c)) => {
                let mut x = changed(&c.stamp, None, Some(&c.stamp));
                x.from_chapter = ch.from.as_deref().and_then(chapter_of_dir);
                set.moved.push(x);
            }
            (_, Some(c)) => set.edited.push(changed(&c.stamp, None, Some(&c.stamp))),
            (_, None) => {} // not a paragraph file
        }
    }
    let stamps: Vec<Stamp> = now.iter().map(|c| c.stamp.clone()).collect();
    set.chapters = chapter_deltas(&set, None, &stamps);
    set
}

/// A path under the project's `books/` tree with a paragraph's extension.
fn is_paragraph_path(p: &str) -> bool {
    p.starts_with("books/") && (p.ends_with(".typ") || p.ends_with(".md") || p.ends_with(".j2") || p.ends_with(".jinja"))
}

/// Parse `git diff --name-status -z` output: NUL-separated, paths verbatim
/// (audit 3.27 C37 — without `-z` git quotes a non-ASCII path, which then
/// matched no paragraph file). Pure.
pub fn parse_name_status_z(out: &str) -> Vec<GitChange> {
    let mut v = Vec::new();
    let mut it = out.split('\0').filter(|s| !s.is_empty());
    while let Some(st) = it.next() {
        let Some(status) = st.chars().next() else { continue };
        let Some(a) = it.next() else { break };
        if matches!(status, 'R' | 'C') {
            let Some(b) = it.next() else { break };
            v.push(GitChange { status, path: b.to_string(), from: Some(a.to_string()) });
        } else {
            v.push(GitChange { status, path: a.to_string(), from: None });
        }
    }
    v
}

/// Parse `git diff --name-status` output (tab-separated). Pure. The tests'
/// readable form of [`parse_name_status_z`].
#[cfg(test)]
pub fn parse_name_status(out: &str) -> Vec<GitChange> {
    out.lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let status = parts.next()?.chars().next()?;
            let a = parts.next()?.trim().to_string();
            match parts.next() {
                Some(b) => Some(GitChange { status, path: b.trim().to_string(), from: Some(a) }),
                None => Some(GitChange { status, path: a, from: None }),
            }
        })
        .collect()
}

/// Parse a `--since` value against what exists. Explicit prefixes
/// (`milestone:`, `git:`, `date:`) skip the guessing; otherwise the order is
/// `last-run`, a milestone label, a duration, a date, then a git ref.
pub fn parse_since(
    s: &str,
    now: DateTime<Utc>,
    is_milestone: impl Fn(&str) -> bool,
    is_git_ref: impl Fn(&str) -> bool,
) -> Result<Baseline, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("--since needs a value".into());
    }
    if s == "last-run" {
        return Ok(Baseline::LastRun);
    }
    if let Some(m) = s.strip_prefix("milestone:") {
        return Ok(Baseline::Milestone(m.to_string()));
    }
    if let Some(g) = s.strip_prefix("git:") {
        check_git_ref(g)?;
        return Ok(Baseline::Git(g.to_string()));
    }
    let date_only = s.strip_prefix("date:");
    if date_only.is_none() && is_milestone(s) {
        return Ok(Baseline::Milestone(s.to_string()));
    }
    let d = date_only.unwrap_or(s);
    if let Some(t) = parse_time(d, now) {
        return Ok(Baseline::Time(t));
    }
    if date_only.is_some() {
        return Err(format!("`{d}` is not a date (YYYY-MM-DD, RFC 3339) or a duration (12h, 3d, 2w)"));
    }
    if is_git_ref(s) {
        return Ok(Baseline::Git(s.to_string()));
    }
    Err(format!(
        "`{s}` is not a milestone, a date (YYYY-MM-DD), a duration (12h, 3d, 2w), a git ref, or `last-run`"
    ))
}

fn parse_time(s: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    // Checked arithmetic: `99999999999h` is not a date (audit 3.27 C33).
    let back = |d: Option<chrono::TimeDelta>| d.and_then(|d| now.checked_sub_signed(d));
    if let Some(n) = s.strip_suffix('h').and_then(|n| n.parse::<i64>().ok()) {
        return back(chrono::TimeDelta::try_hours(n));
    }
    if let Some(n) = s.strip_suffix('d').and_then(|n| n.parse::<i64>().ok()) {
        return back(chrono::TimeDelta::try_days(n));
    }
    if let Some(n) = s.strip_suffix('w').and_then(|n| n.parse::<i64>().ok()) {
        return back(chrono::TimeDelta::try_weeks(n));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    let day = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
    let local = day.and_hms_opt(0, 0, 0)?.and_local_timezone(chrono::Local).earliest()?;
    Some(local.with_timezone(&Utc))
}

// ── IO ──────────────────────────────────────────────────────────────

/// The top-level chapter a node sits in.
fn top_chapter<'a>(h: &'a Hierarchy, n: &Node) -> Option<&'a Node> {
    h.ancestors(n).into_iter().rev().find(|a| a.kind == NodeKind::Chapter)
}

fn label(n: &Node) -> String {
    if n.title.trim().is_empty() { n.slug.clone() } else { n.title.clone() }
}

/// Every user-book paragraph now (optionally one book's), in tree order.
pub fn current(store: &crate::store::Store, h: &Hierarchy, book: Option<Uuid>) -> Vec<Current> {
    let mut out = Vec::new();
    for b in h.children_of(None).into_iter().filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none()) {
        if book.is_some_and(|id| id != b.id) {
            continue;
        }
        for pid in h.collect_subtree(b.id) {
            let Some(n) = h.get(pid) else { continue };
            if n.kind != NodeKind::Paragraph {
                continue;
            }
            let text = store
                .get_content(pid)
                .ok()
                .flatten()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            let chapter = top_chapter(h, n);
            out.push(Current {
                stamp: Stamp {
                    id: pid,
                    title: label(n),
                    chapter: chapter.map(|c| c.id),
                    chapter_title: chapter.map(label).unwrap_or_else(|| format!("({})", label(b))),
                    hash: crate::editorial::text_fp(&text),
                    words: text.split_whitespace().count() as u64,
                },
                file: n.file.clone(),
                modified_at: n.modified_at,
            });
        }
    }
    out
}

/// Open the project's store and return the current paragraphs, scoped to a book.
pub fn current_for_project(project: &Path, book_name: Option<&str>) -> crate::error::Result<Vec<Current>> {
    let layout = crate::project::ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = crate::config::Config::load_layered(&layout.config_path())?;
    let store = crate::store::Store::open(layout.clone(), &cfg)?;
    let h = Hierarchy::load(&store)?;
    let book = match book_name {
        Some(_) => Some(
            crate::cli::resolve_user_book(&h, book_name, "changes")
                .map_err(crate::error::Error::Store)?
                .id,
        ),
        None => None,
    };
    Ok(current(&store, &h, book))
}

#[derive(Serialize, Deserialize)]
struct LastRun {
    at: i64,
    paragraphs: Vec<Stamp>,
    /// 3.27 RS-D — the findings the pass showed (absent in files written by
    /// RS-B), so `changes --since last-run --report` can say what was
    /// introduced and cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    findings: Option<Vec<crate::chronicle::FindingRef>>,
    /// The book the run covered (`None` = every book) — audit 3.27 C5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    book: Option<String>,
}

fn last_run_path(root: &Path) -> PathBuf {
    root.join(".inkhaven").join("last-run.json")
}

/// Remember the paragraphs as the Editorial Pass saw them (the `last-run` baseline).
/// With the pass's report, the findings it showed are kept too (3.27 RS-D).
pub fn save_last_run_with(
    root: &Path,
    now: &[Current],
    report: Option<&crate::editorial::EditorialReport>,
) -> std::io::Result<()> {
    save_last_run_full(root, now, report.map(|r| crate::chronicle::summarise(r).1), None)
}

/// Record a run as the next `last-run` baseline: the paragraphs it covered,
/// its findings (`None` = not recorded) and the book it covered.
pub fn save_last_run_full(
    root: &Path,
    now: &[Current],
    findings: Option<Vec<crate::chronicle::FindingRef>>,
    book: Option<&str>,
) -> std::io::Result<()> {
    let path = last_run_path(root);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec(&LastRun {
        at: Utc::now().timestamp(),
        paragraphs: now.iter().map(|c| c.stamp.clone()).collect(),
        findings,
        book: book.map(str::to_string),
    })
    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    crate::io_atomic::write(&path, &body)
}

/// The paragraphs at the last Editorial Pass, and when.
pub fn load_last_run(root: &Path) -> Option<(DateTime<Utc>, Vec<Stamp>)> {
    let lr: LastRun = serde_json::from_slice(&std::fs::read(last_run_path(root)).ok()?).ok()?;
    Some((DateTime::from_timestamp(lr.at, 0)?, lr.paragraphs))
}

/// The findings recorded with the last Editorial Pass (`None` for a pass run
/// before 3.27 RS-D, or none at all).
pub fn load_last_run_findings(root: &Path) -> Option<Vec<crate::chronicle::FindingRef>> {
    let lr: LastRun = serde_json::from_slice(&std::fs::read(last_run_path(root)).ok()?).ok()?;
    lr.findings
}

/// The book the last run covered (`Some(None)` = every book; `None` = no
/// last run).
pub fn load_last_run_book(root: &Path) -> Option<Option<String>> {
    let lr: LastRun = serde_json::from_slice(&std::fs::read(last_run_path(root)).ok()?).ok()?;
    Some(lr.book)
}

/// Whether a last run over `recorded` can stand for a run over `wanted`: the
/// same book, or every book (narrowed to the one asked for).
pub fn last_run_covers(recorded: Option<&str>, wanted: Option<&str>) -> bool {
    recorded.is_none() || recorded == wanted
}

/// A git ref as the user or a script gave it, before it goes on a git command
/// line: never an option (audit 3.27 S1: `git:--output=/path` made `git diff`
/// write a file), no whitespace or control characters, a sane length.
pub fn check_git_ref(r: &str) -> Result<(), String> {
    if r.is_empty() || r.len() > 256 || r.starts_with('-') || r.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("`{}` is not a git ref", r.escape_debug()));
    }
    Ok(())
}

/// Whether `r` names a commit in the project's git repository.
pub fn git_ref_exists(project: &Path, r: &str) -> bool {
    if check_git_ref(r).is_err() {
        return false;
    }
    std::process::Command::new("git")
        .arg("-C")
        .arg(project)
        .args(["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Paragraph-file changes since a git ref (working tree included), plus
/// untracked files as additions.
pub fn git_changes(project: &Path, r: &str) -> Result<Vec<GitChange>, String> {
    let run = |args: &[&str]| -> Result<String, String> {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(project)
            .args(args)
            .output()
            .map_err(|e| format!("git: {e}"))?;
        if !o.status.success() {
            return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    };
    check_git_ref(r)?;
    if !git_ref_exists(project, r) {
        return Err(format!("git: no commit `{r}`"));
    }
    let mut changes =
        parse_name_status_z(&run(&["diff", "--no-ext-diff", "--no-textconv", "--name-status", "-z", "--relative", "-M", r, "--", "."])?);
    for l in run(&["ls-files", "-z", "--others", "--exclude-standard"])?.split('\0') {
        if !l.is_empty() {
            changes.push(GitChange { status: 'A', path: l.to_string(), from: None });
        }
    }
    Ok(changes)
}

/// Resolve a baseline into a change set for the project.
pub fn changes_since(
    project: &Path,
    baseline: &Baseline,
    book_name: Option<&str>,
) -> crate::error::Result<ChangeSet> {
    use crate::error::Error;
    let now = current_for_project(project, book_name)?;
    let stamps: Vec<Stamp> = now.iter().map(|c| c.stamp.clone()).collect();
    match baseline {
        Baseline::LastRun => {
            let (at, mut before) = load_last_run(project).ok_or_else(|| {
                Error::Store("no last run recorded yet — open the Editorial Pass or run `inkhaven edit` first".into())
            })?;
            // Audit 3.27 C5: a run over one book cannot stand for another (or
            // for all); a run over every book is narrowed to the one asked for.
            let recorded = load_last_run_book(project).flatten();
            let wanted = book_slug(project, book_name)?;
            if !last_run_covers(recorded.as_deref(), wanted.as_deref()) {
                return Err(Error::Store(format!(
                    "the last run covered book `{}` only — pass --book {0}",
                    recorded.unwrap_or_default()
                )));
            }
            if recorded.is_none() && wanted.is_some() {
                let ids: std::collections::HashSet<Uuid> = stamps.iter().map(|s| s.id).collect();
                let chapters: std::collections::HashSet<Uuid> = stamps.iter().filter_map(|s| s.chapter).collect();
                before.retain(|s| ids.contains(&s.id) || s.chapter.is_some_and(|c| chapters.contains(&c)));
            }
            Ok(diff_exact(&before, &stamps, &format!("the last Editorial Pass ({})", at.format("%Y-%m-%d %H:%M")), "last-run"))
        }
        Baseline::Milestone(label) => {
            let store = crate::chronicle::store::ChronicleStore::open_for_project(project)
                .map_err(|e| Error::Store(e.to_string()))?;
            let book_slug = book_slug(project, book_name)?;
            let m = store
                .by_label_in(label, book_slug.as_deref())
                .map_err(|e| Error::Store(e.to_string()))?
                .ok_or_else(|| Error::Store(format!("no milestone labelled `{label}`")))?;
            let before = store.paragraphs_for(m.id).map_err(|e| Error::Store(e.to_string()))?;
            if before.is_empty() {
                let t = DateTime::from_timestamp(m.ts, 0).unwrap_or_else(Utc::now);
                let mut set = diff_since_time(&now, t, &format!("milestone \"{label}\" (marked before 3.27: by edit time)"));
                set.basis = "milestone".into();
                return Ok(set);
            }
            Ok(diff_exact(&before, &stamps, &format!("milestone \"{label}\""), "milestone"))
        }
        Baseline::Time(t) => Ok(diff_since_time(&now, *t, &format!("{}", t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")))),
        Baseline::Git(r) => {
            let changes = git_changes(project, r).map_err(Error::Store)?;
            Ok(diff_git(&now, &changes, &format!("git {r}")))
        }
    }
}

/// The book slug CHRONICLE scopes milestones by (`None` = whole project).
pub fn book_slug(project: &Path, book_name: Option<&str>) -> crate::error::Result<Option<String>> {
    if book_name.is_none() {
        return Ok(None);
    }
    crate::cli::chronicle::resolve_book_slug(project, book_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(id: u128, chapter: u128, text: &str) -> Stamp {
        Stamp {
            id: Uuid::from_u128(id),
            title: format!("p{id}"),
            chapter: Some(Uuid::from_u128(chapter)),
            chapter_title: format!("ch{chapter}"),
            hash: crate::editorial::text_fp(text),
            words: text.split_whitespace().count() as u64,
        }
    }

    #[test]
    fn exact_diff_sees_added_edited_removed_and_moved() {
        let before = vec![st(1, 10, "one two"), st(2, 10, "three"), st(3, 20, "four five six"), st(4, 20, "same")];
        let now = vec![st(1, 10, "one two"), st(2, 10, "three, revised"), st(4, 10, "same"), st(5, 20, "new para here")];
        let set = diff_exact(&before, &now, "m", "milestone");
        let ids = |v: &Vec<Changed>| v.iter().map(|c| c.id.unwrap().as_u128()).collect::<Vec<_>>();
        assert_eq!(ids(&set.added), vec![5]);
        assert_eq!(ids(&set.edited), vec![2]);
        assert_eq!(ids(&set.removed), vec![3]);
        assert_eq!(ids(&set.moved), vec![4]);
        assert_eq!(set.moved[0].from_chapter.as_deref(), Some("ch20"));
        assert_eq!(set.edited[0].words_before, Some(1));
        assert_eq!(set.edited[0].words_after, Some(2));
        let touched = set.touched();
        assert!(touched.contains(&Uuid::from_u128(2)) && touched.contains(&Uuid::from_u128(4)));
        assert!(!touched.contains(&Uuid::from_u128(3)), "a removed paragraph is not touched");

        let ch10 = set.chapters.iter().find(|c| c.chapter == "ch10").unwrap();
        assert_eq!((ch10.words_before, ch10.words_after), (Some(3), 5));
        assert_eq!((ch10.edited, ch10.moved), (1, 1));
        let ch20 = set.chapters.iter().find(|c| c.chapter == "ch20").unwrap();
        assert_eq!((ch20.words_before, ch20.words_after, ch20.added, ch20.removed), (Some(4), 3, 1, 1));
        assert!(diff_exact(&now, &now, "m", "milestone").is_empty());
    }

    #[test]
    fn time_diff_reports_edits_only() {
        let t = Utc::now();
        let mk = |id, ago_h: i64| Current {
            stamp: st(id, 10, "x"),
            file: None,
            modified_at: t - chrono::Duration::hours(ago_h),
        };
        let set = diff_since_time(&[mk(1, 1), mk(2, 48)], t - chrono::Duration::hours(24), "1d");
        assert!(!set.exact);
        assert_eq!(set.edited.len(), 1);
        assert_eq!(set.edited[0].id, Some(Uuid::from_u128(1)));
        assert_eq!(set.chapters[0].words_before, None);
    }

    #[test]
    fn git_name_status_maps_onto_paragraph_files() {
        let out = "M\tbooks/a/01/p1.typ\nA\tbooks/a/01/p2.typ\nD\tbooks/a/01/gone.typ\nR087\tbooks/a/01/old.typ\tbooks/a/02/p3.typ\nM\tinkhaven.hjson\n";
        let ch = parse_name_status(out);
        assert_eq!(ch.len(), 5);
        assert_eq!(ch[3], GitChange { status: 'R', path: "books/a/02/p3.typ".into(), from: Some("books/a/01/old.typ".into()) });
        let cur = |id, f: &str| Current { stamp: st(id, 10, "x"), file: Some(f.into()), modified_at: Utc::now() };
        let now = vec![cur(1, "books/a/01/p1.typ"), cur(2, "books/a/01/p2.typ"), cur(3, "books/a/02/p3.typ")];
        let set = diff_git(&now, &ch, "git HEAD");
        assert_eq!((set.edited.len(), set.added.len(), set.removed.len(), set.moved.len()), (1, 1, 1, 1));
        assert_eq!(set.removed[0].title, "books/a/01/gone.typ");
        // Audit 3.27 C35: a deleted non-paragraph file is no removed paragraph;
        // a move names the chapter it left, not a path.
        let set = diff_git(&now, &parse_name_status("D\tresearch/notes.txt\n"), "git HEAD");
        assert!(set.removed.is_empty());
        let set = diff_git(&now, &ch, "git HEAD");
        assert_eq!(set.moved[0].from_chapter.as_deref(), Some("ch10"));
        // C37: NUL-separated output keeps paths verbatim.
        let z = parse_name_status_z("M\0books/a/01/caf\u{e9}.typ\0R100\0books/a/x.typ\0books/a/y.typ\0");
        assert_eq!(z[0].path, "books/a/01/caf\u{e9}.typ");
        assert_eq!(z[1], GitChange { status: 'R', path: "books/a/y.typ".into(), from: Some("books/a/x.typ".into()) });
    }

    #[test]
    fn since_values_resolve_in_order() {
        let now = DateTime::parse_from_rfc3339("2026-12-24T12:00:00Z").unwrap().with_timezone(&Utc);
        let ms = |s: &str| s == "draft-2" || s == "3d";
        let git = |s: &str| s == "HEAD~1" || s == "v3.26.0";
        assert_eq!(parse_since("last-run", now, ms, git), Ok(Baseline::LastRun));
        assert_eq!(parse_since("draft-2", now, ms, git), Ok(Baseline::Milestone("draft-2".into())));
        // A milestone named like a duration wins, unless `date:` says otherwise.
        assert_eq!(parse_since("3d", now, ms, git), Ok(Baseline::Milestone("3d".into())));
        assert_eq!(parse_since("date:3d", now, ms, git), Ok(Baseline::Time(now - chrono::Duration::days(3))));
        assert_eq!(parse_since("12h", now, ms, git), Ok(Baseline::Time(now - chrono::Duration::hours(12))));
        assert_eq!(parse_since("2w", now, ms, git), Ok(Baseline::Time(now - chrono::Duration::weeks(2))));
        assert!(matches!(parse_since("2026-12-20", now, ms, git), Ok(Baseline::Time(_))));
        assert_eq!(parse_since("v3.26.0", now, ms, git), Ok(Baseline::Git("v3.26.0".into())));
        assert_eq!(parse_since("git:draft-2", now, ms, git), Ok(Baseline::Git("draft-2".into())));
        // Audit 3.27 S1: a ref is never a git option.
        assert!(parse_since("git:--output=/tmp/x", now, ms, git).is_err());
        assert!(parse_since("git:a b", now, ms, git).is_err());
        assert!(parse_since("git:", now, ms, git).is_err());
        // Audit 3.27 C33: a huge duration is an error, not a panic.
        assert!(parse_since("99999999999h", now, ms, git).is_err());
        assert!(parse_since("9223372036854775807w", now, ms, git).is_err());
        assert_eq!(parse_since("milestone:x", now, ms, git), Ok(Baseline::Milestone("x".into())));
        assert!(parse_since("nonsense", now, ms, git).is_err());
        assert!(parse_since("date:nonsense", now, ms, git).is_err());
    }

    #[test]
    fn last_run_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_last_run(dir.path()).is_none());
        let now = vec![Current { stamp: st(1, 10, "a b"), file: None, modified_at: Utc::now() }];
        save_last_run_with(dir.path(), &now, None).unwrap();
        let (_, back) = load_last_run(dir.path()).unwrap();
        assert_eq!(back, vec![st(1, 10, "a b")]);
    }
}
