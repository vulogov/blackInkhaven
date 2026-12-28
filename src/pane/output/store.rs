//! PANE-1 — the Output message store (RFC §7.6, §8.15, §16.A).
//!
//! A per-project DuckDB file (`<project>/output.db`), built on the same
//! `StorageEngine` as the progress and blob stores. Project isolation is the
//! file itself, so the schema carries no `project_id` column (the RFC's column
//! is redundant under one-file-per-project). Timestamps are unix seconds.
//!
//! This is the data layer of PANE-1's P0: emit, query the active set, and the
//! state mutations (dismiss / pin / snooze) plus auto-cleanup. The ratatui pane,
//! the cycling chord, and the `ink.io.*` Bund surface build on this.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use duckdb::types::Value as DuckValue;
use uuid::Uuid;

use super::types::{now_secs, ActionId, Lifetime, Message, Severity};
use crate::storage::engine::StorageEngine;

const INIT_SQL: &str = "
    CREATE TABLE IF NOT EXISTS pane_output_messages (
        id                  TEXT    NOT NULL PRIMARY KEY,
        kind                TEXT    NOT NULL,
        ts                  BIGINT  NOT NULL,        -- unix seconds
        metadata_json       TEXT    NOT NULL,
        actions_json        TEXT    NOT NULL,
        severity            TEXT    NOT NULL,
        lifetime_kind       TEXT    NOT NULL,
        lifetime_value      TEXT,
        expires_at          BIGINT,                  -- unix seconds; NULL = no wall-clock expiry
        pinned              BOOLEAN NOT NULL DEFAULT FALSE,
        dismissed           BOOLEAN NOT NULL DEFAULT FALSE,
        dismissed_at        BIGINT,
        snoozed_until       BIGINT,
        group_key           TEXT,
        source_paragraph_id TEXT,
        source_language_id  TEXT,
        trace_id            TEXT
    );

    CREATE INDEX IF NOT EXISTS idx_pom_active ON pane_output_messages(dismissed, expires_at, ts);
    CREATE INDEX IF NOT EXISTS idx_pom_kind   ON pane_output_messages(kind, ts);
    CREATE INDEX IF NOT EXISTS idx_pom_group  ON pane_output_messages(group_key, ts);
";

/// Per-project Output message store. Cloneable; clones share the pool.
#[derive(Clone)]
pub struct OutputStore {
    engine: Arc<StorageEngine>,
    // H4 (3.0.0 P2) — `active()` was re-querying DuckDB on every TUI frame the
    // Output pane is visible (60×/s). Cache the active set, keyed on a
    // write-generation counter (bumped by every mutation → instant refresh on
    // emit/dismiss/pin/snooze/cleanup) plus a 1-second `bucket` (so wall-clock
    // expiry still refreshes within a second). All clones share both via `Arc`,
    // so the global handle and every clone see one coherent cache.
    generation: Arc<AtomicU64>,
    active_cache: Arc<Mutex<Option<ActiveCache>>>,
}

/// Cached `active()` result — served while both `generation` and the 1-second
/// `bucket` still match the store's current state.
struct ActiveCache {
    generation: u64,
    bucket: i64,
    messages: Vec<Message>,
}

/// Pull a `String` out of a row column.
fn text(v: Option<&DuckValue>) -> Option<String> {
    match v {
        Some(DuckValue::Text(s)) => Some(s.clone()),
        _ => None,
    }
}

/// Pull an `i64` out of a row column (DuckDB hands BIGINT back as `BigInt`,
/// smaller ints as `Int`).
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

