//! 3.27 RS-A — `inkhaven triage`: the judged findings, headless.
//!
//! `list` shows every judgement (and which ones are *back* because their
//! paragraph changed). `dismiss` / `intend` judge a finding by the key that
//! `inkhaven edit --json` prints. `reopen` forgets one judgement; `clear`
//! forgets them in bulk.

use std::path::Path;

use crate::error::{Error, Result};
use crate::triage::{State, TriageStore};

fn store_err(e: anyhow::Error) -> Error {
    Error::Store(format!("triage: {e}"))
}

/// Every judgement, with whether it still applies to the current draft.
pub fn list(project: &Path, json: bool) -> Result<()> {
    let triage = TriageStore::load(project).map_err(store_err)?;
    let report = crate::cli::editorial::collect(project, None, None, true)?;
    let mut rows: Vec<(String, &'static str, &'static str, String, Option<String>)> = Vec::new();
    let mut entries: Vec<_> = triage.entries().collect();
    entries.sort_by(|a, b| a.at.cmp(&b.at).then(a.key.cmp(&b.key)));
    for e in entries {
        let current = report
            .findings
            .iter()
            .find(|f| if e.legacy { f.fingerprint() == e.key } else { f.id.key == e.key });
        let status = match current {
            None => "not found",
            Some(f) if crate::triage::still_applies(e, f.id.anchor_fp) => "hidden",
            Some(_) => "back",
        };
        let message = current.map(|f| f.message.clone()).unwrap_or_else(|| e.key.clone());
        rows.push((e.key.clone(), e.state.as_str(), status, message, e.note.clone()));
    }
    if json {
        let out: Vec<serde_json::Value> = rows
            .iter()
            .map(|(key, state, status, message, note)| {
                serde_json::json!({"key": key, "state": state, "status": status, "message": message, "note": note})
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        return Ok(());
    }
    if rows.is_empty() {
        println!("no judged findings — dismiss with `d` in the Editorial Pass or `inkhaven triage dismiss <key>`");
        return Ok(());
    }
    for (_, state, status, message, note) in &rows {
        let note = note.as_ref().map(|n| format!("  — {n}")).unwrap_or_default();
        println!("  {state:<9} {status:<9} {message}{note}");
    }
    let back = rows.iter().filter(|r| r.2 == "back").count();
    if back > 0 {
        println!("\n  {back} back: the paragraph each was judged against has changed since");
    }
    Ok(())
}

/// Judge the finding with this key in the current draft.
pub fn judge(project: &Path, key: &str, state: State, note: Option<&str>) -> Result<()> {
    let report = crate::cli::editorial::collect(project, None, None, true)?;
    let Some(f) = report.findings.iter().find(|f| f.id.key == key) else {
        return Err(Error::Store(format!(
            "triage: no current finding has key `{key}` (see `inkhaven edit --json`)"
        )));
    };
    TriageStore::open(project).map_err(store_err)?.judge(f, state, note).map_err(store_err)?;
    let until = if f.id.anchor_fp.is_some() { "until its paragraph changes" } else { "until reopened" };
    println!("{}: {} — hidden {until}", state.as_str(), f.message);
    Ok(())
}

/// 3.27 RS-E — snooze the finding with this key for `days`.
pub fn snooze(project: &Path, key: &str, days: i64, note: Option<&str>) -> Result<()> {
    let report = crate::cli::editorial::collect(project, None, None, true)?;
    let Some(f) = report.findings.iter().find(|f| f.id.key == key) else {
        return Err(Error::Store(format!(
            "triage: no current finding has key `{key}` (see `inkhaven edit --json`)"
        )));
    };
    let until = TriageStore::open(project).map_err(store_err)?.snooze(f, days, note).map_err(store_err)?;
    let when = chrono::DateTime::from_timestamp(until, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    println!("snoozed: {} — hidden until {when} (or until its paragraph changes)", f.message);
    Ok(())
}

pub fn reopen(project: &Path, key: &str) -> Result<()> {
    if TriageStore::open(project).map_err(store_err)?.reopen(key).map_err(store_err)? {
        println!("reopened `{key}`");
    } else {
        println!("no judgement with key `{key}`");
    }
    Ok(())
}

pub fn clear(project: &Path, state: Option<State>) -> Result<()> {
    let n = TriageStore::open(project).map_err(store_err)?.clear(state).map_err(store_err)?;
    let what = state.map(|s| s.as_str()).unwrap_or("judged");
    println!("cleared {n} {what} finding(s)");
    Ok(())
}

/// `clear --state dismissed|intended|all`.
pub fn clear_named(project: &Path, state: &str) -> Result<()> {
    let state = match state {
        "all" => None,
        s => Some(State::parse(s).ok_or_else(|| {
            Error::Store(format!("triage clear: --state is dismissed, intended, snoozed or all, not `{s}`"))
        })?),
    };
    clear(project, state)
}
