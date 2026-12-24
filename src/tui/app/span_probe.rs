//! LANG-PROSE probe (3.26, LP-D) — a passage knows its language, driven
//! through the real `App` on a temp project with Kel (the LP-B seed plus a
//! font block):
//!
//! * a `#lang("kel")[…]` span is judged as Kel with no anchoring word around
//!   it: `katanki` alone in English prose is a `conlang_form` row on save, and
//!   neither `lang` nor `kel` is ever a word;
//! * the gloss card inside a span asks Kel only, and an unlisted word there
//!   gets the verdict without a context word;
//! * the badge dims the span's markup; `Ctrl+B '` composes romanized letters
//!   into the Kel script inside the span and turns off outside it; `Ctrl+B "`
//!   shows the span's other form on the editor border;
//! * export: Typst gets `#text(font: …)`, HTML / EPUB get `<span lang="x-kel">`,
//!   the assembled book compiles the span;
//! * who speaks what: Mara's attributed line in Kel counts toward her mix, and
//!   (declaring only Quenya) she is reported once for the chapter.
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture --exact tui::app::span_probe::span_probe
//! ```
#![cfg(test)]

use super::gloss_probe::{card, cursor_on, gloss, seed_kel};
use super::modal_probe::{ctrl, k, open_para, probe_app, render, send, write_body};
use super::pane_probe::run_probe;
use super::*;

const FONT: &str = "```hjson\n{\n  font: {\n    family: \"Kel Script\"\n    glyphs: [\n      { name: \"ka\", codepoint: \"\u{E100}\", phoneme: \"ka\" }\n      { name: \"ta\", codepoint: \"\u{E101}\", phoneme: \"ta\" }\n      { name: \"n\", codepoint: \"\u{E102}\", phoneme: \"n\" }\n      { name: \"ki\", codepoint: \"\u{E103}\", phoneme: \"ki\" }\n    ]\n  }\n}\n```\n";

fn rows(kind: &str) -> Vec<crate::pane::output::Message> {
    crate::pane::output::active().and_then(|s| s.by_kind(kind).ok()).unwrap_or_default()
}

/// Put the cursor just before `word` (no selection).
fn cursor_before(a: &mut App, word: &str) {
    let Some(d) = a.opened.as_mut() else { return };
    d.textarea.cancel_selection();
    let lines: Vec<String> = d.textarea.lines().to_vec();
    for (row, line) in lines.iter().enumerate() {
        if let Some(b) = line.find(word) {
            let col = line[..b].chars().count();
            d.textarea.move_cursor(tui_textarea::CursorMove::Jump(row as u16, col as u16));
            return;
        }
    }
}

fn type_str(a: &mut App, s: &str) {
    for c in s.chars() {
        let _ = send(a, k(KeyCode::Char(c)));
    }
}

