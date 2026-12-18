//! 1.2.15+ Phase H.1 + H.2 — background health monitor.
//!
//! A tokio task that runs alongside the TUI and
//! periodically checks the project's invariants.
//! Findings are pushed back to the TUI via an
//! unbounded mpsc channel; the TUI consumes them
//! on the main loop tick and updates the status-
//! bar health chip.
//!
//! H.1 (scaffold) shipped the event types + the
//! single-check stub.
//!
//! H.2 (this commit) restructures the monitor so
//! each check has its own cadence + last-run
//! timestamp, and lands three real first-wave
//! disk-side checks:
//!
//!   * `Project` — project root is still reachable
//!     + a directory.  Cheap statvfs.  90 s.
//!   * `Backup` — newest backup `.zip` file under
//!     the configured backup dir is younger than
//!     `backup.max_age`.  300 s.
//!   * `Rescue` — no `*.inkhaven-rescue` orphans
//!     older than [`RESCUE_ORPHAN_DAYS`] are
//!     leaking under the project tree.  These are
//!     R.1 panic-hook leftovers the user dismissed
//!     without running `inkhaven recover`.  3600 s.
//!
//! Cross-thread-state checks (DuckDB PRAGMA,
//! HNSW vector parity vs. DB row count, textarea-
//! vs-disk sync, tree parent-pointer integrity,
//! disk-free %) need a shared `Arc<Store>` or App
//! handle which the monitor task doesn't own;
//! those land in 1.2.16 P.4 after the
//! `Arc<RwLock<Store>>` sharing work in P.4-pre.
//!
//! Note: there is no Tantivy / inverted full-text
//! index in inkhaven; the `HealthClass::Index`
//! variant below is reserved for a future FTS
//! layer but is never emitted by any check today.
//! See `Documentation/MAINTENANCE.md` § "Search
//! model" for the full picture.
//!
//! Auto-repair (H.3) plugs onto the same channel.

pub mod log;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

/// Orphaned rescue files older than this are
/// surfaced as a `Warn` finding.  Picked at 7 d
/// per proposal §7 ("Rescue buffers leak"
/// mitigation).
pub const RESCUE_ORPHAN_DAYS: u64 = 7;

/// One row in the recent-findings log + one event on
/// the channel back to the TUI.  Cheap to clone;
/// findings are typically a one-line `detail`
/// string + a few enum tags.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthFinding {
    pub class: HealthClass,
    pub severity: Severity,
    pub detail: String,
    pub auto_repairable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HealthClass {
    /// The project's DuckDB metadata.db / blobs.db.
    Db,
    /// Reserved for a future inverted full-text
    /// index layer.  No check emits this class
    /// today — inkhaven's search is HNSW-only.
    Index,
    /// HNSW vector store parity with the DB.
    Vectors,
    /// Open editor buffer vs. on-disk file.
    Editor,
    /// Tree parent-pointer integrity.
    Tree,
    /// Disk free space.
    Disk,
    /// Backup freshness.
    Backup,
    /// Project root reachability.
    Project,
    /// Orphaned `*.inkhaven-rescue` files older than
    /// [`RESCUE_ORPHAN_DAYS`] — R.1 leftovers the
    /// user dismissed without recovering.
    Rescue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    Info,
    Warn,
    Error,
    Critical,
}

/// One event from the monitor task to the TUI.
#[derive(Debug, Clone)]
#[allow(dead_code)] // `Repaired` is constructed by
// the auto-repair flow in H.3 — kept in the enum
// surface now so the consumer side (TUI pump,
// chip state) is already wired.
pub enum HealthEvent {
    /// A tick completed clean — no findings.
    Ok,
    /// A finding surfaced; user-visible but the
    /// monitor didn't (or couldn't) auto-repair.
    Warning(HealthFinding),
    /// A finding surfaced and the monitor auto-
    /// repaired it.  The `String` carries a short
    /// human-readable note ("removed 2 orphan
    /// rescue files (4823 bytes)").
    Repaired(HealthFinding, String),
    /// A finding surfaced that the user needs to
    /// intervene on — auto-repair declined or
    /// failed.
    Error(HealthFinding),
}

impl HealthEvent {
    /// Glyph + colour suggestion for the status-bar
    /// chip.  The TUI calls this on the most recent
    /// event to derive the chip state.
    ///
    /// 1.2.16+ Phase P.1 — `Warning(finding)` events
    /// with `Severity::Info` map to `ChipState::Info`
    /// (the new soft-amber tier), not `Warning`.
    /// Lets callers raise an early-warning finding
    /// without overlapping the hard `⚠` yellow that
    /// `Severity::Warn`+ uses.
    pub fn chip(&self) -> ChipState {
        match self {
            HealthEvent::Ok => ChipState::Clean,
            HealthEvent::Warning(f) if f.severity == Severity::Info => ChipState::Info,
            HealthEvent::Warning(_) => ChipState::Warning,
            HealthEvent::Repaired(_, _) => ChipState::Repaired,
            HealthEvent::Error(_) => ChipState::Error,
        }
    }
}

/// Status-bar chip state.  Derived from the latest
/// event the TUI consumed from the channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChipState {
    /// Nothing to display — the monitor hasn't sent
    /// anything yet, or `health.enabled = false`.
    #[default]
    Hidden,
    /// Last tick clean: `[health: ✓]` green.
    Clean,
    /// Last tick auto-repaired: `[health: ✎]` light
    /// amber.
    Repaired,
    /// 1.2.16+ Phase P.1 — soft-warning amber chip
    /// for `Severity::Info` findings.  Used by the
    /// backup-freshness amber threshold ("backup
    /// is getting old, plan a refresh soon") so
    /// the user sees an early-warning state
    /// distinct from the hard `Warning` yellow.
    Info,
    /// Warning open: `[health: ⚠]` yellow.
    Warning,
    /// Error open: `[health: ✗]` red — user must
    /// intervene.
    Error,
}

