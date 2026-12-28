//! CHRONICLE-1 (2.5) — the draft-history intelligence.
//!
//! CHRONICLE persists the readers' collective verdict at each draft milestone and
//! trends it over time — measuring whether revision is working (did the sag lift,
//! did the voices separate, did the continuity breaks close) and, the signature
//! move, which findings a revision *cleared* versus which *new* ones it
//! *introduced*.
//!
//! It is pure measurement: there is **no** prose-write surface anywhere in this
//! module. The whole diagnostic state is captured from one headless
//! [`crate::cli::editorial::collect`] call (CH-P1), and the cleared/introduced diff
//! is a set difference over each [`EditorialFinding`](crate::editorial::EditorialFinding)'s
//! stable `key()` (3.27 RS-A; pre-3.27 milestones fall back to the message
//! `fingerprint()`, CH-P3).
//!
//! CH-P0 laid the substrate; CH-P1..P5 wired it into capture, the trend/diff, the
//! REDLINE hook, the dashboard, and the Bund surface.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::editorial::{EditorialFinding, EditorialReport, Severity};

pub mod store;

/// Which way a metric moved between two milestones. Every count CHRONICLE trends is
/// "fewer is better" (findings the readers raised), so a fall is [`Better`](Direction::Better).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Better,
    Worse,
    Same,
}

/// One metric's movement between two milestones.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrendDelta {
    pub key: String,
    pub old: i64,
    pub new: i64,
    pub direction: Direction,
}

/// The trend between two milestones: the headline counts (always shown) and the
/// categories that changed (regressions first). `*_intensity` is the raw LECTOR
/// shape reading — informational, never scored better/worse (`None` today; a
/// forward-compatible slot).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Trend {
    pub headline: Vec<TrendDelta>,
    pub categories: Vec<TrendDelta>,
    pub old_intensity: Option<f32>,
    pub new_intensity: Option<f32>,
}

fn direction(old: i64, new: i64) -> Direction {
    use std::cmp::Ordering::*;
    match new.cmp(&old) {
        Less => Direction::Better,
        Greater => Direction::Worse,
        Equal => Direction::Same,
    }
}

fn delta(key: &str, old: usize, new: usize) -> TrendDelta {
    TrendDelta { key: key.to_string(), old: old as i64, new: new as i64, direction: direction(old as i64, new as i64) }
}

fn worse_first(d: Direction) -> u8 {
    match d {
        Direction::Worse => 0,
        Direction::Better => 1,
        Direction::Same => 2,
    }
}

/// Diff two metric vectors (`old` → `new`). Headline counts always appear;
/// per-category rows appear only where the count changed, sorted regressions-first
/// then by the size of the swing. Pure.
pub fn diff_vectors(old: &MetricVector, new: &MetricVector) -> Trend {
    let headline = vec![
        delta("findings", old.total, new.total),
        delta("errors", old.errors, new.errors),
        delta("warnings", old.warnings, new.warnings),
        delta("infos", old.infos, new.infos),
    ];
    let keys: BTreeSet<&String> = old.by_category.keys().chain(new.by_category.keys()).collect();
    let mut categories: Vec<TrendDelta> = keys
        .into_iter()
        .filter_map(|k| {
            let o = old.by_category.get(k).copied().unwrap_or(0);
            let n = new.by_category.get(k).copied().unwrap_or(0);
            (o != n).then(|| delta(k, o, n))
        })
        .collect();
    categories.sort_by(|a, b| {
        worse_first(a.direction)
            .cmp(&worse_first(b.direction))
            .then((b.new - b.old).abs().cmp(&(a.new - a.old).abs()))
            .then(a.key.cmp(&b.key))
    });
    Trend { headline, categories, old_intensity: old.mean_intensity, new_intensity: new.mean_intensity }
}

/// The editorial severity word CHRONICLE stores (matches `EditorialReport`'s own
/// `errors`/`warnings`/`infos` naming).
fn sev_word(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warn => "warn",
        Severity::Info => "info",
    }
}

