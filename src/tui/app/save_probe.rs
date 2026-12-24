//! Save-path probe (3.23 audit, C1) — the editor's save is the one durability
//! surface that must never lie. Driven through the real `App` on a temp
//! project:
//!
//! * a failed disk write makes `save_current` return `Err`, keeps the buffer
//!   dirty, says so in the status line, and the quit guard and the
//!   open-another-paragraph path both refuse to drop the buffer;
//! * the retry after the cause is gone saves cleanly;
//! * a rename and a cross-chapter move elsewhere in the tree change the
//!   paragraph's on-disk path, and after `reload_hierarchy` the open document
//!   follows: the next save lands at the new path and never recreates the old
//!   file.
//!
//! The active store is process-wide, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::save_probe::save_probe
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
        // The key handler flips this on a real keystroke; a direct insert
        // into the textarea does not.
        d.dirty = true;
    }
}

fn dirty(a: &App) -> bool {
    a.opened.as_ref().is_some_and(|d| d.dirty)
}

fn rel(a: &App) -> String {
    a.opened.as_ref().map(|d| d.rel_path.clone()).unwrap_or_default()
}

fn file_of(a: &App, id: Uuid) -> String {
    a.hierarchy.get(id).and_then(|n| n.file.clone()).unwrap_or_default()
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn save_probe() {
    run_probe("save", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (tmp, mut app, pid) = probe_app_with(|_| {});
        let root = tmp.path().to_path_buf();
        open_para(&mut app, pid);
        let orig_rel = rel(&app);
        check!(!orig_rel.is_empty(), "the probe paragraph opened ({orig_rel})");
        let other = app
            .hierarchy
            .iter()
            .find(|n| n.kind == NodeKind::Paragraph && n.id != pid && n.file.is_some())
            .map(|n| n.id)
            .expect("a second paragraph");

        // ---- 1. a failed write is an error, and the buffer survives it ------
        out.push("--- failed write".into());
        edit(&mut app, "\n\nUnsaved sentence one.\n");
        check!(dirty(&app), "the edit made the buffer dirty");
        // A path whose parent is a regular file: the atomic write's temp file
        // cannot be created there (ENOTDIR), the one failure we can stage.
        if let Some(d) = app.opened.as_mut() {
            d.rel_path = "inkhaven.hjson/para.typ".to_string();
        }
        let r = app.save_current().map_err(|e| e.to_string());
        check!(r.is_err(), "save_current returns Err when the write fails ({r:?})");
        check!(dirty(&app), "the buffer stays dirty after the failed write");
        check!(app.status.contains("Ctrl+S to retry"), "the status line says the buffer was kept (got `{}`)", app.status);
        check!(root.join("inkhaven.hjson").is_file(), "the config file is still a file");
        let quit = app.request_quit();
        check!(!quit, "the quit guard refuses while the buffer cannot be saved");
        open_para(&mut app, other);
        check!(
            app.opened.as_ref().is_some_and(|d| d.id == pid),
            "opening another paragraph is blocked while the dirty buffer cannot be saved"
        );
        check!(app.status.contains("opening blocked"), "…and the status line explains it (got `{}`)", app.status);

        // ---- 2. the retry lands --------------------------------------------
        out.push("--- retry".into());
        if let Some(d) = app.opened.as_mut() {
            d.rel_path = orig_rel.clone();
        }
        let r = app.save_current().map_err(|e| e.to_string());
        check!(r.is_ok(), "save_current succeeds once the path is writable ({r:?})");
        check!(!dirty(&app), "the buffer is clean after the successful save");
        let on_disk = std::fs::read_to_string(root.join(&orig_rel)).unwrap_or_default();
        check!(on_disk.contains("Unsaved sentence one."), "the edit reached the file");

        // ---- 3. a rename elsewhere in the tree: the open doc follows -------
        out.push("--- rename".into());
        app.store.rename_node(&app.hierarchy, pid, "Renamed by the probe").expect("rename");
        app.reload_hierarchy();
        let renamed_rel = file_of(&app, pid);
        check!(renamed_rel != orig_rel, "the rename changed the on-disk path ({orig_rel} → {renamed_rel})");
        check!(rel(&app) == renamed_rel, "reload_hierarchy refreshed the open doc's rel_path (got {})", rel(&app));
        check!(
            app.opened.as_ref().is_some_and(|d| d.title == "Renamed by the probe"),
            "reload_hierarchy refreshed the open doc's title (got {:?})",
            app.opened.as_ref().map(|d| d.title.clone())
        );
        edit(&mut app, "After the rename.\n");
        let r = app.save_current().map_err(|e| e.to_string());
        check!(r.is_ok(), "save after the rename succeeds ({r:?})");
        let on_disk = std::fs::read_to_string(root.join(&renamed_rel)).unwrap_or_default();
        check!(on_disk.contains("After the rename."), "the save landed at the renamed path");
        check!(!root.join(&orig_rel).exists(), "the old path was not recreated ({orig_rel})");

        // ---- 4. a move to another chapter -----------------------------------
        out.push("--- move".into());
        let book = app
            .hierarchy
            .iter()
            .find(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
            .cloned()
            .expect("user book");
        let ch2 = app
            .store
            .create_node(&app.cfg, &app.hierarchy, NodeKind::Chapter, "Chapter Two", Some(&book), None, InsertPosition::End)
            .expect("chapter two");
        app.reload_hierarchy();
        app.store
            .move_node_to_parent(&app.cfg, &app.hierarchy, pid, Some(ch2.id))
            .expect("move");
        app.reload_hierarchy();
        let moved_rel = file_of(&app, pid);
        check!(moved_rel != renamed_rel, "the move changed the on-disk path ({renamed_rel} → {moved_rel})");
        check!(rel(&app) == moved_rel, "reload_hierarchy refreshed the open doc's rel_path after the move (got {})", rel(&app));
        edit(&mut app, "After the move.\n");
        let r = app.save_current().map_err(|e| e.to_string());
        check!(r.is_ok(), "save after the move succeeds ({r:?})");
        let on_disk = std::fs::read_to_string(root.join(&moved_rel)).unwrap_or_default();
        check!(on_disk.contains("After the move."), "the save landed at the moved path");
        check!(!root.join(&renamed_rel).exists(), "the pre-move path was not recreated ({renamed_rel})");

        // ---- 5. a dirty buffer survives a rename too -------------------------
        out.push("--- dirty across rename".into());
        edit(&mut app, "Dirty across the rename.\n");
        app.store.rename_node(&app.hierarchy, pid, "Renamed again").expect("rename again");
        app.reload_hierarchy();
        let again_rel = file_of(&app, pid);
        check!(dirty(&app), "the buffer is still dirty after the reload");
        check!(rel(&app) == again_rel, "the dirty doc follows the rename (got {})", rel(&app));
        let r = app.save_current().map_err(|e| e.to_string());
        check!(r.is_ok(), "the dirty buffer saves at the new path ({r:?})");
        let on_disk = std::fs::read_to_string(root.join(&again_rel)).unwrap_or_default();
        check!(on_disk.contains("Dirty across the rename."), "the pending edit reached the renamed file");
        check!(!root.join(&moved_rel).exists(), "the previous path was not recreated ({moved_rel})");

        // ---- 6. a failed Ctrl+S keeps the editor running (3.26 C1) ----------
        out.push("--- failed Ctrl+S".into());
        let good_rel = rel(&app);
        edit(&mut app, "Typed before a failing Ctrl+S.\n");
        if let Some(d) = app.opened.as_mut() {
            d.rel_path = "inkhaven.hjson/para.typ".to_string();
        }
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        let r = app.handle_key(ctrl_s).map_err(|e| e.to_string());
        check!(matches!(r, Ok(false)), "a failed Ctrl+S does not end the main loop ({r:?})");
        check!(dirty(&app), "…and the buffer is still dirty");
        if let Some(d) = app.opened.as_mut() {
            d.rel_path = good_rel.clone();
        }
        check!(app.save_current().is_ok(), "the retry saves");

        // ---- 7. the right pane is never dropped unsaved (3.26 C2–C5) ---------
        out.push("--- right pane".into());
        let r = app.load_secondary_paragraph(pid);
        check!(r.is_err(), "the left pane's paragraph is not pinned again on the right ({r:?})");
        let r = app.load_secondary_paragraph(other);
        check!(r.is_ok(), "a second paragraph pins to the right pane ({r:?})");
        let other_rel = app.secondary.as_ref().map(|d| d.rel_path.clone()).unwrap_or_default();
        app.split_view = true;
        app.secondary_focused = true;
        app.focus = Focus::Editor;
        app.handle_paste("Pasted on the right.".to_string());
        check!(
            app.secondary.as_ref().is_some_and(|d| d.dirty && d.textarea.lines().join("\n").contains("Pasted on the right.")),
            "a paste with the right pane focused lands in the right pane"
        );
        check!(
            !app.opened.as_ref().is_some_and(|d| d.textarea.lines().join("\n").contains("Pasted on the right.")),
            "…not in the left one"
        );
        app.secondary_focused = false;
        if let Some(d) = app.secondary.as_mut() {
            d.rel_path = "inkhaven.hjson/right.typ".to_string();
        }
        check!(!app.request_quit(), "quit is refused while the right pane cannot be saved");
        let r = app.load_secondary_paragraph(other);
        check!(r.is_err(), "re-pinning over the unsaveable right pane is refused ({r:?})");
        check!(app.secondary.as_ref().is_some_and(|d| d.dirty), "…and the right pane keeps its edit");
        app.toggle_split_view();
        check!(app.secondary.is_some() && app.split_view, "leaving split view keeps the unsaveable right pane open");
        if let Some(d) = app.secondary.as_mut() {
            d.rel_path = other_rel.clone();
        }
        app.toggle_split_view();
        check!(app.secondary.is_none() && !app.split_view, "once it can be saved, leaving split view closes it");
        let on_disk = std::fs::read_to_string(root.join(&other_rel)).unwrap_or_default();
        check!(on_disk.contains("Pasted on the right."), "the right pane's edit reached its file");

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} save problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
