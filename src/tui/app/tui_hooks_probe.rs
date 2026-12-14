//! TUI-fired hooks probe (3.22) — the lifecycle hooks the editor itself fires
//! (`hook.on_status_promoted` from both the manual cycle and the auto-promote
//! on a word target, `hook.on_goal_hit`, `hook.on_streak_milestone`,
//! `hook.on_assemble`), driven through the real `App` on a trusted temp project
//! whose bootstrap stores every argument in a Bund variable the probe reads
//! back. The store-fired hooks (`on_create` … `on_delete`) are covered by
//! `scripting::hooks_probe`.
//!
//! Not driven here, and said so in the report: `hook.on_streak_break` needs a
//! day boundary to pass inside one session, and `hook.on_take` compiles with
//! typst and copies the PDF into the launch cwd.
//!
//! Adam, the policy and the active store are process-wide singletons set by
//! the first `Store::open`, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::tui_hooks_probe::tui_hooks_probe
//! ```
//!
//! (`--exact`: a bare `hooks_probe` filter also matches `scripting::hooks_probe`,
//! and two probes sharing one Adam read each other's variables.)
#![cfg(test)]

use super::modal_probe::{open_para, probe_app_with};
use super::pane_probe::run_probe;
use super::*;

/// Each hook stores its arguments under `seen.*` (the top of the workbench is
/// the last argument, so the stores run right to left).
const BOOTSTRAP: &str = r#"
"hook.on_status_promoted" { "seen.status_to" swap var "seen.status_from" swap var "seen.status_uuid" swap var } register
"hook.on_goal_hit" { "seen.goal" swap var "seen.goal_words" swap var } register
"hook.on_streak_milestone" { "seen.milestone" swap var } register
"hook.on_streak_break" { "seen.streak_break" swap var } register
"hook.on_assemble" { "seen.assemble_files" swap var "seen.assemble_root" swap var "seen.assemble_slug" swap var "seen.assemble_uuid" swap var } register
"hook.probe_insert" { ink.editor.insert } register
"hook.probe_leaves_args" { "seen.leaves" "ran" var } register
"seen.boot" "yes" var
"#;

/// The value of Bund variable `name` rendered as text, or the eval error.
fn var(name: &str) -> Result<String, String> {
    let out = crate::scripting::eval(&format!("\"{name}\" var?")).map_err(|e| e.to_string())?;
    let v = out.top.ok_or_else(|| "nothing on the stack".to_string())?;
    Ok(crate::scripting::format_value(&v))
}