/// Tally an [`EditorialReport`] into a [`MetricVector`] + the finding set — pure,
/// so the capture logic is unit-testable without a project. The report's own
/// severity/deferred/stale tallies are reused verbatim.
pub fn summarise(report: &EditorialReport) -> (MetricVector, Vec<FindingRef>) {
    let mut m = MetricVector {
        total: report.findings.len(),
        errors: report.errors,
        warnings: report.warnings,
        infos: report.infos,
        deferred: report.deferred,
        stale: report.stale,
        ..Default::default()
    };
    for f in &report.findings {
        *m.by_category.entry(f.category.clone()).or_insert(0) += 1;
        *m.by_response.entry(f.response().label().to_string()).or_insert(0) += 1;
        *m.by_source.entry(f.source.to_string()).or_insert(0) += 1;
    }
    m.sag_count = m.by_category.get("shape_sag").copied().unwrap_or(0);
    let refs = report.findings.iter().map(finding_ref).collect();
    (m, refs)
}

fn finding_ref(f: &EditorialFinding) -> FindingRef {
    FindingRef {
        fingerprint: f.fingerprint(),
        category: f.category.clone(),
        severity: sev_word(f.severity).to_string(),
        location: Some(f.location.label()).filter(|s| s.as_str() != "—"),
        paragraph: f.location.paragraph,
        key: Some(if f.id.key.is_empty() { f.key() } else { f.id.key.clone() }),
        anchor_fp: f.id.anchor_fp,
    }
}

/// Capture the current draft state — one headless
/// [`crate::cli::editorial::collect`] over the whole worklist, tallied into a
/// [`MetricVector`] + finding set. Deterministic (no live AI); the LECTOR
/// `mean_intensity` enrichment is folded in at CH-P2.
pub fn capture(project: &Path, book_name: Option<&str>) -> crate::error::Result<(MetricVector, Vec<FindingRef>)> {
    let (metrics, all, judged) = capture_all(project, book_name)?;
    Ok((metrics, all.into_iter().filter(|f| f.key.as_ref().is_none_or(|k| !judged.contains(k))).collect()))
}

/// [`capture`] with the judged findings kept in the set, and their keys apart
/// (audit 3.27 C38): a milestone records everything, so a finding whose
/// snooze runs out later is *persisted*, not *introduced*; the comparison
/// drops what is judged now from both sides. The metrics count open findings.
pub fn capture_all(
    project: &Path,
    book_name: Option<&str>,
) -> crate::error::Result<(MetricVector, Vec<FindingRef>, std::collections::HashSet<String>)> {
    let full = crate::cli::editorial::collect(project, book_name, None, true)?;
    let (metrics, _) = summarise(&crate::editorial::open_view(&full));
    let (_, all) = summarise(&full);
    let judged = full
        .findings
        .iter()
        .filter(|f| crate::editorial::is_judged(f))
        .map(|f| if f.id.key.is_empty() { f.key() } else { f.id.key.clone() })
        .collect();
    Ok((metrics, all, judged))
}

/// Capture and persist a milestone now, returning its metric vector. The no-IO
/// path shared by `chronicle mark` (CLI, which then prints the headline) and the
/// dashboard's `m` quick-mark (TUI, which must NOT touch stdout in raw mode).
/// `book_slug` is the pre-resolved canonical slug to scope by (`None` = whole
/// project); `book_name` is the same book as a `collect` filter.
pub fn record(
    project: &Path,
    label: &str,
    book_name: Option<&str>,
    book_slug: Option<String>,
    git_ref: Option<String>,
) -> crate::error::Result<MetricVector> {
    let (mut metrics, findings, _) = capture_all(project, book_name)?;
    // 3.27 RS-D — the voices and open threads, for the regression report.
    let (voices, threads) = crate::revision::report::capture_extras(project, book_name)?;
    metrics.voices = Some(voices.into_iter().map(|v| (v.key, v.snap)).collect());
    metrics.open_threads = Some(threads);
    let milestone = Milestone {
        id: Uuid::new_v4(),
        label: label.to_string(),
        day: crate::dayclock::today_days(),
        ts: crate::dayclock::now_secs(),
        book_slug,
        git_ref,
        metrics: metrics.clone(),
    };
    // 3.27 RS-B — the paragraphs as they read now, so `--since <label>` is exact.
    let paragraphs: Vec<crate::revision::Stamp> = crate::revision::current_for_project(project, book_name)?
        .into_iter()
        .map(|c| c.stamp)
        .collect();
    let store = store::ChronicleStore::open_for_project(project)
        .map_err(|e| crate::error::Error::Store(e.to_string()))?;
    store
        .insert_milestone_with(&milestone, &findings, &paragraphs)
        .map_err(|e| crate::error::Error::Store(e.to_string()))?;
    Ok(metrics)
}