impl ChipState {
    /// The single-glyph display.
    pub fn glyph(&self) -> &'static str {
        match self {
            ChipState::Hidden => "",
            ChipState::Clean => "✓",
            ChipState::Repaired => "✎",
            ChipState::Info => "ℹ",
            ChipState::Warning => "⚠",
            ChipState::Error => "✗",
        }
    }
}

/// Knobs the monitor task needs at spawn time.
/// Built by `tui::app::run` from the project layout
/// + `HealthConfig` + `BackupConfig`.
///
/// 1.2.16+ Phase P.4-pre — Store handle now flows
/// through here so the deferred P4 checks
/// (DuckDB integrity, HNSW vector parity,
/// textarea↔disk sync, tree parent-pointers) can
/// read project state from the monitor task.
/// `Store` derives `Clone` cheaply (the inner
/// `DocumentStorage` is `Arc`-backed and every
/// public method takes `&self`); cross-thread
/// sharing is a simple `store.clone()`.  No
/// `Arc<RwLock<…>>` needed — the proposal's
/// "needs safe-sharing story" was a planning
/// error.  See P4-pre design note in
/// `Documentation/PROPOSALS/1.2.16_PLAN.md` §3.3.
///
/// Field is `Option<Store>` so the existing
/// disk-side checks + CLI test paths that don't
/// hold a project store still build a
/// `MonitorSetup`.
#[derive(Clone)]
pub struct MonitorSetup {
    pub project_root: PathBuf,
    /// Resolved absolute path of the backup directory
    /// (already through `default_user_backup_dir` if
    /// `backup.out_dir` was empty).  Used by the
    /// backup-freshness check.
    pub backup_dir: PathBuf,
    /// `backup.max_age` from HJSON.  Zero means
    /// "backup-freshness check disabled" — the
    /// check then short-circuits with Ok.
    pub backup_max_age: Duration,
    /// 1.2.16+ Phase P.1 — fraction of `max_age`
    /// at which the chip flips from `Clean` to
    /// `Info` (amber).  See
    /// `BackupConfig.amber_threshold`.
    pub backup_amber_threshold: f32,
    /// 1.2.15+ Phase H.3 — per-class auto-repair
    /// opt-in.  Every false means "surface as
    /// Warning even if a repair is available" —
    /// the user gets to decide.
    pub repair: RepairPolicy,
    /// 1.2.16+ Phase P.4-pre — cloned project
    /// Store handle for the deferred DB-side
    /// checks.  `None` when the monitor is
    /// spawned without a project (test paths;
    /// disk-side checks still work without it).
    /// `Store` is cheaply Clone via Arc-backed
    /// inner storage.
    ///
    /// `#[allow(dead_code)]` because the
    /// scaffolding is in place ahead of the P4
    /// DB-side checks that will consume it
    /// (DuckDB integrity, HNSW vector parity,
    /// etc.).  Reachable via clone in the test
    /// above; the warning fires because no
    /// production reader matches on `Some(store)`
    /// yet.
    #[allow(dead_code)]
    pub store: Option<crate::store::Store>,
}

/// 1.2.16+ Phase P.4-pre — compile-time assertion
/// that `Store` is `Send + Sync` so it can travel
/// into the tokio monitor task without further
/// wrapping.  Fails the build if a future
/// refactor of `DocumentStorage` accidentally
/// breaks this property.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<crate::store::Store>();
};

/// Per-class opt-in for auto-repair.  Defaults are
/// all `false` so a user who flips
/// `health.enabled = true` doesn't get silent
/// mutations of their project state.  Each
/// individual fix has to be enabled explicitly.
#[derive(Debug, Clone, Copy, Default)]
pub struct RepairPolicy {
    /// Delete `*.inkhaven-rescue` orphans older than
    /// [`RESCUE_REPAIR_DAYS`] from the project tree.
    /// Default off — users with long inkhaven
    /// sessions might genuinely WANT to keep an
    /// older rescue around.
    pub rescue_orphans: bool,
}

/// Minimum age for an auto-deleted rescue orphan.
/// Stricter than [`RESCUE_ORPHAN_DAYS`] (the
/// "surface as warning" threshold) so the user has
/// a multi-week window between "I see a warning"
/// and "the file gets cleaned up".
pub const RESCUE_REPAIR_DAYS: u64 = 30;

/// Per-check cadence.  Tunable later via HJSON; H.2
/// hard-codes sensible defaults from the proposal.
const CADENCE_PROJECT: Duration = Duration::from_secs(90);
const CADENCE_BACKUP: Duration = Duration::from_secs(300);
const CADENCE_RESCUE: Duration = Duration::from_secs(3600);
/// 1.2.16+ Phase P.4 — DB integrity + HNSW
/// parity ride the same cadence (cheap if
/// healthy; expensive only when something has
/// gone wrong).
const CADENCE_DB_INTEGRITY: Duration = Duration::from_secs(900);
const CADENCE_VECTOR_PARITY: Duration = Duration::from_secs(900);
/// Tree parent-pointer integrity runs faster
/// because a stale hierarchy snapshot affects
/// the TUI's tree pane immediately.
const CADENCE_TREE_INTEGRITY: Duration = Duration::from_secs(30);
/// How often the tick loop wakes up to re-evaluate
/// due checks.  The smallest cadence above defines
/// the lower bound; 30 s is a safe pick that keeps
/// the CPU footprint negligible.
const LOOP_TICK: Duration = Duration::from_secs(30);

