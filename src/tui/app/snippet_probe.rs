//! Snippet trust probe (3.23 audit, S2) — a `bund:` snippet is a program
//! that arrives through the project's `inkhaven.hjson`, so it runs under
//! the same trust decision as the project's Script nodes. Driven through
//! the real `App` on a temp project:
//!
//! * trusted project: `;;x␠` expands to the program's result, a plain
//!   placeholder snippet expands as before;
//! * trust revoked (`.inkhaven/trust` removed): the same trigger is left
//!   in the buffer untouched, nothing is evaluated, the status says why;
//!   plain snippets keep working;
//! * trust granted again: the trigger expands.
//!
//! The active store is process-wide, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::snippet_probe::snippet_probe
//! ```
#![cfg(test)]

use super::modal_probe::{k, open_para, probe_app_with, send};
use super::pane_probe::run_probe;
use super::*;

fn type_text(a: &mut App, text: &str) -> Result<(), String> {
    for c in text.chars() {
        send(a, k(KeyCode::Char(c)))?;
    }
    Ok(())
}

fn last_line(a: &App) -> String {
    a.opened
        .as_ref()
        .and_then(|d| d.textarea.lines().last().cloned())
        .unwrap_or_default()
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn snippet_probe() {
    run_probe("snippet", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (tmp, mut app, pid) = probe_app_with(|cfg| {
            cfg.editor.snippets.enabled = true;
            cfg.editor.snippets.triggers.insert(";;x".into(), "bund:40 2 +".into());
            cfg.editor.snippets.triggers.insert(";;d".into(), "plain-{paragraph_slug}".into());
        });
        let root = tmp.path().to_path_buf();
        open_para(&mut app, pid);
        app.focus = Focus::Editor;
        check!(app.opened.as_ref().map(|d| d.id) == Some(pid), "Para One is open in the editor");
        check!(crate::project_trust::is_trusted(&root), "the probe project starts trusted");

        // ── trusted: both snippet kinds expand ────────────────────────────
        if let Some(d) = app.opened.as_mut() {
            d.textarea.move_cursor(tui_textarea::CursorMove::Bottom);
            d.textarea.move_cursor(tui_textarea::CursorMove::End);
            d.textarea.insert_newline();
        }
        let r = type_text(&mut app, ";;x ");
        check!(r.is_ok(), "typing the bund trigger raised no error ({r:?})");
        let line = last_line(&app);
        check!(line.contains("42") && !line.contains(";;x"), "trusted: `;;x␠` became the program's result (line `{line}`)");
        let r = type_text(&mut app, ";;d ");
        check!(r.is_ok(), "typing the plain trigger raised no error ({r:?})");
        let line = last_line(&app);
        check!(line.contains("plain-para-one") && !line.contains(";;d"), "trusted: the placeholder snippet expanded (line `{line}`)");
        let before = app.opened.as_ref().map(|d| d.textarea.lines().join("\n")).unwrap_or_default();

        // ── trust revoked: the bund snippet is refused, the trigger stays ──
        crate::project_trust::revoke(&root).unwrap();
        check!(!crate::project_trust::is_trusted(&root), "trust marker removed");
        check!(!crate::scripting::scripts_trusted_for(&root), "scripts_trusted_for reports untrusted");
        app.status.clear();
        let r = type_text(&mut app, ";;x ");
        check!(r.is_ok(), "typing the bund trigger untrusted raised no error ({r:?})");
        let line = last_line(&app);
        check!(count(&line, ";;x") == 1, "untrusted: the trigger text is left in the buffer (line `{line}`)");
        check!(count(&line, "42") == 1, "untrusted: nothing new was evaluated (`42` appears {} time(s))", count(&line, "42"));
        check!(app.status.contains("not trusted") && app.status.contains("inkhaven trust"), "untrusted: status explains the refusal (got `{}`)", app.status);
        let after = app.opened.as_ref().map(|d| d.textarea.lines().join("\n")).unwrap_or_default();
        // The expansion leaves the cursor before the trigger's trailing space,
        // so the typed text lands mid-line: compare with it removed.
        check!(after.replacen(";;x ", "", 1) == before, "untrusted: the buffer changed by exactly the typed text (`{after}` vs `{before}`)");
        app.status.clear();
        let _ = type_text(&mut app, ";;d ");
        let line = last_line(&app);
        check!(count(&line, "plain-para-one") == 2 && !line.contains(";;d"), "untrusted: plain snippets still expand (line `{line}`)");
        check!(!app.status.contains("not trusted"), "untrusted: the plain snippet set no trust warning (status `{}`)", app.status);

        // ── trust granted again: the trigger expands ──────────────────────
        crate::project_trust::grant(&root).unwrap();
        check!(crate::scripting::scripts_trusted_for(&root), "scripts_trusted_for reports trusted after the grant");
        app.status.clear();
        let _ = type_text(&mut app, ";;x ");
        let line = last_line(&app);
        check!(count(&line, "42") == 2 && count(&line, ";;x") == 1, "re-trusted: the bund trigger expands again, the refused one stays as text (line `{line}`)");
        check!(!app.status.contains("not trusted"), "re-trusted: no trust warning (status `{}`)", app.status);

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} snippet problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