/// The readers' collective verdict at one draft milestone, tallied from a single
/// [`crate::cli::editorial::collect`] report. Every count is "fewer is better"
/// (findings the readers raised), so a falling number is an improvement — except
/// [`mean_intensity`](Self::mean_intensity), which is a raw shape reading, not a
/// score. Serialised to the milestone's `metrics_json` column.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricVector {
    /// Total findings across every reader.
    pub total: usize,
    /// Findings by editorial severity (the report's own tallies).
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    /// Findings grouped by their category (`echo`, `shape_sag`, `co_location`, …).
    #[serde(default)]
    pub by_category: BTreeMap<String, usize>,
    /// Findings grouped by REDLINE response kind (`rewrite` / `decision` / `brief`).
    #[serde(default)]
    pub by_response: BTreeMap<String, usize>,
    /// Findings grouped by the detector that raised them (`continuity`,
    /// `read-through`, `stylist`, `doctor`, …).
    #[serde(default)]
    pub by_source: BTreeMap<String, usize>,
    /// Findings hidden by the defer sidecar at capture time.
    pub deferred: usize,
    /// Whether an AI sidecar predated the latest edits (some findings may be stale).
    pub stale: bool,
    /// LECTOR enrichment (CH-P2): mean measured dramatic intensity across chapters
    /// (0..=1), or `None` before the shape read is folded in. A raw reading, never
    /// scored as better/worse.
    #[serde(default)]
    pub mean_intensity: Option<f32>,
    /// Count of `shape_sag` findings — a convenience mirror of `by_category`.
    #[serde(default)]
    pub sag_count: usize,
    /// 3.27 RS-D — each character's CHORUS voice at the mark (`None` for a
    /// milestone marked before 3.27). Keyed by name, or `book/name` when the
    /// mark spans several books.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voices: Option<BTreeMap<String, crate::revision::report::VoiceSnap>>,
    /// 3.27 RS-D — the LECTOR threads still open at the end of the read
    /// (`None` before 3.27).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_threads: Option<Vec<String>>,
}

/// One captured draft milestone: its metric vector plus enough identity to trend
/// and diff it. The `label` is the writer's ("draft-3"); `git_ref` is a string
/// recorded verbatim for the writer's own bookkeeping — CHRONICLE never resolves
/// or enumerates git refs.
#[derive(Debug, Clone)]
pub struct Milestone {
    pub id: Uuid,
    pub label: String,
    /// Days since the epoch (via [`crate::dayclock::today_days`]).
    pub day: i64,
    /// Unix seconds at capture — the trend/ordering key.
    pub ts: i64,
    /// The user book this milestone scopes to, or `None` for the whole project.
    pub book_slug: Option<String>,
    /// A git ref string the writer passed (`--ref`), stored verbatim, never resolved.
    pub git_ref: Option<String>,
    pub metrics: MetricVector,
}