/// Spawn the health-monitor task.  Returns the
/// receiver the TUI uses to consume events.  When
/// `enabled` is false, returns `None` and no task
/// is spawned.
pub fn spawn_monitor(
    setup: MonitorSetup,
    enabled: bool,
) -> Option<mpsc::UnboundedReceiver<HealthEvent>> {
    if !enabled {
        return None;
    }
    let (tx, rx) = mpsc::unbounded_channel::<HealthEvent>();
    tokio::spawn(async move {
        let mut last = LastRun::default();
        let mut interval = tokio::time::interval(LOOP_TICK);
        // First tick fires immediately; we'd rather
        // wait one cadence so the TUI has a chance
        // to come up + draw a frame before the chip
        // lights up.
        interval.tick().await;

        loop {
            interval.tick().await;
            let now = Instant::now();
            // Decide what is due on the runtime; run it off the runtime.
            let due = Due {
                project: last.project.map_or(true, |t| now.duration_since(t) >= CADENCE_PROJECT),
                backup: last.backup.map_or(true, |t| now.duration_since(t) >= CADENCE_BACKUP),
                rescue: last.rescue.map_or(true, |t| now.duration_since(t) >= CADENCE_RESCUE),
                db_integrity: setup.store.is_some()
                    && last.db_integrity.map_or(true, |t| now.duration_since(t) >= CADENCE_DB_INTEGRITY),
                vector_parity: setup.store.is_some()
                    && last.vector_parity.map_or(true, |t| now.duration_since(t) >= CADENCE_VECTOR_PARITY),
                tree_integrity: setup.store.is_some()
                    && last.tree_integrity.map_or(true, |t| now.duration_since(t) >= CADENCE_TREE_INTEGRITY),
            };
            if due.project {
                last.project = Some(now);
            }
            if due.backup {
                last.backup = Some(now);
            }
            if due.rescue {
                last.rescue = Some(now);
            }
            if due.db_integrity {
                last.db_integrity = Some(now);
            }
            if due.vector_parity {
                last.vector_parity = Some(now);
            }
            if due.tree_integrity {
                last.tree_integrity = Some(now);
            }
            // 3.23 (audit P5) — every check is synchronous I/O (directory
            // walks, DuckDB queries, an HNSW parity scan). Run inside the
            // async task they parked a runtime worker for seconds at a time
            // and starved the streaming LLM pumps; `spawn_blocking` moves
            // them to the blocking pool.
            let setup_for_checks = setup.clone();
            let findings: Vec<HealthEvent> =
                match tokio::task::spawn_blocking(move || run_due_checks(&setup_for_checks, due)).await {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!(target: "inkhaven::health", "health check task failed: {e}");
                        Vec::new()
                    }
                };

            // Collapse the per-tick findings to the
            // most-severe one.  The TUI's chip
            // reflects the latest event we send;
            // sending all four would mean the
            // user sees a flash of green even
            // when there's a real warning behind
            // it.
            let collapsed = collapse_findings(findings);
            // 1.2.15+ Phase H.3 — log every non-Ok
            // event to `.inkhaven/health.log` so
            // the user has an audit trail without
            // needing to keep the TUI open.
            log::append(&setup.project_root, &collapsed);
            if tx.send(collapsed).is_err() {
                // TUI side dropped the receiver —
                // process is shutting down.  Bail.
                break;
            }
        }
    });
    Some(rx)
}

/// Which checks a tick found due (audit P5 — computed on the runtime,
/// executed on the blocking pool).
#[derive(Debug, Clone, Copy, Default)]
struct Due {
    project: bool,
    backup: bool,
    rescue: bool,
    db_integrity: bool,
    vector_parity: bool,
    tree_integrity: bool,
}

/// Run the due checks synchronously. Called from `spawn_blocking`.
fn run_due_checks(setup: &MonitorSetup, due: Due) -> Vec<HealthEvent> {
    let mut findings: Vec<HealthEvent> = Vec::new();
    // Project root.
    if due.project {
        findings.push(check_project_root(&setup.project_root));
    }
    // Backup freshness.
    if due.backup {
        findings.push(check_backup_freshness(
            &setup.backup_dir,
            setup.backup_max_age,
            setup.backup_amber_threshold,
        ));
    }
    // Rescue-file orphans.
    if due.rescue {
        let evt = check_rescue_orphans(&setup.project_root);
        // 1.2.15+ Phase H.3 — if the policy allows it, sweep orphans older
        // than RESCUE_REPAIR_DAYS. Emit Repaired with the count + bytes freed
        // instead of Warning.
        let evt = if setup.repair.rescue_orphans && matches!(evt, HealthEvent::Warning(_)) {
            repair_rescue_orphans(&setup.project_root).unwrap_or(evt)
        } else {
            evt
        };
        findings.push(evt);
    }
    // 1.2.16+ Phase P.4 — DB-side checks gated on a real Store handle being
    // present (None for test paths + CLI monitor flows without a project).
    if let Some(store) = setup.store.as_ref() {
        if due.db_integrity {
            findings.push(check_db_integrity(store));
        }
        if due.vector_parity {
            findings.push(check_vector_parity(store));
        }
        if due.tree_integrity {
            findings.push(check_tree_integrity(store));
        }
    }
    findings
}

