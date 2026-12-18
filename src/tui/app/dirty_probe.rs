//! Dirty-buffer probe (3.23 audit, C2) — no editor operation may drop
//! unsaved prose, and autosave must not write over a file someone else
//! changed. Driven through the real `App` on a temp project:
//!
//! * Ctrl+B T (type cycle) on an open dirty buffer saves it first, so the
//!   edit is in the converted file; when that save fails the cycle is
//!   cancelled and the buffer stays open and dirty;
//! * the project replace review flushes the buffer before scanning, so the
//!   scan sees the latest text and the apply cannot drop it;
//! * idle autosave skips a paragraph whose file changed on disk since it
//!   was loaded (primary and right-pane secondary alike), leaves the
//!   buffer dirty and warns; a manual save is still the overwrite.
//!
//! The active store is process-wide, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::dirty_probe::dirty_probe
//! ```
#![cfg(test)]

use super::modal_probe::{open_para, probe_app_with};
use super::pane_probe::run_probe;
use super::*;

fn edit(a: &mut App, text: &str) {
    if let Some(d) = a.opened.as_mut() {
        d.textarea.cancel_selection();
        d.textarea.move_cursor(tui_textarea::CursorMove::Bottom);
        d.textarea.move_cursor(tui_textarea::CursorMove::End);
        d.textarea.insert_str(text);
        d.dirty = true;
    }
}

fn dirty(a: &App) -> bool {
    a.opened.as_ref().is_some_and(|d| d.dirty)
}

fn file_of(a: &App, id: Uuid) -> String {
    a.hierarchy.get(id).and_then(|n| n.file.clone()).unwrap_or_default()
}

fn content_type_of(a: &App, id: Uuid) -> Option<String> {
    a.hierarchy.get(id).and_then(|n| n.content_type.clone())
}

/// Make the doc's idle timer look long expired.
fn idle(d: &mut OpenedDoc) {
    d.last_activity = std::time::Instant::now() - std::time::Duration::from_secs(600);
}

