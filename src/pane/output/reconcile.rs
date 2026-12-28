//! 3.27 RS-E — reader rows that keep their state.
//!
//! Before 3.27 each reader's review-pass emitter dismissed every row of its
//! kind and posted the current findings afresh, so a row the author dismissed
//! came straight back on the next pass. Now each row carries its finding's
//! stable key (`metadata.finding_key`) and the hash of its anchor paragraph
//! (`metadata.anchor_fp`), and [`reconcile`] matches the new run against the
//! rows already there:
//!
//! - same key, same paragraph text → the row is kept as it is (dismissed,
//!   snoozed or pinned stays so); only its text and severity are refreshed;
//! - same key, the paragraph changed → the old row goes and a fresh one is
//!   posted (the `Lifetime::UntilParagraphEdited` the row was posted with);
//! - a key no longer found → its row is deleted (the finding is gone);
//! - a new key → a new row.
//!
//! A row is the emitter's own only if `owned` says so, which keeps, for
//! example, the LLM coherence rows out of a deterministic emitter's reach.

use std::collections::HashMap;

use uuid::Uuid;

use super::{Lifetime, Message, Severity};

/// One finding, ready to post.
#[derive(Debug, Clone)]
pub struct Row {
    pub key: String,
    pub anchor: Option<Uuid>,
    /// FNV-1a of the anchor paragraph's text now (`None` when unanchored).
    pub anchor_fp: Option<u64>,
    pub severity: Severity,
    pub metadata: serde_json::Value,
}

/// What to do with the existing rows and the new run. Indices are into the
/// new run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub refresh: Vec<(usize, Uuid)>,
    pub delete: Vec<Uuid>,
    pub emit: Vec<usize>,
}

/// An existing row's identity: id, finding key, anchor hash.
pub type Existing = (Uuid, Option<String>, Option<u64>);

/// Match a new run against existing rows. Pure. Rows are matched as a
/// multiset: each fresh row takes one unused existing row with its key and
/// anchor hash, earlier rows first — the caller puts the rows the author
/// dismissed, snoozed or pinned first, so a key that occurs twice keeps the
/// judged copy (audit 3.27 C10: the first fresh row took every row of its key
/// and a dismissed duplicate came back on every pass).
pub fn plan(existing: &[Existing], fresh: &[(String, Option<u64>)]) -> Plan {
    let mut by_key: HashMap<&str, Vec<&Existing>> = HashMap::new();
    let mut out = Plan::default();
    for e in existing {
        match &e.1 {
            Some(k) => by_key.entry(k.as_str()).or_default().push(e),
            // A row posted before 3.27 carries no key: replace it.
            None => out.delete.push(e.0),
        }
    }
    for (i, (key, fp)) in fresh.iter().enumerate() {
        let taken = by_key
            .get_mut(key.as_str())
            .and_then(|rows| rows.iter().position(|e| e.2 == *fp).map(|j| rows.remove(j)));
        match taken {
            Some(e) => out.refresh.push((i, e.0)),
            None => out.emit.push(i),
        }
    }
    for rows in by_key.into_values() {
        out.delete.extend(rows.iter().map(|e| e.0));
    }
    out
}

/// The metadata a row is stored with: the finding's own plus its identity.
fn stamped(r: &Row) -> serde_json::Value {
    let mut m = r.metadata.clone();
    if let Some(obj) = m.as_object_mut() {
        obj.insert("finding_key".into(), serde_json::Value::String(r.key.clone()));
        if let Some(fp) = r.anchor_fp {
            obj.insert("anchor_fp".into(), serde_json::Value::String(fp.to_string()));
        }
    }
    m
}

fn identity(m: &Message) -> Existing {
    let key = m.metadata.get("finding_key").and_then(|v| v.as_str()).map(String::from);
    let fp = m.metadata.get("anchor_fp").and_then(|v| v.as_str()).and_then(|s| s.parse().ok());
    (m.id, key, fp)
}

/// Reconcile one kind's rows with a new run. Returns how many rows the run
/// has (kept or posted). A no-op outside the editor (no Output store).
pub fn reconcile(kind: &str, rows: Vec<Row>, owned: impl Fn(&Message) -> bool) -> usize {
    match super::active() {
        Some(store) => reconcile_in(&store, kind, rows, owned),
        None => rows.len(),
    }
}