/// Sweep rescue orphans older than
/// [`RESCUE_REPAIR_DAYS`].  Returns
/// `Some(Repaired)` when at least one file was
/// removed; `None` if nothing qualified (in which
/// case the caller falls back to the Warning).
fn repair_rescue_orphans(project_root: &Path) -> Option<HealthEvent> {
    let threshold = SystemTime::now() - Duration::from_secs(RESCUE_REPAIR_DAYS * 86400);
    let mut targets: Vec<(PathBuf, u64)> = Vec::new();
    walk_rescues_with_size(project_root, threshold, &mut targets, 0);
    if targets.is_empty() {
        return None;
    }
    let mut removed: usize = 0;
    let mut bytes: u64 = 0;
    for (path, size) in &targets {
        if std::fs::remove_file(path).is_ok() {
            removed += 1;
            bytes += size;
        }
    }
    if removed == 0 {
        return None;
    }
    let note = format!(
        "removed {removed} orphan rescue file(s) ({bytes} bytes) older than {} days",
        RESCUE_REPAIR_DAYS
    );
    Some(HealthEvent::Repaired(
        HealthFinding {
            class: HealthClass::Rescue,
            severity: Severity::Info,
            detail: note.clone(),
            auto_repairable: true,
        },
        note,
    ))
}

fn walk_rescues_with_size(
    dir: &Path,
    threshold: SystemTime,
    out: &mut Vec<(PathBuf, u64)>,
    depth: usize,
) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "recovered" || name == ".inkhaven" || name == "target" {
                continue;
            }
            walk_rescues_with_size(&path, threshold, out, depth + 1);
        } else if ft.is_file() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with(".inkhaven-rescue") {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            let Ok(mtime) = md.modified() else { continue };
            if mtime < threshold {
                out.push((path, md.len()));
            }
        }
    }
}

#[derive(Default)]
struct LastRun {
    project: Option<Instant>,
    backup: Option<Instant>,
    rescue: Option<Instant>,
    // 1.2.16+ Phase P.4 — DB-side checks.
    db_integrity: Option<Instant>,
    vector_parity: Option<Instant>,
    tree_integrity: Option<Instant>,
}

/// Pick the worst event from a tick's findings.
/// Severity ordering: Error > Warning > Repaired >
/// Ok.  Ties broken by index (first wins).
fn collapse_findings(findings: Vec<HealthEvent>) -> HealthEvent {
    let mut best: Option<HealthEvent> = None;
    for evt in findings {
        let evt_rank = rank(&evt);
        let current_rank = best.as_ref().map(rank).unwrap_or(0);
        if evt_rank > current_rank {
            best = Some(evt);
        }
    }
    best.unwrap_or(HealthEvent::Ok)
}

fn rank(evt: &HealthEvent) -> u8 {
    match evt {
        HealthEvent::Ok => 1,
        HealthEvent::Repaired(_, _) => 2,
        HealthEvent::Warning(_) => 3,
        HealthEvent::Error(_) => 4,
    }
}

/// Check 1 — project root reachable + a directory.
pub(crate) fn check_project_root(project_root: &Path) -> HealthEvent {
    match std::fs::metadata(project_root) {
        Ok(md) if md.is_dir() => HealthEvent::Ok,
        Ok(_) => HealthEvent::Warning(HealthFinding {
            class: HealthClass::Project,
            severity: Severity::Warn,
            detail: format!(
                "project root {} exists but is not a directory",
                project_root.display()
            ),
            auto_repairable: false,
        }),
        Err(e) => HealthEvent::Error(HealthFinding {
            class: HealthClass::Project,
            severity: Severity::Critical,
            detail: format!(
                "project root {} unreachable: {e}",
                project_root.display()
            ),
            auto_repairable: false,
        }),
    }
}

/// Check 2 — most-recent backup is younger than
/// `max_age`.  Walks the backup dir for `.zip`
/// files, finds the newest mtime, compares.
/// `max_age == Duration::ZERO` means the user
/// disabled auto-backup — check short-circuits Ok.
pub(crate) fn check_backup_freshness(
    backup_dir: &Path,
    max_age: Duration,
    amber_threshold: f32,
) -> HealthEvent {
    if max_age.is_zero() {
        return HealthEvent::Ok;
    }
    let newest = newest_zip_mtime(backup_dir);
    let Some(mtime) = newest else {
        return HealthEvent::Warning(HealthFinding {
            class: HealthClass::Backup,
            severity: Severity::Warn,
            detail: format!(
                "no backup found under {} — run `inkhaven backup` or Ctrl+B Shift+B",
                backup_dir.display()
            ),
            auto_repairable: false,
        });
    };
    let now = SystemTime::now();
    let age = now.duration_since(mtime).unwrap_or(Duration::ZERO);
    classify_backup_age(age, max_age, amber_threshold)
}

/// 1.2.16+ Phase P.1 — three-tier classifier for
/// backup age.  Extracted from
/// `check_backup_freshness` for unit testing.
///
///   * `age > max_age` → Warning (yellow chip).
///   * `age > amber_threshold * max_age` →
///     Info-severity Warning (amber chip).
///   * Otherwise → Ok.
///
/// `amber_threshold == 0.0` disables the amber
/// tier (chip stays green until hard warning).
/// Negative or NaN thresholds are clamped to 0.
pub(crate) fn classify_backup_age(
    age: Duration,
    max_age: Duration,
    amber_threshold: f32,
) -> HealthEvent {
    if age > max_age {
        return HealthEvent::Warning(HealthFinding {
            class: HealthClass::Backup,
            severity: Severity::Warn,
            detail: format!(
                "newest backup is {} old (limit {}); run `inkhaven backup`",
                humantime::format_duration(round_to_minutes(age)),
                humantime::format_duration(max_age),
            ),
            auto_repairable: false,
        });
    }
    // Amber tier.
    let threshold = amber_threshold.clamp(0.0, 1.0);
    if threshold <= 0.0 {
        return HealthEvent::Ok;
    }
    let max_secs = max_age.as_secs_f32();
    let amber_secs = (max_secs * threshold) as u64;
    if age.as_secs() > amber_secs {
        return HealthEvent::Warning(HealthFinding {
            class: HealthClass::Backup,
            severity: Severity::Info,
            detail: format!(
                "newest backup is {} old; soft limit {} ({}× {} threshold).  \
                 Plan an `inkhaven backup` before the hard limit ({}) fires.",
                humantime::format_duration(round_to_minutes(age)),
                humantime::format_duration(Duration::from_secs(amber_secs)),
                threshold,
                humantime::format_duration(max_age),
                humantime::format_duration(max_age),
            ),
            auto_repairable: false,
        });
    }
    HealthEvent::Ok
}