#[test]
#[ignore = "probe: process-wide active store; run alone with --ignored --nocapture"]
fn span_probe() {
    run_probe("span", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($cond:expr, $($arg:tt)*) => {{
                let msg = format!($($arg)*);
                if $cond { out.push(format!("  ok   {msg}")); } else { out.push(format!("  !!   {msg}")); problems.push(msg); }
            }};
        }
        use crate::pane::output::kinds;

        let (tmp, mut app, pid) = probe_app();
        let root = tmp.path().to_path_buf();
        let (kel, _kata) = seed_kel(&app, &root);
        // A font block, so Kel has a script.
        let h = Hierarchy::load(&app.store).unwrap();
        let phon_ch = h.children_of(Some(kel.id)).into_iter().find(|n| n.title.eq_ignore_ascii_case("Phonology")).cloned().unwrap();
        let mut f = app.store.create_node(&app.cfg, &h, NodeKind::Paragraph, "font", Some(&phon_ch), None, InsertPosition::End).unwrap();
        write_body(&app.store, &root, &mut f, FONT.as_bytes());

        // English prose with one Kel span and no other Kel word.
        let h = Hierarchy::load(&app.store).unwrap();
        let mut para = h.get(pid).cloned().unwrap();
        write_body(&app.store, &root, &mut para, b"The ferryman said #lang(\"kel\")[katanki tosa] and left.\n");
        app.reload_hierarchy();
        open_para(&mut app, pid);

        // ── 1. on save: the span is Kel, no anchoring word needed ──
        if let Some(d) = app.opened.as_mut() {
            d.dirty = true;
        }
        let saved = app.save_current();
        check!(saved.is_ok(), "[SCAN] save → {saved:?}");
        let form = rows(kinds::CONLANG_FORM);
        let texts: Vec<String> = form.iter().filter_map(|m| m.metadata.get("text").and_then(|v| v.as_str()).map(str::to_string)).collect();
        check!(texts.len() == 1 && texts[0].contains("`katanki` is not a form of `kata`"), "[SCAN] the span's katanki is flagged with no Kel word around it → {texts:?}");
        let oracle: Vec<String> = rows(kinds::ORACLE).iter().filter_map(|m| m.metadata.get("word").and_then(|v| v.as_str()).map(str::to_string)).collect();
        check!(!oracle.iter().any(|w| w == "lang" || w == "kel"), "[SCAN] the markup is never a word → {oracle:?}");
        let plain = crate::audiobook::typst_to_plain("The ferryman said #lang(\"kel\")[katanki tosa] and left.");
        check!(plain == "The ferryman said katanki tosa and left.", "[PLAIN] the span reads as its text → {plain:?}");

        // ── 2. the gloss card inside a span asks Kel only ──
        cursor_on(&mut app, "tosa");
        gloss(&mut app);
        let c = card(&app);
        check!(
            c.as_ref().is_some_and(|c| c.0 == 1 && c.1.contains("well-formed")),
            "[CARD] tosa in the span → one Kel page, judged without a context word → {:?} / {}",
            c.as_ref().map(|c| (c.0, &c.1)),
            app.status
        );
        let _ = send(&mut app, k(KeyCode::Esc));

        // ── 3. the badge, script input, the span view ──
        let src = app.opened.as_ref().map(|d| d.textarea.lines().join("\n")).unwrap_or_default();
        let mut hl = crate::tui::highlight::TypstHighlighter::new().expect("highlighter");
        let lines = super::highlight_for_content(&mut hl, &src, &app.theme, None);
        let dim: String = lines
            .iter()
            .flatten()
            .filter(|r| r.style.add_modifier.contains(ratatui::style::Modifier::ITALIC))
            .map(|r| r.text.as_str())
            .collect();
        check!(dim == "#lang(\"kel\")[]", "[BADGE] the span head and close (only) are dimmed → {dim:?}");
        for (w, hh) in [(120u16, 40u16), (80, 24), (60, 16)] {
            check!(render(&mut app, w, hh).is_ok(), "[BADGE] editor renders at {w}x{hh}");
        }

        // Script input: on inside the span, compose, commit on space.
        cursor_before(&mut app, "tosa");
        let _ = send(&mut app, ctrl('b'));
        let _ = send(&mut app, k(KeyCode::Char('\'')));
        check!(app.script_input.is_some(), "[SCRIPT] Ctrl+B ' inside the span turns script input on → {}", app.status);
        type_str(&mut app, "kan");
        check!(app.script_input.as_ref().is_some_and(|s| s.pending == "kan"), "[SCRIPT] letters compose (pending) → {}", app.status);
        check!(app.script_view_line().is_some_and(|l| l.contains("kan")), "[SCRIPT] the border shows the pending letters");
        let _ = send(&mut app, k(KeyCode::Char(' ')));
        let buf = app.opened.as_ref().map(|d| d.textarea.lines().join("\n")).unwrap_or_default();
        check!(buf.contains("\u{E100}\u{E102} tosa"), "[SCRIPT] space commits ka+n as the script → {buf:?}");
        let _ = send(&mut app, ctrl('b'));
        let _ = send(&mut app, k(KeyCode::Char('\'')));
        check!(app.script_input.is_none(), "[SCRIPT] the chord again turns it off → {}", app.status);
        cursor_on(&mut app, "ferryman");
        let _ = send(&mut app, ctrl('b'));
        let _ = send(&mut app, k(KeyCode::Char('\'')));
        check!(app.script_input.is_none() && app.status.contains("#lang"), "[SCRIPT] outside a span it refuses → {}", app.status);

        // The span view: the script part reads back romanized.
        cursor_on(&mut app, "tosa");
        let _ = send(&mut app, ctrl('b'));
        let _ = send(&mut app, k(KeyCode::Char('"')));
        let line = app.script_view_line().unwrap_or_default();
        check!(app.script_view && line.contains("⟦Kel⟧") && line.contains("kan tosa"), "[VIEW] Ctrl+B \" shows the span romanized → {line:?}");
        check!(render(&mut app, 100, 30).is_ok(), "[VIEW] the border read-out renders");
        let _ = send(&mut app, ctrl('b'));
        let _ = send(&mut app, k(KeyCode::Char('"')));
        check!(!app.script_view, "[VIEW] the chord again turns it off");
        if let Some(d) = app.opened.as_mut() {
            d.dirty = true;
        }
        let _ = app.save_current();

        // ── 4. export ──
        let table = crate::conlang::span::LangTable::load(&app.store, &app.hierarchy);
        let body = "Said #lang(\"kel\")[katan].";
        let typ = crate::conlang::span::expand_for_typst(body, &table);
        check!(typ.contains("#text(font: (\"Kel Script\",), fallback: true, hyphenate: false)[katan]"), "[EXPORT] Typst carries the script font → {typ}");
        let mut hs = crate::conlang::span::HtmlSpans::default();
        let stashed = hs.stash(body, &table);
        let x = hs.restore(&crate::epub::typst_to_xhtml_pending(&stashed), true);
        check!(x.contains("<span lang=\"x-kel\" xml:lang=\"x-kel\" class=\"conlang\" data-language=\"Kel\">katan</span>"), "[EXPORT] EPUB gets lang / xml:lang → {x}");
        let md = crate::export::markdown::typst_to_markdown("#lang(\"kel\")[katan] opens the line.\n");
        check!(md.trim() == "#lang(\"kel\")[katan] opens the line.", "[EXPORT] Markdown keeps the markup → {md:?}");
        let book = app.hierarchy.iter().find(|n| n.kind == NodeKind::Book && n.title == "Probe Book").cloned().unwrap();
        app.store.provision_user_book(&app.cfg, &book).expect("typst skeleton");
        // The probe paragraph is a timeline event (never assembled); the span
        // goes in a manuscript paragraph of its own.
        let h = Hierarchy::load(&app.store).unwrap();
        let ch1 = h.get(pid).and_then(|n| n.parent_id).and_then(|p| h.get(p)).cloned().unwrap();
        let mut sp = app.store.create_node(&app.cfg, &h, NodeKind::Paragraph, "Span", Some(&ch1), None, InsertPosition::End).unwrap();
        write_body(&app.store, &root, &mut sp, b"= Span\n\nShe wrote #lang(\"kel\")[katanki] on the wall.\n");
        app.reload_hierarchy();
        let rep = crate::assemble::assemble_book(&app.store, &app.layout, &app.cfg, &book, &mut |_: usize, _: usize, _: &std::path::Path| {});
        let mut assembled = String::new();
        let mut stack = vec![app.store.resolve_artefacts_dir(&app.cfg).join(&book.slug)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(t) = std::fs::read_to_string(&p)
                    && t.contains("katanki")
                {
                    assembled = t;
                }
            }
        }
        check!(rep.is_ok() && assembled.contains("#text(font: (\"Kel Script\",)") && !assembled.contains("#lang("), "[EXPORT] the assembled paragraph compiles the span → {:?} / {assembled:?}", rep.as_ref().err());

        // ── 5. who speaks what ──
        let h = Hierarchy::load(&app.store).unwrap();
        let chars = h.iter().find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_CHARACTERS)).cloned().expect("Characters book");
        app.store.create_node(&app.cfg, &h, NodeKind::Paragraph, "Mara", Some(&chars), None, InsertPosition::End).unwrap();
        let mut para = h.get(pid).cloned().unwrap();
        write_body(&app.store, &root, &mut para, b"\"Go to the #lang(\"kel\")[sino katan],\" Mara said quietly.\n");
        let mut links = crate::conlang::links::ConlangLinks::default();
        links.set_character_proficiency("Mara", "Quenya", crate::conlang::links::Level::Native);
        links.save(app.store.project_root()).unwrap();
        app.reload_hierarchy();
        let mix = crate::conlang::speech::collect(&app.store, &app.hierarchy, Some((&app.layout, &app.cfg)));
        let heard = mix.of_language("Kel");
        check!(heard.len() == 1 && heard[0].character == "Mara" && heard[0].words == 2, "[SPEAKERS] Mara's line counts 2 Kel words → {:?}", mix.utterances);
        let n = super::run_oracle_check(&app.store, &app.cfg, &app.layout);
        let sp = rows(kinds::CONLANG_SPEAKER);
        let t = sp.first().and_then(|m| m.metadata.get("text").and_then(|v| v.as_str()).map(str::to_string)).unwrap_or_default();
        check!(n.is_ok() && sp.len() == 1 && t.contains("Mara speaks Kel in chapter 1") && t.contains("declares no Kel"), "[SPEAKERS] reported once for the chapter → {t:?}");
        let hub = crate::tui::conlang_hub::build_rows(&app.store, &app.hierarchy, &root);
        let hub_text: Vec<&str> = hub.iter().map(|r| r.text.as_str()).collect();
        check!(hub_text.iter().any(|t| t.contains("In dialogue") && t.contains("Mara 2w/1ch")) && hub_text.iter().any(|t| t.contains("⚠ Mara speaks Kel")), "[SPEAKERS] the ConLang hub shows the mix → {hub_text:?}");

        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "span probe found problems: {problems:#?}");
    });
}
