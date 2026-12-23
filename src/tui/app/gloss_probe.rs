//! LANG-PROSE probe (3.26, LP-B + LP-C) — the gloss card and the passage
//! interlinear, driven through the real `App` on a temp project with one
//! language (`Kel`: a phonology with stress and an allophony rule, a noun
//! paradigm, two words):
//!
//! * `Ctrl+B ;` on a listed word opens the card with its entry and IPA;
//! * on an inflected form the card names the root, the cell and the gloss;
//!   `p` toggles the paradigm; `Enter` opens the Dictionary entry;
//! * on an unlisted, well-formed word in a Kel paragraph: the phonotactic
//!   verdict; on an English word: no card, the status says so;
//! * on a selection: a `conlang_igt` Output row; `i` inserts a `para:igt`
//!   paragraph right after the glossed one;
//! * the card renders at three sizes;
//! * LP-C — on save, `katanki` (PL+DAT stacked, no cell of the paradigm) is a
//!   `conlang_form` row naming the nearest valid form; `Enter` opens the card
//!   with the verdict; the review pass posts the same; `katan` stays quiet.
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::gloss_probe::gloss_probe
//! ```
#![cfg(test)]

use super::modal_probe::{ctrl, k, open_para, probe_app, render, send, write_body};
use super::pane_probe::run_probe;
use super::*;
use crate::tui::modal::Modal;

const PHONOLOGY: &str = "```hjson\n{\n  phonemes: [\n    { ipa: \"k\", kind: \"consonant\" }, { ipa: \"t\", kind: \"consonant\" },\n    { ipa: \"s\", kind: \"consonant\" }, { ipa: \"n\", kind: \"consonant\" },\n    { ipa: \"a\", kind: \"vowel\" }, { ipa: \"i\", kind: \"vowel\" }, { ipa: \"o\", kind: \"vowel\" }\n  ]\n  classes: { C: [\"k\", \"t\", \"s\", \"n\"], V: [\"a\", \"i\", \"o\"] }\n  stress: \"penultimate\"\n  allophony: [ { rule: \"t > s / _ i\" } ]\n}\n```\n";

const MORPHOLOGY: &str = "```hjson\n{\n  morphemes: [\n    { id: \"pl\", form: \"n\", gloss: \"PL\", position: \"suffix\" }\n    { id: \"dat\", form: \"ki\", gloss: \"DAT\", position: \"suffix\" }\n  ]\n  paradigms: [ { name: \"noun\", cells: [\n    { features: { number: \"pl\" }, morphemes: [\"pl\"] }\n    { features: { case: \"dat\" }, morphemes: [\"dat\"] }\n  ] } ]\n}\n```\n";

pub(super) fn card(a: &App) -> Option<(usize, String, bool)> {
    match &a.modal {
        Modal::GlossCard { entries, index, show_paradigm, .. } => {
            let e = entries.get(*index)?;
            let body = super::gloss_card::gloss_card_lines(&e.card, *show_paradigm)
                .into_iter()
                .map(|(l, t)| format!("{l} {t}"))
                .collect::<Vec<_>>()
                .join("\n");
            Some((entries.len(), body, *show_paradigm))
        }
        _ => None,
    }
}

/// Put the editor cursor on the first occurrence of `word` (no selection).
pub(super) fn cursor_on(a: &mut App, word: &str) {
    let Some(d) = a.opened.as_mut() else { return };
    d.textarea.cancel_selection();
    let lines: Vec<String> = d.textarea.lines().to_vec();
    for (row, line) in lines.iter().enumerate() {
        if let Some(b) = line.find(word) {
            let col = line[..b].chars().count() + 1;
            d.textarea.move_cursor(tui_textarea::CursorMove::Jump(row as u16, col as u16));
            return;
        }
    }
}

