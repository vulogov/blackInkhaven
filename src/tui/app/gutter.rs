//! 3.27 RS-M — the gutter-mark API.
//!
//! The line-number gutter keeps one marker cell after the digits. Up to 3.26
//! it showed only Typst diagnostics. Now any Output row anchored to the open
//! paragraph marks a line there: research drift and stale citations,
//! retracted sources, anachronisms, continuity, conlang forms, sourcing, and
//! the rest. One mark per line, the most severe first — a Typst error, then a
//! contradiction, then a warning, then an info. The mark is the row kind's
//! glyph ([`crate::pane::output::kind_glyph`]) in the severity's colour.
//!
//! A row lands on the line holding the text it names (its `sentence`,
//! `excerpt`, `quote`, `word`, `form` or `term`, or an explicit 1-based
//! `line`), else on the paragraph's first written line. `editor.gutter_marks`
//! turns the row marks off; Typst diagnostics always show. `Ctrl+V !` opens
//! the row on the cursor line ([`App::open_gutter_mark`]).

use std::collections::BTreeMap;

use ratatui::style::Color;
use unicode_width::UnicodeWidthChar;
use uuid::Uuid;

use super::App;
use crate::pane::output::{kinds, Message, Severity};

/// What one gutter cell shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mark {
    pub glyph: char,
    pub color: Color,
    /// 4 Typst error · 3 contradiction · 2 warning · 1 info.
    pub rank: u8,
    /// The Output row behind the mark (`None` for a Typst diagnostic).
    pub message: Option<Uuid>,
    /// A one-line description for the status bar.
    pub label: String,
    /// Other marks on the same line, hidden under this one.
    pub more: usize,
}

/// Row kinds that are notices, not findings about the text: never marked.
fn is_notice(kind: &str) -> bool {
    matches!(
        kind,
        kinds::BUND_PRINT
            | kinds::BUND_LOG
            | kinds::TRANSLATION_RESULT
            | kinds::TRANSLATION_MEMORY_LISTING
            | kinds::TRANSLATION_CORPUS_PROGRESS
            | kinds::TRANSLATION_EVAL_RESULT
            | kinds::TRANSLATION_EXPORT_RESULT
            | kinds::TRANSLATION_UNCOVERED_WORD_REPORT
            | kinds::LEXICON_PROPOSAL
            | kinds::VARIETY_RENDERING
            | kinds::AI_TASK_COMPLETE
            | kinds::CONLANG_IGT
            | kinds::CONLANG_SPEAKER
            | kinds::HAIKU
            | kinds::SECURITY
    )
}

fn rank(s: Severity) -> u8 {
    match s {
        Severity::Contradiction => 3,
        Severity::Warning => 2,
        Severity::Info => 1,
        Severity::Progress => 0,
    }
}

fn color(rank: u8) -> Color {
    match rank {
        4 | 3 => Color::Red,
        2 => Color::Yellow,
        _ => Color::Cyan,
    }
}

/// The glyph for a row: its kind's, when that fits one cell, else the
/// severity icon.
fn glyph(m: &Message) -> char {
    crate::pane::output::kind_glyph(&m.kind)
        .filter(|g| g.width() == Some(1))
        .unwrap_or_else(|| m.severity.icon())
}

/// The 0-based line a row belongs on. `lower` is `lines` lower-cased once
/// per call of [`marks`], not once per row and field (audit 3.27 P1).
fn locate(lines: &[String], lower: &[String], meta: &serde_json::Value) -> usize {
    let first_written = lines.iter().position(|l| !l.trim().is_empty() && !l.trim_start().starts_with('=')).unwrap_or(0);
    if let Some(n) = meta.get("line").and_then(|v| v.as_u64()) {
        let n = n as usize;
        if n >= 1 && n <= lines.len() {
            return n - 1;
        }
    }
    for field in ["sentence", "excerpt", "quote", "word", "form", "term"] {
        let Some(needle) = meta.get(field).and_then(|v| v.as_str()).map(str::trim) else { continue };
        if needle.chars().count() < 3 {
            continue;
        }
        // A long sentence may wrap over source lines: match its opening.
        let head: String = needle.chars().take(40).collect();
        let head_lc = head.to_lowercase();
        if let Some(i) = lines.iter().zip(lower).position(|(l, lc)| l.contains(head.as_str()) || lc.contains(&head_lc)) {
            return i;
        }
    }
    first_written
}

