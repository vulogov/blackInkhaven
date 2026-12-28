//! 3.27 RS-D — the regression report: what a revision did to the readers'
//! verdict.
//!
//! `inkhaven changes --since <x> --report` puts the change set beside the
//! findings at the baseline and now:
//! - findings **introduced** and **cleared**, each marked *by your edits* (its
//!   paragraph is in the change set) or *elsewhere*, and how many persist;
//! - LECTOR threads **opened** and **closed** (still open at the end of the read
//!   now but not then, and the reverse);
//! - characters whose CHORUS **voice moved** off what it was at the baseline,
//!   with the changed chapters whose dialogue for them is furthest from it;
//! - the word deltas per chapter (from the change set).
//!
//! The findings at the baseline come from the milestone, or from the last
//! Editorial Pass for `last-run`. A date or a git ref has no findings record of
//! its own, so the report uses the latest milestone marked at or before it and
//! says so. Voices and threads are recorded by `chronicle mark` from 3.27 on.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Baseline, ChangeSet, ChapterDelta};
use crate::chronicle::{diff_findings, FindingRef};

/// The voice axes a snapshot holds, in [`crate::chorus::distinct::feature_vector`] order.
pub const VOICE_AXES: [&str; 6] =
    ["sentence length", "rhythm variety", "burstiness", "lexical diversity", "hedging", "interiority"];

/// A voice moved when its axes changed by this much (RMS of relative changes).
pub const VOICE_SHIFT: f32 = 0.15;

/// One character's voice at a point: the CHORUS feature vector over all their
/// dialogue.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VoiceSnap {
    pub features: [f32; 6],
    pub utterances: u32,
    /// Enough dialogue to compare (CHORUS `Confidence::is_comparable`).
    pub comparable: bool,
}

/// A voice now, with its per-chapter features (for blame).
#[derive(Debug, Clone)]
pub struct VoiceNow {
    pub key: String,
    pub book: Uuid,
    pub snap: VoiceSnap,
    pub per_chapter: Vec<(u32, [f32; 6])>,
}

/// RMS of the per-axis relative change from `old` to `new`. The denominator has
/// a floor so an axis near zero (hedging in a terse voice) can't explode.
pub fn voice_distance(old: &[f32; 6], new: &[f32; 6]) -> f32 {
    let sum: f32 = old
        .iter()
        .zip(new)
        .map(|(o, n)| {
            let d = (n - o) / o.abs().max(n.abs()).max(0.05);
            d * d
        })
        .sum();
    (sum / old.len() as f32).sqrt()
}

/// The baseline's side of the comparison.
#[derive(Debug, Clone, Default)]
pub struct Recorded {
    /// Where the findings came from (`milestone "d2"`, `the last Editorial Pass`, …).
    pub label: String,
    pub findings: Vec<FindingRef>,
    pub voices: Option<BTreeMap<String, VoiceSnap>>,
    pub open_threads: Option<Vec<String>>,
}