/// Rewrite the paragraph's file as an outside tool would, strictly after
/// the buffer's loaded mtime.
fn external_write(root: &std::path::Path, rel: &str, text: &str) {
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(root.join(rel), text).unwrap();
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn dirty_probe() {
    run_probe("dirty", |out| {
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
            cfg.editor.autosave_seconds = 1;
        });
        let root = tmp.path().to_path_buf();
        let other = app
            .hierarchy
            .iter()
            .find(|n| n.kind == NodeKind::Paragraph && n.id != pid && n.file.is_some())
            .map(|n| n.id)
            .expect("a second paragraph");

        // ---- 1. Ctrl+B T on a dirty buffer saves first ----------------------
        out.push("--- type cycle".into());
        open_para(&mut app, pid);
        app.focus = Focus::Editor;
        edit(&mut app, "\n\nAn edit made just before the type cycle.\n");
        let ct_before = content_type_of(&app, pid);
        app.cycle_leaf_type();
        let ct_after = content_type_of(&app, pid);
        check!(ct_before != ct_after, "the type cycle converted the node ({ct_before:?} → {ct_after:?})");
        check!(
            app.opened.as_ref().is_some_and(|d| d.id == pid && !d.dirty),
            "the buffer was reopened on the converted node, clean"
        );
        let on_disk = std::fs::read_to_string(root.join(file_of(&app, pid))).unwrap_or_default();
        check!(
            on_disk.contains("just before the type cycle"),
            "the unsaved edit survived the cycle into the converted file"
        );

        // ---- 2. a cycle whose pre-save fails is cancelled --------------------
        out.push("--- cancelled cycle".into());
        edit(&mut app, "\nAnother edit, this one cannot be written.\n");
        let good_rel = app.opened.as_ref().map(|d| d.rel_path.clone()).unwrap_or_default();
        if let Some(d) = app.opened.as_mut() {
            d.rel_path = "inkhaven.hjson/para.typ".to_string();
        }
        let ct_before = content_type_of(&app, pid);
        app.cycle_leaf_type();
        check!(content_type_of(&app, pid) == ct_before, "the node was not converted");
        check!(
            app.opened.as_ref().is_some_and(|d| d.id == pid) && dirty(&app),
            "the buffer is still open and still dirty"
        );
        check!(app.status.contains("cancelled, buffer kept"), "the status says why (got `{}`)", app.status);
        if let Some(d) = app.opened.as_mut() {
            d.rel_path = good_rel;
        }
        let r = app.save_current().map_err(|e| e.to_string());
        check!(r.is_ok() && !dirty(&app), "the buffer saves once the path is writable again ({r:?})");

        // ---- 3. the replace review flushes the buffer first -------------------
        out.push("--- replace review".into());
        edit(&mut app, "\nThe zebrafish swam past.\n");
        check!(dirty(&app), "the buffer is dirty before the replace");
        app.open_replace_review("zebrafish".into(), "lionfish".into(), crate::replace::ReplaceOpts::default());
        check!(!dirty(&app), "opening the replace review saved the buffer");
        let hits = match &app.modal {
            Modal::ReplaceReview { matches, .. } => matches.iter().map(|m| m.hits.len()).sum::<usize>(),
            _ => 0,
        };
        check!(hits == 1, "the scan saw the unsaved edit (hits = {hits})");
        app.modal = Modal::None;

        // ---- 4. autosave never writes over an external change ----------------
        out.push("--- autosave vs external change".into());
        edit(&mut app, "\nTyped while someone else edited the file.\n");
        let rel = app.opened.as_ref().map(|d| d.rel_path.clone()).unwrap_or_default();
        external_write(&root, &rel, "= Para One\n\nRewritten by an outside tool.\n");
        if let Some(d) = app.opened.as_mut() {
            idle(d);
        }
        app.tick_autosave();
        let on_disk = std::fs::read_to_string(root.join(&rel)).unwrap_or_default();
        check!(on_disk.contains("outside tool"), "autosave left the external change on disk");
        check!(dirty(&app), "the buffer is still dirty");
        check!(
            app.status.contains("changed on disk"),
            "the status warns about the external change (got `{}`)",
            app.status
        );
        // A second tick does not sneak the write in either.
        app.tick_autosave();
        let on_disk = std::fs::read_to_string(root.join(&rel)).unwrap_or_default();
        check!(on_disk.contains("outside tool"), "…and a later tick still does not overwrite it");
        let r = app.save_current().map_err(|e| e.to_string());
        let on_disk = std::fs::read_to_string(root.join(&rel)).unwrap_or_default();
        check!(
            r.is_ok() && !dirty(&app) && on_disk.contains("someone else edited"),
            "a manual save is the explicit overwrite ({r:?})"
        );
        app.tick_autosave();
        check!(
            !app.status.contains("changed on disk"),
            "after the manual save the watch is quiet (got `{}`)",
            app.status
        );

        // ---- 5. the right-pane secondary follows the same rule ----------------
        out.push("--- secondary autosave".into());
        let r = app.load_secondary_paragraph(other);
        check!(r.is_ok(), "the secondary paragraph opened ({r:?})");
        if let Some(d) = app.secondary.as_mut() {
            d.textarea.move_cursor(tui_textarea::CursorMove::Bottom);
            d.textarea.insert_str("\nRight-pane edit.\n");
            d.dirty = true;
            idle(d);
        }
        let sec_rel = app.secondary.as_ref().map(|d| d.rel_path.clone()).unwrap_or_default();
        external_write(&root, &sec_rel, "= Other\n\nRewritten under the right pane.\n");
        app.tick_autosave();
        let on_disk = std::fs::read_to_string(root.join(&sec_rel)).unwrap_or_default();
        check!(on_disk.contains("under the right pane"), "secondary autosave left the external change on disk");
        check!(app.secondary.as_ref().is_some_and(|d| d.dirty), "the secondary buffer is still dirty");
        check!(app.status.contains("right pane"), "the status names the right pane (got `{}`)", app.status);

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} dirty-buffer problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
