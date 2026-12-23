//! 3.26 LANG-PROSE (LP-B) — the word under the cursor explains itself.
//!
//! `Ctrl+B ;` in the editor:
//!
//! * on a word — resolve it against every language book and open
//!   `Modal::GlossCard` (one page per language that knows the word): the
//!   entry, the paradigm cell and Leipzig gloss of an inflected form, the
//!   pronunciation with stress and the LP-A variants, the romanization and
//!   script form, or, for an unlisted word, the phonotactic verdict.
//!   `Enter` opens the entry in the Language book, `p` toggles the full
//!   paradigm, `n`/`p`… page languages, `Esc` closes;
//! * on a selection of several words — build the interlinear in the language
//!   that recognises most of it and post it to the Output pane as a
//!   `conlang_igt` row; `Enter` or `i` on the row inserts it under the
//!   paragraph as a `para:igt` paragraph.
//!
//! The lookups are `conlang::hover`; this file is the plumbing.

use crossterm::event::{KeyCode, KeyEvent};
use uuid::Uuid;

use super::super::modal::{GlossCardEntry, Modal};
use super::App;
use super::{Focus, RightPane};
use crate::conlang::hover::{self, Lang, WordCard};
use crate::store::node::{Node, NodeKind};

/// The `para:igt` tag a gloss insert stamps.
pub(super) const IGT_TAG: &str = "para:igt";