/// The marks for one open paragraph, by 0-based line. Pure.
pub(crate) fn marks(
    paragraph: Uuid,
    lines: &[String],
    diagnostics: &[crate::typst_check::TypstDiagnostic],
    messages: &[Message],
    rows: bool,
) -> BTreeMap<usize, Mark> {
    let lower: Vec<String> = if rows { lines.iter().map(|l| l.to_lowercase()).collect() } else { Vec::new() };
    let mut out: BTreeMap<usize, Mark> = BTreeMap::new();
    let mut put = |line: usize, m: Mark| match out.get_mut(&line) {
        Some(cur) if cur.rank >= m.rank => cur.more += 1,
        Some(cur) => {
            let more = cur.more + 1;
            *cur = Mark { more, ..m };
        }
        None => {
            out.insert(line, m);
        }
    };
    // A diagnostic past the end of the buffer is stale (lines deleted since
    // the check): no mark (audit 3.27 C27 — `Ctrl+V !` looped on it).
    for d in diagnostics.iter().filter(|d| d.line >= 1 && d.line <= lines.len().max(1)) {
        let line = d.line.saturating_sub(1);
        put(line, Mark { glyph: '●', color: color(4), rank: 4, message: None, label: format!("typst: {}", d.message), more: 0 });
    }
    if rows {
        for m in messages.iter().filter(|m| m.source_paragraph_id == Some(paragraph)) {
            if is_notice(&m.kind) || m.severity == Severity::Progress {
                continue;
            }
            let r = rank(m.severity);
            let text = crate::pane::output::filter::message_text(m);
            let line = locate(lines, &lower, &m.metadata).min(lines.len().saturating_sub(1));
            put(
                line,
                Mark { glyph: glyph(m), color: color(r), rank: r, message: Some(m.id), label: format!("{}: {text}", m.kind), more: 0 },
            );
        }
    }
    out
}

