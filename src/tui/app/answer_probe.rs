//! RESRCH-ANSWER probe (3.24, ANSWER-A) — the fact card and the citation
//! glyphs, driven through the real `App` on a temp project:
//!
//! * `Ctrl+V =` with one cited fact opens the card directly; with two it lists
//!   Output rows (the card then opens from a row);
//! * `n` / `p` page through the paragraph's facts; `Esc` closes;
//! * a LOOP-D stale flag shows on the card and `r` clears it by re-citing with
//!   the editor's current fingerprint;
//! * `Enter` jumps to the fact; `u u` uncites (one `u` asks, any other key
//!   cancels); the last uncite closes the card;
//! * the tree glyph is `◆` for a cited paragraph, `◇` for a paragraph with a
//!   checkable claim and no citation, nothing for plain prose.
//!
//! The active store is process-wide, so this runs alone:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::answer_probe::answer_probe
//! ```
#![cfg(test)]

use super::modal_probe::{ctrl, k, open_para, probe_app, render, send, write_body};
use super::pane_probe::run_probe;
use super::*;
use crate::research::manuscript as ms;
use crate::tui::modal::Modal;

fn card(a: &App) -> Option<(usize, usize, Option<String>, bool)> {
    match &a.modal {
        Modal::FactCard { entries, index, confirm_uncite, .. } => {
            Some((entries.len(), *index, entries.get(*index).and_then(|e| e.stale_since.clone()), *confirm_uncite))
        }
        _ => None,
    }
}

