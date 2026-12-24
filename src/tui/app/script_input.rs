//! 3.26 LANG-PROSE (LP-D) — typing a constructed script inside a language
//! span, and seeing a span in its other form.
//!
//! * `Ctrl+B '` with the cursor inside `#lang("kel")[…]` turns script input
//!   on for Kel. Letters that belong to the font's glyph keys compose on the
//!   status line; a space, punctuation, `Enter` or a cursor move commits them
//!   through `writing::input::to_script` (longest key first, so `th` beats
//!   `t`). `Backspace` edits the pending letters. Leaving the span, or the
//!   chord again, turns it off (committing what is pending).
//! * `Ctrl+B "` toggles the span view: while the cursor is inside a span, the
//!   editor's bottom border shows it in the other form — a span written in
//!   script romanized, a romanized span in script. The text is never changed.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::App;
use crate::conlang::types::font::FontConfig;

/// Live script input for one language.
pub(super) struct ScriptInput {
    /// The language book's title.
    pub language: String,
    pub font: FontConfig,
    /// Romanized letters typed but not yet committed.
    pub pending: String,
    /// Every character that occurs in some glyph key.
    key_chars: HashSet<char>,
}

impl ScriptInput {
    fn new(language: String, font: FontConfig) -> Self {
        let key_chars = font.glyphs.iter().filter_map(|g| g.phoneme.as_deref()).flat_map(str::chars).collect();
        Self { language, font, pending: String::new(), key_chars }
    }
}

/// `text` romanized: every glyph codepoint replaced by the key it stands for.
pub(super) fn romanize(font: &FontConfig, text: &str) -> (String, usize) {
    let mut n = 0;
    let out = text
        .chars()
        .map(|c| match font.glyphs.iter().find(|g| g.codepoint == Some(c)).and_then(|g| g.phoneme.clone()) {
            Some(k) => {
                n += 1;
                k
            }
            None => c.to_string(),
        })
        .collect();
    (out, n)
}

/// A span shown in its other form: romanized when it holds script, in script
/// otherwise. `None` when the language has no glyphs to map.
pub(super) fn other_form(font: &FontConfig, text: &str) -> Option<String> {
    let (roman, n) = romanize(font, text);
    if n > 0 {
        return Some(roman);
    }
    let s = crate::conlang::writing::input::to_script(font, text);
    (s.mapped > 0).then_some(s.script)
}

impl App {
    /// The span under the cursor and the language book it names.
    fn cursor_span_language(&self) -> Result<(crate::conlang::span::LangSpan, crate::store::node::Node), String> {
        let doc = self.opened.as_ref().ok_or("open a paragraph first")?;
        let buffer = doc.textarea.lines().join("\n");
        let at = super::gloss_card::cursor_byte(doc);
        let span = crate::conlang::span::span_at(&buffer, at)
            // 3.26 (audit C22) — on the head or just past `]` is not inside:
            // committed glyphs would land outside the span.
            .filter(|s| s.inner_start <= at && at <= s.inner_end)
            .ok_or("put the cursor inside a #lang(\"…\")[…] span")?;
        let book = self
            .span_language(&span.key)
            .ok_or_else(|| format!("`#lang(\"{}\")` names no project language", span.key))?;
        Ok((span, book))
    }

    fn span_font(&self, book: &crate::store::node::Node) -> Result<FontConfig, String> {
        let cached = self.span_font_cache.borrow().get(&book.id).cloned();
        let font = match cached {
            Some(f) => f,
            None => {
                let f = crate::cli::language::load_font_config(&self.store, &self.hierarchy, book)
                    .ok()
                    .flatten()
                    .filter(|f| f.glyphs.iter().any(|g| g.codepoint.is_some() && g.phoneme.is_some()));
                self.span_font_cache.borrow_mut().insert(book.id, f.clone());
                f
            }
        };
        font.ok_or_else(|| format!("{} has no font block with glyphs bound to phonemes", book.title))
    }

    /// `Ctrl+B '` — script input on (inside a span) or off.
    pub(super) fn toggle_script_input(&mut self) {
        if self.script_input.is_some() {
            self.commit_script_pending();
            let lang = self.script_input.take().map(|s| s.language).unwrap_or_default();
            self.status = format!("script input off ({lang})");
            return;
        }
        let result = self.cursor_span_language().and_then(|(_, book)| Ok((self.span_font(&book)?, book)));
        match result {
            Ok((font, book)) => {
                self.status = format!(
                    "⟦{}⟧ script input on — type romanized; space / punctuation commits; Ctrl+B ' turns it off",
                    book.title
                );
                self.script_input = Some(ScriptInput::new(book.title.clone(), font));
            }
            Err(e) => self.status = format!("script input: {e}"),
        }
    }