/// One introduced or cleared finding.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub category: String,
    pub severity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraph: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Its paragraph is in the change set.
    pub by_edits: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Threads {
    pub opened: Vec<String>,
    pub closed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AxisMove {
    pub axis: &'static str,
    pub before: f32,
    pub after: f32,
}

/// A changed chapter whose dialogue for the character sits far from their
/// baseline voice.
#[derive(Debug, Clone, Serialize)]
pub struct Blame {
    pub chapter: u32,
    pub title: String,
    pub distance: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct VoiceShift {
    pub character: String,
    pub shift: f32,
    /// The axes that moved most (largest relative change first).
    pub axes: Vec<AxisMove>,
    /// Changed chapters, furthest from the baseline voice first. Empty when no
    /// changed chapter has enough of their dialogue to measure.
    pub chapters: Vec<Blame>,
}

/// The whole report.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub since: String,
    pub basis: String,
    pub exact: bool,
    /// Where the baseline findings came from; `None` when there is no record.
    pub findings_from: Option<String>,
    pub introduced: Vec<Row>,
    pub cleared: Vec<Row>,
    pub persisted: usize,
    /// `None` when the baseline recorded no threads (marked before 3.27, or a
    /// last run).
    pub threads: Option<Threads>,
    /// `None` when the baseline recorded no voices.
    pub voices: Option<Vec<VoiceShift>>,
    pub chapters: Vec<ChapterDelta>,
}

impl Report {
    /// Introduced findings at or above `severity` (`error` | `warn` | `info`).
    pub fn introduced_at_least(&self, severity: &str) -> usize {
        let rank = |s: &str| match s {
            "error" => 0,
            "warn" | "warning" => 1,
            _ => 2,
        };
        let floor = rank(severity);
        self.introduced.iter().filter(|r| rank(&r.severity) <= floor).count()
    }
}

fn row(f: &FindingRef, edited: &HashSet<Uuid>) -> Row {
    Row {
        category: f.category.clone(),
        severity: f.severity.clone(),
        location: f.location.clone(),
        message: f.message().to_string(),
        paragraph: f.paragraph,
        key: f.key.clone(),
        by_edits: f.paragraph.is_some_and(|p| edited.contains(&p)),
    }
}

/// Compare the baseline with now. Pure. `changed_chapter(book, ord)` names a
/// changed chapter (its title) in a book's top-level numbering, for voice blame.
pub fn compare(
    set: &ChangeSet,
    base: Option<&Recorded>,
    now_findings: &[FindingRef],
    judged: &HashSet<String>,
    now_threads: &[String],
    now_voices: &[VoiceNow],
    changed_chapter: &dyn Fn(Uuid, u32) -> Option<String>,
) -> Report {
    let mut report = Report {
        since: set.since.clone(),
        basis: set.basis.clone(),
        exact: set.exact,
        chapters: set.chapters.clone(),
        ..Default::default()
    };
    let Some(base) = base else { return report };
    report.findings_from = Some(base.label.clone());

    // The paragraphs the revision touched, removed ones included (a finding
    // cleared with its paragraph was cleared by the edit).
    let mut edited = set.touched();
    edited.extend(set.removed.iter().filter_map(|c| c.id));

    // What is judged now is out of both sides (audit 3.27 C38): a snooze
    // that ran out since the baseline is not an introduced finding, and a
    // finding dismissed since is not a cleared one.
    let open = |fs: &[FindingRef]| -> Vec<FindingRef> {
        fs.iter().filter(|f| f.key.as_ref().is_none_or(|k| !judged.contains(k))).cloned().collect()
    };
    let fd = diff_findings(&open(&base.findings), &open(now_findings));
    report.introduced = fd.introduced.iter().map(|f| row(f, &edited)).collect();
    report.cleared = fd.cleared.iter().map(|f| row(f, &edited)).collect();
    report.persisted = fd.persisted.len();
    // By-your-edits first within each list (the diff already sorts by severity).
    report.introduced.sort_by_key(|r| !r.by_edits);
    report.cleared.sort_by_key(|r| !r.by_edits);

    if let Some(then) = &base.open_threads {
        let then: BTreeSet<&String> = then.iter().collect();
        let now: BTreeSet<&String> = now_threads.iter().collect();
        report.threads = Some(Threads {
            opened: now.difference(&then).map(|s| s.to_string()).collect(),
            closed: then.difference(&now).map(|s| s.to_string()).collect(),
        });
    }

    if let Some(then) = &base.voices {
        let mut shifts = Vec::new();
        for v in now_voices {
            // Keys are `book/name`; a milestone from before 3.27.1 with one
            // book in scope keyed the bare name (audit 3.27 C36).
            let Some(old) = then.get(&v.key).or_else(|| v.key.split_once('/').and_then(|(_, n)| then.get(n))) else {
                continue;
            };
            if !(old.comparable && v.snap.comparable) {
                continue;
            }
            let shift = voice_distance(&old.features, &v.snap.features);
            if shift < VOICE_SHIFT {
                continue;
            }
            let mut axes: Vec<(f32, AxisMove)> = VOICE_AXES
                .iter()
                .enumerate()
                .map(|(i, axis)| {
                    let (b, a) = (old.features[i], v.snap.features[i]);
                    let rel = ((a - b) / b.abs().max(a.abs()).max(0.05)).abs();
                    (rel, AxisMove { axis, before: b, after: a })
                })
                .filter(|(rel, _)| *rel >= VOICE_SHIFT)
                .collect();
            axes.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut chapters: Vec<Blame> = v
                .per_chapter
                .iter()
                .filter_map(|(ord, f)| {
                    changed_chapter(v.book, *ord).map(|title| Blame {
                        chapter: *ord,
                        title,
                        distance: voice_distance(&old.features, f),
                    })
                })
                .collect();
            chapters.sort_by(|a, b| b.distance.partial_cmp(&a.distance).unwrap_or(std::cmp::Ordering::Equal));
            chapters.truncate(3);
            shifts.push(VoiceShift {
                character: v.key.clone(),
                shift,
                axes: axes.into_iter().map(|(_, m)| m).take(3).collect(),
                chapters,
            });
        }
        shifts.sort_by(|a, b| b.shift.partial_cmp(&a.shift).unwrap_or(std::cmp::Ordering::Equal));
        report.voices = Some(shifts);
    }
    report
}

// ── IO ──────────────────────────────────────────────────────────────────────

/// The user books in scope (one named book, else all of them).
fn books<'h>(
    h: &'h crate::store::hierarchy::Hierarchy,
    book_name: Option<&str>,
) -> crate::error::Result<Vec<&'h crate::store::node::Node>> {
    use crate::store::node::NodeKind;
    Ok(match book_name {
        Some(_) => vec![crate::cli::resolve_user_book(h, book_name, "changes").map_err(crate::error::Error::Store)?],
        None => h
            .children_of(None)
            .into_iter()
            .filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
            .collect(),
    })
}