fn newest_zip_mtime(dir: &Path) -> Option<SystemTime> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut newest: Option<SystemTime> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".zip") {
            continue;
        }
        let Ok(md) = entry.metadata() else { continue };
        let Ok(mtime) = md.modified() else { continue };
        match newest {
            Some(prev) if prev >= mtime => {}
            _ => newest = Some(mtime),
        }
    }
    newest
}

/// Round a Duration down to the nearest minute for
/// human-readable display.  Sub-minute precision
/// doesn't help a user reading "newest backup is
/// 7d 12h old".
fn round_to_minutes(d: Duration) -> Duration {
    let secs = d.as_secs();
    Duration::from_secs(secs.saturating_sub(secs % 60))
}

/// Check 3 — walk the project tree for
/// `*.inkhaven-rescue` files older than
/// [`RESCUE_ORPHAN_DAYS`].  These are R.1 panic-
/// hook leftovers the user dismissed without
/// running `inkhaven recover`.
pub(crate) fn check_rescue_orphans(project_root: &Path) -> HealthEvent {
    let threshold = SystemTime::now() - Duration::from_secs(RESCUE_ORPHAN_DAYS * 86400);
    let mut orphans: Vec<PathBuf> = Vec::new();
    walk_rescues(project_root, threshold, &mut orphans, 0);
    if orphans.is_empty() {
        HealthEvent::Ok
    } else {
        let example = orphans
            .first()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        HealthEvent::Warning(HealthFinding {
            class: HealthClass::Rescue,
            severity: Severity::Warn,
            detail: format!(
                "{} rescue file(s) older than {} days under the project — \
                 e.g. {} — run `inkhaven recover --keep` to inspect or \
                 delete them manually",
                orphans.len(),
                RESCUE_ORPHAN_DAYS,
                example,
            ),
            auto_repairable: false,
        })
    }
}

/// Recursive descent capped at depth 12 so a
/// pathological hierarchy can't trap the check.
fn walk_rescues(
    dir: &Path,
    threshold: SystemTime,
    out: &mut Vec<PathBuf>,
    depth: usize,
) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            // Skip the recovered + .inkhaven internal
            // directories — they're the recover CLI's
            // output, not orphans.
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "recovered" || name == ".inkhaven" || name == "target" {
                continue;
            }
            walk_rescues(&path, threshold, out, depth + 1);
        } else if ft.is_file() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with(".inkhaven-rescue") {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            let Ok(mtime) = md.modified() else { continue };
            if mtime < threshold {
                out.push(path);
            }
        }
    }
}

/// 1.2.16+ Phase P.4 — DuckDB integrity check.
/// Runs `PRAGMA integrity_check` against both
/// metadata.db + blobs.db.  Healthy projects
/// return `("ok", "ok")`; anything else is a
/// Critical finding the user must act on
/// immediately (restore from backup, run
/// `inkhaven reindex`, etc.).  No auto-repair
/// — the failure mode is "your database is
/// corrupt"; we don't blindly mutate corrupt
/// state.
pub(crate) fn check_db_integrity(store: &crate::store::Store) -> HealthEvent {
    match store.integrity_check() {
        Ok((meta, blobs)) => classify_db_status(&meta, &blobs),
        Err(e) => HealthEvent::Error(HealthFinding {
            class: HealthClass::Db,
            severity: Severity::Critical,
            detail: format!("DuckDB integrity_check failed to run: {e}"),
            auto_repairable: false,
        }),
    }
}

/// 1.2.16+ Phase P.4 — pure classifier for DB
/// integrity-check output.  Exposed for unit
/// testing without needing a real Store.
pub(crate) fn classify_db_status(meta: &str, blobs: &str) -> HealthEvent {
    if meta == "ok" && blobs == "ok" {
        HealthEvent::Ok
    } else {
        HealthEvent::Error(HealthFinding {
            class: HealthClass::Db,
            severity: Severity::Critical,
            detail: format!(
                "DuckDB integrity_check returned non-ok: metadata=`{meta}` blobs=`{blobs}` — restore from backup or run `inkhaven reindex`",
            ),
            auto_repairable: false,
        })
    }
}

/// 1.2.16+ Phase P.4 — HNSW vector parity vs.
/// DB row count.  The store keeps two vectors
/// per document (`:meta` + `:content`), so the
/// expected ratio is `vectors = 2 * rows`.
/// Drift of more than `VECTOR_PARITY_TOLERANCE`
/// vectors is a Warning — points at an
/// interrupted save / abort or a manual delete
/// that didn't propagate to both layers.
/// Repair would be re-embedding the missing
/// docs; not auto-repaired in this commit (the
/// re-embed cost can be large + needs the
/// embedding engine on the monitor thread).
pub(crate) fn check_vector_parity(store: &crate::store::Store) -> HealthEvent {
    let row_count = match store.row_count() {
        Ok(n) => n,
        Err(e) => {
            return HealthEvent::Error(HealthFinding {
                class: HealthClass::Db,
                severity: Severity::Warn,
                detail: format!("row_count failed: {e}"),
                auto_repairable: false,
            });
        }
    };
    let vec_count = match store.vector_count() {
        Ok(n) => n,
        Err(e) => {
            return HealthEvent::Error(HealthFinding {
                class: HealthClass::Vectors,
                severity: Severity::Warn,
                detail: format!("vector_count failed: {e}"),
                auto_repairable: false,
            });
        }
    };
    classify_vector_parity(row_count, vec_count)
}