fn editor_fp(a: &App) -> u64 {
    a.opened
        .as_ref()
        .map(|d| ms::fingerprint_lines(d.textarea.lines().iter().map(|s| s.as_str())))
        .unwrap_or(0)
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn answer_probe() {
    run_probe("answer", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }

        let (tmp, mut app, pid) = probe_app();
        let root = tmp.path().to_path_buf();

        // ── seed: two facts under facts/harbor, a claim paragraph, a plain one ──
        let mut h = Hierarchy::load(&app.store).unwrap();
        let facts_book = ms::facts_book(&h).expect("Facts system book");
        let chapter = ms::ensure_facts_target(&app.store, &app.cfg, &mut h, "facts/harbor").expect("facts/harbor");
        let h = Hierarchy::load(&app.store).unwrap();
        let f0 = crate::research::insert::insert_paragraph(
            &app.store, &app.cfg, &h, facts_book, Some(chapter), "Harbour freeze",
            "The harbour froze for six weeks in the winter of 1847.",
        ).expect("fact 0");
        let h = Hierarchy::load(&app.store).unwrap();
        let f1 = crate::research::insert::insert_paragraph(
            &app.store, &app.cfg, &h, facts_book, Some(chapter), "Forty ships",
            "Forty ships wintered in the harbour that year.",
        ).expect("fact 1");
        let h = Hierarchy::load(&app.store).unwrap();
        let parent = h.get(pid).and_then(|n| n.parent_id).and_then(|p| h.get(p)).cloned().expect("chapter");
        let mut claim = app
            .store
            .create_node(&app.cfg, &h, NodeKind::Paragraph, "Claim", Some(&parent), None, InsertPosition::End)
            .expect("claim paragraph");
        write_body(&app.store, &root, &mut claim, b"In 1847 the harbour held 40 ships.\n");
        let h = Hierarchy::load(&app.store).unwrap();
        let mut plain = app
            .store
            .create_node(&app.cfg, &h, NodeKind::Paragraph, "Plain", Some(&parent), None, InsertPosition::End)
            .expect("plain paragraph");
        write_body(&app.store, &root, &mut plain, b"The morning was quiet and nobody spoke.\n");
        app.reload_hierarchy();
        open_para(&mut app, pid);
        check!(app.opened.as_ref().map(|d| d.id) == Some(pid), "[SEED] probe paragraph open");
        let fp = editor_fp(&app);
        ms::cite(&app.store, pid, f0, fp, ms::VIA_PICKER).expect("cite f0");
        app.refresh_citation_index();

        // ── 1. one fact: Ctrl+V = opens the card directly ──
        let _ = send(&mut app, ctrl('v'));
        let _ = send(&mut app, k(KeyCode::Char('=')));
        check!(card(&app).map(|c| (c.0, c.1)) == Some((1, 0)), "[CARD] Ctrl+V = with one fact opens the card → {:?} / {}", card(&app), app.status);
        for (w, hh) in [(120u16, 40u16), (80, 24), (60, 16)] {
            check!(render(&mut app, w, hh).is_ok(), "[CARD] renders at {w}x{hh}");
        }
        let _ = send(&mut app, k(KeyCode::Esc));
        check!(card(&app).is_none(), "[CARD] Esc closes");

        // ── 2. two facts: Ctrl+V = lists Output rows; the card opens from a row ──
        ms::cite(&app.store, pid, f1, fp, ms::VIA_PICKER).expect("cite f1");
        app.refresh_citation_index();
        let _ = send(&mut app, ctrl('v'));
        let _ = send(&mut app, k(KeyCode::Char('=')));
        let rows = crate::pane::output::active()
            .and_then(|s| s.by_kind(crate::pane::output::kinds::FACTS_BEHIND).ok())
            .map(|v| v.len())
            .unwrap_or(0);
        check!(card(&app).is_none() && rows == 2, "[ROWS] two facts → no card, 2 facts_behind rows (got card {:?}, rows {rows})", card(&app).is_some());
        app.open_fact_card(pid, Some(f1));
        check!(card(&app).map(|c| (c.0, c.1)) == Some((2, 1)), "[CARD] opened from the row on the second fact → {:?}", card(&app));
        let _ = send(&mut app, k(KeyCode::Char('n')));
        check!(card(&app).map(|c| c.1) == Some(0), "[CARD] n wraps to the first fact");
        let _ = send(&mut app, k(KeyCode::Char('p')));
        check!(card(&app).map(|c| c.1) == Some(1), "[CARD] p goes back to the second");
        let _ = send(&mut app, k(KeyCode::Esc));

        // ── 3. stale flag shows; r re-cites with the editor fingerprint ──
        ms::mark_stale(&app.store, &app.hierarchy, pid, fp ^ 0x5151).expect("flag");
        app.open_fact_card(pid, Some(f1));
        check!(card(&app).and_then(|c| c.2).is_some(), "[STALE] the card shows the stale flag → {:?}", card(&app));
        let _ = send(&mut app, k(KeyCode::Char('r')));
        let after = ms::cited_facts(&app.store, &app.hierarchy, pid).unwrap_or_default();
        let f1_link = after.iter().find(|c| c.fact == f1).cloned();
        check!(
            card(&app).and_then(|c| c.2).is_none()
                && f1_link.as_ref().map(|c| (c.stale_since.is_none(), c.fingerprint)) == Some((true, Some(fp))),
            "[STALE] r clears the flag on the card and in the store, fingerprint = editor buffer → {f1_link:?}"
        );
        check!(after.iter().find(|c| c.fact == f0).map(|c| c.stale_since.is_some()) == Some(true), "[STALE] the other link keeps its flag");
        check!(app.status.contains("re-cited"), "[STALE] status says re-cited → {}", app.status);

        // ── 4. Enter jumps to the fact ──
        let _ = send(&mut app, k(KeyCode::Enter));
        check!(card(&app).is_none() && app.opened.as_ref().map(|d| d.id) == Some(f1), "[JUMP] Enter opens the fact → {:?}", app.opened.as_ref().map(|d| d.title.clone()));
        open_para(&mut app, pid);

        // ── 5. uncite: one u asks, another key cancels, u u removes ──
        app.open_fact_card(pid, Some(f0));
        let _ = send(&mut app, k(KeyCode::Char('u')));
        check!(card(&app).map(|c| c.3) == Some(true) && app.status.contains("press u again"), "[UNCITE] first u asks → {}", app.status);
        let _ = send(&mut app, k(KeyCode::Down));
        check!(card(&app).map(|c| c.3) == Some(false) && ms::cited_count(&app.store, &app.hierarchy, pid) == 2, "[UNCITE] another key cancels, both links kept");
        let _ = send(&mut app, k(KeyCode::Char('u')));
        let _ = send(&mut app, k(KeyCode::Char('u')));
        check!(card(&app).map(|c| c.0) == Some(1) && ms::cited_count(&app.store, &app.hierarchy, pid) == 1, "[UNCITE] u u removes one, card shows the other → {:?}", card(&app));
        check!(app.cited_count_cache == 1, "[UNCITE] the chip count follows → {}", app.cited_count_cache);
        let _ = send(&mut app, k(KeyCode::Char('u')));
        let _ = send(&mut app, k(KeyCode::Char('u')));
        check!(card(&app).is_none() && ms::cited_count(&app.store, &app.hierarchy, pid) == 0, "[UNCITE] the last uncite closes the card → {}", app.status);
        app.open_fact_card(pid, None);
        check!(card(&app).is_none() && app.status.contains("no facts behind"), "[CARD] nothing cited → no card, says so → {}", app.status);

        // ── 6. glyphs ──
        ms::cite(&app.store, pid, f0, editor_fp(&app), ms::VIA_PICKER).expect("cite again");
        app.refresh_citation_index();
        let g = |a: &App, id: Uuid| a.hierarchy.get(id).and_then(|n| a.citation_glyph(n)).map(|(s, _)| s);
        check!(g(&app, pid) == Some("◆"), "[GLYPH] cited paragraph → ◆ (got {:?})", g(&app, pid));
        check!(g(&app, claim.id) == Some("◇"), "[GLYPH] claim without citation → ◇ (got {:?})", g(&app, claim.id));
        check!(g(&app, plain.id).is_none(), "[GLYPH] plain prose → nothing (got {:?})", g(&app, plain.id));
        check!(g(&app, f0).is_none(), "[GLYPH] a Facts-book paragraph gets no glyph");
        check!(app.claim_glyph_cache.borrow().len() >= 2, "[GLYPH] the ◇ pass is memoised → {} entries", app.claim_glyph_cache.borrow().len());
        check!(render(&mut app, 120, 40).is_ok(), "[GLYPH] tree renders with glyphs");
        ms::uncite(&app.store, pid, f0).expect("uncite");
        app.refresh_citation_index();
        check!(g(&app, pid) != Some("◆"), "[GLYPH] uncite drops the ◆");

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "answer probe found problems: {problems:#?}");
    });
}
