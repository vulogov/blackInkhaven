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
    // 3.27 RS-F — offer the CANON decision (never recorded silently).
    if state == State::Intended {
        let gist = crate::canon::intended::gist_for(f);
        println!(
            "  record it as a CANON decision (a committed one keeps it hidden after edits):\n    inkhaven triage canon {} --gist {} --level committed",
            shell_quote(key),
            shell_quote(&gist)
        );
    }
    Ok(())
}

/// Single-quote `s` for a POSIX shell (finding keys carry `|` and backticks).
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 3.27 RS-F — `inkhaven triage canon <key>`: record the CANON decision for a
/// finding and link it, so the readers honour it.
pub fn canon(project: &Path, key: &str, gist: Option<&str>, kind: Option<&str>, level: &str) -> Result<()> {
    let level = smysl::Commitment::parse(level).filter(|l| *l != smysl::Commitment::Retconned).ok_or_else(|| {
        Error::Store(format!("triage canon: unknown level `{level}` (floated, drafted, committed, canonical)"))
    })?;
    let report = crate::cli::editorial::collect(project, None, None, true)?;
    let Some(f) = report.findings.iter().find(|f| f.id.key == key) else {
        return Err(Error::Store(format!(
            "triage canon: no current finding has key `{key}` (see `inkhaven edit --json --show-deferred`)"
        )));
    };
    let kind = match kind {
        Some(k) => crate::canon::NarrativeKind::from_short(k).ok_or_else(|| {
            Error::Store(format!(
                "triage canon: unknown kind `{k}` (world-fact, character-trait, plot-point, reveal, setup)"
            ))
        })?,
        None => crate::canon::intended::kind_for(f),
    };
    let gist = gist.map(str::to_string).unwrap_or_else(|| crate::canon::intended::gist_for(f));
    let layout = crate::project::ProjectLayout::new(project);
    let cfg = crate::config::Config::load_layered(&layout.config_path())?;
    let store = crate::store::Store::open(layout.clone(), &cfg)?;
    let uid = crate::canon::intended::record(project, store.raw().canon(), f, &gist, kind, level).map_err(store_err)?;
    let effect = if matches!(level, smysl::Commitment::Committed | smysl::Commitment::Canonical) {
        "the readers will not report this finding again (retcon the decision to reopen it)"
    } else {
        "the finding stays, annotated — commit the decision to stop the readers reporting it"
    };
    println!("canon: recorded {} ({level}) “{gist}” — {effect}", uid.short());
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

#[cfg(test)]
mod shell_tests {
    #[test]
    fn a_key_is_quoted_for_the_shell() {
        assert_eq!(super::shell_quote("a|b `c`"), "'a|b `c`'");
        assert_eq!(super::shell_quote("it's"), "'it'\\''s'");
    }
}