/// The CHORUS voices now (refreshing the dialogue index first) and the LECTOR
/// threads still open at the end of the read.
pub fn capture_extras(project: &Path, book_name: Option<&str>) -> crate::error::Result<(Vec<VoiceNow>, Vec<String>)> {
    use crate::error::Error;
    let layout = crate::project::ProjectLayout::new(project);
    let cfg = crate::config::Config::load_layered(&layout.config_path())?;
    let store = crate::store::Store::open(layout.clone(), &cfg)?;
    let h = crate::store::hierarchy::Hierarchy::load(&store)?;
    let now = chrono::Utc::now().to_rfc3339();

    let books = books(&h, book_name)?;
    let mut voices = Vec::new();
    if !books.is_empty() {
        let pstore = crate::prose::ProseStore::open(store.project_root()).map_err(|e| Error::Store(e.to_string()))?;
        let ds = crate::dialogue::DialogueStore::open(store.project_root()).map_err(|e| Error::Store(e.to_string()))?;
        for book in &books {
            crate::dialogue::refresh_book(&ds, &layout, &h, &cfg, book, None, &now)
                .map_err(|e| Error::Store(e.to_string()))?;
            let profiles = crate::chorus::voices::character_profiles(&pstore, &ds, &cfg, book, None, &now)
                .map_err(|e| Error::Store(e.to_string()))?;
            for v in profiles {
                let key = format!("{}/{}", book.slug, v.name);
                let per_chapter = v
                    .per_chapter
                    .iter()
                    .filter_map(|p| match p.scope {
                        crate::prose::VoiceScope::Chapter(ord) => {
                            Some((ord, crate::chorus::distinct::feature_vector(p)))
                        }
                        _ => None,
                    })
                    .collect();
                voices.push(VoiceNow {
                    key,
                    book: book.id,
                    snap: VoiceSnap {
                        features: crate::chorus::distinct::feature_vector(&v.profile),
                        utterances: v.utterances,
                        comparable: v.confidence.is_comparable(),
                    },
                    per_chapter,
                });
            }
        }
    }

    let read = crate::lector::walk::read_forward(&store, &cfg, &layout, &h);
    let mut open: Vec<String> = Vec::new();
    for c in &read.chapters {
        open.extend(c.opened_threads.iter().cloned());
        open.retain(|t| !c.resolved_threads.contains(t));
    }
    open.sort();
    open.dedup();
    Ok((voices, open))
}