impl App {
    /// The open paragraph's gutter marks, by 0-based line.
    pub(super) fn gutter_marks_for_open(&self) -> BTreeMap<usize, Mark> {
        let Some(d) = self.opened.as_ref() else { return BTreeMap::new() };
        let rows = self.cfg.editor.gutter_marks;
        // Audit 3.27 P1: drawn every frame; recomputed only when the buffer,
        // its diagnostics or the Output set changed (or a minute passed, for
        // rows that expire), never cloning the Output set otherwise.
        let store = if rows { crate::pane::output::active() } else { None };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            d.id.hash(&mut h);
            d.textarea.lines().hash(&mut h);
            for x in &d.typst_diagnostics {
                (x.line, &x.message).hash(&mut h);
            }
            rows.hash(&mut h);
            store.as_ref().map(|s| s.generation()).hash(&mut h);
            (crate::dayclock::now_secs() / 60).hash(&mut h);
            h.finish()
        };
        thread_local! {
            static CACHE: std::cell::RefCell<Option<(u64, BTreeMap<usize, Mark>)>> = const { std::cell::RefCell::new(None) };
        }
        if let Some(hit) = CACHE.with(|c| c.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, m)| m.clone())) {
            return hit;
        }
        let messages = store.and_then(|s| s.active().ok()).unwrap_or_default();
        let out = marks(d.id, d.textarea.lines(), &d.typst_diagnostics, &messages, rows);
        CACHE.with(|c| *c.borrow_mut() = Some((key, out.clone())));
        out
    }

    /// `Ctrl+V !` — open the mark on the cursor line: a row is selected in the
    /// Output pane (Enter there acts on it, the fact card for research rows);
    /// a Typst diagnostic is read out. With no mark on the line the cursor
    /// moves to the next marked line, so pressing again opens it.
    pub(super) fn open_gutter_mark(&mut self) {
        let Some(row) = self.opened.as_ref().map(|d| d.textarea.cursor().0) else {
            self.status = "open a paragraph first".into();
            return;
        };
        let marks = self.gutter_marks_for_open();
        if marks.is_empty() {
            self.status = if self.cfg.editor.gutter_marks {
                "no marks in this paragraph".into()
            } else {
                "no marks in this paragraph (editor.gutter_marks is off — Typst diagnostics only)".into()
            };
            return;
        }
        let Some(mark) = marks.get(&row).cloned() else {
            let next = marks.range(row + 1..).next().or_else(|| marks.iter().next()).map(|(l, _)| *l).unwrap_or(0);
            if let Some(d) = self.opened.as_mut() {
                d.textarea.move_cursor(tui_textarea::CursorMove::Jump(next as u16, 0));
            }
            self.status = format!("no mark on this line — moved to line {} · Ctrl+V ! opens it", next + 1);
            return;
        };
        let more = if mark.more > 0 { format!(" (+{} more on this line)", mark.more) } else { String::new() };
        let Some(id) = mark.message else {
            self.status = format!("{}{more}", mark.label);
            return;
        };
        self.right_pane = super::RightPane::Output;
        self.change_focus(super::Focus::Ai);
        self.right_pane = super::RightPane::Output;
        let msgs = self.filtered_output_messages();
        match msgs.iter().position(|m| m.id == id) {
            Some(i) => {
                self.set_output_cursor(&msgs, i);
                let short: String = mark.label.chars().take(90).collect();
                self.status = format!("{short}{more} · Enter acts on it");
            }
            None => {
                self.status = format!("the Output filter hides this row ({}) — f clears it", self.output_filter.summary());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::output::Lifetime;

    fn row(kind: &str, sev: Severity, para: Uuid, meta: serde_json::Value) -> Message {
        Message::new(kind, sev, Lifetime::UntilActedOn, meta).with_source_paragraph(para)
    }

    #[test]
    fn rows_land_on_their_line_and_the_most_severe_wins() {
        let p = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let lines: Vec<String> =
            ["= Title", "", "The tavern was loud.", "Mara waited by the fire."].iter().map(|s| s.to_string()).collect();
        let msgs = vec![
            row(kinds::SOURCING, Severity::Info, p, serde_json::json!({"text": "uncited", "sentence": "Mara waited by the fire."})),
            row(kinds::SOURCE_RETRACTED, Severity::Contradiction, p, serde_json::json!({"text": "retracted"})),
            row(kinds::CONTINUITY, Severity::Warning, p, serde_json::json!({"text": "fire", "excerpt": "waited by the fire"})),
            row(kinds::CONTINUITY, Severity::Warning, other, serde_json::json!({"text": "elsewhere"})),
            row(kinds::AI_TASK_COMPLETE, Severity::Info, p, serde_json::json!({"text": "done"})),
        ];
        let m = marks(p, &lines, &[], &msgs, true);
        assert_eq!(m.len(), 2);
        // No locator → the first written line (the heading is skipped).
        assert_eq!(m[&2].glyph, '✗');
        assert_eq!(m[&2].rank, 3);
        // Warning beats info on the same line; the info is counted under it.
        assert_eq!(m[&3].glyph, '⧗');
        assert_eq!(m[&3].more, 1);
        // Rows off: nothing but diagnostics.
        assert!(marks(p, &lines, &[], &msgs, false).is_empty());
    }

    #[test]
    fn a_typst_error_outranks_every_row() {
        let p = Uuid::from_u128(1);
        let lines: Vec<String> = ["a", "b #(", "c"].iter().map(|s| s.to_string()).collect();
        let d = crate::typst_check::TypstDiagnostic {
            line: 2,
            col: 3,
            byte_start: 0,
            byte_end: 0,
            message: "unclosed delimiter".into(),
            hints: vec![],
        };
        let msgs = vec![row(kinds::RESEARCH_DRIFT, Severity::Contradiction, p, serde_json::json!({"text": "x", "line": 2}))];
        let m = marks(p, &lines, &[d], &msgs, true);
        assert_eq!(m[&1].glyph, '●');
        assert_eq!(m[&1].message, None);
        assert_eq!(m[&1].more, 1);
    }
}