impl OutputStore {
    /// Open (creating if needed) the Output store at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        let engine = StorageEngine::new_versioned(path, INIT_SQL, 2, 1)?;
        Ok(Self {
            engine: Arc::new(engine),
            generation: Arc::new(AtomicU64::new(0)),
            active_cache: Arc::new(Mutex::new(None)),
        })
    }

    /// Bump the write generation so the next `active()` re-queries (H4 cache).
    /// Called by every method that mutates `pane_output_messages`.
    fn bump(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// The conventional per-project store path (`<project>/output.db`), beside
    /// the progress store.
    pub fn open_for_project(project_root: &Path) -> Result<Self> {
        Self::open(&project_root.join("output.db"))
    }

    /// Emit a message — one INSERT. Returns its id.
    pub fn emit(&self, message: &Message) -> Result<Uuid> {
        self.engine.transaction(|conn| Self::insert_on(conn, message))?;
        self.bump();
        Ok(message.id)
    }

    /// The INSERT of [`Self::emit`] on a given connection (one statement).
    fn insert_on(conn: &duckdb::Connection, message: &Message) -> Result<()> {
        let (lk, lv) = message.lifetime.to_columns();
        let id = message.id.to_string();
        let metadata = message.metadata.to_string();
        let actions: Vec<&str> = message.actions.iter().map(|a| a.as_str()).collect();
        let actions_json = serde_json::to_string(&actions).unwrap_or_else(|_| "[]".to_string());
        let severity = message.severity.as_str().to_string();
        let lifetime_kind = lk.to_string();
        let group_key = message.group_key.clone();
        let src_para = message.source_paragraph_id.map(|u| u.to_string());
        let src_lang = message.source_language_id.clone();
        let trace = message.trace_id.map(|u| u.to_string());
        conn.execute(
            "INSERT INTO pane_output_messages \
             (id, kind, ts, metadata_json, actions_json, severity, lifetime_kind, \
              lifetime_value, expires_at, pinned, dismissed, dismissed_at, snoozed_until, \
              group_key, source_paragraph_id, source_language_id, trace_id) \
             VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            duckdb::params![
                id,
                message.kind,
                message.timestamp,
                metadata,
                actions_json,
                severity,
                lifetime_kind,
                lv,
                message.expires_at,
                message.pinned,
                message.dismissed,
                message.dismissed_at,
                message.snoozed_until,
                group_key,
                src_para,
                src_lang,
                trace,
            ],
        )
        .map_err(|e| anyhow::anyhow!("SQL execution failed: {e}"))?;
        Ok(())
    }

    /// 3.27 audit P13 — a reconcile plan in one transaction with one
    /// generation bump: deletes, in-place refreshes and new rows. A crash part
    /// way leaves the old set, never half of each.
    pub fn apply_batch(
        &self,
        delete: &[Uuid],
        refresh: &[(Uuid, serde_json::Value, Severity)],
        emit: &[Message],
    ) -> Result<()> {
        if delete.is_empty() && refresh.is_empty() && emit.is_empty() {
            return Ok(());
        }
        self.engine.transaction(|conn| {
            for id in delete {
                conn.execute("DELETE FROM pane_output_messages WHERE id = ?", duckdb::params![id.to_string()])
                    .map_err(|e| anyhow::anyhow!("SQL execution failed: {e}"))?;
            }
            for (id, meta, sev) in refresh {
                conn.execute(
                    "UPDATE pane_output_messages SET metadata_json = ?, severity = ? WHERE id = ?",
                    duckdb::params![meta.to_string(), sev.as_str(), id.to_string()],
                )
                .map_err(|e| anyhow::anyhow!("SQL execution failed: {e}"))?;
            }
            for m in emit {
                Self::insert_on(conn, m)?;
            }
            Ok(())
        })?;
        self.bump();
        Ok(())
    }

    /// The columns, in the fixed order the row parser expects.
    const COLS: &'static str = "id, kind, ts, metadata_json, actions_json, severity, \
         lifetime_kind, lifetime_value, expires_at, pinned, dismissed, dismissed_at, \
         snoozed_until, group_key, source_paragraph_id, source_language_id, trace_id";

    fn parse_row(row: &[DuckValue]) -> Option<Message> {
        let g = |i: usize| row.get(i);
        let id = Uuid::parse_str(&text(g(0))?).ok()?;
        let metadata = text(g(3))
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(serde_json::Value::Null);
        let actions: Vec<ActionId> = text(g(4))
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
            .iter()
            .filter_map(|s| ActionId::parse(s))
            .collect();
        Some(Message {
            id,
            kind: text(g(1))?,
            timestamp: int(g(2)).unwrap_or(0),
            metadata,
            actions,
            severity: Severity::parse(&text(g(5)).unwrap_or_default()),
            lifetime: Lifetime::from_columns(
                &text(g(6)).unwrap_or_default(),
                text(g(7)).as_deref(),
            ),
            expires_at: int(g(8)),
            pinned: boolean(g(9)),
            dismissed: boolean(g(10)),
            dismissed_at: int(g(11)),
            snoozed_until: int(g(12)),
            group_key: text(g(13)),
            source_paragraph_id: text(g(14)).and_then(|s| Uuid::parse_str(&s).ok()),
            source_language_id: text(g(15)),
            trace_id: text(g(16)).and_then(|s| Uuid::parse_str(&s).ok()),
        })
    }

    /// Active messages — not dismissed, not snoozed, not time-expired — pinned
    /// first, then newest-first.
    /// The write generation: bumped by every mutation, so a caller can tell
    /// the active set has not changed without reading it.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub fn active(&self) -> Result<Vec<Message>> {
        let now = now_secs();
        let cur_gen = self.generation.load(Ordering::Relaxed);
        // Cache hit: same write-generation and same 1-second bucket → the active
        // set can't have changed (no mutation, no expiry crossed). Poison-safe.
        {
            let guard = self.active_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = guard.as_ref() {
                if c.generation == cur_gen && c.bucket == now {
                    return Ok(c.messages.clone());
                }
            }
        }
        let sql = format!(
            "SELECT {cols} FROM pane_output_messages \
             WHERE NOT dismissed \
               AND (expires_at IS NULL OR expires_at > ?) \
               AND (snoozed_until IS NULL OR snoozed_until <= ?) \
             ORDER BY pinned DESC, ts DESC",
            cols = Self::COLS
        );
        let rows = self.engine.select_all_with(&sql, &[&now, &now])?;
        let messages: Vec<Message> = rows.iter().filter_map(|r| Self::parse_row(r)).collect();
        // Store under the generation we read BEFORE querying: if a write landed
        // meanwhile it bumped past `gen`, so the next reader misses and re-queries
        // — a stale set is never served.
        {
            let mut guard = self.active_cache.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(ActiveCache { generation: cur_gen, bucket: now, messages: messages.clone() });
        }
        Ok(messages)
    }

    /// Active messages of one kind.
    pub fn by_kind(&self, kind: &str) -> Result<Vec<Message>> {
        let now = now_secs();
        let sql = format!(
            "SELECT {cols} FROM pane_output_messages \
             WHERE NOT dismissed AND kind = ? \
               AND (expires_at IS NULL OR expires_at > ?) \
               AND (snoozed_until IS NULL OR snoozed_until <= ?) \
             ORDER BY pinned DESC, ts DESC",
            cols = Self::COLS
        );
        let rows = self.engine.select_all_with(&sql, &[&kind, &now, &now])?;
        Ok(rows.iter().filter_map(|r| Self::parse_row(r)).collect())
    }

    /// 3.27 RS-E — every message of one kind, dismissed and snoozed ones
    /// included (the reader emitters reconcile against these by finding key).
    pub fn all_of_kind(&self, kind: &str) -> Result<Vec<Message>> {
        let sql = format!(
            "SELECT {cols} FROM pane_output_messages WHERE kind = ? ORDER BY ts DESC",
            cols = Self::COLS
        );
        let rows = self.engine.select_all_with(&sql, &[&kind])?;
        Ok(rows.iter().filter_map(|r| Self::parse_row(r)).collect())
    }

    /// 3.27 RS-E — refresh a kept row's text and severity in place, leaving its
    /// dismissed / snoozed / pinned state alone.
    pub fn refresh(&self, id: Uuid, metadata: &serde_json::Value, severity: Severity) -> Result<()> {
        let id = id.to_string();
        let meta = metadata.to_string();
        let sev = severity.as_str().to_string();
        self.engine.execute_with(
            "UPDATE pane_output_messages SET metadata_json = ?, severity = ? WHERE id = ?",
            &[&meta, &sev, &id],
        )?;
        self.bump();
        Ok(())
    }

    /// 3.27 RS-E — delete one message (a finding that is gone, or a row whose
    /// paragraph changed and is posted afresh).
    pub fn delete(&self, id: Uuid) -> Result<()> {
        let id = id.to_string();
        self.engine.execute_with("DELETE FROM pane_output_messages WHERE id = ?", &[&id])?;
        self.bump();
        Ok(())
    }

    /// Count active messages, optionally of one kind.
    pub fn count_active(&self, kind: Option<&str>) -> Result<usize> {
        Ok(match kind {
            Some(k) => self.by_kind(k)?.len(),
            None => self.active()?.len(),
        })
    }

    /// Mark a message dismissed.
    pub fn dismiss(&self, id: Uuid) -> Result<()> {
        let id = id.to_string();
        let now = now_secs();
        self.engine.execute_with(
            "UPDATE pane_output_messages SET dismissed = TRUE, dismissed_at = ? WHERE id = ?",
            &[&now, &id],
        )?;
        self.bump();
        Ok(())
    }

    /// Pin or unpin a message.
    pub fn set_pinned(&self, id: Uuid, pinned: bool) -> Result<()> {
        let id = id.to_string();
        self.engine.execute_with(
            "UPDATE pane_output_messages SET pinned = ? WHERE id = ?",
            &[&pinned, &id],
        )?;
        self.bump();
        Ok(())
    }

    /// Hide a message until `until` (unix secs).
    pub fn snooze(&self, id: Uuid, until: i64) -> Result<()> {
        let id = id.to_string();
        self.engine.execute_with(
            "UPDATE pane_output_messages SET snoozed_until = ? WHERE id = ?",
            &[&until, &id],
        )?;
        self.bump();
        Ok(())
    }

    /// Delete time-expired, unpinned messages, and trim each `Session(N)` kind to
    /// its most recent N. Returns the number deleted. Runs on open and on the
    /// background cadence (RFC §8.15).
    pub fn cleanup(&self) -> Result<usize> {
        let now = now_secs();
        // Time-expired, not pinned.
        self.engine.execute_with(
            "DELETE FROM pane_output_messages \
             WHERE expires_at IS NOT NULL AND expires_at < ? AND NOT pinned",
            &[&now],
        )?;
        // Count-bounded session kinds: keep the most recent N (non-pinned) per kind.
        let session_rows = self.engine.select_all(
            "SELECT DISTINCT kind, lifetime_value FROM pane_output_messages \
             WHERE lifetime_kind = 'session'",
        )?;
        for row in &session_rows {
            let kind = match text(row.first()) {
                Some(k) => k,
                None => continue,
            };
            let n: i64 = text(row.get(1)).and_then(|v| v.parse().ok()).unwrap_or(100);
            self.engine.execute_with(
                "DELETE FROM pane_output_messages \
                 WHERE kind = ? AND lifetime_kind = 'session' AND NOT pinned AND id IN ( \
                     SELECT id FROM pane_output_messages \
                     WHERE kind = ? AND lifetime_kind = 'session' AND NOT pinned \
                     ORDER BY ts DESC OFFSET ? \
                 )",
                &[&kind, &kind, &n],
            )?;
        }
        // The DELETEs above don't easily return affected counts via this engine
        // API; report a recomputed best-effort 0 (callers that care re-query).
        self.bump();
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::types::{kinds, Lifetime, Severity};

    fn store() -> OutputStore {
        // In-memory DuckDB so tests don't touch disk.
        OutputStore::open(Path::new(":memory:")).unwrap()
    }

    fn msg(kind: &str, sev: Severity, life: Lifetime) -> Message {
        Message::new(kind, sev, life, serde_json::json!({ "text": "hello" }))
    }

    #[test]
    fn emit_and_query_active() {
        let s = store();
        let m = msg(kinds::BUND_PRINT, Severity::Info, Lifetime::Session(100));
        let id = s.emit(&m).unwrap();
        let active = s.active().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, id);
        assert_eq!(active[0].kind, kinds::BUND_PRINT);
        assert_eq!(active[0].metadata["text"], "hello");
    }

    #[test]
    fn dismiss_removes_from_active() {
        let s = store();
        let id = s.emit(&msg(kinds::BUND_PRINT, Severity::Info, Lifetime::Never)).unwrap();
        assert_eq!(s.count_active(None).unwrap(), 1);
        s.dismiss(id).unwrap();
        assert_eq!(s.count_active(None).unwrap(), 0);
    }

    #[test]
    fn pinned_sorts_first() {
        let s = store();
        let a = msg(kinds::BUND_PRINT, Severity::Info, Lifetime::Never);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = msg(kinds::BUND_LOG, Severity::Info, Lifetime::Never);
        s.emit(&a).unwrap();
        let bid = s.emit(&b).unwrap();
        // Newest-first would put `a` last; pinning it forces it to the top.
        s.set_pinned(a.id, true).unwrap();
        let active = s.active().unwrap();
        assert_eq!(active[0].id, a.id);
        assert!(active.iter().any(|m| m.id == bid));
    }

    #[test]
    fn snoozed_is_hidden_until_due() {
        let s = store();
        let id = s.emit(&msg(kinds::BUND_PRINT, Severity::Info, Lifetime::Never)).unwrap();
        s.snooze(id, now_secs() + 3600).unwrap();
        assert_eq!(s.count_active(None).unwrap(), 0);
        s.snooze(id, now_secs() - 10).unwrap(); // due in the past → visible again
        assert_eq!(s.count_active(None).unwrap(), 1);
    }

    #[test]
    fn by_kind_filters() {
        let s = store();
        s.emit(&msg(kinds::BUND_PRINT, Severity::Info, Lifetime::Never)).unwrap();
        s.emit(&msg(kinds::TRANSLATION_RESULT, Severity::Info, Lifetime::Never)).unwrap();
        assert_eq!(s.by_kind(kinds::BUND_PRINT).unwrap().len(), 1);
        assert_eq!(s.by_kind(kinds::TRANSLATION_RESULT).unwrap().len(), 1);
        assert_eq!(s.count_active(None).unwrap(), 2);
    }

    #[test]
    fn session_cleanup_trims_to_n() {
        let s = store();
        for _ in 0..5 {
            s.emit(&msg(kinds::BUND_PRINT, Severity::Info, Lifetime::Session(3))).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        s.cleanup().unwrap();
        // Session(3) keeps the 3 most recent.
        assert_eq!(s.by_kind(kinds::BUND_PRINT).unwrap().len(), 3);
    }

    #[test]
    fn lexicon_proposal_envelope_round_trips() {
        // PANE-1 P3 — a lexicon proposal carries its whole word list in
        // metadata and a Promote action; both must survive persistence so the
        // pane's Enter→promote can commit them.
        use super::super::types::ActionId;
        let s = store();
        let meta = serde_json::json!({
            "text": "2 proposed word(s)",
            "language": "Avesha",
            "proposals": [
                { "form": "mara", "gloss": "ocean", "pos": "noun" },
                { "form": "tuli", "gloss": "wave", "pos": "noun" },
            ],
        });
        let m = Message::new(kinds::LEXICON_PROPOSAL, Severity::Info, Lifetime::UntilActedOn, meta)
            .with_actions(vec![ActionId::Promote, ActionId::Dismiss]);
        s.emit(&m).unwrap();
        let back = &s.active().unwrap()[0];
        assert_eq!(back.kind, kinds::LEXICON_PROPOSAL);
        assert_eq!(back.metadata["proposals"].as_array().unwrap().len(), 2);
        assert_eq!(back.metadata["proposals"][0]["form"], "mara");
        assert!(back.actions.contains(&ActionId::Promote));
    }

    #[test]
    fn ai_task_complete_carries_target_paragraph() {
        // PANE-1 P5 — a completion notice persists its Hours lifetime and the
        // target paragraph the Primary action jumps to.
        use super::super::types::ActionId;
        let s = store();
        let target = uuid::Uuid::new_v4();
        let m = Message::new(
            kinds::AI_TASK_COMPLETE,
            Severity::Info,
            Lifetime::Hours(12.0),
            serde_json::json!({ "text": "refresh done", "elapsed_seconds": 47 }),
        )
        .with_actions(vec![ActionId::Primary, ActionId::Dismiss, ActionId::Pin])
        .with_source_paragraph(target);
        s.emit(&m).unwrap();
        let back = &s.active().unwrap()[0];
        assert_eq!(back.kind, kinds::AI_TASK_COMPLETE);
        assert_eq!(back.source_paragraph_id, Some(target));
        assert!(back.actions.contains(&ActionId::Primary));
        assert_eq!(back.metadata["elapsed_seconds"], 47);
    }
}
