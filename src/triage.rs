//! 3.27 RS-A — findings triage that remembers.
//!
//! One row per judged finding in `<project>/.inkhaven/findings.duckdb`, keyed
//! by the finding's stable [`EditorialFinding::key`](crate::editorial::EditorialFinding::key):
//! its state (`dismissed` or `intended`), the FNV-1a hash of the anchor
//! paragraph when it was judged, when, and an optional note.
//!
//! A judged finding stays hidden while its anchor paragraph reads the same.
//! Once that paragraph's text changes, the judgement no longer applies and the
//! finding comes back (the row stays, so `inkhaven triage list` can show it as
//! *returned*). Unanchored findings stay hidden until reopened.
//!
//! The 1.3.6 sidecar `.inkhaven/editorial-dismissed.json` held message-based
//! fingerprints. On first open its entries are imported as `legacy` rows that
//! match a finding's old [`fingerprint`](crate::editorial::EditorialFinding::fingerprint),
//! and the file is renamed to `editorial-dismissed.json.migrated`.
//!
//! The store is opened per operation and dropped, so the TUI and a CLI run
//! never hold it at the same time for long.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use duckdb::types::Value as DuckValue;

use crate::editorial::EditorialFinding;
use crate::storage::engine::StorageEngine;

const INIT_SQL: &str = "
    CREATE TABLE IF NOT EXISTS triage (
        key        TEXT    PRIMARY KEY,
        state      TEXT    NOT NULL,   -- dismissed | intended
        anchor_fp  BIGINT,             -- FNV-1a of the anchor paragraph, NULL = unanchored
        judged_at  BIGINT  NOT NULL,   -- unix seconds
        note       TEXT,
        legacy     BOOLEAN NOT NULL DEFAULT FALSE,  -- a 1.3.6 message fingerprint
        until_at   BIGINT              -- 3.27 RS-E: a snooze ends then (unix seconds)
    );
";

/// v2 (3.27 RS-E) — snoozes.
const MIGRATIONS: &[(i64, &[&str])] = &[(2, &["ALTER TABLE triage ADD COLUMN IF NOT EXISTS until_at BIGINT"])];

/// How long `z` in the Editorial Pass snoozes a finding.
pub const SNOOZE_DAYS: i64 = 7;

/// How a finding was judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not now / not a problem — hidden until its paragraph changes.
    Dismissed,
    /// Deliberate — the author meant it (RS-F offers a CANON decision).
    Intended,
    /// 3.27 RS-E — not this week: hidden until its `until` time (or until its
    /// paragraph changes, whichever comes first).
    Snoozed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Dismissed => "dismissed",
            State::Intended => "intended",
            State::Snoozed => "snoozed",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "dismissed" => Some(State::Dismissed),
            "intended" => Some(State::Intended),
            "snoozed" => Some(State::Snoozed),
            _ => None,
        }
    }
}

/// One judged finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub state: State,
    pub anchor_fp: Option<u64>,
    pub at: i64,
    pub note: Option<String>,
    pub legacy: bool,
    /// When a snooze ends (unix seconds); `None` for other states.
    pub until: Option<i64>,
}

/// Whether a finding's judgement still holds, given the entry and the
/// finding's current anchor hash. Pure.
pub fn still_applies(e: &Entry, current_fp: Option<u64>) -> bool {
    still_applies_at(e, current_fp, now())
}

/// [`still_applies`] at a given time (a snooze ends at its `until`). Pure.
pub fn still_applies_at(e: &Entry, current_fp: Option<u64>, now: i64) -> bool {
    if e.until.is_some_and(|u| u <= now) {
        return false;
    }
    match e.anchor_fp {
        // Judged against a paragraph: holds while it reads the same. A
        // paragraph that vanished (no current hash) no longer holds either.
        Some(fp) => current_fp == Some(fp),
        None => true,
    }
}

/// The loaded triage table, for filtering a run.
#[derive(Debug, Clone, Default)]
pub struct Triage {
    by_key: HashMap<String, Entry>,
}

/// What [`Triage::partition`] did with a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Split {
    pub hidden: usize,
    /// Judged findings shown again because their paragraph changed.
    pub returned: usize,
}

impl Triage {
    pub fn from_entries(entries: Vec<Entry>) -> Self {
        Self { by_key: entries.into_iter().map(|e| (e.key.clone(), e)).collect() }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.by_key.values()
    }