/// Select from the start of `from` to the end of `to` on one line.
fn select(a: &mut App, from: &str, to: &str) {
    let Some(d) = a.opened.as_mut() else { return };
    d.textarea.cancel_selection();
    let lines: Vec<String> = d.textarea.lines().to_vec();
    for (row, line) in lines.iter().enumerate() {
        if let (Some(b0), Some(b1)) = (line.find(from), line.find(to)) {
            let c0 = line[..b0].chars().count();
            let c1 = line[..b1].chars().count() + to.chars().count();
            d.textarea.move_cursor(tui_textarea::CursorMove::Jump(row as u16, c0 as u16));
            d.textarea.start_selection();
            d.textarea.move_cursor(tui_textarea::CursorMove::Jump(row as u16, c1 as u16));
            return;
        }
    }
}

pub(super) fn gloss(a: &mut App) {
    let _ = send(a, ctrl('b'));
    let _ = send(a, k(KeyCode::Char(';')));
}

/// Kel, as the LANG-PROSE probes use it: the phonology (stress, `t > s / _ i`),
/// a noun paradigm (PL `-n`, DAT `-ki`), `kata` "stone" (inflects by the
/// paradigm) and `sino` "river". Returns the language book and `kata`'s entry.
pub(super) fn seed_kel(app: &App, root: &std::path::Path) -> (Node, Node) {
    let kel = crate::cli::language::init_language(&app.store, &app.cfg, "Kel").expect("init Kel");
    let h = Hierarchy::load(&app.store).unwrap();
    let chapter = |h: &Hierarchy, title: &str| {
        h.children_of(Some(kel.id)).into_iter().find(|n| n.title.eq_ignore_ascii_case(title)).cloned().expect(title)
    };
    let phon_ch = chapter(&h, "Phonology");
    let mut p = app.store.create_node(&app.cfg, &h, NodeKind::Paragraph, "inventory", Some(&phon_ch), None, InsertPosition::End).unwrap();
    write_body(&app.store, root, &mut p, PHONOLOGY.as_bytes());
    let h = Hierarchy::load(&app.store).unwrap();
    let gram_ch = chapter(&h, "Grammar");
    let mut m = app.store.create_node(&app.cfg, &h, NodeKind::Paragraph, "morphology", Some(&gram_ch), None, InsertPosition::End).unwrap();
    write_body(&app.store, root, &mut m, MORPHOLOGY.as_bytes());
    let (kata, _) = crate::cli::language::add_dictionary_entry_impl(&app.store, &app.cfg, &kel, "kata", "noun", "stone", None, None).expect("kata");
    let mut kata = kata;
    let body = String::from_utf8(app.store.get_content(kata.id).ok().flatten().unwrap_or_default()).unwrap_or_default();
    let body = body.replacen("translation:  ", "paradigm: \"noun\"\n  translation:  ", 1);
    write_body(&app.store, root, &mut kata, body.as_bytes());
    crate::cli::language::add_dictionary_entry_impl(&app.store, &app.cfg, &kel, "sino", "noun", "river", None, None).expect("sino");
    (kel, kata)
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn gloss_probe() {
    run_probe("gloss", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }

        let (tmp, mut app, pid) = probe_app();
        let root = tmp.path().to_path_buf();

        let (kel, kata) = seed_kel(&app, &root);

        // The probe paragraph: Kel words in English prose.
        let h = Hierarchy::load(&app.store).unwrap();
        let mut para = h.get(pid).cloned().unwrap();
        write_body(&app.store, &root, &mut para, b"The ferryman said katan sino tosa and pointed at the water.\n");
        app.reload_hierarchy();
        open_para(&mut app, pid);
        check!(app.opened.as_ref().map(|d| d.id) == Some(pid), "[SEED] probe paragraph open");

        // ── 1. a listed word ──
        cursor_on(&mut app, "sino");
        gloss(&mut app);
        let c = card(&app);
        check!(c.as_ref().is_some_and(|c| c.1.contains("entry sino (noun) — river")), "[WORD] listed word → entry line → {:?} / {}", c.as_ref().map(|c| &c.1), app.status);
        check!(c.as_ref().is_some_and(|c| c.1.contains("ipa /sino/  [ˈsi.no]")), "[WORD] IPA with stress → {:?}", c.as_ref().map(|c| &c.1));
        for (w, hh) in [(120u16, 40u16), (80, 24), (60, 16)] {
            check!(render(&mut app, w, hh).is_ok(), "[WORD] card renders at {w}x{hh}");
        }
        let _ = send(&mut app, k(KeyCode::Esc));
        check!(card(&app).is_none(), "[WORD] Esc closes");

        // ── 2. an inflected form: root, cell, gloss; p; Enter ──
        cursor_on(&mut app, "katan");
        gloss(&mut app);
        let c = card(&app);
        check!(
            c.as_ref().is_some_and(|c| c.1.contains("form of kata (noun) — stone") && c.1.contains("cell PL") && c.1.contains("gloss stone-PL") && c.1.contains("segments kata-n")),
            "[FORM] katan → kata, PL, stone-PL, kata-n → {:?} / {}",
            c.as_ref().map(|c| &c.1),
            app.status
        );
        let _ = send(&mut app, k(KeyCode::Char('p')));
        let c = card(&app);
        check!(c.as_ref().is_some_and(|c| c.2 && c.1.contains("katan") && c.1.contains("◀")), "[FORM] p shows the paradigm, the cell marked → {:?}", c.as_ref().map(|c| &c.1));
        check!(render(&mut app, 80, 24).is_ok(), "[FORM] paradigm view renders");
        let _ = send(&mut app, k(KeyCode::Char('p')));
        check!(card(&app).is_some_and(|c| !c.2), "[FORM] p again goes back");
        let _ = send(&mut app, k(KeyCode::Enter));
        check!(app.opened.as_ref().map(|d| d.id) == Some(kata.id), "[FORM] Enter opens the Dictionary entry → {}", app.status);
        open_para(&mut app, pid);

        // ── 3. unlisted but well-formed, in a Kel context; an English word ──
        cursor_on(&mut app, "tosa");
        gloss(&mut app);
        let c = card(&app);
        check!(c.as_ref().is_some_and(|c| c.1.contains("well-formed")), "[UNLISTED] tosa → phonotactic verdict → {:?} / {}", c.as_ref().map(|c| &c.1), app.status);
        let _ = send(&mut app, k(KeyCode::Esc));
        cursor_on(&mut app, "ferryman");
        gloss(&mut app);
        check!(card(&app).is_none() && app.status.contains("not a word of") && app.status.contains("Kel"), "[ENGLISH] ferryman → no card → {}", app.status);

        // ── 4. a passage → Output → i inserts a para:igt paragraph ──
        select(&mut app, "katan", "tosa");
        gloss(&mut app);
        let rows = crate::pane::output::active()
            .and_then(|s| s.by_kind(crate::pane::output::kinds::CONLANG_IGT).ok())
            .unwrap_or_default();
        let block = rows.first().and_then(|m| m.metadata.get("block").and_then(|v| v.as_str()).map(str::to_string)).unwrap_or_default();
        check!(rows.len() == 1, "[IGT] selection → one conlang_igt row → {} / {}", rows.len(), app.status);
        check!(block.contains("kata-n") && block.contains("stone-PL") && block.contains("river") && block.contains("''"), "[IGT] block aligned with an empty free line → {block:?}");
        check!(matches!(app.right_pane, RightPane::Output), "[IGT] Output pane shown");
        check!(render(&mut app, 120, 40).is_ok(), "[IGT] Output renders the interlinear");
        let _ = send(&mut app, k(KeyCode::Char('i')));
        let h = &app.hierarchy;
        let anchor = h.get(pid).cloned().unwrap();
        let next = h
            .children_of(anchor.parent_id)
            .into_iter()
            .find(|n| n.order == anchor.order + 1)
            .cloned();
        check!(next.as_ref().is_some_and(|n| n.tags.iter().any(|t| t == "para:igt")), "[IGT] i inserts a para:igt paragraph right after → {:?} / {}", next.as_ref().map(|n| (&n.title, &n.tags)), app.status);
        let stored = next.and_then(|n| app.store.get_content(n.id).ok().flatten()).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        check!(stored.contains("// igt: Kel") && stored.contains("```text"), "[IGT] the stored body is the block → {stored:?}");

        // ── 5. LP-C — an impossible inflection on save, Enter → card, review pass ──
        let forms_of = |_: &App| {
            crate::pane::output::active()
                .and_then(|s| s.by_kind(crate::pane::output::kinds::CONLANG_FORM).ok())
                .unwrap_or_default()
        };
        open_para(&mut app, pid);
        if let Some(d) = app.opened.as_mut() {
            d.textarea.cancel_selection();
            d.textarea.move_cursor(tui_textarea::CursorMove::Bottom);
            d.textarea.move_cursor(tui_textarea::CursorMove::End);
            d.textarea.insert_str("Later he said katanki.");
            d.dirty = true;
        }
        let saved = app.save_current();
        check!(saved.is_ok(), "[FORMCHECK] save → {saved:?}");
        let rows = forms_of(&app);
        let text = rows.first().and_then(|m| m.metadata.get("text").and_then(|v| v.as_str()).map(str::to_string)).unwrap_or_default();
        check!(rows.len() == 1 && rows[0].source_paragraph_id == Some(pid), "[FORMCHECK] one conlang_form row, anchored → {} rows", rows.len());
        check!(
            text.contains("`katanki`") && text.contains("not a form of `kata`") && text.contains("PL.DAT") && text.contains("nearest: `kataki` (DAT)"),
            "[FORMCHECK] names the root, the parse and the nearest form → {text:?}"
        );
        check!(!text.contains("katan`"), "[FORMCHECK] the valid katan is not flagged");
        app.change_focus(Focus::Ai);
        app.right_pane = RightPane::Output;
        let msgs = app.filtered_output_messages();
        if let Some(i) = msgs.iter().position(|m| m.kind == crate::pane::output::kinds::CONLANG_FORM) {
            app.set_output_cursor(&msgs, i);
        }
        check!(render(&mut app, 120, 40).is_ok(), "[FORMCHECK] Output renders the row");
        app.output_primary_action();
        let c = card(&app);
        check!(
            c.as_ref().is_some_and(|c| c.1.contains("form of kata") && c.1.contains("verdict not a form of `kata`")),
            "[FORMCHECK] Enter opens the card with the verdict → {:?} / {}",
            c.as_ref().map(|c| &c.1),
            app.status
        );
        check!(render(&mut app, 80, 24).is_ok(), "[FORMCHECK] the verdict card renders");
        let _ = send(&mut app, k(KeyCode::Esc));
        let n = super::run_oracle_check(&app.store, &app.cfg, &app.layout);
        let rows = forms_of(&app);
        check!(n.is_ok() && rows.len() == 1, "[FORMCHECK] the review pass posts the same finding → {n:?}, {} rows", rows.len());

        let kel_book = app.hierarchy.get(kel.id).cloned().unwrap();
        let headless = crate::cli::language::lexicon::scan_manuscript_report(&app.store, &app.hierarchy, &kel_book, "Kel", false);
        let headless = headless.expect("scan-manuscript report");
        let (undef, found) = (headless.undefined, headless.findings);
        check!(
            found.len() == 1 && found[0].1.form.as_ref().is_some_and(|f| f.nearest.as_deref() == Some("kataki")),
            "[FORMCHECK] scan-manuscript reports the same finding headless → {:?}",
            found.iter().map(|(p, f)| (p, &f.word)).collect::<Vec<_>>()
        );
        check!(
            !undef.candidates.iter().any(|c| c.word == "katan" || c.word == "katanki"),
            "[FORMCHECK] neither the valid form nor the flagged one is an undefined candidate → {:?}",
            undef.candidates.iter().map(|c| &c.word).collect::<Vec<_>>()
        );

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "gloss probe found problems: {problems:#?}");
    });
}