#[test]
#[ignore = "probe: builds the process-wide Adam VM through the editor; run alone with --ignored --nocapture"]
fn tui_hooks_probe() {
    run_probe("tui-hooks", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (_tmp, mut app, pid) = probe_app_with(|cfg| {
            cfg.scripting.bootstrap = BOOTSTRAP.to_string();
            cfg.scripting.trust_decision = "trust".to_string();
            // `hook.probe_insert` calls `ink.editor.insert` (editor_write).
            cfg.scripting.enabled_categories.push("editor_write".to_string());
            cfg.goals.daily_words = 3;
        });
        let book_id = app
            .hierarchy
            .iter()
            .find(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
            .map(|n| n.id)
            .expect("user book");

        // The TUI builds Adam eagerly, and a trusted project runs the bootstrap.
        check!(crate::scripting::adam_initialised(), "the editor built Adam at startup");
        check!(var("seen.boot").as_deref() == Ok("yes"), "the bootstrap ran (seen.boot = {:?})", var("seen.boot"));

        // ---- on_status_promoted ( uuid from to -- ) ---------------------------
        let before = app.hierarchy.get(pid).and_then(|n| n.status.clone());
        let cycled = app.cycle_status_single(pid);
        check!(cycled.is_ok(), "cycle_status_single succeeded ({cycled:?})");
        app.reload_hierarchy();
        let after = app.hierarchy.get(pid).and_then(|n| n.status.clone());
        check!(before != after, "the status changed ({before:?} → {after:?})");
        check!(
            var("seen.status_uuid").as_deref() == Ok(pid.to_string().as_str()),
            "on_status_promoted saw the paragraph's uuid (got {:?})",
            var("seen.status_uuid")
        );
        let to = var("seen.status_to").unwrap_or_default();
        check!(
            after.as_deref().map(|s| s.to_ascii_lowercase()) == Some(to.clone()),
            "on_status_promoted's `to` matches the stored status ({to:?} vs {after:?})"
        );
        check!(
            !var("seen.status_from").unwrap_or_default().is_empty(),
            "on_status_promoted carried a `from` label ({:?})",
            var("seen.status_from")
        );

        // ---- multi-select status cycle (3.22) -----------------------------------
        // Tree `o` with marked rows cycles every marked paragraph; each one
        // reaches the progress ledger and fires on_status_promoted (the old
        // path stopped at the store update for marked paragraphs).
        {
            let marked: Vec<Uuid> = app
                .hierarchy
                .iter()
                .filter(|n| n.kind == NodeKind::Paragraph && n.id != pid && n.title.starts_with("Para "))
                .map(|n| n.id)
                .collect();
            check!(marked.len() == 2, "two other paragraphs to mark (found {})", marked.len());
            let before: Vec<Option<String>> = marked.iter().map(|id| app.hierarchy.get(*id).and_then(|n| n.status.clone())).collect();
            let ledger_before: i64 = crate::progress::with_active(|s| s.status_promotions_recent(1))
                .and_then(|r| r.ok())
                .map(|rows| rows.iter().map(|(_, n)| *n).sum())
                .unwrap_or(0);
            let _ = crate::scripting::eval("\"seen.status_uuid\" var-");
            app.tree_marked = marked.iter().copied().collect();
            app.cycle_paragraph_status();
            let after: Vec<Option<String>> = marked.iter().map(|id| app.hierarchy.get(*id).and_then(|n| n.status.clone())).collect();
            check!(before.iter().zip(&after).all(|(b, a)| b != a), "both marked paragraphs changed status ({before:?} → {after:?})");
            check!(app.status.contains("status cycled on 2 paragraph(s)"), "the status line reports the multi-cycle ({})", app.status);
            let ledger_after: i64 = crate::progress::with_active(|s| s.status_promotions_recent(1))
                .and_then(|r| r.ok())
                .map(|rows| rows.iter().map(|(_, n)| *n).sum())
                .unwrap_or(0);
            check!(ledger_after == ledger_before + 2, "the ledger gained one status row per marked paragraph ({ledger_before} → {ledger_after})");
            let seen = var("seen.status_uuid").unwrap_or_default();
            check!(marked.iter().any(|id| id.to_string() == seen), "on_status_promoted fired for a marked paragraph (last uuid {seen:?})");
            app.tree_marked.clear();
        }

        // ---- on_streak_milestone needs history: seed six earlier writing days ----
        // Today's save (below) becomes the seventh consecutive day; the editor's
        // first progress snapshot (at open) saw no history, so 0 → 7 crosses the
        // first milestone.
        let now = crate::dayclock::now_secs();
        let seeded = crate::progress::with_active(|s| {
            for d in 1..=6 {
                s.record_event_at(now - d * 86_400, "save", pid, Some(book_id), 10, 100)?;
            }
            Ok(())
        });
        check!(matches!(seeded, Some(Ok(()))), "six earlier writing days seeded into the progress store ({seeded:?})");

        // ---- on_goal_hit ( today_words daily_goal -- ) via a real save ----------
        open_para(&mut app, pid);
        if let Some(doc) = app.opened.as_mut() {
            doc.textarea.move_cursor(tui_textarea::CursorMove::Bottom);
            doc.textarea.move_cursor(tui_textarea::CursorMove::End);
            doc.textarea.insert_str("\n\nSix more words land on this line today.\n");
        }
        let saved = app.save_current().map_err(|e| e.to_string());
        check!(saved.is_ok(), "save_current succeeded ({saved:?})");
        let goal_words = var("seen.goal_words");
        check!(
            goal_words.as_deref().map(|w| w.parse::<i64>().unwrap_or(0) >= 3) == Ok(true),
            "on_goal_hit fired with today's words ≥ goal (today_words {goal_words:?})"
        );
        check!(var("seen.goal").as_deref() == Ok("3"), "on_goal_hit carried the daily goal (got {:?})", var("seen.goal"));
        let streak = app.progress_cache.as_ref().map(|s| s.streak.days).unwrap_or(-1);
        check!(streak >= 7, "the progress snapshot counts the seven-day streak (got {streak})");
        check!(
            var("seen.milestone").as_deref() == Ok("7"),
            "on_streak_milestone fired for the 7-day crossing (got {:?})",
            var("seen.milestone")
        );
        check!(
            var("seen.streak_break").is_err(),
            "on_streak_break did not fire (the streak is alive)"
        );

        // A second save over the line must not re-fire the goal hook.
        let _ = crate::scripting::eval("\"seen.goal\" var-");
        if let Some(doc) = app.opened.as_mut() {
            doc.textarea.insert_str("More.");
        }
        let _ = app.save_current();
        check!(var("seen.goal").is_err(), "on_goal_hit does not re-fire while still over the line");

        // ---- auto-promote on target (3.22) --------------------------------------
        // The first save at or over the paragraph's word target promotes it one
        // rung, writes one status_change ledger row and fires on_status_promoted
        // once; later saves over the line do nothing until a manual cycle clears
        // the bookkeeping, after which the next save promotes again.
        let clear_status_vars = || {
            for v in ["seen.status_uuid", "seen.status_from", "seen.status_to"] {
                let _ = crate::scripting::eval(&format!("\"{v}\" var-"));
            }
        };
        let promoted_to = |status: &str| -> i64 {
            crate::progress::with_active(|s| s.status_promotions_recent(1))
                .and_then(|r| r.ok())
                .unwrap_or_default()
                .into_iter()
                .find(|(to, _)| to == status)
                .map(|(_, n)| n)
                .unwrap_or(0)
        };
        use crate::tui::status_helpers::{display_status, next_status};
        clear_status_vars();
        app.reload_hierarchy();
        let status_before = app.hierarchy.get(pid).and_then(|n| n.status.clone());
        let words_before = app.hierarchy.get(pid).map(|n| n.word_count as i64).unwrap_or(0);
        // `word_count` on the node counts every whitespace token; the save path
        // counts prose through `progress::count_words`, which skips markup, so
        // the two can differ by a few words. A one-word save stays under a +4
        // target either way, and a ten-word save clears it either way.
        let target = (words_before + 4) as i32;
        let set = app.set_paragraph_target_now(pid, Some(target));
        check!(set.is_ok(), "the word target is set to {target} with {words_before} words on file ({set:?})");

        if let Some(doc) = app.opened.as_mut() {
            doc.textarea.insert_str(" One.");
        }
        let _ = app.save_current();
        app.reload_hierarchy();
        let status_below = app.hierarchy.get(pid).and_then(|n| n.status.clone());
        check!(status_below == status_before, "a save below the target leaves the status alone ({status_below:?})");
        check!(var("seen.status_to").is_err(), "on_status_promoted stays quiet below the target");

        let rung1 = next_status(status_before.as_deref());
        let rung1_lower = rung1.to_ascii_lowercase();
        let ledger_before = promoted_to(&rung1_lower);
        if let Some(doc) = app.opened.as_mut() {
            doc.textarea.insert_str("\n\nTen more plain words carry this paragraph over its word target.\n");
        }
        let _ = app.save_current();
        app.reload_hierarchy();
        let after = app.hierarchy.get(pid).cloned();
        check!(
            after.as_ref().and_then(|n| n.status.as_deref()) == Some(rung1),
            "crossing the target promoted {status_before:?} → {rung1} (got {:?})",
            after.as_ref().and_then(|n| n.status.clone())
        );
        check!(
            after.as_ref().and_then(|n| n.target_hit_at_status.as_deref()) == Some(rung1),
            "target_hit_at_status records the rung ({:?})",
            after.as_ref().and_then(|n| n.target_hit_at_status.clone())
        );
        check!(app.status.starts_with("goal-hit:"), "the status line announces the goal hit ({})", app.status);
        check!(
            var("seen.status_to").as_deref() == Ok(rung1_lower.as_str()),
            "on_status_promoted carried `to` = {rung1_lower} (got {:?})",
            var("seen.status_to")
        );
        let from_want = display_status(status_before.as_deref()).to_ascii_lowercase();
        check!(
            var("seen.status_from").as_deref() == Ok(from_want.as_str()),
            "on_status_promoted carried `from` = {from_want} (got {:?})",
            var("seen.status_from")
        );
        check!(
            var("seen.status_uuid").as_deref() == Ok(pid.to_string().as_str()),
            "on_status_promoted carried the paragraph's uuid"
        );
        let ledger_after = promoted_to(&rung1_lower);
        check!(
            ledger_after == ledger_before + 1,
            "one status_change ledger row for the promotion ({ledger_before} → {ledger_after})"
        );

        // Idempotent per (paragraph, status): more words, same rung, no row, no hook.
        clear_status_vars();
        if let Some(doc) = app.opened.as_mut() {
            doc.textarea.insert_str("Still over the line.");
        }
        let _ = app.save_current();
        app.reload_hierarchy();
        check!(
            app.hierarchy.get(pid).and_then(|n| n.status.as_deref()) == Some(rung1),
            "a second save over the target keeps {rung1}"
        );
        check!(var("seen.status_to").is_err(), "on_status_promoted does not re-fire at the same rung");
        check!(promoted_to(&rung1_lower) == ledger_after, "no second ledger row at the same rung");

        // A manual cycle clears the bookkeeping: the next save promotes again.
        let cycled = app.cycle_status_single(pid);
        app.reload_hierarchy();
        let manual = app.hierarchy.get(pid).and_then(|n| n.status.clone());
        check!(
            cycled.is_ok() && app.hierarchy.get(pid).map(|n| n.target_hit_at_status.is_none()) == Some(true),
            "a manual cycle to {manual:?} clears target_hit_at_status ({cycled:?})"
        );
        clear_status_vars();
        let rung3 = next_status(manual.as_deref());
        if let Some(doc) = app.opened.as_mut() {
            doc.textarea.insert_str(" Again.");
        }
        let _ = app.save_current();
        app.reload_hierarchy();
        check!(
            app.hierarchy.get(pid).and_then(|n| n.status.as_deref()) == Some(rung3),
            "after the manual cycle the next save promotes {manual:?} → {rung3} (got {:?})",
            app.hierarchy.get(pid).and_then(|n| n.status.clone())
        );
        check!(
            var("seen.status_to").as_deref() == Ok(rung3.to_ascii_lowercase().as_str()),
            "on_status_promoted fired again from the new rung (got {:?})",
            var("seen.status_to")
        );
        // Clearing the target drops the bookkeeping too.
        let cleared = app.set_paragraph_target_now(pid, None);
        check!(
            cleared.is_ok() && app.hierarchy.get(pid).map(|n| n.target_words.is_none() && n.target_hit_at_status.is_none()) == Some(true),
            "clearing the target also clears target_hit_at_status ({cleared:?})"
        );

        // ---- on_assemble ( uuid slug root_typ files_written -- ) -----------------
        // The probe book was created straight in the store; the editor's
        // `add book` provisions the Typst skeleton (chapter + index/settings/
        // globals) that assembly reads, so do that first.
        if let Some(book_node) = app.hierarchy.get(book_id).cloned() {
            let provisioned = app.store.provision_user_book(&app.cfg, &book_node).map_err(|e| e.to_string());
            check!(provisioned.is_ok(), "the book's Typst skeleton is provisioned ({provisioned:?})");
            app.reload_hierarchy();
        }
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        app.pending_assembly = Some(book_id);
        app.run_pending_assembly(&mut terminal, book_id);
        check!(
            app.status.starts_with("Book assembly: wrote"),
            "assembly reported success ({})",
            app.status
        );
        check!(
            var("seen.assemble_uuid").as_deref() == Ok(book_id.to_string().as_str()),
            "on_assemble saw the book's uuid (got {:?})",
            var("seen.assemble_uuid")
        );
        let slug = app.hierarchy.get(book_id).map(|n| n.slug.clone()).unwrap_or_default();
        check!(
            var("seen.assemble_slug").as_deref() == Ok(slug.as_str()),
            "on_assemble saw the book's slug (got {:?})",
            var("seen.assemble_slug")
        );
        let root = var("seen.assemble_root").unwrap_or_default();
        check!(
            std::path::Path::new(&root).is_file(),
            "on_assemble's root .typ exists on disk ({root})"
        );
        check!(
            var("seen.assemble_files").map(|s| s.parse::<i64>().unwrap_or(0) > 0) == Ok(true),
            "on_assemble reported a positive file count (got {:?})",
            var("seen.assemble_files")
        );

        // ---- hooks run with the editor in scope (3.22) ---------------------------
        // `ink.input` fires its hook on Enter; the lambda calls `ink.editor.insert`,
        // which needs the active App. The TUI used to fire hooks without it.
        open_para(&mut app, pid);
        if let Some(doc) = app.opened.as_mut() {
            doc.textarea.move_cursor(tui_textarea::CursorMove::Bottom);
            doc.textarea.move_cursor(tui_textarea::CursorMove::End);
        }
        let opened = app.scripting_eval("\"Insert what?\" \"hook.probe_insert\" ink.input").map_err(|e| e.to_string());
        check!(opened.is_ok(), "`ink.input` opened its prompt ({opened:?})");
        check!(matches!(app.modal, Modal::BundInput { .. }), "the BundInput modal is up");
        for c in "ZEBRA".chars() {
            let _ = app.handle_key(super::modal_probe::k(KeyCode::Char(c)));
        }
        let _ = app.handle_key(super::modal_probe::k(KeyCode::Enter));
        check!(matches!(app.modal, Modal::None), "Enter closed the prompt");
        let buffer = app.opened.as_ref().map(|d| d.textarea.lines().join("\n")).unwrap_or_default();
        check!(buffer.contains("ZEBRA"), "the hook's `ink.editor.insert` landed the typed text in the buffer");

        // A hook that ignores its arguments leaves nothing behind for the next eval.
        app.fire_hook("hook.probe_leaves_args", vec![
            rust_dynamic::value::Value::from_string("stale"),
            rust_dynamic::value::Value::from_string("path"),
        ]);
        let depth = crate::scripting::with_adam(|b| b.vm.stack.current_stack_len()).unwrap_or(usize::MAX);
        check!(depth == 0, "the workbench is empty after the hooks ran (depth {depth})");

        out.push(String::new());
        out.push("  not driven: hook.on_streak_break (needs a day boundary), hook.on_take (typst + launch cwd)".into());
        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} hook problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