    /// The entry judging this finding, if any: by key, else (pre-3.27) by
    /// its old message fingerprint.
    pub fn entry_for(&self, f: &EditorialFinding) -> Option<&Entry> {
        let key = if f.id.key.is_empty() { f.key() } else { f.id.key.clone() };
        self.by_key
            .get(&key)
            .or_else(|| self.by_key.get(&f.fingerprint()).filter(|e| e.legacy))
    }

    /// Whether this finding is hidden by a judgement that still applies.
    #[cfg(test)]
    pub fn hides(&self, f: &EditorialFinding) -> bool {
        self.entry_for(f).is_some_and(|e| still_applies(e, f.id.anchor_fp))
    }

    /// 3.27 RS-E — label each finding with its triage state: `dismissed`,
    /// `intended` or `snoozed` while the judgement holds, `returned` when its
    /// paragraph changed since (or the snooze ran out).
    pub fn annotate(&self, findings: &mut [EditorialFinding]) {
        for f in findings.iter_mut() {
            f.id.triage = match self.entry_for(f) {
                Some(e) if still_applies(e, f.id.anchor_fp) => Some(e.state.as_str()),
                Some(_) => Some("returned"),
                None => None,
            };
        }
    }

    /// Drop the hidden findings from a run, counting them and the returned
    /// ones. Pure.
    pub fn partition(&self, findings: &mut Vec<EditorialFinding>) -> Split {
        let mut split = Split::default();
        findings.retain(|f| match self.entry_for(f) {
            Some(e) if still_applies(e, f.id.anchor_fp) => {
                split.hidden += 1;
                false
            }
            Some(_) => {
                split.returned += 1;
                true
            }
            None => true,
        });
        split
    }
}

fn text(v: Option<&DuckValue>) -> Option<String> {
    match v {
        Some(DuckValue::Text(s)) => Some(s.clone()),
        _ => None,
    }
}

fn int(v: Option<&DuckValue>) -> Option<i64> {
    match v {
        Some(DuckValue::BigInt(i)) => Some(*i),
        Some(DuckValue::Int(i)) => Some(*i as i64),
        Some(DuckValue::HugeInt(i)) => Some(*i as i64),
        _ => None,
    }
}

