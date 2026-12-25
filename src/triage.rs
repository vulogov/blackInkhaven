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
        legacy     BOOLEAN NOT NULL DEFAULT FALSE  -- a 1.3.6 message fingerprint
    );
";

/// How a finding was judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not now / not a problem — hidden until its paragraph changes.
    Dismissed,
    /// Deliberate — the author meant it (RS-F offers a CANON decision).
    Intended,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Dismissed => "dismissed",
            State::Intended => "intended",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "dismissed" => Some(State::Dismissed),
            "intended" => Some(State::Intended),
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
}

/// Whether a finding's judgement still holds, given the entry and the
/// finding's current anchor hash. Pure.
pub fn still_applies(e: &Entry, current_fp: Option<u64>) -> bool {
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
    pub fn open(root: &Path) -> Result<Self> {
        let path = Self::path(root);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let engine = StorageEngine::new_versioned(&path, INIT_SQL, 1, 1)?;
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
            .select_all_with("SELECT key, state, anchor_fp, judged_at, note, legacy FROM triage ORDER BY judged_at", &[])?;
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
                })
            })
            .collect())
    }

    /// Judge a finding (replacing any earlier judgement of the same key).
    pub fn set(&self, key: &str, state: State, anchor_fp: Option<u64>, note: Option<&str>) -> Result<()> {
        let fp = anchor_fp.map(|v| v as i64);
        self.engine.execute_with(
            "INSERT INTO triage (key, state, anchor_fp, judged_at, note, legacy)
             VALUES (?, ?, ?, ?, ?, FALSE)
             ON CONFLICT (key) DO UPDATE SET
               state = excluded.state, anchor_fp = excluded.anchor_fp,
               judged_at = excluded.judged_at, note = excluded.note, legacy = FALSE",
            &[&key, &state.as_str(), &fp, &now(), &note],
        )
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
}