impl App {
    /// Every language book under the Language system book, in tree order.
    fn language_books(&self) -> Vec<Node> {
        let Some(root) = self
            .hierarchy
            .iter()
            .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_LANGUAGES))
        else {
            return Vec::new();
        };
        self.hierarchy
            .children_of(Some(root.id))
            .into_iter()
            .filter(|n| n.kind == NodeKind::Book)
            .cloned()
            .collect()
    }

    /// `Ctrl+B ;` — the card for the word under the cursor, or the passage
    /// gloss for a selection of more than one word.
    pub(super) fn conlang_gloss(&mut self) {
        use unicode_segmentation::UnicodeSegmentation;
        let Some(doc) = self.opened.as_ref() else {
            self.status = "gloss: open a paragraph first".into();
            return;
        };
        let paragraph = doc.id;
        let buffer = doc.textarea.lines().join("\n");
        // LP-D — a `#lang("…")[…]` span names its language: no guessing.
        let at = cursor_byte(doc);
        let selection = if doc.textarea.selection_range().is_some() { self.editor_selection_text() } else { None };
        let span_key = crate::conlang::span::span_at(&buffer, at).map(|s| s.key).or_else(|| {
            let sel = selection.as_deref()?;
            let keys: std::collections::BTreeSet<String> =
                crate::conlang::span::find_spans(sel).into_iter().map(|s| s.key.to_lowercase()).collect();
            (keys.len() == 1).then(|| keys.into_iter().next()).flatten()
        });
        let forced = match span_key {
            Some(key) => match self.span_language(&key) {
                Some(book) => Some(book),
                None => {
                    self.status = format!("gloss: `#lang(\"{key}\")` names no project language");
                    return;
                }
            },
            None => None,
        };
        if let Some(sel) = selection.map(|s| crate::conlang::span::unwrap(&s)).filter(|s| s.unicode_words().nth(1).is_some()) {
            self.gloss_passage(paragraph, &sel, forced);
            return;
        }
        let Some(doc) = self.opened.as_ref() else { return };
        let word = super::current_word_or_selection(doc);
        let word = word.unicode_words().next().unwrap_or("").to_string();
        if word.is_empty() {
            self.status = "gloss: put the cursor on a word (or select a passage)".into();
            return;
        }
        let plain = crate::audiobook::typst_to_plain(&buffer);
        self.open_gloss_card_in(&word, &plain, forced);
    }

    /// LP-D — the language book a span key names: its title or its
    /// `iso_code`, any case.
    pub(super) fn span_language(&self, key: &str) -> Option<Node> {
        let books = self.language_books();
        let k = crate::conlang::span::split_key(key).0;
        if let Some(b) = books.iter().find(|b| b.title.eq_ignore_ascii_case(k)) {
            return Some(b.clone());
        }
        books.into_iter().find(|b| {
            crate::conlang::model::cached(&self.store, &self.hierarchy, b)
                .ok()
                .and_then(|(m, _)| m.overview.as_ref().map(|o| o.iso_code.trim().eq_ignore_ascii_case(k) && !o.iso_code.trim().is_empty()))
                .unwrap_or(false)
        })
    }

    /// Open the card for `word`; `context_text` is the surrounding paragraph
    /// (plain text), whose other words decide whether an unlisted word is
    /// judged as a word of the language.
    pub(super) fn open_gloss_card(&mut self, word: &str, context_text: &str) {
        self.open_gloss_card_in(word, context_text, None);
    }

    /// [`Self::open_gloss_card`], or — `forced` (LP-D, the word sits in a
    /// `#lang` span) — only that language, with the word judged as its word.
    fn open_gloss_card_in(&mut self, word: &str, context_text: &str, forced: Option<Node>) {
        use unicode_segmentation::UnicodeSegmentation;
        let word = word.to_string();
        let in_span = forced.is_some();
        let langs = match forced {
            Some(b) => vec![b],
            None => self.language_books(),
        };
        if langs.is_empty() {
            self.status = "gloss: this project has no language books — `inkhaven language init <Name>`".into();
            return;
        }
        let para_words: Vec<&str> = context_text.unicode_words().collect();
        let mut entries = Vec::new();
        for book in &langs {
            let Ok((m, _)) = crate::conlang::model::cached(&self.store, &self.hierarchy, book) else { continue };
            let font = crate::cli::language::load_font_config(&self.store, &self.hierarchy, book).ok().flatten();
            let lang = Lang {
                phon: m.phon(),
                morph: m.morph(),
                entries: &m.entries,
                analyzer: m.analyzer(),
                forms: m.forms(),
                font: font.as_ref(),
                varieties: &m.varieties.varieties,
            };
            // A conlang context: some other word of the paragraph is a word
            // of this language (the on-save scan's guard).
            let context = in_span || para_words.iter().any(|w| !w.eq_ignore_ascii_case(&word) && lang.knows(w));
            if let Some(card) = hover::explain(&lang, &word, context) {
                let entry_node = card.root().and_then(|root| {
                    crate::cli::language::find_dictionary_entry(&self.store, &self.hierarchy, book, root)
                        .ok()
                        .flatten()
                        .map(|(_, n)| n.id)
                });
                entries.push(GlossCardEntry { language: book.title.clone(), entry_node, card });
            }
        }
        if entries.is_empty() {
            let names: Vec<&str> = langs.iter().map(|b| b.title.as_str()).collect();
            self.status = format!("`{word}` is not a word of {}", names.join(", "));
            return;
        }
        // Known readings before bare phonotactic verdicts.
        entries.sort_by_key(|e| !e.card.is_known());
        let n = entries.len();
        let first = entries[0].language.clone();
        self.modal = Modal::GlossCard { entries, index: 0, scroll: 0, show_paradigm: false };
        self.status = gloss_card_hint(&first, 0, n);
    }

    /// The passage half of `Ctrl+B ;`: the interlinear in the language that
    /// recognises most of the selection, posted to the Output pane.
    fn gloss_passage(&mut self, paragraph: Uuid, text: &str, forced: Option<Node>) {
        use crate::pane::output::{kinds, Lifetime, Message, Severity};
        let mut best: Option<(String, crate::conlang::igt::Igt)> = None;
        let mut others: Vec<String> = Vec::new();
        let books = match forced {
            Some(b) => vec![b],
            None => self.language_books(),
        };
        for book in books {
            let Ok((m, _)) = crate::conlang::model::cached(&self.store, &self.hierarchy, &book) else { continue };
            let lang = Lang {
                phon: m.phon(),
                morph: m.morph(),
                entries: &m.entries,
                analyzer: m.analyzer(),
                forms: m.forms(),
                font: None,
                varieties: &m.varieties.varieties,
            };
            let igt = hover::gloss_passage(&lang, text);
            if igt.recognised == 0 {
                continue;
            }
            match &best {
                Some((_, b)) if b.recognised >= igt.recognised => others.push(book.title.clone()),
                _ => {
                    if let Some((prev, _)) = best.take() {
                        others.push(prev);
                    }
                    best = Some((book.title.clone(), igt));
                }
            }
        }
        let Some((language, igt)) = best else {
            self.status = "gloss: no word of the selection is in a project language".into();
            return;
        };
        let rendered = igt.render();
        let block = hover::igt_block(&language, &igt);
        let total = igt.words.len();
        let text = format!(
            "[{language}] interlinear · {} of {total} word{} glossed — Enter / i inserts it under the paragraph",
            igt.recognised,
            if total == 1 { "" } else { "s" }
        );
        let msg = Message::new(
            kinds::CONLANG_IGT,
            Severity::Info,
            Lifetime::UntilActedOn,
            serde_json::json!({
                "text": text,
                "language": language,
                "igt_lines": rendered.lines().collect::<Vec<_>>(),
                "block": block,
                "paragraph": paragraph.to_string(),
            }),
        )
        .with_source_paragraph(paragraph)
        .with_source_language(language.clone());
        crate::pane::output::emit(&msg);
        self.output_selected = 0;
        self.output_selected_id = None;
        self.change_focus(Focus::Ai);
        self.right_pane = RightPane::Output;
        let also = if others.is_empty() { String::new() } else { format!(" · also partly {}", others.join(", ")) };
        self.status = format!("interlinear in {language} → Output · Enter or i inserts it{also}");
    }

    /// `Enter` / `i` on a `conlang_igt` Output row: insert the block as a
    /// `para:igt` paragraph right after the glossed one. `false` when the
    /// selected row is not an interlinear.
    pub(super) fn insert_output_igt(&mut self) -> bool {
        let msgs = self.filtered_output_messages();
        let Some(m) = msgs.get(self.output_selection_index(&msgs)).cloned() else { return false };
        if m.kind != crate::pane::output::kinds::CONLANG_IGT {
            return false;
        }
        let block = m.metadata.get("block").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let language = m.metadata.get("language").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let anchor = m
            .metadata
            .get("paragraph")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .or(m.source_paragraph_id);
        let Some(anchor) = anchor.and_then(|id| self.hierarchy.get(id)).cloned() else {
            self.status = "insert interlinear: the glossed paragraph no longer exists".into();
            return true;
        };
        let parent = anchor.parent_id.and_then(|p| self.hierarchy.get(p)).cloned();
        let title = format!("Interlinear ({language})");
        let created = self.store.create_paragraph_with_body(
            &self.cfg,
            &self.hierarchy,
            &title,
            parent.as_ref(),
            crate::store::InsertPosition::After(anchor.id),
            block.as_bytes(),
            None,
        );
        match created {
            Ok(node) => {
                self.reload_hierarchy();
                if self.add_tags_to_node(node.id, &[IGT_TAG.to_string()]) {
                    self.reload_hierarchy();
                }
                if let Some(s) = crate::pane::output::active() {
                    let _ = s.dismiss(m.id);
                }
                if let Some(i) = self.rows.iter().position(|(id, _)| *id == node.id) {
                    self.tree_cursor = i;
                }
                self.status = format!("inserted the {language} interlinear under `{}`", anchor.title);
            }
            Err(e) => self.status = format!("insert interlinear: {e}"),
        }
        true
    }

    /// LP-C — `Enter` on a `conlang_form` row: the card for the flagged word,
    /// judged against the paragraph it was found in.
    pub(super) fn open_output_form_card(&mut self, m: &crate::pane::output::Message) {
        let word = m.metadata.get("word").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if word.is_empty() {
            return;
        }
        let context = m
            .source_paragraph_id
            .and_then(|id| self.store.get_content(id).ok().flatten())
            .and_then(|b| String::from_utf8(b).ok())
            .map(|b| crate::audiobook::typst_to_plain(&b))
            .unwrap_or_default();
        self.open_gloss_card(&word, &context);
    }

    pub(super) fn gloss_card_handle_key(&mut self, key: KeyEvent) {
        let (n, index, show_paradigm) = match &self.modal {
            Modal::GlossCard { entries, index, show_paradigm, .. } => (entries.len(), *index, *show_paradigm),
            _ => return,
        };
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::None;
                self.status = "gloss card closed".into();
            }
            KeyCode::Up => self.gloss_card_scroll(|s| s.saturating_sub(1)),
            KeyCode::Down => self.gloss_card_scroll(|s| s + 1),
            KeyCode::PageUp => self.gloss_card_scroll(|s| s.saturating_sub(8)),
            KeyCode::PageDown => self.gloss_card_scroll(|s| s + 8),
            KeyCode::Home => self.gloss_card_scroll(|_| 0),
            KeyCode::Char('n') | KeyCode::Right | KeyCode::Tab if n > 1 => self.gloss_card_select((index + 1) % n),
            KeyCode::Left | KeyCode::BackTab if n > 1 => self.gloss_card_select((index + n - 1) % n),
            KeyCode::Char('p') => {
                let has = match &self.modal {
                    Modal::GlossCard { entries, .. } => entries.get(index).is_some_and(|e| !e.card.paradigm.is_empty()),
                    _ => false,
                };
                if !has {
                    self.status = "no paradigm — the entry names no paradigm template".into();
                    return;
                }
                if let Modal::GlossCard { show_paradigm: sp, scroll, .. } = &mut self.modal {
                    *sp = !show_paradigm;
                    *scroll = 0;
                }
                self.status = if show_paradigm { "gloss card · entry".into() } else { "gloss card · full paradigm · p back".into() };
            }
            KeyCode::Enter => {
                let target = match &self.modal {
                    Modal::GlossCard { entries, .. } => entries.get(index).map(|e| (e.entry_node, e.language.clone(), e.card.root().map(str::to_string))),
                    _ => None,
                };
                let Some((node, language, root)) = target else { return };
                let Some(node) = node else {
                    self.status = format!("`{}` has no entry in {language}'s Dictionary", root.unwrap_or_default());
                    return;
                };
                self.modal = Modal::None;
                match self.open_paragraph_by_uuid(node) {
                    Ok(()) => self.status = format!("opened {language} · {}", root.unwrap_or_default()),
                    Err(e) => self.status = format!("open entry: {e}"),
                }
            }
            _ => {}
        }
    }

    fn gloss_card_scroll(&mut self, f: impl FnOnce(usize) -> usize) {
        if let Modal::GlossCard { scroll, entries, index, show_paradigm } = &mut self.modal {
            let max = entries.get(*index).map(|e| gloss_card_lines(&e.card, *show_paradigm).len()).unwrap_or(0);
            *scroll = f(*scroll).min(max.saturating_sub(1));
        }
    }

    fn gloss_card_select(&mut self, new_index: usize) {
        let (n, language) = if let Modal::GlossCard { entries, index, scroll, show_paradigm } = &mut self.modal {
            *index = new_index;
            *scroll = 0;
            *show_paradigm = false;
            (entries.len(), entries.get(new_index).map(|e| e.language.clone()).unwrap_or_default())
        } else {
            return;
        };
        self.status = gloss_card_hint(&language, new_index, n);
    }
}