fn boolean(v: Option<&DuckValue>) -> bool {
    matches!(v, Some(DuckValue::Boolean(true)))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The per-project triage store.
pub struct TriageStore {
    engine: StorageEngine,
}

impl TriageStore {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".inkhaven").join("findings.duckdb")
    }

    fn legacy_path(root: &Path) -> PathBuf {
        crate::editorial::Dismissed::sidecar_path(root)
    }

    /// Open (creating if needed), importing the 1.3.6 sidecar once.
    /// [`Self::open`], retried briefly: a TUI key press that meets the file
    /// held by a concurrent `inkhaven triage` / `edit` waits it out instead of
    /// failing at once (audit 3.27 P9).
    pub fn open_retrying(root: &Path) -> Result<Self> {
        let mut last = None;
        for i in 0..5 {
            match Self::open(root) {
                Ok(t) => return Ok(t),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(std::time::Duration::from_millis(60 * (i + 1)));
        }
        Err(last.expect("at least one attempt"))
    }

    pub fn open(root: &Path) -> Result<Self> {
        let path = Self::path(root);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let engine = StorageEngine::new_migrating(&path, INIT_SQL, 1, 2, MIGRATIONS)?;
        let store = Self { engine };
        store.import_legacy(root)?;
        Ok(store)
    }

    /// Load the table without creating anything: a project that never
    /// judged a finding (and has no legacy sidecar) reads as empty.
    pub fn load(root: &Path) -> Result<Triage> {
        if !Self::path(root).exists() && !Self::legacy_path(root).exists() {
            return Ok(Triage::default());
        }
        Ok(Triage::from_entries(Self::open(root)?.all()?))
    }

    fn import_legacy(&self, root: &Path) -> Result<()> {
        let legacy = Self::legacy_path(root);
        if !legacy.exists() {
            return Ok(());
        }
        let old = crate::editorial::Dismissed::load(root);
        let at = now();
        self.engine.transaction(|conn| {
            for fp in &old.fingerprints {
                conn.execute(
                    "INSERT INTO triage (key, state, anchor_fp, judged_at, note, legacy)
                     VALUES (?, 'dismissed', NULL, ?, NULL, TRUE)
                     ON CONFLICT (key) DO NOTHING",
                    duckdb::params![fp, at],
                )?;
            }
            Ok(())
        })?;
        let mut done = legacy.clone().into_os_string();
        done.push(".migrated");
        std::fs::rename(&legacy, PathBuf::from(done))?;
        Ok(())
    }

    /// Every entry.
    pub fn all(&self) -> Result<Vec<Entry>> {
        let rows = self
            .engine
            .select_all_with(
                "SELECT key, state, anchor_fp, judged_at, note, legacy, until_at FROM triage ORDER BY judged_at",
                &[],
            )?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                Some(Entry {
                    key: text(r.first())?,
                    state: State::parse(&text(r.get(1))?)?,
                    anchor_fp: int(r.get(2)).map(|v| v as u64),
                    at: int(r.get(3))?,
                    note: text(r.get(4)),
                    legacy: boolean(r.get(5)),
                    until: int(r.get(6)),
                })
            })
            .collect())
    }

    /// Judge a finding (replacing any earlier judgement of the same key).
    pub fn set(&self, key: &str, state: State, anchor_fp: Option<u64>, note: Option<&str>) -> Result<()> {
        self.set_until(key, state, anchor_fp, note, None)
    }

    fn set_until(
        &self,
        key: &str,
        state: State,
        anchor_fp: Option<u64>,
        note: Option<&str>,
        until: Option<i64>,
    ) -> Result<()> {
        let fp = anchor_fp.map(|v| v as i64);
        self.engine.execute_with(
            "INSERT INTO triage (key, state, anchor_fp, judged_at, note, legacy, until_at)
             VALUES (?, ?, ?, ?, ?, FALSE, ?)
             ON CONFLICT (key) DO UPDATE SET
               state = excluded.state, anchor_fp = excluded.anchor_fp,
               judged_at = excluded.judged_at, note = excluded.note, legacy = FALSE,
               until_at = excluded.until_at",
            &[&key, &state.as_str(), &fp, &now(), &note, &until],
        )
    }

    /// 3.27 RS-E — snooze a finding for `days` (it also returns early if its
    /// paragraph changes).
    pub fn snooze(&self, f: &EditorialFinding, days: i64, note: Option<&str>) -> Result<i64> {
        let key = if f.id.key.is_empty() { f.key() } else { f.id.key.clone() };
        let until = now() + days.max(1) * 86_400;
        self.set_until(&key, State::Snoozed, f.id.anchor_fp, note, Some(until))?;
        Ok(until)
    }

    /// Judge a finding by its current identity.
    pub fn judge(&self, f: &EditorialFinding, state: State, note: Option<&str>) -> Result<()> {
        let key = if f.id.key.is_empty() { f.key() } else { f.id.key.clone() };
        self.set(&key, state, f.id.anchor_fp, note)
    }

    /// Forget one judgement (the finding is open again). True if one existed.
    pub fn reopen(&self, key: &str) -> Result<bool> {
        let n = self
            .engine
            .select_all_with("SELECT count(*) FROM triage WHERE key = ?", &[&key])?
            .first()
            .and_then(|r| int(r.first()))
            .unwrap_or(0);
        self.engine.execute_with("DELETE FROM triage WHERE key = ?", &[&key])?;
        Ok(n > 0)
    }

    /// Forget every judgement in `state` (`None` = all). Returns how many.
    pub fn clear(&self, state: Option<State>) -> Result<usize> {
        let n = self.all()?.iter().filter(|e| state.is_none_or(|s| e.state == s)).count();
        match state {
            Some(s) => self.engine.execute_with("DELETE FROM triage WHERE state = ?", &[&s.as_str()])?,
            None => self.engine.execute("DELETE FROM triage")?,
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editorial::{Location, Severity};
    use uuid::Uuid;

    fn finding(msg: &str, para: Option<Uuid>, fp: Option<u64>) -> EditorialFinding {
        let mut f = EditorialFinding {
            category: "timeline".into(),
            severity: Severity::Warn,
            location: Location { paragraph: para, ..Default::default() },
            message: msg.into(),
            hint: None,
            source: "continuity",
            autofixable: false,
            id: Default::default(),
        }
        .about("mara,tavern");
        f.id.key = f.key();
        f.id.anchor_fp = fp;
        f
    }

    #[test]
    fn a_dismissal_holds_until_the_paragraph_changes_not_the_wording() {
        let dir = tempfile::tempdir().unwrap();
        let p = Uuid::from_u128(7);
        TriageStore::open(dir.path())
            .unwrap()
            .judge(&finding("Mara is in two places in ch. 3", Some(p), Some(11)), State::Dismissed, None)
            .unwrap();
        let t = TriageStore::load(dir.path()).unwrap();

        // Reworded (new chapter number), same paragraph text → still hidden.
        assert!(t.hides(&finding("Mara is in two places in ch. 4", Some(p), Some(11))));
        // The paragraph was edited → it comes back.
        let mut run = vec![finding("Mara is in two places in ch. 4", Some(p), Some(12))];
        assert_eq!(t.partition(&mut run), Split { hidden: 0, returned: 1 });
        assert_eq!(run.len(), 1);
        // The paragraph is gone → the judgement does not hold either.
        assert!(!t.hides(&finding("Mara is in two places", Some(p), None)));
    }

    #[test]
    fn unanchored_judgements_hold_and_reopen_and_clear_work() {
        let dir = tempfile::tempdir().unwrap();
        let f = finding("book-level", None, None);
        TriageStore::open(dir.path()).unwrap().judge(&f, State::Intended, Some("unreliable narrator")).unwrap();
        let t = TriageStore::load(dir.path()).unwrap();
        let store = TriageStore::open(dir.path()).unwrap();
        assert!(t.hides(&f));
        let e = t.entry_for(&f).unwrap();
        assert_eq!(e.state, State::Intended);
        assert_eq!(e.note.as_deref(), Some("unreliable narrator"));

        // Re-judging replaces the row.
        store.judge(&f, State::Dismissed, None).unwrap();
        assert_eq!(store.all().unwrap().len(), 1);
        assert_eq!(store.all().unwrap()[0].state, State::Dismissed);

        assert!(store.reopen(&f.id.key).unwrap());
        assert!(!store.reopen(&f.id.key).unwrap());
        store.judge(&f, State::Dismissed, None).unwrap();
        store.set("other", State::Intended, None, None).unwrap();
        assert_eq!(store.clear(Some(State::Dismissed)).unwrap(), 1);
        assert_eq!(store.clear(None).unwrap(), 1);
        assert!(store.all().unwrap().is_empty());
        // The store is opened per operation; a fresh open sees the same table.
        drop(store);
        assert!(TriageStore::load(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn the_1_3_6_sidecar_is_imported_once_and_still_matches() {
        let dir = tempfile::tempdir().unwrap();
        let f = finding("old message", None, None);
        crate::editorial::Dismissed::defer(dir.path(), &f.fingerprint()).unwrap();

        let t = TriageStore::load(dir.path()).unwrap();
        assert!(t.hides(&f), "a legacy fingerprint still hides its finding");
        assert!(!crate::editorial::Dismissed::sidecar_path(dir.path()).exists());
        assert!(dir.path().join(".inkhaven/editorial-dismissed.json.migrated").exists());
        // A non-legacy key that happens to equal a fingerprint does not count.
        assert_eq!(TriageStore::open(dir.path()).unwrap().all().unwrap().len(), 1);
    }

    #[test]
    fn a_project_that_never_judged_creates_nothing_on_load() {
        let dir = tempfile::tempdir().unwrap();
        assert!(TriageStore::load(dir.path()).unwrap().is_empty());
        assert!(!TriageStore::path(dir.path()).exists());
    }

    #[test]
    fn a_snooze_hides_until_it_runs_out_and_annotate_labels_states() {
        let dir = tempfile::tempdir().unwrap();
        let p = Uuid::from_u128(9);
        let f = finding("snoozed one", Some(p), Some(5));
        let until = TriageStore::open(dir.path()).unwrap().snooze(&f, 7, None).unwrap();
        let t = TriageStore::load(dir.path()).unwrap();
        let e = t.entry_for(&f).unwrap().clone();
        assert_eq!(e.state, State::Snoozed);
        assert!(still_applies_at(&e, Some(5), until - 1));
        assert!(!still_applies_at(&e, Some(5), until), "the snooze ran out");
        assert!(!still_applies_at(&e, Some(6), until - 1), "the paragraph changed first");

        let mut run = vec![f.clone(), finding("edited", Some(Uuid::from_u128(10)), Some(6)), finding("open", None, None)];
        TriageStore::open(dir.path()).unwrap().judge(&run[1], State::Intended, None).unwrap();
        run[1].id.anchor_fp = Some(7);
        let t = TriageStore::load(dir.path()).unwrap();
        t.annotate(&mut run);
        let states: Vec<Option<&str>> = run.iter().map(|f| f.id.triage).collect();
        assert_eq!(states, vec![Some("snoozed"), Some("returned"), None]);
    }
}