/// A single finding's identity within a milestone — enough to diff two milestones'
/// finding sets (the cleared/introduced hook, CH-P3) and to jump to the paragraph
/// (the dashboard, CH-P4). `fingerprint` is the finding's own stable
/// `category ⟂ message` identity (matching REDLINE's defer key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingRef {
    pub fingerprint: String,
    pub category: String,
    /// The editorial severity word: `"error"` | `"warn"` | `"info"`.
    pub severity: String,
    /// A short display label for the finding's location (chapter, else file).
    pub location: Option<String>,
    /// The anchored paragraph, when the finding resolved to one (the jump target).
    pub paragraph: Option<Uuid>,
    /// 3.27 RS-A — the finding's stable key (`None` in pre-3.27 milestones).
    pub key: Option<String>,
    /// 3.27 RS-A — FNV-1a of the anchor paragraph's text at the milestone.
    pub anchor_fp: Option<u64>,
}

impl FindingRef {
    /// Whether this is an error-severity finding (the gate `check` keys off, CH-P5).
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    /// The finding's message — the part of the `fingerprint` after the category
    /// (`category ⟂ message`). Falls back to the whole fingerprint if malformed.
    pub fn message(&self) -> &str {
        self.fingerprint.split('\u{1}').nth(1).unwrap_or(self.fingerprint.as_str())
    }
}

/// The cleared / introduced / persisted split between two milestones' finding sets
/// — the REDLINE hook. Set difference over each finding's stable `fingerprint`:
/// what a revision *resolved*, what it *introduced*, and what still stands.
#[derive(Debug, Clone, Default)]
pub struct FindingDiff {
    /// In `old`, gone from `new` — the revision resolved these.
    pub cleared: Vec<FindingRef>,
    /// New since `old` — the revision (or the edits around it) introduced these.
    pub introduced: Vec<FindingRef>,
    /// In both (the current copy) — unchanged.
    pub persisted: Vec<FindingRef>,
}

/// Severity ordering for the itemised lists: errors first, then warnings, then info.
fn sev_rank(sev: &str) -> u8 {
    match sev {
        "error" => 0,
        "warn" => 1,
        _ => 2,
    }
}

