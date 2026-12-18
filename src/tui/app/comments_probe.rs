//! Comment-sidecar probe (3.23 audit, C4) — a paragraph's
//! `<stem>.comments.json` must follow the paragraph everywhere its file
//! moves, and go with it when it is deleted. Driven through the real
//! `Store` and `App` on a temp project:
//!
//! * sibling swap, bulk reorder, rename (slug change), move to another
//!   chapter and the leaf type cycle each leave exactly one sidecar, beside
//!   the paragraph's current file, with its comment intact;
//! * a delete removes the sidecar with the file and stashes it; Ctrl+B U
//!   writes it back beside the restored file;
//! * the comments panel sees the comment on the restored paragraph.
//!
//! The active store is process-wide, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::comments_probe::comments_probe
//! ```
#![cfg(test)]

use super::super::comments::{self, Comment, CommentsFile};
use super::modal_probe::{open_para, probe_app};
use super::pane_probe::run_probe;
use super::*;

fn file_of(a: &App, id: Uuid) -> String {
    a.hierarchy.get(id).and_then(|n| n.file.clone()).unwrap_or_default()
}

fn sidecar_of(a: &App, root: &std::path::Path, id: Uuid) -> std::path::PathBuf {
    comments::sidecar_path(&root.join(file_of(a, id)))
}

/// Every `*.comments.json` under `books/`, relative to the root.
fn all_sidecars(root: &std::path::Path) -> Vec<String> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, root, out);
            } else if p.to_string_lossy().ends_with(".comments.json") {
                out.push(p.strip_prefix(root).unwrap_or(&p).to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join("books"), root, &mut out);
    out.sort();
    out
}

fn comment_text(path: &std::path::Path) -> Option<String> {
    let typ = path.with_file_name(
        path.file_name()?.to_string_lossy().replace(".comments.json", ".typ"),
    );
    comments::load_from_sidecar(&typ).ok()?.comments.first().map(|c| c.text.clone())
}

fn delete(a: &mut App, id: Uuid) {
    a.focus = Focus::Tree;
    a.rebuild_rows_preserving_cursor();
    let row = a.rows.iter().position(|(rid, _)| *rid == id).expect("row for node");
    a.tree_cursor = row;
    a.open_delete_modal();
    a.commit_delete();
}

