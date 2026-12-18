//! Per-save cost probe (3.23 audit, P1) — a Ctrl+S in the manuscript must not
//! pay for the whole project. Driven through the real `App` on a temp
//! project:
//!
//! * after a manuscript save the word-total pass re-reads exactly one
//!   paragraph file (the one just written), and the lexicon is not rebuilt
//!   (`lexicon_generation` holds);
//! * a save inside the Characters book does rebuild the lexicon, once;
//! * a rename in the manuscript leaves the lexicon alone, a rename in
//!   Characters rebuilds it;
//! * the progress modal still recounts everything when opened.
//!
//! The active store is process-wide, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::save_cost_probe::save_cost_probe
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

/// The paragraph titled `title` under the book titled `book`.
fn para_in_book(a: &App, book: &str, title: &str) -> Option<Uuid> {
    let book_id = a
        .hierarchy
        .iter()
        .find(|n| n.kind == NodeKind::Book && n.title == book)?
        .id;
    a.hierarchy
        .collect_subtree(book_id)
        .into_iter()
        .find(|id| a.hierarchy.get(*id).is_some_and(|n| n.kind == NodeKind::Paragraph && n.title == title))
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn save_cost_probe() {
    run_probe("save-cost", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (_tmp, mut app, pid) = probe_app_with(|_| {});
        let paragraphs = app
            .hierarchy
            .iter()
            .filter(|n| n.kind == NodeKind::Paragraph && n.file.is_some())
            .count();
        check!(paragraphs >= 4, "the fixture has several paragraphs ({paragraphs})");
        // `install_progress` ran the first (full) pass and then the cached one.
        check!(
            app.word_totals.last_reads() == 0 && !app.word_totals.is_empty(),
            "startup primed the word-count cache ({} cached, {} read on the last pass)",
            app.word_totals.len(),
            app.word_totals.last_reads()
        );

        // ---- 1. a manuscript save re-reads one file and keeps the lexicon ---
        let gen0 = app.lexicon_generation;
        open_para(&mut app, pid);
        edit(&mut app, "\n\nA few more words for the probe.\n");
        let saved = app.save_current().map_err(|e| e.to_string());
        check!(saved.is_ok(), "manuscript save succeeded ({saved:?})");
        check!(
            app.word_totals.last_reads() == 1,
            "the save re-read exactly one paragraph file (got {})",
            app.word_totals.last_reads()
        );
        check!(
            app.lexicon_generation == gen0,
            "the lexicon was not rebuilt by a manuscript save (generation {} → {})",
            gen0,
            app.lexicon_generation
        );
        let total_after_save = app.progress_cache.as_ref().map(|s| s.project.total_words).unwrap_or(-1);
        check!(total_after_save > 0, "the progress cache carries a project total ({total_after_save})");

        // ---- 2. a save inside Characters rebuilds the lexicon once ----------
        let mara = para_in_book(&app, "Characters", "Mara").expect("Mara in Characters");
        open_para(&mut app, mara);
        edit(&mut app, "\n\nMara is also called the Harbourmistress.\n");
        let saved = app.save_current().map_err(|e| e.to_string());
        check!(saved.is_ok(), "Characters save succeeded ({saved:?})");
        check!(
            app.lexicon_generation == gen0 + 1,
            "a save in Characters rebuilt the lexicon once (generation {} → {})",
            gen0,
            app.lexicon_generation
        );
        // Characters is a system book: its words are not manuscript words,
        // and its file is not in the word-count cache at all.
        check!(
            app.word_totals.last_reads() == 0,
            "a system-book save read no manuscript files (got {})",
            app.word_totals.last_reads()
        );
        let gen1 = app.lexicon_generation;

        // ---- 3. renames: manuscript no, Characters yes -----------------------
        app.store.rename_node(&app.hierarchy, pid, "Para One, renamed").expect("rename manuscript");
        app.reload_hierarchy();
        check!(
            app.lexicon_generation == gen1,
            "a manuscript rename left the lexicon alone (generation {})",
            app.lexicon_generation
        );
        app.store.rename_node(&app.hierarchy, mara, "Marah").expect("rename character");
        app.reload_hierarchy();
        check!(
            app.lexicon_generation == gen1 + 1,
            "a Characters rename rebuilt the lexicon (generation {} → {})",
            gen1,
            app.lexicon_generation
        );
        check!(
            !app.lexicon.row_hits("Marah walked to the harbour.").is_empty(),
            "the rebuilt lexicon knows the new character name"
        );

        // ---- 4. the progress modal recounts from scratch ----------------------
        app.open_progress_modal();
        check!(
            app.word_totals.last_reads() == app.word_totals.len() && app.word_totals.len() > 0,
            "opening the progress modal re-read every manuscript paragraph ({} of {})",
            app.word_totals.last_reads(),
            app.word_totals.len()
        );
        let total_modal = app.progress_cache.as_ref().map(|s| s.project.total_words).unwrap_or(-1);
        check!(
            total_modal == total_after_save,
            "the full recount agrees with the cached total ({total_modal} vs {total_after_save})"
        );
        app.modal = Modal::None;

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} save-cost problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