/// Diff two finding sets (`old` → `new`) into cleared / introduced / persisted.
/// `cleared` and `introduced` are sorted errors-first (the worst news at the top).
/// Pure.
pub fn diff_findings(old: &[FindingRef], new: &[FindingRef]) -> FindingDiff {
    // 3.27 RS-A — compare by stable key when both milestones recorded keys, so a
    // reworded finding is not reported as cleared-and-introduced. A pre-3.27
    // milestone has none, and then both sides use the message fingerprint.
    let by_key = old.iter().chain(new.iter()).all(|f| f.key.is_some());
    let ident = |f: &FindingRef| -> String {
        match (&f.key, by_key) {
            (Some(k), true) => k.clone(),
            _ => f.fingerprint.clone(),
        }
    };
    let old_ids: BTreeSet<String> = old.iter().map(ident).collect();
    let new_ids: BTreeSet<String> = new.iter().map(ident).collect();

    let mut cleared: Vec<FindingRef> =
        old.iter().filter(|f| !new_ids.contains(&ident(f))).cloned().collect();
    let mut introduced: Vec<FindingRef> =
        new.iter().filter(|f| !old_ids.contains(&ident(f))).cloned().collect();
    let persisted: Vec<FindingRef> =
        new.iter().filter(|f| old_ids.contains(&ident(f))).cloned().collect();

    let by_severity = |v: &mut Vec<FindingRef>| {
        v.sort_by(|a, b| {
            sev_rank(&a.severity)
                .cmp(&sev_rank(&b.severity))
                .then(a.category.cmp(&b.category))
                .then(a.fingerprint.cmp(&b.fingerprint))
        });
    };
    by_severity(&mut cleared);
    by_severity(&mut introduced);
    FindingDiff { cleared, introduced, persisted }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_vector_json_round_trips() {
        let mut mv = MetricVector { total: 5, errors: 1, warnings: 2, infos: 2, ..Default::default() };
        mv.by_category.insert("echo".into(), 2);
        mv.by_response.insert("rewrite".into(), 3);
        mv.by_source.insert("continuity".into(), 1);
        mv.mean_intensity = Some(0.5);
        mv.sag_count = 1;
        let s = serde_json::to_string(&mv).unwrap();
        let back: MetricVector = serde_json::from_str(&s).unwrap();
        assert_eq!(mv, back);
    }

    #[test]
    fn summarise_tallies_the_report_by_every_axis() {
        use crate::editorial::{Location, Severity};
        let mk = |cat: &str, sev: Severity, src: &'static str, para: bool| EditorialFinding {
            category: cat.into(),
            severity: sev,
            location: Location {
                chapter: Some("ch. 3".into()),
                paragraph: para.then(uuid::Uuid::now_v7),
                ..Default::default()
            },
            message: format!("{cat} msg"),
            hint: None,
            source: src,
            autofixable: false,
            id: Default::default(),
        };
        let report = EditorialReport {
            findings: vec![
                mk("echo", Severity::Warn, "doctor", true),      // rewrite
                mk("shape_sag", Severity::Info, "read-through", false), // brief
                mk("co_location", Severity::Error, "continuity", true), // decision
            ],
            errors: 1,
            warnings: 1,
            infos: 1,
            deferred: 2,
            returned: 0,
            stale: true,
            since: None,
        };
        let (m, refs) = summarise(&report);
        assert_eq!(m.total, 3);
        assert_eq!((m.errors, m.warnings, m.infos), (1, 1, 1));
        assert_eq!(m.deferred, 2);
        assert!(m.stale);
        assert_eq!(m.by_category.get("echo"), Some(&1));
        assert_eq!(m.by_source.get("continuity"), Some(&1));
        assert_eq!(m.by_response.get("rewrite"), Some(&1)); // echo
        assert_eq!(m.by_response.get("decision"), Some(&1)); // co_location
        assert_eq!(m.by_response.get("brief"), Some(&1)); // shape_sag
        assert_eq!(m.sag_count, 1);
        // finding set: fingerprints + severity words + jump targets.
        assert_eq!(refs.len(), 3);
        let co = refs.iter().find(|r| r.category == "co_location").unwrap();
        assert_eq!(co.severity, "error");
        assert!(co.paragraph.is_some());
        assert_eq!(co.location.as_deref(), Some("ch. 3"));
    }

    #[test]
    fn diff_vectors_polarity_and_regressions_first() {
        let mut old = MetricVector { total: 31, errors: 4, warnings: 12, infos: 15, ..Default::default() };
        old.by_category.insert("echo".into(), 4);
        old.by_category.insert("co_location".into(), 2);
        old.by_category.insert("shape_sag".into(), 3);
        old.by_category.insert("filter".into(), 1); // unchanged below

        let mut new = MetricVector { total: 27, errors: 2, warnings: 11, infos: 14, ..Default::default() };
        new.by_category.insert("echo".into(), 2); // ▼
        new.by_category.insert("co_location".into(), 0); // cleared
        new.by_category.insert("shape_sag".into(), 1); // ▼
        new.by_category.insert("filter".into(), 1); // unchanged → omitted
        new.by_category.insert("confusion".into(), 1); // NEW ▲

        let t = diff_vectors(&old, &new);

        // Headline: fewer findings/errors = Better.
        let findings = t.headline.iter().find(|d| d.key == "findings").unwrap();
        assert_eq!((findings.old, findings.new), (31, 27));
        assert_eq!(findings.direction, Direction::Better);
        assert_eq!(t.headline.iter().find(|d| d.key == "errors").unwrap().direction, Direction::Better);

        // Categories: only changed ones; the regression (confusion) sorts first.
        assert_eq!(t.categories.first().unwrap().key, "confusion");
        assert_eq!(t.categories.first().unwrap().direction, Direction::Worse);
        assert!(t.categories.iter().all(|d| d.key != "filter"), "unchanged category omitted");
        let colo = t.categories.iter().find(|d| d.key == "co_location").unwrap();
        assert_eq!((colo.old, colo.new, colo.direction), (2, 0, Direction::Better));
    }

    #[test]
    fn diff_vectors_omits_unchanged_categories() {
        let mut old = MetricVector::default();
        old.by_category.insert("echo".into(), 2);
        let mut new = MetricVector::default();
        new.by_category.insert("echo".into(), 2);
        assert!(diff_vectors(&old, &new).categories.is_empty());
    }

    fn fref(fp: &str, cat: &str, sev: &str) -> FindingRef {
        FindingRef {
            fingerprint: fp.into(),
            category: cat.into(),
            severity: sev.into(),
            location: None,
            paragraph: None,
            key: None,
            anchor_fp: None,
        }
    }

    #[test]
    fn diff_findings_partitions_and_extracts_message() {
        let old = vec![
            fref("echo\u{1}about ×5", "echo", "warn"),
            fref("co_location\u{1}Mara in two places", "co_location", "error"),
        ];
        let new = vec![
            fref("echo\u{1}about ×5", "echo", "warn"), // persisted
            fref("confusion\u{1}who is Cael?", "confusion", "warn"), // introduced
        ];
        let d = diff_findings(&old, &new);
        assert_eq!(cats(&d.cleared), vec!["co_location"]); // gone from new
        assert_eq!(cats(&d.introduced), vec!["confusion"]); // new
        assert_eq!(cats(&d.persisted), vec!["echo"]); // in both
        // message extracts the part after the category.
        assert_eq!(d.introduced[0].message(), "who is Cael?");
        assert_eq!(d.cleared[0].message(), "Mara in two places");
    }

    #[test]
    fn diff_findings_sorts_errors_first() {
        let new = vec![
            fref("z\u{1}i", "z-info", "info"),
            fref("a\u{1}e", "a-error", "error"),
            fref("m\u{1}w", "m-warn", "warn"),
        ];
        let d = diff_findings(&[], &new);
        assert_eq!(
            d.introduced.iter().map(|f| f.severity.as_str()).collect::<Vec<_>>(),
            vec!["error", "warn", "info"]
        );
    }

    fn cats(v: &[FindingRef]) -> Vec<&str> {
        v.iter().map(|f| f.category.as_str()).collect()
    }

    #[test]
    fn finding_ref_error_gate() {
        let mk = |sev: &str| FindingRef {
            fingerprint: "k".into(),
            category: "c".into(),
            severity: sev.into(),
            location: None,
            paragraph: None,
            key: None,
            anchor_fp: None,
        };
        assert!(mk("error").is_error());
        assert!(!mk("warn").is_error());
        assert!(!mk("info").is_error());
    }

    #[test]
    fn diff_uses_keys_when_both_milestones_have_them_and_fingerprints_otherwise() {
        let r = |fp: &str, key: Option<&str>| FindingRef {
            fingerprint: fp.into(),
            category: "timeline".into(),
            severity: "warn".into(),
            location: None,
            paragraph: None,
            key: key.map(String::from),
            anchor_fp: None,
        };
        // Reworded between milestones, same key → persisted, not cleared + introduced.
        let d = diff_findings(&[r("timeline\u{1}in ch. 3", Some("k1"))], &[r("timeline\u{1}in ch. 4", Some("k1"))]);
        assert_eq!((d.cleared.len(), d.introduced.len(), d.persisted.len()), (0, 0, 1));
        // A pre-3.27 milestone (no keys) → the fingerprint decides, as before.
        let d = diff_findings(&[r("timeline\u{1}in ch. 3", None)], &[r("timeline\u{1}in ch. 4", Some("k1"))]);
        assert_eq!((d.cleared.len(), d.introduced.len(), d.persisted.len()), (1, 1, 0));
        let d = diff_findings(&[r("timeline\u{1}same", None)], &[r("timeline\u{1}same", Some("k1"))]);
        assert_eq!(d.persisted.len(), 1);
    }
}