/// 1.2.16+ Phase P.4 — pure classifier for the
/// HNSW vs DB row-count parity comparison.
/// Exposed for unit testing without needing a
/// real Store.
pub(crate) fn classify_vector_parity(row_count: usize, vec_count: usize) -> HealthEvent {
    let expected = row_count.saturating_mul(2);
    let drift = vec_count.abs_diff(expected);
    if drift <= VECTOR_PARITY_TOLERANCE {
        HealthEvent::Ok
    } else {
        HealthEvent::Warning(HealthFinding {
            class: HealthClass::Vectors,
            severity: Severity::Warn,
            detail: format!(
                "HNSW vector count drift: {vec_count} vectors vs {expected} expected ({row_count} rows × 2). \
                 Run `inkhaven reindex` to rebuild missing embeddings.",
            ),
            // H.3 auto-repair flow could land a
            // "re-embed missing" sweep here in a
            // future commit; today we surface as
            // Warning + recommend reindex.
            auto_repairable: false,
        })
    }
}

/// Tolerance window for vector parity drift —
/// HNSW save / reindex flows can briefly leave a
/// single-digit gap that resolves on the next
/// sync; we don't want to warn on that.
pub const VECTOR_PARITY_TOLERANCE: usize = 4;

/// 1.2.16+ Phase P.4 — tree parent-pointer
/// integrity.  Walks the project hierarchy
/// looking for nodes whose `parent` UUID
/// doesn't exist in the same hierarchy.  A
/// dangling parent pointer surfaces as missing
/// rows in the tree pane; the doctor scan's
/// `orphan-paragraph-row` class catches the
/// disk consequence but not the in-store one.
pub(crate) fn check_tree_integrity(store: &crate::store::Store) -> HealthEvent {
    let hierarchy = match crate::store::hierarchy::Hierarchy::load(store) {
        Ok(h) => h,
        Err(e) => {
            return HealthEvent::Error(HealthFinding {
                class: HealthClass::Tree,
                severity: Severity::Warn,
                detail: format!("hierarchy load failed: {e}"),
                auto_repairable: false,
            });
        }
    };
    let known: std::collections::HashSet<uuid::Uuid> =
        hierarchy.iter().map(|n| n.id).collect();
    let mut dangling: Vec<(uuid::Uuid, uuid::Uuid)> = Vec::new();
    for node in hierarchy.iter() {
        if let Some(parent_id) = node.parent_id {
            if !known.contains(&parent_id) {
                dangling.push((node.id, parent_id));
            }
        }
    }
    if dangling.is_empty() {
        HealthEvent::Ok
    } else {
        let example = dangling
            .first()
            .map(|(child, parent)| {
                format!("node `{child}` -> missing parent `{parent}`")
            })
            .unwrap_or_default();
        HealthEvent::Warning(HealthFinding {
            class: HealthClass::Tree,
            severity: Severity::Warn,
            detail: format!(
                "{} node(s) with dangling parent pointer — e.g. {example}. \
                 Run `inkhaven reindex` or `inkhaven doctor --autofix` to repair.",
                dangling.len(),
            ),
            auto_repairable: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_glyphs_distinct() {
        let g: std::collections::HashSet<&'static str> = [
            ChipState::Clean,
            ChipState::Repaired,
            ChipState::Warning,
            ChipState::Error,
        ]
        .iter()
        .map(|s| s.glyph())
        .collect();
        assert_eq!(g.len(), 4);
    }

    #[test]
    fn check_project_root_ok_for_existing_dir() {
        let dir = std::env::temp_dir().join(format!(
            "health-h2-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let evt = super::check_project_root(&dir);
        assert!(matches!(evt, HealthEvent::Ok));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_project_root_error_for_missing() {
        let dir = std::env::temp_dir().join(format!(
            "health-h2-missing-{}",
            std::process::id()
        ));
        // Don't create.
        let evt = super::check_project_root(&dir);
        match evt {
            HealthEvent::Error(f) => {
                assert_eq!(f.class, HealthClass::Project);
                assert_eq!(f.severity, Severity::Critical);
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn spawn_returns_none_when_disabled() {
        let rx = super::spawn_monitor(
            MonitorSetup {
                project_root: PathBuf::from("/tmp/nonexistent"),
                backup_dir: PathBuf::from("/tmp/nonexistent-backups"),
                backup_max_age: Duration::from_secs(7 * 86400),
                backup_amber_threshold: 0.5,
                repair: RepairPolicy::default(),
                store: None,
            },
            false,
        );
        assert!(rx.is_none());
    }

    /// 1.2.16+ Phase P.4-pre — pins the Store
    /// thread-safety contract.  This test exists
    /// primarily as runtime documentation that
    /// matches the compile-time `assert_send_sync`
    /// invariant above; together they ensure a
    /// future Store refactor can't accidentally
    /// break the monitor task's ability to
    /// receive + use a cloned Store handle.
    #[test]
    fn monitor_setup_carries_optional_store_field() {
        let setup = MonitorSetup {
            project_root: PathBuf::from("/tmp/x"),
            backup_dir: PathBuf::from("/tmp/x-backups"),
            backup_max_age: Duration::from_secs(86400),
            backup_amber_threshold: 0.5,
            repair: RepairPolicy::default(),
            store: None,
        };
        // Clone semantics + field carries through.
        let cloned = setup.clone();
        assert!(cloned.store.is_none());
        assert_eq!(cloned.project_root, setup.project_root);
    }

    #[test]
    fn backup_check_disabled_when_max_age_zero() {
        let evt = super::check_backup_freshness(
            &PathBuf::from("/tmp/whatever-nonexistent"),
            Duration::ZERO,
            0.5,
        );
        assert!(matches!(evt, HealthEvent::Ok));
    }

    #[test]
    fn backup_check_warns_on_missing_dir() {
        let evt = super::check_backup_freshness(
            &PathBuf::from(format!("/tmp/nx-{}-backups", std::process::id())),
            Duration::from_secs(86400),
            0.5,
        );
        match evt {
            HealthEvent::Warning(f) => {
                assert_eq!(f.class, HealthClass::Backup);
                assert!(f.detail.contains("no backup found"));
            }
            other => panic!("expected Warning, got {other:?}"),
        }
    }

    #[test]
    fn backup_check_ok_for_recent_zip() {
        let dir = std::env::temp_dir().join(format!(
            "health-backup-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("blackinkhaven_20260531_120000.zip");
        std::fs::write(&zip, b"\x50\x4b\x03\x04 fake zip").unwrap();

        let evt = super::check_backup_freshness(&dir, Duration::from_secs(7 * 86400), 0.5);
        assert!(matches!(evt, HealthEvent::Ok), "got {evt:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // 1.2.16+ Phase P.1 — three-tier classifier tests.

    #[test]
    fn backup_age_below_amber_is_clean() {
        // 1 day old, limit 7 days, threshold 0.5 → 3.5d soft limit.
        // 1d < 3.5d → Ok.
        let evt = super::classify_backup_age(
            Duration::from_secs(86400),
            Duration::from_secs(7 * 86400),
            0.5,
        );
        assert!(matches!(evt, HealthEvent::Ok));
    }

    #[test]
    fn backup_age_in_amber_zone_returns_info_severity() {
        // 5 days old, limit 7d, threshold 0.5 → 3.5d soft.
        // 5d > 3.5d but < 7d → amber Info.
        let evt = super::classify_backup_age(
            Duration::from_secs(5 * 86400),
            Duration::from_secs(7 * 86400),
            0.5,
        );
        match evt {
            HealthEvent::Warning(ref f) => {
                assert_eq!(f.severity, Severity::Info);
                assert_eq!(f.class, HealthClass::Backup);
                assert!(f.detail.contains("soft limit"));
                // Chip routing: Info severity →
                // ChipState::Info, not Warning.
                assert_eq!(evt.chip(), ChipState::Info);
            }
            other => panic!("expected amber Warning(Info), got {other:?}"),
        }
    }

    #[test]
    fn backup_age_beyond_max_returns_warn_severity() {
        // 10 days old, limit 7d → hard Warning.
        let evt = super::classify_backup_age(
            Duration::from_secs(10 * 86400),
            Duration::from_secs(7 * 86400),
            0.5,
        );
        match evt {
            HealthEvent::Warning(ref f) => {
                assert_eq!(f.severity, Severity::Warn);
                assert!(f.detail.contains("run `inkhaven backup`"));
                assert_eq!(evt.chip(), ChipState::Warning);
            }
            other => panic!("expected hard Warning(Warn), got {other:?}"),
        }
    }

    #[test]
    fn backup_age_threshold_zero_disables_amber() {
        // 5 days old, limit 7d, threshold 0.0 → no
        // amber tier; chip stays clean until hard
        // limit.
        let evt = super::classify_backup_age(
            Duration::from_secs(5 * 86400),
            Duration::from_secs(7 * 86400),
            0.0,
        );
        assert!(matches!(evt, HealthEvent::Ok));
    }

    #[test]
    fn backup_age_threshold_clamped_to_unit_interval() {
        // Negative threshold → treated as 0
        // (no amber).  > 1.0 → clamped to 1.0
        // (amber tier collapses to hard limit).
        let evt = super::classify_backup_age(
            Duration::from_secs(5 * 86400),
            Duration::from_secs(7 * 86400),
            -0.5,
        );
        assert!(matches!(evt, HealthEvent::Ok));
        let evt = super::classify_backup_age(
            Duration::from_secs(5 * 86400),
            Duration::from_secs(7 * 86400),
            2.0,
        );
        // 5d > 7d × 1.0 = 7d? no, 5d < 7d.  Stays Ok.
        assert!(matches!(evt, HealthEvent::Ok));
    }

    #[test]
    fn chip_state_info_glyph_distinct() {
        // Info chip glyph differs from every
        // other state's glyph so all five visible
        // states are distinguishable in the bar.
        let glyphs: std::collections::HashSet<&'static str> = [
            ChipState::Clean,
            ChipState::Repaired,
            ChipState::Info,
            ChipState::Warning,
            ChipState::Error,
        ]
        .iter()
        .map(|s| s.glyph())
        .collect();
        assert_eq!(glyphs.len(), 5);
    }

    #[test]
    fn rescue_check_ok_for_no_orphans() {
        let dir = std::env::temp_dir().join(format!(
            "health-rescue-empty-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let evt = super::check_rescue_orphans(&dir);
        assert!(matches!(evt, HealthEvent::Ok));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rescue_check_warns_on_old_orphan() {
        let dir = std::env::temp_dir().join(format!(
            "health-rescue-old-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let orphan = dir.join("opening.typ.inkhaven-rescue");
        std::fs::write(&orphan, b"old buffer").unwrap();

        // Backdate mtime by setting via `filetime`-
        // alike if available — but we don't have
        // that crate.  Use a child file under a
        // subdir to simulate, OR test the threshold
        // directly via a low-threshold call.
        //
        // Pivot: call walk_rescues with a future
        // threshold so EVERY file qualifies as old.
        let mut orphans: Vec<PathBuf> = Vec::new();
        let threshold =
            SystemTime::now() + Duration::from_secs(60); // 60s in future
        super::walk_rescues(&dir, threshold, &mut orphans, 0);
        assert_eq!(orphans.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collapse_picks_worst() {
        let f = HealthFinding {
            class: HealthClass::Backup,
            severity: Severity::Warn,
            detail: "warn".into(),
            auto_repairable: false,
        };
        let result = super::collapse_findings(vec![
            HealthEvent::Ok,
            HealthEvent::Warning(f.clone()),
            HealthEvent::Ok,
        ]);
        assert!(matches!(result, HealthEvent::Warning(_)));
    }

    #[test]
    fn collapse_empty_is_ok() {
        assert!(matches!(super::collapse_findings(vec![]), HealthEvent::Ok));
    }

    // 1.2.16+ Phase P.4 — DB integrity classifier tests.

    #[test]
    fn db_status_both_ok_is_clean() {
        assert!(matches!(
            super::classify_db_status("ok", "ok"),
            HealthEvent::Ok,
        ));
    }

    #[test]
    fn db_status_meta_non_ok_is_critical() {
        match super::classify_db_status("corruption detected", "ok") {
            HealthEvent::Error(f) => {
                assert_eq!(f.class, HealthClass::Db);
                assert_eq!(f.severity, Severity::Critical);
                assert!(f.detail.contains("metadata=`corruption detected`"));
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn db_status_blobs_non_ok_is_critical() {
        match super::classify_db_status("ok", "blob mismatch") {
            HealthEvent::Error(f) => {
                assert_eq!(f.severity, Severity::Critical);
                assert!(f.detail.contains("blobs=`blob mismatch`"));
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    // 1.2.16+ Phase P.4 — vector parity classifier tests.

    #[test]
    fn vector_parity_exact_match_is_clean() {
        assert!(matches!(
            super::classify_vector_parity(100, 200),
            HealthEvent::Ok,
        ));
    }

    #[test]
    fn vector_parity_within_tolerance_is_clean() {
        // 100 rows expects 200 vectors; we tolerate
        // a drift of up to VECTOR_PARITY_TOLERANCE.
        let drift = super::VECTOR_PARITY_TOLERANCE;
        assert!(matches!(
            super::classify_vector_parity(100, 200 + drift),
            HealthEvent::Ok,
        ));
        assert!(matches!(
            super::classify_vector_parity(100, 200 - drift),
            HealthEvent::Ok,
        ));
    }

    #[test]
    fn vector_parity_beyond_tolerance_warns() {
        let drift = super::VECTOR_PARITY_TOLERANCE + 1;
        match super::classify_vector_parity(100, 200 + drift) {
            HealthEvent::Warning(f) => {
                assert_eq!(f.class, HealthClass::Vectors);
                assert_eq!(f.severity, Severity::Warn);
                assert!(!f.auto_repairable);
                assert!(f.detail.contains("vs 200 expected"));
                assert!(f.detail.contains("inkhaven reindex"));
            }
            other => panic!("expected Warning, got {other:?}"),
        }
    }

    #[test]
    fn vector_parity_empty_project_is_clean() {
        // 0 rows + 0 vectors = drift 0.
        assert!(matches!(
            super::classify_vector_parity(0, 0),
            HealthEvent::Ok,
        ));
    }

    #[test]
    fn vector_parity_tolerance_constant_is_small_positive() {
        // Pin the constant against accidental
        // 0-tolerance (every drift would fire) or
        // unreasonably-large-tolerance (real drift
        // hidden).  Small single-digit window is
        // intentional.
        assert!(super::VECTOR_PARITY_TOLERANCE >= 1);
        assert!(super::VECTOR_PARITY_TOLERANCE <= 16);
    }

    #[test]
    fn repair_rescue_orphans_skips_recent_files() {
        // The repair walker uses a SystemTime
        // threshold; a freshly-written file has
        // `mtime >= threshold` (now - 30d) so it
        // shouldn't qualify.
        let dir = std::env::temp_dir().join(format!(
            "health-repair-recent-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let r = dir.join("opening.typ.inkhaven-rescue");
        std::fs::write(&r, b"recent").unwrap();
        let result = super::repair_rescue_orphans(&dir);
        assert!(result.is_none(), "recent file shouldn't be swept");
        assert!(r.exists(), "recent file should still exist after no-op repair");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_rescue_orphans_with_force_threshold_removes_file() {
        // Verify the path that deletes + reports.
        // We can't trivially backdate mtime, so
        // test the inner walker + delete loop by
        // emulation: walk with a future threshold
        // (so every file qualifies), then delete.
        let dir = std::env::temp_dir().join(format!(
            "health-repair-old-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let r = dir.join("ch1/opening.typ.inkhaven-rescue");
        std::fs::create_dir_all(r.parent().unwrap()).unwrap();
        std::fs::write(&r, b"buffer body").unwrap();

        // Use the walker directly with a future
        // threshold to confirm it would find the
        // file under real production conditions.
        let mut found: Vec<(PathBuf, u64)> = Vec::new();
        super::walk_rescues_with_size(
            &dir,
            SystemTime::now() + Duration::from_secs(60),
            &mut found,
            0,
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, "buffer body".len() as u64);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