const TEXT: &str = "Does the lantern beat land here?";

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn comments_probe() {
    run_probe("comments", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }
        // One sidecar, beside the paragraph's current file, carrying TEXT.
        macro_rules! follows {
            ($app:expr, $root:expr, $id:expr, $what:expr) => {{
                let all = all_sidecars($root);
                let here = sidecar_of($app, $root, $id);
                let rel = here.strip_prefix($root).unwrap_or(&here).to_string_lossy().into_owned();
                let text = comment_text(&here);
                check!(
                    all.len() == 1 && all[0] == rel && text.as_deref() == Some(TEXT),
                    "{}: one sidecar, beside `{}` (found {:?}, text {:?})",
                    $what, file_of($app, $id), all, text
                );
            }};
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (tmp, mut app, pid) = probe_app();
        let root = tmp.path().to_path_buf();
        let parent = app.hierarchy.get(pid).and_then(|n| n.parent_id);
        let book = parent.and_then(|c| app.hierarchy.get(c)).and_then(|n| n.parent_id).and_then(|b| app.hierarchy.get(b).cloned()).expect("book");
        let two = app.hierarchy.children_of(parent).iter().find(|n| n.title == "Para Two").map(|n| n.id).expect("Para Two");

        // ---- 0. a comment on the probe paragraph ----------------------------
        let mut cf = CommentsFile::new();
        cf.comments.push(Comment {
            id: Uuid::new_v4(),
            char_start: 0,
            char_end: 4,
            author: "probe".into(),
            created_at: chrono::Utc::now(),
            resolved: false,
            resolved_at: None,
            text: TEXT.into(),
            replies: vec![],
        });
        comments::save_to_sidecar(&root.join(file_of(&app, pid)), &cf).unwrap();
        follows!(&app, &root, pid, "seeded");

        // ---- 1. sibling swap (Ctrl+B ↓) -------------------------------------
        out.push("--- swap".into());
        let before = file_of(&app, pid);
        app.store.swap_siblings(&app.hierarchy, pid, two).unwrap();
        app.reload_hierarchy();
        check!(file_of(&app, pid) != before, "the swap renamed the file (`{before}` → `{}`)", file_of(&app, pid));
        follows!(&app, &root, pid, "swap");

        // ---- 2. bulk reorder --------------------------------------------------
        out.push("--- reorder".into());
        let mut ids: Vec<Uuid> = app.hierarchy.children_of(parent).iter().map(|n| n.id).collect();
        ids.reverse();
        let before = file_of(&app, pid);
        let moved = app.store.reorder_children(&mut app.hierarchy, parent, &ids).unwrap();
        app.reload_hierarchy();
        check!(moved > 0 && file_of(&app, pid) != before, "the reorder renamed the file ({moved} moved; `{before}` → `{}`)", file_of(&app, pid));
        follows!(&app, &root, pid, "reorder");

        // ---- 3. rename (slug change) -----------------------------------------
        out.push("--- rename".into());
        let before = file_of(&app, pid);
        app.store.rename_node(&app.hierarchy, pid, "Harbour Lantern").unwrap();
        app.reload_hierarchy();
        check!(file_of(&app, pid).contains("harbour-lantern") && file_of(&app, pid) != before, "the rename changed the slug (`{}`)", file_of(&app, pid));
        follows!(&app, &root, pid, "rename");

        // ---- 4. move to another chapter --------------------------------------
        out.push("--- move".into());
        let chapter_two = app
            .store
            .create_node(&app.cfg, &app.hierarchy, NodeKind::Chapter, "Chapter Two", Some(&book), None, crate::store::InsertPosition::End)
            .unwrap();
        app.reload_hierarchy();
        app.store.move_node_to_parent(&app.cfg, &app.hierarchy, pid, Some(chapter_two.id)).unwrap();
        app.reload_hierarchy();
        check!(file_of(&app, pid).contains("chapter-two"), "the paragraph moved (`{}`)", file_of(&app, pid));
        follows!(&app, &root, pid, "move");

        // ---- 5. leaf type cycle (extension change) ---------------------------
        out.push("--- type cycle".into());
        open_para(&mut app, pid);
        app.focus = Focus::Editor;
        let before = file_of(&app, pid);
        app.cycle_leaf_type();
        out.push(format!("  ..   cycle: `{before}` → `{}`", file_of(&app, pid)));
        follows!(&app, &root, pid, "type cycle");
        check!(
            app.opened.as_ref().is_some_and(|d| d.id == pid && d.comments.comments.len() == 1),
            "the reopened buffer carries the comment"
        );
        app.opened = None;

        // ---- 6. delete removes and stashes, undo restores --------------------
        out.push("--- delete + undo".into());
        let new_parent = app.hierarchy.get(pid).and_then(|n| n.parent_id);
        delete(&mut app, pid);
        check!(app.hierarchy.get(pid).is_none(), "the paragraph was deleted");
        check!(all_sidecars(&root).is_empty(), "the sidecar went with it ({:?})", all_sidecars(&root));
        check!(
            app.kill_ring.front().is_some_and(|s| s.comments.is_some()),
            "the stash carries the sidecar"
        );
        app.undo_last_delete();
        let restored = app
            .hierarchy
            .children_of(new_parent)
            .into_iter()
            .find(|n| n.title == "Harbour Lantern")
            .map(|n| n.id);
        check!(restored.is_some(), "the paragraph came back");
        if let Some(rid) = restored {
            follows!(&app, &root, rid, "undo");
            let panel = app.collect_all_comments_for_panel();
            check!(
                panel.len() == 1 && panel[0].paragraph_id == rid,
                "the comments panel lists the comment on the restored paragraph ({} entries)",
                panel.len()
            );
        }

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} comment-sidecar problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