    /// Insert the pending letters as script.
    pub(super) fn commit_script_pending(&mut self) {
        let Some(si) = self.script_input.as_mut() else { return };
        if si.pending.is_empty() {
            return;
        }
        let out = crate::conlang::writing::input::to_script(&si.font, &si.pending);
        si.pending.clear();
        if let Some(doc) = self.opened.as_mut() {
            doc.textarea.insert_str(&out.script);
            doc.dirty = true;
        }
    }

    /// The editor key hook: `true` when the key was consumed by composing.
    pub(super) fn script_input_key(&mut self, key: &KeyEvent) -> bool {
        if self.script_input.is_none() {
            return false;
        }
        // Still inside a span of the same language?
        let inside = self
            .cursor_span_language()
            .ok()
            .is_some_and(|(_, b)| self.script_input.as_ref().is_some_and(|s| s.language == b.title));
        if !inside {
            self.commit_script_pending();
            let lang = self.script_input.take().map(|s| s.language).unwrap_or_default();
            self.status = format!("script input off — the cursor left the {lang} span");
            return false;
        }
        let plain = !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER);
        let si = self.script_input.as_mut().expect("checked above");
        match key.code {
            KeyCode::Char(c) if plain && si.key_chars.contains(&c) => {
                si.pending.push(c);
                self.status = format!("⟦{}⟧ {}▏", si.language, si.pending);
                true
            }
            KeyCode::Backspace if plain && !si.pending.is_empty() => {
                si.pending.pop();
                self.status = format!("⟦{}⟧ {}▏", si.language, si.pending);
                true
            }
            KeyCode::Esc if !si.pending.is_empty() => {
                si.pending.clear();
                self.status = format!("⟦{}⟧ pending letters dropped", si.language);
                true
            }
            _ => {
                // Anything else commits first, then does what it does.
                self.commit_script_pending();
                false
            }
        }
    }

    /// `Ctrl+B "` — the span view on or off.
    pub(super) fn toggle_script_view(&mut self) {
        self.script_view = !self.script_view;
        self.status = if self.script_view {
            match self.cursor_span_language() {
                Ok((_, book)) => format!("span view on — {} spans show their other form on the editor border", book.title),
                Err(_) => "span view on — move into a #lang span to see it".into(),
            }
        } else {
            "span view off".into()
        };
    }

    /// The bottom-border line of the span view, when it is on and the cursor
    /// is inside a span whose language has glyphs.
    pub(super) fn script_view_line(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(si) = &self.script_input {
            parts.push(format!("⟦{} script⟧{}", si.language, if si.pending.is_empty() { String::new() } else { format!(" {}▏", si.pending) }));
        }
        if self.script_view
            && let Ok((span, book)) = self.cursor_span_language()
        {
            let doc = self.opened.as_ref()?;
            let buffer = doc.textarea.lines().join("\n");
            let inner = crate::conlang::span::unwrap(span.inner(&buffer));
            if let Some(shown) = self.span_font(&book).ok().and_then(|f| other_form(&f, &inner)) {
                parts.push(format!("⟦{}⟧ {}", book.title, shown.replace('\n', " ")));
            }
        }
        (!parts.is_empty()).then(|| format!(" {} ", parts.join(" · ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conlang::types::font::FontGlyph;

    fn font() -> FontConfig {
        let g = |ph: &str, cp: char| FontGlyph { name: ph.into(), codepoint: Some(cp), phoneme: Some(ph.into()) };
        FontConfig { glyphs: vec![g("ka", '\u{E100}'), g("t", '\u{E101}'), g("th", '\u{E102}'), g("a", '\u{E103}')], ..Default::default() }
    }

    #[test]
    fn other_form_goes_both_ways() {
        let f = font();
        assert_eq!(other_form(&f, "katha").as_deref(), Some("\u{E100}\u{E102}\u{E103}"));
        assert_eq!(other_form(&f, "\u{E100}\u{E102}\u{E103}").as_deref(), Some("katha"));
        assert_eq!(other_form(&f, "xyz"), None);
    }
}
