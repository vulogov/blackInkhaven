//! Undo-delete probe (3.23 audit, C3) — a kill-ring restore must never
//! lose the paragraph it is restoring. Driven through the real `App` on a
//! temp project:
//!
//! * Ctrl+B U brings back body, slug, position, tags and status in one
//!   create; the word count on the node is the body's, not a template's;
//! * when the restoring write fails (the chapter directory is read-only),
//!   nothing is created, the stash stays at the front of the ring, the
//!   status says so, and a retry after the cause is removed succeeds with
//!   the body intact; a first child goes back to the front of the chapter;
//! * the Ctrl+V Shift+U picker path (`restore_kill_ring_entry`) follows the
//!   same rule, re-inserting the stash at its index.
//!
//! The active store is process-wide, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::undo_probe::undo_probe
//! ```
#![cfg(test)]

use super::modal_probe::probe_app;
use super::pane_probe::run_probe;
use super::*;

const BODY: &str = "= Para Two\n\nMarah carried the lantern down to the harbour wall and waited.\n";
const BODY_WORDS: u64 = 14;

fn by_slug(a: &App, parent: Option<Uuid>, slug: &str) -> Option<Node> {
    a.hierarchy
        .children_of(parent)
        .into_iter()
        .find(|n| n.kind == NodeKind::Paragraph && n.slug == slug)
        .cloned()
}

fn index_of(a: &App, parent: Option<Uuid>, id: Uuid) -> Option<usize> {
    a.hierarchy.children_of(parent).iter().position(|n| n.id == id)
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn delete(a: &mut App, id: Uuid) {
    a.focus = Focus::Tree;
    a.rebuild_rows_preserving_cursor();
    let row = a.rows.iter().position(|(rid, _)| *rid == id).expect("row for node");
    a.tree_cursor = row;
    a.open_delete_modal();
    a.commit_delete();
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn undo_probe() {
    run_probe("undo", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (tmp, mut app, pid) = probe_app();
        let root = tmp.path().to_path_buf();

        // Give the paragraph a distinctive body and metadata.
        let mut node = app.hierarchy.get(pid).cloned().expect("probe paragraph");
        let parent = node.parent_id;
        let slug = node.slug.clone();
        let rel = node.file.clone().expect("paragraph file");
        std::fs::write(root.join(&rel), BODY).unwrap();
        app.store.update_paragraph_content(&mut node, BODY.as_bytes()).unwrap();
        node.tags = vec!["harbour".into(), "lantern".into()];
        node.status = Some("draft".into());
        node.target_words = Some(500);
        app.store.raw().update_metadata(node.id, node.to_json()).unwrap();
        app.reload_hierarchy();
        let siblings_before = app.hierarchy.children_of(parent).len();
        let index_before = index_of(&app, parent, pid).expect("index");
        let chapter_dir = root.join(&rel).parent().unwrap().to_path_buf();

        // ---- 1. delete, then a restore whose write fails ---------------------
        out.push("--- failed restore keeps the stash".into());
        delete(&mut app, pid);
        check!(app.hierarchy.get(pid).is_none(), "the paragraph was deleted");
        check!(!root.join(&rel).exists(), "its file is gone from disk");
        check!(app.kill_ring.len() == 1, "the kill-ring holds the stash (len {})", app.kill_ring.len());

        // Make the chapter read-only, so the restoring write fails.
        set_mode(&chapter_dir, 0o555);
        app.undo_last_delete();
        check!(app.kill_ring.len() == 1, "the stash is still in the ring after the failed restore (len {})", app.kill_ring.len());
        check!(
            app.kill_ring.front().is_some_and(|s| s.content == BODY.as_bytes()),
            "the stash still carries the body"
        );
        check!(
            by_slug(&app, parent, &slug).is_none(),
            "no empty paragraph was left in the hierarchy"
        );
        check!(
            app.status.contains("couldn't restore") && app.status.contains("retry"),
            "the status reports the failure and the retry (got `{}`)",
            app.status
        );
        check!(
            app.hierarchy.children_of(parent).len() == siblings_before - 1,
            "the siblings are all still there ({} of {})",
            app.hierarchy.children_of(parent).len(),
            siblings_before - 1
        );

        // ---- 2. retry after the cause is removed -----------------------------
        out.push("--- retry succeeds".into());
        set_mode(&chapter_dir, 0o755);
        app.undo_last_delete();
        check!(app.kill_ring.is_empty(), "the stash was consumed (len {})", app.kill_ring.len());
        let restored = by_slug(&app, parent, &slug);
        check!(restored.is_some(), "the paragraph is back under its parent with slug `{slug}`");
        if let Some(n) = &restored {
            let on_disk = n
                .file
                .as_ref()
                .map(|f| std::fs::read_to_string(root.join(f)).unwrap_or_default())
                .unwrap_or_default();
            check!(on_disk == BODY, "the body is back on disk byte for byte");
            check!(n.word_count == BODY_WORDS, "the node's word count is the body's ({} = {BODY_WORDS})", n.word_count);
            let idx = index_of(&app, parent, n.id);
            check!(idx == Some(index_before), "the paragraph sits at its old position (index {idx:?} = {index_before})");
            check!(n.tags == vec!["harbour".to_string(), "lantern".to_string()], "tags restored ({:?})", n.tags);
            check!(n.status.as_deref() == Some("draft"), "status restored ({:?})", n.status);
            check!(n.target_words == Some(500), "target restored ({:?})", n.target_words);
            check!(n.id != pid, "the restored node has a fresh uuid");
        }
        check!(app.status.contains("↺ restored"), "the status reports the restore (got `{}`)", app.status);
        check!(!app.status.contains("not restored"), "no metadata loss was reported");
        check!(
            app.hierarchy.children_of(parent).len() == siblings_before,
            "the sibling count is back to {siblings_before}"
        );

        // ---- 3. the picker path follows the same rule ------------------------
        out.push("--- picker restore".into());
        let other = app
            .hierarchy
            .children_of(parent)
            .into_iter()
            .find(|n| n.kind == NodeKind::Paragraph && n.title == "Para Three")
            .cloned()
            .expect("Para Three");
        let other_rel = other.file.clone().expect("file");
        let other_body = std::fs::read_to_string(root.join(&other_rel)).unwrap_or_default();
        let other_index = index_of(&app, parent, other.id).expect("index");
        delete(&mut app, other.id);
        check!(app.kill_ring.len() == 1, "the second delete is stashed");
        set_mode(&chapter_dir, 0o555);
        app.restore_kill_ring_entry(0);
        check!(app.kill_ring.len() == 1, "the picker restore kept the stash on failure (len {})", app.kill_ring.len());
        check!(by_slug(&app, parent, &other.slug).is_none(), "and left no empty paragraph");
        check!(app.status.contains("couldn't restore"), "picker status reports the failure (got `{}`)", app.status);
        set_mode(&chapter_dir, 0o755);
        app.restore_kill_ring_entry(0);
        check!(app.kill_ring.is_empty(), "the picker retry consumed the stash");
        let back = by_slug(&app, parent, &other.slug);
        let back_body = back
            .as_ref()
            .and_then(|n| n.file.as_ref())
            .map(|f| std::fs::read_to_string(root.join(f)).unwrap_or_default())
            .unwrap_or_default();
        check!(back.is_some() && back_body == other_body, "the picker retry brought the body back intact");
        let back_index = back.as_ref().and_then(|n| index_of(&app, parent, n.id));
        check!(back_index == Some(other_index), "and put it back in its slot (index {back_index:?} = {other_index})");

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} undo problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