/// The findings (and, for a milestone, voices and threads) recorded at a baseline.
fn recorded(project: &Path, baseline: &Baseline, book_name: Option<&str>) -> crate::error::Result<Option<Recorded>> {
    use crate::chronicle::store::ChronicleStore;
    use crate::error::Error;
    let serr = |e: anyhow::Error| Error::Store(e.to_string());
    let from_milestone = |m: crate::chronicle::Milestone, label: String| -> crate::error::Result<Recorded> {
        let store = ChronicleStore::open_for_project(project).map_err(serr)?;
        Ok(Recorded {
            label,
            findings: store.findings_for(m.id).map_err(serr)?,
            voices: m.metrics.voices.clone(),
            open_threads: m.metrics.open_threads.clone(),
        })
    };
    let book_slug = super::book_slug(project, book_name)?;
    let nearest_before = |ts: i64| -> crate::error::Result<Option<crate::chronicle::Milestone>> {
        let store = ChronicleStore::open_for_project(project).map_err(serr)?;
        let mut ms = store.list_in_scope(book_slug.as_deref()).map_err(serr)?;
        ms.retain(|m| m.ts <= ts);
        Ok(ms.into_iter().max_by_key(|m| m.ts))
    };
    match baseline {
        Baseline::Milestone(label) => {
            let store = ChronicleStore::open_for_project(project).map_err(serr)?;
            match store.by_label_in(label, book_slug.as_deref()).map_err(serr)? {
                Some(m) => Ok(Some(from_milestone(m, format!("milestone \"{label}\""))?)),
                None => Ok(None),
            }
        }
        Baseline::LastRun => {
            // Audit 3.27 C5: only a run over this book (or every book,
            // narrowed to it) stands as its baseline.
            let recorded = super::load_last_run_book(project).flatten();
            if !super::last_run_covers(recorded.as_deref(), book_slug.as_deref()) {
                return Ok(None);
            }
            let narrow: Option<HashSet<Uuid>> = match (&recorded, &book_slug) {
                (None, Some(_)) => Some(
                    super::current_for_project(project, book_name)?.into_iter().map(|c| c.stamp.id).collect(),
                ),
                _ => None,
            };
            Ok(super::load_last_run_findings(project).map(|mut findings| {
                if let Some(ids) = &narrow {
                    findings.retain(|f| f.paragraph.is_none_or(|p| ids.contains(&p)));
                }
                Recorded { label: "the last Editorial Pass".into(), findings, voices: None, open_threads: None }
            }))
        }
        Baseline::Time(t) => match nearest_before(t.timestamp())? {
            Some(m) => {
                let label = format!("milestone \"{}\" (the latest mark before it)", m.label);
                Ok(Some(from_milestone(m, label)?))
            }
            None => Ok(None),
        },
        Baseline::Git(r) => {
            let ts = crate::revision::check_git_ref(r).ok().and_then(|_| std::process::Command::new("git")
                .arg("-C")
                .arg(project)
                .args(["log", "-1", "--format=%ct", r])
                .output()
                .ok())
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| s.trim().parse::<i64>().ok());
            match ts {
                Some(ts) => match nearest_before(ts)? {
                    Some(m) => {
                        let label = format!("milestone \"{}\" (the latest mark before {r})", m.label);
                        Ok(Some(from_milestone(m, label)?))
                    }
                    None => Ok(None),
                },
                None => Ok(None),
            }
        }
    }
}