fn gloss_card_hint(language: &str, index: usize, n: usize) -> String {
    let page = if n > 1 { format!(" {}/{n} · n next", index + 1) } else { String::new() };
    format!("gloss card · {language}{page} · Enter open entry · p paradigm · Esc")
}

/// A card line: a dim label (or none) and its text.
pub(super) type CardLine = (&'static str, String);

/// The card's body, as label/text lines — the renderer styles them; the
/// scroll clamp counts them.
pub(super) fn gloss_card_lines(card: &WordCard, show_paradigm: bool) -> Vec<CardLine> {
    let mut out: Vec<CardLine> = Vec::new();
    if show_paradigm {
        let root = card.root().unwrap_or("");
        out.push(("paradigm", format!("of {root}")));
        let w = card.paradigm.iter().map(|c| c.cell.chars().count()).max().unwrap_or(0).max(4);
        let fw = card.paradigm.iter().map(|c| c.form.chars().count()).max().unwrap_or(0);
        for c in &card.paradigm {
            let cell = if c.cell.is_empty() { "—".to_string() } else { c.cell.clone() };
            let mark = if c.form.eq_ignore_ascii_case(&card.word) { "  ◀" } else { "" };
            out.push(("", format!("{cell:<w$}  {:<fw$}  {}{mark}", c.form, c.gloss)));
        }
        return out;
    }
    for (i, r) in card.readings.iter().enumerate() {
        if i > 0 {
            out.push(("", String::new()));
        }
        let e = &r.entry;
        let pos = if e.pos.is_empty() { String::new() } else { format!(" ({})", e.pos) };
        match r.source {
            hover::Source::Headword => out.push(("entry", format!("{}{pos} — {}", e.headword, e.gloss))),
            _ => {
                let how = if r.source == hover::Source::Parser { "  (parsed)" } else { "" };
                out.push(("form of", format!("{}{pos} — {}", e.headword, e.gloss)));
                out.push(("cell", format!("{}{how}", r.cell)));
                if !r.segmented.is_empty() {
                    out.push(("segments", r.segmented.clone()));
                }
                out.push(("gloss", r.leipzig.clone()));
            }
        }
        if let Some(era) = &e.era {
            out.push(("era", era.clone()));
        }
        if let Some(et) = &e.etymology {
            out.push(("etymology", et.clone()));
        }
        if !e.registers.is_empty() {
            out.push(("register", e.registers.join(", ")));
        }
        if !e.domain.is_empty() {
            out.push(("domain", e.domain.join(", ")));
        }
        if !e.example.is_empty() {
            out.push(("example", e.example.clone()));
        }
        if let Some(n) = &e.notes {
            out.push(("notes", n.clone()));
        }
    }
    for (who, form) in &card.by_age {
        out.push(("by age", format!("{who}: {form}")));
    }
    if let Some(f) = &card.form_check {
        out.push(("", String::new()));
        out.push(("verdict", f.message()));
    }
    if let Some(found) = &card.phonotactics {
        if found.is_empty() {
            out.push(("unlisted", "not in the lexicon — but well-formed for the language".into()));
        } else {
            out.push(("unlisted", "not in the lexicon, and it breaks the phonotactics:".into()));
            for f in found {
                out.push(("", format!("• {f}")));
            }
        }
    }
    // LP-H — an unlisted word whose edges match a paradigm cell.
    for (i, g) in card.guesses.iter().enumerate() {
        out.push((if i == 0 { "guess" } else { "" }, g.clone()));
    }
    if let Some(p) = &card.pronunciation {
        out.push(("", String::new()));
        out.push(("ipa", format!("/{}/  [{}]", p.underlying, p.surface)));
        if !p.variants.is_empty() {
            let v: Vec<String> = p.variants.iter().map(|v| format!("[{v}]")).collect();
            out.push(("variants", format!("{}  (optional rules)", v.join(" ~ "))));
        }
        if let Some(r) = &p.romanized {
            out.push(("romanized", r.clone()));
        }
        if let Some(t) = &p.tone {
            out.push(("tone", t.clone()));
        }
    }
    if let Some(s) = &card.script {
        let cps: Vec<String> = s.chars().take(8).map(|c| format!("U+{:04X}", c as u32)).collect();
        out.push(("script", format!("{s}   {}", cps.join(" "))));
    }
    if !card.paradigm.is_empty() {
        out.push(("", String::new()));
        out.push(("paradigm", format!("{} cells · p shows them", card.paradigm.len())));
    }
    out
}

/// The byte offset of the editor cursor in the buffer joined with `\n`.
pub(super) fn cursor_byte(doc: &super::OpenedDoc) -> usize {
    let (row, col) = doc.textarea.cursor();
    let lines = doc.textarea.lines();
    let mut at = 0;
    for l in lines.iter().take(row) {
        at += l.len() + 1;
    }
    if let Some(l) = lines.get(row) {
        at += l.char_indices().nth(col).map(|(b, _)| b).unwrap_or(l.len());
    }
    at
}