/// [`reconcile`] against a given store — for a headless run (the shell, the
/// research console) that opens the project's Output store itself.
pub fn reconcile_in(store: &super::OutputStore, kind: &str, rows: Vec<Row>, owned: impl Fn(&Message) -> bool) -> usize {
    let n = rows.len();
    let mut held_first: Vec<(bool, Existing)> = store
        .all_of_kind(kind)
        .unwrap_or_default()
        .iter()
        .filter(|m| owned(m))
        .map(|m| (m.dismissed || m.pinned || m.snoozed_until.is_some(), identity(m)))
        .collect();
    held_first.sort_by_key(|(held, _)| !*held);
    let existing: Vec<Existing> = held_first.into_iter().map(|(_, e)| e).collect();
    let fresh: Vec<(String, Option<u64>)> = rows.iter().map(|r| (r.key.clone(), r.anchor_fp)).collect();
    let p = plan(&existing, &fresh);
    let refresh: Vec<(Uuid, serde_json::Value, super::Severity)> =
        p.refresh.iter().map(|(i, id)| (*id, stamped(&rows[*i]), rows[*i].severity)).collect();
    let emit: Vec<Message> = p
        .emit
        .iter()
        .map(|i| {
            let r = &rows[*i];
            let lifetime = match r.anchor {
                Some(p) => Lifetime::UntilParagraphEdited(p),
                None => Lifetime::UntilActedOn,
            };
            let mut msg = Message::new(kind, r.severity, lifetime, stamped(r));
            if let Some(a) = r.anchor {
                msg = msg.with_source_paragraph(a);
            }
            msg
        })
        .collect();
    // One transaction, one repaint (audit 3.27 P13).
    if let Err(e) = store.apply_batch(&p.delete, &refresh, &emit) {
        tracing::warn!("output: reconcile of `{kind}` failed: {e}");
    }
    n
}

/// The Output store a headless run posts to: the installed one (inside the
/// editor), else the project's own `output.db`.
pub fn store_for(project_root: &std::path::Path) -> Option<super::OutputStore> {
    super::active().or_else(|| super::OutputStore::open_for_project(project_root).ok())
}

/// The finding keys of `kind`'s rows (in any state), so an on-save emitter
/// does not post a duplicate of a row the author dismissed — leaving out a row
/// whose paragraph changed since it was posted.
pub fn live_keys(kind: &str, current_fp: impl Fn(Uuid) -> Option<u64>) -> std::collections::HashSet<String> {
    let Some(rows) = super::active().and_then(|s| s.all_of_kind(kind).ok()) else { return Default::default() };
    rows.iter()
        .filter(|m| match (m.source_paragraph_id, identity(m).2) {
            // A row stamped with its paragraph's hash counts while the
            // paragraph still reads the same.
            (Some(p), Some(fp)) => current_fp(p) == Some(fp),
            _ => true,
        })
        .filter_map(|m| identity(m).1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn kept_rows_keep_their_state_and_edited_or_gone_ones_are_replaced() {
        let existing = vec![
            (id(1), Some("a".into()), Some(10)), // same text → kept (refreshed)
            (id(2), Some("b".into()), Some(20)), // paragraph edited → replaced
            (id(3), Some("c".into()), None),     // finding gone → deleted
            (id(4), None, None),                 // pre-3.27 row → deleted
            (id(5), Some("a".into()), Some(99)), // a stale duplicate of a → deleted
        ];
        let fresh = vec![("a".to_string(), Some(10)), ("b".to_string(), Some(21)), ("d".to_string(), None)];
        let mut p = plan(&existing, &fresh);
        p.delete.sort();
        assert_eq!(p.refresh, vec![(0, id(1))]);
        assert_eq!(p.emit, vec![1, 2]);
        assert_eq!(p.delete, vec![id(2), id(3), id(4), id(5)]);
    }

    #[test]
    fn a_duplicated_key_keeps_both_rows_and_the_judged_one_first() {
        // Audit 3.27 C10: two fresh rows share a key; the existing judged copy
        // (listed first by the caller) and the other copy are both kept.
        let existing = vec![(id(1), Some("k".into()), Some(7)), (id(2), Some("k".into()), Some(7))];
        let fresh = vec![("k".to_string(), Some(7)), ("k".to_string(), Some(7))];
        let p = plan(&existing, &fresh);
        assert_eq!(p.refresh, vec![(0, id(1)), (1, id(2))]);
        assert!(p.emit.is_empty() && p.delete.is_empty());
    }

    #[test]
    fn identity_reads_the_stamped_metadata_back() {
        let r = Row {
            key: "k".into(),
            anchor: Some(id(7)),
            anchor_fp: Some(42),
            severity: Severity::Info,
            metadata: serde_json::json!({"text": "t"}),
        };
        let m = Message::new("x", Severity::Info, Lifetime::UntilActedOn, stamped(&r));
        let (_, key, fp) = identity(&m);
        assert_eq!(key.as_deref(), Some("k"));
        assert_eq!(fp, Some(42));
    }
}