/// 3.27 RS-E — the finding keys recorded at a baseline (`None` when nothing
/// was recorded there), for the Editorial Pass's *new* badge.
pub fn recorded_keys(
    project: &Path,
    baseline: &Baseline,
    book_name: Option<&str>,
) -> crate::error::Result<Option<HashSet<String>>> {
    Ok(recorded(project, baseline, book_name)?.map(|r| r.findings.into_iter().filter_map(|f| f.key).collect()))
}

/// Build the report for a project.
pub fn build(project: &Path, baseline: &Baseline, book_name: Option<&str>) -> crate::error::Result<Report> {
    let (_, now_findings, judged) = crate::chronicle::capture_all(project, book_name)?;
    build_with(project, baseline, book_name, &now_findings, &judged)
}

/// [`build`] over findings already captured (the TUI's CHRONICLE view has them).
pub fn build_with(
    project: &Path,
    baseline: &Baseline,
    book_name: Option<&str>,
    now_findings: &[FindingRef],
    judged: &HashSet<String>,
) -> crate::error::Result<Report> {
    let set = super::changes_since(project, baseline, book_name)?;
    let base = recorded(project, baseline, book_name)?;
    let (voices, threads) = if base.as_ref().is_some_and(|b| b.voices.is_some() || b.open_threads.is_some()) {
        capture_extras(project, book_name)?
    } else {
        (Vec::new(), Vec::new())
    };

    // Changed chapters per book, in each book's top-level numbering.
    let layout = crate::project::ProjectLayout::new(project);
    let cfg = crate::config::Config::load_layered(&layout.config_path())?;
    let store = crate::store::Store::open(layout.clone(), &cfg)?;
    let h = crate::store::hierarchy::Hierarchy::load(&store)?;
    let scope = super::DeltaScope::build(&layout, &h, &set);
    let mut changed: BTreeMap<(Uuid, u32), String> = BTreeMap::new();
    for book in books(&h, book_name)? {
        let chapters: Vec<&crate::store::node::Node> = h
            .children_of(Some(book.id))
            .into_iter()
            .filter(|n| n.kind == crate::store::node::NodeKind::Chapter)
            .collect();
        for (i, ch) in chapters.iter().enumerate() {
            if scope.chapters.contains(&ch.id) {
                changed.insert((book.id, (i + 1) as u32), ch.title.clone());
            }
        }
    }
    Ok(compare(&set, base.as_ref(), now_findings, judged, &threads, &voices, &|b, o| changed.get(&(b, o)).cloned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::revision::Changed;

    fn fr(key: &str, sev: &str, para: Option<u128>) -> FindingRef {
        FindingRef {
            fingerprint: format!("cat\u{1}{key} message"),
            category: "cat".into(),
            severity: sev.into(),
            location: None,
            paragraph: para.map(Uuid::from_u128),
            key: Some(key.into()),
            anchor_fp: None,
        }
    }

    fn edited(id: u128) -> Changed {
        Changed {
            id: Some(Uuid::from_u128(id)),
            title: "p".into(),
            chapter: "Two".into(),
            from_chapter: None,
            words_before: Some(1),
            words_after: Some(2),
        }
    }

    #[test]
    fn introduced_and_cleared_are_split_by_whether_the_edits_touched_them() {
        let set = ChangeSet { since: "m".into(), basis: "milestone".into(), exact: true, edited: vec![edited(7)], ..Default::default() };
        let base = Recorded {
            label: "milestone \"m\"".into(),
            findings: vec![fr("a", "warn", Some(7)), fr("b", "info", Some(9)), fr("keep", "info", Some(9))],
            ..Default::default()
        };
        let now = vec![fr("keep", "info", Some(9)), fr("c", "error", Some(7)), fr("d", "warn", Some(9))];
        let r = compare(&set, Some(&base), &now, &HashSet::new(), &[], &[], &|_, _| None);
        assert_eq!(r.persisted, 1);
        let intro: Vec<(&str, bool)> = r.introduced.iter().map(|x| (x.key.as_deref().unwrap(), x.by_edits)).collect();
        assert_eq!(intro, vec![("c", true), ("d", false)]);
        let cleared: Vec<(&str, bool)> = r.cleared.iter().map(|x| (x.key.as_deref().unwrap(), x.by_edits)).collect();
        assert_eq!(cleared, vec![("a", true), ("b", false)]);
        assert_eq!(r.introduced_at_least("error"), 1);
        assert_eq!(r.introduced_at_least("warn"), 2);
        assert!(r.threads.is_none() && r.voices.is_none(), "nothing recorded, nothing claimed");
    }

    #[test]
    fn no_record_means_no_finding_lists() {
        let set = ChangeSet { since: "3d".into(), basis: "date".into(), ..Default::default() };
        let r = compare(&set, None, &[fr("x", "error", None)], &HashSet::new(), &[], &[], &|_, _| None);
        assert!(r.findings_from.is_none() && r.introduced.is_empty());
        assert_eq!(r.introduced_at_least("info"), 0);
    }

    #[test]
    fn threads_opened_and_closed_compare_the_open_sets() {
        let set = ChangeSet::default();
        let base = Recorded { label: "m".into(), open_threads: Some(vec!["the letter".into(), "the key".into()]), ..Default::default() };
        let r = compare(&set, Some(&base), &[], &HashSet::new(), &["the key".into(), "the ring".into()], &[], &|_, _| None);
        let t = r.threads.unwrap();
        assert_eq!(t.opened, vec!["the ring".to_string()]);
        assert_eq!(t.closed, vec!["the letter".to_string()]);
    }

    #[test]
    fn a_voice_that_moved_names_the_changed_chapters_responsible() {
        let book = Uuid::from_u128(1);
        let old = VoiceSnap { features: [12.0, 0.5, 0.2, 0.7, 0.02, 0.1], utterances: 30, comparable: true };
        let moved = [18.0, 0.8, 0.2, 0.7, 0.02, 0.1];
        let base = Recorded {
            label: "m".into(),
            voices: Some(BTreeMap::from([("Mara".to_string(), old.clone()), ("Tobin".to_string(), old.clone())])),
            ..Default::default()
        };
        let now = vec![
            VoiceNow {
                key: "Mara".into(),
                book,
                snap: VoiceSnap { features: moved, ..old.clone() },
                per_chapter: vec![(1, old.features), (2, moved), (3, [30.0, 0.9, 0.2, 0.7, 0.02, 0.1])],
            },
            VoiceNow { key: "Tobin".into(), book, snap: old.clone(), per_chapter: vec![] },
        ];
        let changed = |_b: Uuid, o: u32| (o == 2 || o == 3).then(|| format!("ch{o}"));
        let r = compare(&ChangeSet::default(), Some(&base), &[], &HashSet::new(), &[], &now, &changed);
        let v = r.voices.unwrap();
        assert_eq!(v.len(), 1, "Tobin held still");
        assert_eq!(v[0].character, "Mara");
        assert_eq!(v[0].axes[0].axis, "rhythm variety");
        let ch: Vec<u32> = v[0].chapters.iter().map(|b| b.chapter).collect();
        assert_eq!(ch, vec![3, 2], "only changed chapters, furthest first");
    }

    #[test]
    fn voice_distance_is_relative_and_floored() {
        let a = [10.0, 0.5, 0.2, 0.7, 0.0, 0.0];
        assert!(voice_distance(&a, &a) < 1e-6);
        let b = [10.0, 0.5, 0.2, 0.7, 0.01, 0.0];
        assert!(voice_distance(&a, &b) < VOICE_SHIFT, "a hair on a near-zero axis is not a shift");
    }
}
