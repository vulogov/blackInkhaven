//! 3.28 VL-H — read on from the cursor (Ctrl+B ,) and the in-TUI offer to
//! install the built-in voice. No audio is played: the engines here are
//! disabled or not installed.

use crossterm::event::KeyCode;

use super::modal_probe::{k, open_para, probe_app, probe_app_with, render};
use super::*;

fn title(a: &App, id: Uuid) -> String {
    a.hierarchy.get(id).map(|n| n.title.clone()).unwrap_or_default()
}

#[test]
fn the_text_starts_at_the_cursor_word() {
    let lines: Vec<String> = ["= Title", "", "The harbor froze. Mara left.", "Snow fell."].iter().map(|s| s.to_string()).collect();
    assert_eq!(text_from_cursor(&lines, 2, 21), "Mara left.\nSnow fell.");
    assert_eq!(text_from_cursor(&lines, 2, 18), "Mara left.\nSnow fell.");
    assert_eq!(text_from_cursor(&lines, 2, 6), "harbor froze. Mara left.\nSnow fell.");
    assert_eq!(text_from_cursor(&lines, 3, 0), "Snow fell.");
    // On the heading: the whole paragraph.
    assert_eq!(text_from_cursor(&lines, 0, 3), lines.join("\n"));
    assert_eq!(text_from_cursor(&lines, 9, 0), "");
}

#[test]
fn the_queue_is_the_following_prose_paragraphs_of_the_book() {
    let (_t, a, pid) = probe_app();
    let q: Vec<String> = paragraphs_after(&a.hierarchy, pid).iter().map(|id| title(&a, *id)).collect();
    assert_eq!(&q[..3], ["Para Two", "Para Three", "Verse One"]);
    // Nothing from another book: the flattened order stops at the next book.
    let flat = a.hierarchy.flatten();
    let book_of = |id: Uuid| {
        let n = a.hierarchy.get(id).unwrap();
        a.hierarchy.ancestors(n).into_iter().find(|x| x.kind == crate::store::node::NodeKind::Book).map(|b| b.id)
    };
    let mine = book_of(pid);
    for id in paragraphs_after(&a.hierarchy, pid) {
        assert_eq!(book_of(id), mine);
    }
    assert!(flat.len() > q.len());
}

#[test]
fn esc_stops_a_session_and_the_tree_marks_the_paragraph_being_read() {
    let (_t, mut a, pid) = probe_app();
    open_para(&mut a, pid);
    let next = paragraphs_after(&a.hierarchy, pid);
    a.read_on = Some(ReadOn { current: next[0], queue: next, voice: String::new(), wpm: 180, voice_label: "v".into(), read: 1, say: Default::default() });
    assert_eq!(a.reading_paragraph().map(|id| title(&a, id)).as_deref(), Some("Para Two"));
    let row = a.rows.iter().position(|(id, _)| Some(*id) == a.reading_paragraph()).unwrap();
    let text: String = a.tree_row_lines(row, 60).iter().flat_map(|l| l.spans.iter().map(|s| s.content.to_string())).collect();
    assert!(text.contains('♪'), "{text}");
    render(&mut a, 120, 40).unwrap();
    let _ = a.handle_key(k(KeyCode::Esc));
    assert!(a.read_on.is_none());
    assert_eq!(a.status, "TTS: stopped");
}

#[test]
fn a_missing_voice_is_offered_once_then_the_current_engine_goes_on() {
    let model = tempfile::tempdir().unwrap();
    let dir = model.path().to_string_lossy().into_owned();
    let (_t, mut a, pid) = probe_app_with(move |c| {
        c.editor.tts.enabled = true;
        c.editor.tts.engine = "local".into();
        c.editor.tts.local.model_dir = Some(dir);
    });
    open_para(&mut a, pid);
    a.focus = Focus::Editor;
    a.tts_read_from_cursor();
    assert!(matches!(a.modal, Modal::TtsInstallOffer { after: TtsAfter::ReadOn, .. }));
    render(&mut a, 120, 50).unwrap();
    // Not now: the session goes on with the current engine, which is not
    // ready (forced local, nothing installed), so the explanation shows.
    let _ = a.handle_key(k(KeyCode::Char('n')));
    assert!(a.tts_install_declined);
    assert!(matches!(a.modal, Modal::TtsUnavailable { .. }), "{:?}", std::mem::discriminant(&a.modal));
    assert!(a.read_on.is_none());
    // Asked once a session.
    a.modal = Modal::None;
    a.tts_read_paragraph();
    assert!(!matches!(a.modal, Modal::TtsInstallOffer { .. }));
    // Yes never downloads from a test.
    a.tts_install_declined = false;
    a.modal = Modal::None;
    a.tts_open_save_as_audio_picker();
    assert!(matches!(a.modal, Modal::TtsInstallOffer { after: TtsAfter::Save, .. }));
    let _ = a.handle_key(k(KeyCode::Char('y')));
    assert!(a.tts_install.is_none());
    assert!(a.status.contains("(test)"));
}

#[test]
fn an_explicit_system_engine_is_never_offered_the_download() {
    let model = tempfile::tempdir().unwrap();
    let dir = model.path().to_string_lossy().into_owned();
    let (_t, mut a, pid) = probe_app_with(move |c| {
        c.editor.tts.enabled = true;
        c.editor.tts.engine = "system".into();
        c.editor.tts.local.model_dir = Some(dir);
    });
    open_para(&mut a, pid);
    assert!(!a.tts_offer_install(TtsAfter::Read));
}

/// 3.28 audit P4 — a read-on session hands its prebuilt `say:` rules to
/// every paragraph instead of reading them from the store again.
#[test]
fn read_on_uses_the_say_rules_built_for_the_session() {
    let (_t, a, _pid) = probe_app();
    let say = crate::speech::say::Say::from_pairs([("Mara".to_string(), "Marah".to_string())]);
    assert!(a.aloud_text_with("Mara left.", true, Some(&say)).contains("Marah"));
    // The probe project has no `say:` rules of its own.
    assert!(!a.aloud_text_in("Mara left.", true).contains("Marah"));
}

fn frame_text(app: &mut App, w: u16, h: u16) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.draw(f)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

/// 3.28 — the install offer is drawn whole: the licence and the y / n keys,
/// not clipped to the 8-row confirm box.
#[test]
fn the_install_offer_shows_the_licence_and_its_keys() {
    let (_t, mut a, _pid) = probe_app();
    a.modal = Modal::TtsInstallOffer { after: TtsAfter::Read, download: "423 MB".into() };
    let text = frame_text(&mut a, 120, 45);
    assert!(text.contains("y  accept the licence"), "{text}");
    assert!(text.contains("n  not now"), "{text}");
    assert!(text.contains("RUAccent"), "{text}");
    // A short terminal still draws (clipped), without a panic.
    let _ = frame_text(&mut a, 90, 16);
}
