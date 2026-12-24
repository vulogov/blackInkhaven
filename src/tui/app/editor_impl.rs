//! Editor-buffer methods on `App` — clipboard, smart auto-pair
//! / smart-delete behaviour, line-killing chords, session +
//! chat-history persistence, paragraph open / save / load,
//! hierarchy reload after store mutations, the editor-pane
//! `Block` builder, and the F7 paragraph-target modal pair.
//! Extracted from `tui::app` in the 1.2.7 refactor, Phase 3
//! batch 8.


use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders};

use super::super::focus::Focus;
use tui_textarea::{CursorMove, TextArea};
use uuid::Uuid;


use crate::ai::stream::ChatTurn;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

use super::super::input::TextInput;
use super::super::lexicon_build::build_lexicon;
use super::super::modal::{Modal, ScriptPickerEntry};
use super::super::session::{
    EditorSession, ParagraphCursor, SessionState, TimelineViewSnapshot, TreeSession,
};
use super::super::state::OpenedDoc;
use super::super::text_utils::{
    body_to_lines, extract_first_sentence, PARAGRAPH_PLACEHOLDER_TITLE,
};

impl super::App {

    /// Insert `open` + `close` at the cursor and step back one
    /// character so the cursor sits between them.
    pub(super) fn editor_auto_open_pair(&mut self, open: char, close: char) {
        let Some(doc) = self.opened.as_mut() else { return };
        doc.textarea.insert_char(open);
        doc.textarea.insert_char(close);
        doc.textarea.move_cursor(CursorMove::Back);
        doc.dirty = true;
    }

    /// A2 — whether a typed quote at the cursor should auto-pair. A quote adjacent
    /// to a word char is an apostrophe / closing quote / mid-word insert, not an
    /// opening quote, so it must NOT spawn a phantom closer (`don't` → `don''t`).
    pub(super) fn editor_quote_pair_ok(&self) -> bool {
        let Some(doc) = self.opened.as_ref() else { return true };
        let (row, col) = doc.textarea.cursor();
        let line = doc.textarea.lines().get(row).cloned().unwrap_or_default();
        let chars: Vec<char> = line.chars().collect();
        let before = if col > 0 { chars.get(col - 1).copied() } else { None };
        let after = chars.get(col).copied();
        super::should_pair_quote(before, after)
    }

    /// When the next char on the line is the same close character
    /// the user just typed, step over it instead of inserting a
    /// duplicate. Returns `false` when the next char doesn't match
    /// (caller falls through to normal insertion).
    pub(super) fn editor_try_skip_close(&mut self, close: char) -> bool {
        let Some(doc) = self.opened.as_mut() else { return false };
        let (row, col) = doc.textarea.cursor();
        let line = doc.textarea.lines().get(row).cloned().unwrap_or_default();
        let next_char = line.chars().nth(col);
        if next_char == Some(close) {
            doc.textarea.move_cursor(CursorMove::Forward);
            return true;
        }
        false
    }

    /// Enter pressed with the cursor between matching brackets:
    /// expand to a 3-line indented block. Returns `false` when the
    /// cursor isn't between a pair (caller does the regular Enter).
    pub(super) fn editor_try_expand_pair_on_enter(&mut self) -> bool {
        let Some(doc) = self.opened.as_ref() else { return false };
        let (row, col) = doc.textarea.cursor();
        let line = doc.textarea.lines().get(row).cloned().unwrap_or_default();
        let chars: Vec<char> = line.chars().collect();
        let before = if col > 0 { chars.get(col - 1).copied() } else { None };
        let after = chars.get(col).copied();
        if !matches!(
            (before, after),
            (Some('('), Some(')')) | (Some('['), Some(']')) | (Some('{'), Some('}'))
        ) {
            return false;
        }
        let base_indent: String = chars
            .iter()
            .take_while(|c| **c == ' ' || **c == '\t')
            .collect();
        let extra = " ".repeat(self.cfg.editor.tab_width.max(1));
        let new_indent = format!("{base_indent}{extra}");
        let Some(doc) = self.opened.as_mut() else { return false };
        // 1. Newline → cursor lands at column 0 of a new line with
        //    the close-bracket as its first char.
        doc.textarea.insert_char('\n');
        // 2. Type the deeper indent, then ANOTHER newline so the
        //    close-bracket slides further down. Cursor lands at
        //    column 0 of the close-bracket line.
        doc.textarea.insert_str(&new_indent);
        doc.textarea.insert_char('\n');
        // 3. Indent the close-bracket line with the base indent.
        doc.textarea.insert_str(&base_indent);
        // 4. Move up to the middle line, end of indent.
        doc.textarea.move_cursor(CursorMove::Up);
        doc.textarea.move_cursor(CursorMove::End);
        doc.dirty = true;
        true
    }

    /// Backspace when cursor sits between a freshly typed pair like
    /// `(|)`: delete BOTH halves. Returns `false` otherwise.
    pub(super) fn editor_try_delete_pair(&mut self) -> bool {
        let Some(doc) = self.opened.as_ref() else { return false };
        let (row, col) = doc.textarea.cursor();
        let line = doc.textarea.lines().get(row).cloned().unwrap_or_default();
        let chars: Vec<char> = line.chars().collect();
        let before = if col > 0 { chars.get(col - 1).copied() } else { None };
        let after = chars.get(col).copied();
        let is_pair = matches!(
            (before, after),
            (Some('('), Some(')'))
                | (Some('['), Some(']'))
                | (Some('{'), Some('}'))
                | (Some('"'), Some('"'))
                | (Some('\''), Some('\''))
        );
        if !is_pair {
            return false;
        }
        let Some(doc) = self.opened.as_mut() else { return false };
        doc.textarea.delete_next_char();
        doc.textarea.delete_char();
        doc.dirty = true;
        true
    }

    pub(super) fn editor_copy(&mut self) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        doc.textarea.copy();
        let text = doc.textarea.yank_text();
        if !text.is_empty() {
            if let Some(cb) = self.clipboard.as_mut() {
                let _ = cb.set_text(text);
            }
        }
    }

    pub(super) fn editor_cut(&mut self) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        if doc.textarea.cut() {
            let text = doc.textarea.yank_text();
            if !text.is_empty() {
                if let Some(cb) = self.clipboard.as_mut() {
                    let _ = cb.set_text(text);
                }
            }
            doc.dirty = true;
        }
    }

    pub(super) fn editor_paste(&mut self) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        if let Some(cb) = self.clipboard.as_mut() {
            if let Ok(text) = cb.get_text() {
                doc.textarea.set_yank_text(text);
            }
        }
        if doc.textarea.paste() {
            doc.dirty = true;
        }
    }

    /// Delete the current line entirely (content + trailing newline). Cursor
    /// lands on the line that took its place. Preserves the yank buffer.
    pub(super) fn editor_delete_line(&mut self) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        if delete_whole_line(&mut doc.textarea) {
            doc.dirty = true;
        }
    }

    /// Delete from the cursor to the end of the current line. Used by both
    /// Ctrl+E and Ctrl+Z (the user requested both bindings for the same op).
    pub(super) fn editor_delete_to_eol(&mut self) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        let saved_yank = doc.textarea.yank_text();
        if doc.textarea.delete_line_by_end() {
            doc.dirty = true;
        }
        doc.textarea.set_yank_text(saved_yank);
    }

    /// Delete from the cursor back to the beginning of the current line.
    pub(super) fn editor_delete_to_bol(&mut self) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        let saved_yank = doc.textarea.yank_text();
        if doc.textarea.delete_line_by_head() {
            doc.dirty = true;
        }
        doc.textarea.set_yank_text(saved_yank);
    }

    pub(super) fn editor_select_all(&mut self) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        doc.textarea.move_cursor(CursorMove::Top);
        doc.textarea.start_selection();
        doc.textarea.move_cursor(CursorMove::Bottom);
        // CursorMove::Bottom lands at (last_row, 0). Without this End move
        // the selection would exclude the last line's content entirely.
        doc.textarea.move_cursor(CursorMove::End);
    }

    pub(super) fn save_session(&mut self) -> std::io::Result<()> {
        // Snapshot the live paragraph's cursor into the persistent map before
        // we serialise — otherwise an exit (or focus-loss session save) right
        // after a cursor move would lose the latest position.
        self.snapshot_open_paragraph_cursor();

        let cursor_id = self
            .rows
            .get(self.tree_cursor)
            .map(|(id, _)| id.to_string());
        let collapsed: Vec<String> = self
            .collapsed_nodes
            .iter()
            .map(|u| u.to_string())
            .collect();
        let editor_session = self.opened.as_ref().map(|d| {
            let (row, col) = d.textarea.cursor();
            EditorSession {
                opened_id: d.id.to_string(),
                cursor_row: row,
                cursor_col: col,
            }
        });
        let paragraph_cursors: std::collections::HashMap<String, ParagraphCursor> = self
            .paragraph_cursors
            .iter()
            .map(|(id, pc)| (id.to_string(), *pc))
            .collect();
        let visited_history: Vec<String> = self
            .visited_history
            .iter()
            .map(|u| u.to_string())
            .collect();
        // 1.2.7+ — also serialise any open timeline view's
        // state into the cache so the snapshot we persist
        // includes the user's CURRENT layout, not just the
        // last one they closed.
        if matches!(self.modal, Modal::TimelineView { .. }) {
            self.timeline_capture_view_state();
        }
        let timeline_views: std::collections::HashMap<String, TimelineViewSnapshot> =
            self.timeline_views
                .iter()
                .map(|(id, snap)| (id.to_string(), snap.clone()))
                .collect();
        let state = SessionState {
            tree: TreeSession {
                cursor_id,
                collapsed_nodes: collapsed,
            },
            editor: editor_session,
            focus: format!("{:?}", self.focus),
            right_pane: format!("{:?}", self.right_pane),
            output_filter: self.output_filter.clone(),
            paragraph_cursors,
            visited_history,
            visited_cursor: self.visited_cursor,
            timeline_views,
        };
        state.save(&self.layout.root)
    }

    /// Save an arbitrary OpenedDoc to disk. Used by the
    /// similar-paragraph mode toggle to flush the secondary doc
    /// (which lives in `self.secondary`, outside the normal
    /// save_current path). Mirrors save_current's body so the
    /// two stay in sync; refactoring both onto one impl is
    /// future work.
    pub(super) fn save_doc(
        &mut self,
        doc: &mut OpenedDoc,
    ) -> std::result::Result<(), String> {
        let abs = self.layout.root.join(&doc.rel_path);
        let body = doc.textarea.lines().join("\n");
        let prev_words =
            crate::progress::count_words(&doc.saved_lines.join("\n"));
        // 3.26 (audit C19) — look the node up first: a paragraph deleted
        // under an open pane must not be recreated on disk by its autosave.
        let mut node = self
            .hierarchy
            .get(doc.id)
            .cloned()
            .ok_or_else(|| format!("paragraph {} not in hierarchy", doc.id))?;
        // 1.2.15+ Phase S.4 — atomic write so a crash
        // mid-save can't leave the paragraph file
        // truncated on disk.  Matches save_current.
        crate::io_atomic::write(&abs, body.as_bytes())
            .map_err(|e| format!("write {}: {e}", abs.display()))?;
        // Refresh the store so subsequent searches see the new
        // text. We deliberately skip the snapshot machinery —
        // secondary saves are routine + cheap; explicit snapshots
        // go through the F5 / Ctrl+B N flow on the primary doc.
        self.store
            .update_paragraph_content(&mut node, body.as_bytes())
            .map_err(|e| format!("store update: {e}"))?;
        doc.dirty = false;
        self.span_font_cache.borrow_mut().clear();
        // 1.2.15+ Phase R.1 — buffer is clean, drop
        // its crash-rescue mirror so the next panic
        // doesn't try to rescue stale content.
        crate::crash::context().clear_mirror(&doc.rel_path);
        doc.saved_lines = doc.textarea.lines().to_vec();
        // 3.23 RESRCH-LOOP (LOOP-D) — flag cited facts the text drifted from.
        if let Some(note) = super::note_cites_after_save(&self.store, &self.hierarchy, doc.id, &doc.saved_lines) {
            self.status = note;
        }
        // 1.2.7+ — restamp loaded_mtime so the external-
        // change watcher doesn't see our OWN save as a
        // "file changed under us" event.
        let abs = self.layout.root.join(&doc.rel_path);
        doc.loaded_mtime = std::fs::metadata(&abs)
            .and_then(|m| m.modified())
            .ok();
        let new_words = crate::progress::count_words(&body);
        let book_id = self.book_of_node(doc.id);
        crate::progress::record_save(doc.id, book_id, prev_words, new_words);
        self.refresh_progress_cache();
        // The save re-embedded this paragraph; an active Book-scope
        // retrieval is now grounded in pre-edit text (BOOK_RAG-1 P5).
        self.book_rag_note_possible_staleness();
        Ok(())
    }

    /// Write the in-memory `chat_history` to disk. Empty history
    /// removes the file so a stale list doesn't haunt the next
    /// session.
    pub(super) fn save_chat_history_to_disk(&self) -> std::io::Result<()> {
        let path = self.chat_history_path();
        if self.chat_history.is_empty() {
            // Nothing to save — clean up any prior file so the next
            // entry doesn't restore a phantom.
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
            return Ok(());
        }
        let json = serde_json::to_string_pretty(&self.chat_history)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        std::fs::write(&path, json)
    }

    /// Load the on-disk chat history into `chat_history`. Returns
    /// the number of turns loaded (0 when the file is absent or
    /// empty). Parse / IO errors propagate so the caller can log.
    pub(super) fn load_chat_history_from_disk(&mut self) -> std::io::Result<usize> {
        let path = self.chat_history_path();
        if !path.exists() {
            return Ok(0);
        }
        let bytes = std::fs::read(&path)?;
        if bytes.is_empty() {
            return Ok(0);
        }
        let history: Vec<ChatTurn> = serde_json::from_slice(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let n = history.len();
        self.chat_history = history;
        Ok(n)
    }

    /// 3.9 — conversation library directory (`<root>/.inkhaven/conversations/`).
    fn conversations_dir(&self) -> std::path::PathBuf {
        self.layout.root.join(".inkhaven").join("conversations")
    }

    /// 3.9 — saved conversations as picker rows (title = file stem, slug_path =
    /// "N turn(s) · date"), newest first.
    pub(super) fn list_conversation_entries(&self) -> Vec<ScriptPickerEntry> {
        let Ok(rd) = std::fs::read_dir(self.conversations_dir()) else {
            return Vec::new();
        };
        let mut rows: Vec<(std::time::SystemTime, ScriptPickerEntry)> = Vec::new();
        for e in rd.flatten() {
            let path = e.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let turns = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Vec<ChatTurn>>(&b).ok())
                .map(|h| h.len())
                .unwrap_or(0);
            let mtime = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            let when = chrono::DateTime::<chrono::Local>::from(mtime)
                .format("%Y-%m-%d %H:%M")
                .to_string();
            rows.push((
                mtime,
                ScriptPickerEntry {
                    id: Uuid::nil(),
                    title: stem.to_string(),
                    slug_path: format!("{turns} turn(s) · {when}"),
                },
            ));
        }
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        rows.into_iter().map(|(_, e)| e).collect()
    }

    /// 3.9 — save the current chat into the library under a name auto-derived
    /// from its first user turn (counter-suffixed to avoid clobbering).
    pub(super) fn save_current_conversation(&mut self) {
        if self.chat_history.is_empty() {
            self.status = "no conversation to save".into();
            return;
        }
        let base = self
            .chat_history
            .iter()
            .find_map(|t| match t {
                ChatTurn::User(s) => Some(s.as_str()),
                _ => None,
            })
            .unwrap_or("conversation");
        // Slugify the first prompt into a filesystem-safe stem: lowercase,
        // non-alphanumerics collapse to single '-', trimmed, length-capped.
        let mut stem = String::with_capacity(48);
        let mut prev_dash = false;
        for c in base.chars().flat_map(|c| c.to_lowercase()) {
            if c.is_alphanumeric() {
                stem.push(c);
                prev_dash = false;
            } else if !prev_dash && !stem.is_empty() {
                stem.push('-');
                prev_dash = true;
            }
            if stem.chars().count() >= 48 {
                break;
            }
        }
        let stem: String = stem.trim_matches('-').to_string();
        let stem = if stem.is_empty() {
            "conversation".to_string()
        } else {
            stem
        };
        let dir = self.conversations_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.status = format!("save conversation: {e}");
            return;
        }
        let mut path = dir.join(format!("{stem}.json"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{stem}-{n}.json"));
            n += 1;
        }
        let json = match serde_json::to_string_pretty(&self.chat_history) {
            Ok(j) => j,
            Err(e) => {
                self.status = format!("save conversation: {e}");
                return;
            }
        };
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        match std::fs::write(&path, json) {
            Ok(()) => self.status = format!("saved conversation `{name}`"),
            Err(e) => self.status = format!("save conversation: {e}"),
        }
    }

    /// 3.9 — reopen a saved conversation by stem, replacing the current chat.
    pub(super) fn open_conversation(&mut self, stem: &str) {
        let path = self.conversations_dir().join(format!("{stem}.json"));
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Vec<ChatTurn>>(&bytes) {
                Ok(history) => {
                    let n = history.len();
                    self.chat_history = history;
                    self.chat_history_scroll = 0;
                    self.inference = None;
                    self.status = format!("opened conversation `{stem}` ({n} turn(s))");
                }
                Err(e) => self.status = format!("open conversation: {e}"),
            },
            Err(e) => self.status = format!("open conversation: {e}"),
        }
    }

    /// 3.9 — delete a saved conversation by stem.
    pub(super) fn delete_conversation(&mut self, stem: &str) {
        let path = self.conversations_dir().join(format!("{stem}.json"));
        match std::fs::remove_file(&path) {
            Ok(()) => self.status = format!("deleted conversation `{stem}`"),
            Err(e) => self.status = format!("delete conversation: {e}"),
        }
    }

    pub(super) fn load_file_into_editor(&mut self, path: &std::path::Path) {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("read {}: {e}", path.display());
                return;
            }
        };
        let body = String::from_utf8_lossy(&bytes).into_owned();
        let Some(doc) = self.opened.as_mut() else {
            self.status =
                "no paragraph open — open one first, then F3 to replace its body".into();
            return;
        };
        if doc.read_only {
            self.status = "Help is read-only — file not loaded".into();
            return;
        }
        doc.textarea = editor_textarea(body_to_lines(&body), self.cfg.editor.tab_width);
        doc.dirty = true;
        doc.scroll_row = 0;
        doc.scroll_col = 0;
        doc.last_activity = std::time::Instant::now();
        self.change_focus(Focus::Editor);
        self.status = format!("loaded `{}` — bold marks the change vs saved", path.display());
    }

    pub(super) fn load_paragraph(&mut self, node: &Node) -> Result<()> {
        // 3.26 (audit C19) — two editable buffers of one file overwrite each
        // other's saves: a paragraph already editable in the other pane is
        // not opened again.
        if self.secondary.as_ref().is_some_and(|d| d.id == node.id && !d.read_only) {
            self.status = format!("`{}` is already open in the other pane — Tab to it", node.title);
            return Ok(());
        }
        if let Some(prev) = &self.opened {
            if prev.id == node.id {
                self.change_focus(Focus::Editor);
                return Ok(());
            }
            // Auto-save any pending edits in the previous paragraph before
            // swapping to the new one. If the save fails (disk error etc.),
            // keep the old doc open so the user can see and fix it.
            if prev.dirty {
                let _ = self.save_current();
                if self.opened.as_ref().is_some_and(|d| d.dirty) {
                    self.status = format!(
                        "couldn't autosave `{}` — opening blocked. Fix the error or Ctrl+S manually.",
                        self.opened.as_ref().map(|d| d.title.as_str()).unwrap_or("")
                    );
                    return Ok(());
                }
            }
            // Memorise the outgoing paragraph's cursor so re-opening it
            // (now or next session) lands back where the user left it.
            self.snapshot_open_paragraph_cursor();
        }

        let Some(rel) = node.file.as_ref() else {
            self.status = format!("paragraph `{}` has no file on disk", node.title);
            return Ok(());
        };
        let abs = self.layout.root.join(rel);
        // 1.2.12+ Phase D follow-up — fall back to bdslib
        // (`store.get_content`) when the on-disk file is
        // missing.  Some paragraphs live only in the
        // document store (prompts-editor TUI writes
        // bdslib without disk; some import flows do
        // similar).  We'd rather show bdslib content
        // than refuse to open the paragraph.
        let body = match std::fs::read_to_string(&abs) {
            Ok(b) => b,
            Err(disk_err) => {
                match self.store.get_content(node.id) {
                    Ok(Some(bytes)) => match String::from_utf8(bytes) {
                        Ok(s) => s,
                        Err(e) => {
                            self.status = format!(
                                "open `{}`: bdslib content isn't UTF-8: {e}",
                                node.title,
                            );
                            return Ok(());
                        }
                    },
                    Ok(None) => {
                        self.status = format!(
                            "read {}: {disk_err} · no bdslib record either",
                            abs.display(),
                        );
                        return Ok(());
                    }
                    Err(bdslib_err) => {
                        self.status = format!(
                            "read {}: {disk_err} · bdslib lookup failed: {bdslib_err}",
                            abs.display(),
                        );
                        return Ok(());
                    }
                }
            }
        };

        let lines = body_to_lines(&body);
        let saved_lines = lines.clone();
        let mut textarea = editor_textarea(lines, self.cfg.editor.tab_width);

        let read_only = self.hierarchy.ancestors(node).iter().any(|a| {
            a.protected && a.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_HELP)
        });

        // Restore the saved cursor + scroll for this paragraph if we've
        // seen it before. Coords are clamped against the loaded buffer so a
        // shorter post-edit body can't crash the cursor.
        let saved_cursor = self.paragraph_cursors.get(&node.id).copied();
        let (init_row, init_col, init_scroll_row, init_scroll_col) = match saved_cursor {
            Some(pc) => {
                let max_row = textarea.lines().len().saturating_sub(1);
                let row = pc.cursor_row.min(max_row);
                let line_len = textarea
                    .lines()
                    .get(row)
                    .map_or(0, |s| s.chars().count());
                let col = pc.cursor_col.min(line_len);
                (row, col, pc.scroll_row.min(max_row), pc.scroll_col)
            }
            None => (0, 0, 0, 0),
        };
        if init_row > 0 || init_col > 0 {
            textarea.move_cursor(CursorMove::Jump(init_row as u16, init_col as u16));
        }

        // 1.2.14+ Phase C.1 — load the sidecar
        // comments file alongside the .typ.  Errors
        // are silently degraded to an empty file
        // (malformed JSON shouldn't block opening
        // the paragraph for editing); the next
        // status-bar refresh shows a hint via the
        // status field.
        let comments = match super::super::comments::load_from_sidecar(&abs) {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(
                    "comments sidecar load failed for {}: {e}",
                    abs.display()
                );
                super::super::comments::CommentsFile::new()
            }
        };
        // 3.23 RESRCH-LOOP — the `◆n` chip: how many facts this paragraph cites.
        self.cited_count_cache =
            crate::research::manuscript::cited_count(&self.store, &self.hierarchy, node.id);
        self.opened = Some(OpenedDoc {
            id: node.id,
            title: node.title.clone(),
            rel_path: rel.clone(),
            textarea,
            dirty: false,
            scroll_row: init_scroll_row,
            scroll_col: init_scroll_col,
            block_anchor: None,
            block_select_mode: false,
            last_activity: std::time::Instant::now(),
            saved_lines,
            comments,
            loaded_mtime: std::fs::metadata(&abs)
                .and_then(|m| m.modified())
                .ok(),
            split: None,
            search: None,
            read_only,
            correction_baseline: None,
            // Script nodes default to the "bund" content_type even
            // if the persisted metadata is missing it — covers
            // scripts created before content_type stamping landed.
            content_type: node
                .content_type
                .clone()
                .or_else(|| match node.kind {
                    NodeKind::Script => Some("bund".to_string()),
                    _ => None,
                }),
            typst_diagnostics: Vec::new(),
            typst_diagnostics_checked_at: std::time::Instant::now(),
            typst_diag_last_fired: None,
            detected_language: None,
            detected_language_length: 0,
            highlight_cache: None,
            lex_cache: None,
        });
        // 1.2.15+ Phase R.1 — register the open
        // paragraph with the crash-report context so
        // the panic hook knows what was being edited.
        let book_slug = self
            .hierarchy
            .ancestors(node)
            .into_iter()
            .find(|a| a.kind == NodeKind::Book)
            .map(|b| b.slug.clone());
        crate::crash::context().set_open_paragraph(
            book_slug,
            Some(node.slug.clone()),
            Some(rel.clone()),
        );
        crate::crash::context().push_action(
            crate::crash::ActionRecord::with_detail("editor.load_paragraph", &node.slug),
        );

        self.refresh_typst_diagnostics_for_opened();
        // 1.2.12+ — run whatlang on the freshly loaded body so
        // the AI resolver has a cached language when the user
        // fires their first chord.  No-op when the paragraph is
        // too short or `editor.prompt_language_mode` is
        // `book_defined` (the function itself short-circuits in
        // book mode to avoid unnecessary work).
        self.detect_paragraph_language();
        self.change_focus(Focus::Editor);
        self.status = format!("opened {}", abs.display());
        // CANON-UI-1 (A1) — if this paragraph established canon decisions, say so
        // (and how much rests on them) right where the author is about to edit it.
        // Membership check is cheap; the summary read runs only on the hit.
        if self.canon_source_nodes.contains(&node.id) {
            if let Ok((n, m)) = self.store.raw().canon().node_stake(node.id) {
                if n > 0 {
                    self.status = format!(
                        "canon: this paragraph sources {n} decision(s) · {m} elsewhere rest on them · Ctrl+B Tab → Canon"
                    );
                }
            }
        }
        // HAIKU-1 T2 — if this is the freshly-created manuscript paragraph armed
        // by `commit_add`, greet the blank buffer with a haiku now that it's open
        // for editing. Fires once (the id is cleared on match), and only for the
        // paragraph that was just created — never on re-opening existing prose.
        if self.pending_haiku_paragraph == Some(node.id) {
            self.pending_haiku_paragraph = None;
            if self.cfg.editor.startup_haiku {
                crate::haiku::emit_for_lang(&self.cfg.language);
            }
        }
        // 1.2.7+ — push to the visited-paragraph history,
        // unless this load_paragraph was triggered by a
        // back/forward navigation (in which case the cursor
        // already moved + the caller set skip_next_push).
        if std::mem::take(&mut self.visited_skip_next_push) {
            // back/forward — nothing to push
        } else {
            // New visit. Truncate any forward stack (browser
            // semantics) and push.
            let cur = self.visited_cursor;
            let already_current = self
                .visited_history
                .get(cur)
                .copied()
                == Some(node.id);
            if !already_current {
                self.visited_history.truncate(cur + 1);
                self.visited_history.push(node.id);
                // 1.3.37 — bound the history (and thus .session.json
                // growth) when `editor.visited_history_cap > 0`; drop
                // the oldest entries from the front. `0` = unbounded.
                let cap = self.cfg.editor.visited_history_cap;
                if cap > 0 && self.visited_history.len() > cap {
                    let overflow = self.visited_history.len() - cap;
                    self.visited_history.drain(0..overflow);
                }
                self.visited_cursor = self.visited_history.len() - 1;
            }
        }
        // POEM-TUI (PO-P16) — ambient Inner Poet: if enabled, scan the just-opened
        // verse paragraph (no-op for non-verse or when ambient is off).
        let opened_id = self.opened.as_ref().map(|d| d.id);
        if let Some(id) = opened_id {
            self.poet_ambient_scan(id);
        }
        Ok(())
    }

    /// Save whichever editor pane currently has keyboard focus. In
    /// split / similar mode with the right pane focused, the live doc
    /// is `self.secondary` — the save chord runs in `handle_key`
    /// (above the `opened ↔ secondary` swap in `handle_editor_key`),
    /// so without this it would save the *left* pane and silently drop
    /// the right pane's edits. Read-only pins are no-ops via
    /// `save_current`'s own guard.
    pub(super) fn save_focused(&mut self) -> Result<()> {
        if self.secondary_focused && self.secondary.is_some() {
            std::mem::swap(&mut self.opened, &mut self.secondary);
            let r = self.save_current();
            std::mem::swap(&mut self.opened, &mut self.secondary);
            r
        } else {
            self.save_current()
        }
    }

    pub(super) fn save_current(&mut self) -> Result<()> {
        let Some(doc) = self.opened.as_mut() else {
            return Ok(());
        };
        if doc.read_only {
            // Quietly clear the dirty bit so the autosave loop doesn't keep
            // retrying. Nothing got mutated anyway — the editor's key handler
            // blocks every write — but a stray block_anchor or focus blur
            // could still flip dirty=true on a corner case.
            doc.dirty = false;
        self.span_font_cache.borrow_mut().clear();
            self.status = "Help is read-only — nothing to save".into();
            return Ok(());
        }
        // Whether this save carries an actual edit (Ctrl+S on an untouched
        // buffer still re-saves) — the canon impact-on-edit note is about edits.
        let was_dirty = doc.dirty;
        let body = doc.textarea.lines().join("\n");
        // Capture pre-save word count before we overwrite anything
        // — used by the progress event log to compute word_delta.
        let prev_words = crate::progress::count_words(&doc.saved_lines.join("\n"));
        let abs = self.layout.root.join(&doc.rel_path);

        // Filesystem write first; if that fails, abort before touching the store.
        //
        // 1.2.15+ Phase S.4 — atomic write so a panic
        // or power loss mid-save preserves either the
        // last-saved version on disk or the new one,
        // never a half-written truncated file.  THIS
        // is the manuscript-prose save path — the
        // single most important durability surface in
        // inkhaven.
        //
        // 3.23 audit (C1) — every failure below leaves `doc.dirty` as it was
        // and returns `Err`, so the callers that guard on the dirty bit (quit,
        // open-another-paragraph, pane toggles) refuse to drop the buffer, and
        // the ones that report errors can show this one.  The status line is
        // set here too, for the fire-and-forget callers.
        // 3.26 (audit C19) — the node is looked up before the write, so a
        // paragraph deleted under the open buffer is not recreated on disk.
        let id = doc.id;
        let Some(mut node) = self.hierarchy.get(id).cloned() else {
            self.status = format!("node {id} missing from hierarchy — try reopening the TUI");
            return Err(anyhow::anyhow!("paragraph {id} missing from hierarchy"));
        };
        if let Err(e) = crate::io_atomic::write(&abs, body.as_bytes()) {
            self.status = format!("write {}: {e} — buffer kept, Ctrl+S to retry", abs.display());
            return Err(anyhow::anyhow!("write {}: {e}", abs.display()));
        }

        // If this paragraph still has the placeholder title, derive a real one
        // from the body's first sentence and stamp it onto the node — that
        // becomes the displayed name in the tree pane.
        //
        // 1.2.4+: when we auto-derive a title here, route through
        // `rename_node` so the on-disk filename + slug track the
        // new title. The body has already been written to the
        // OLD path above; `rename_node` will `fs::rename` it to
        // the new path, so the bytes follow the new name.
        let title_was_placeholder = node.title == PARAGRAPH_PLACEHOLDER_TITLE;
        if title_was_placeholder {
            if let Some(derived) = extract_first_sentence(&body) {
                if let Err(e) =
                    self.store.rename_node(&self.hierarchy, node.id, &derived)
                {
                    tracing::warn!(
                        target: "inkhaven::save",
                        "auto-rename to first sentence failed: {e:#}",
                    );
                } else {
                    // Reload so the local `node` + the open doc
                    // reflect the new slug + file path. If the
                    // hierarchy reload itself fails, leave the
                    // existing one in place — the rename is
                    // already on disk, just no in-memory refresh.
                    if let Ok(h) =
                        crate::store::hierarchy::Hierarchy::load(&self.store)
                    {
                        self.hierarchy = h;
                    }
                    if let Some(refreshed) = self.hierarchy.get(node.id).cloned() {
                        // Sync `doc` (the outstanding &mut borrow
                        // taken at the top of save_current_inner)
                        // so its title + rel_path match the new
                        // on-disk layout.
                        doc.title = refreshed.title.clone();
                        if let Some(rel) = refreshed.file.as_ref() {
                            doc.rel_path = rel.clone();
                        }
                        node = refreshed;
                    }
                }
            }
        }

        if let Err(e) = self
            .store
            .update_paragraph_content(&mut node, body.as_bytes())
        {
            // The bytes are on disk but the store (and so search, word
            // counts, snapshots) is stale: keep the buffer dirty so the next
            // save retries the store side.
            self.status = format!("written to disk but store update failed: {e} — buffer kept, Ctrl+S to retry");
            return Err(anyhow::anyhow!("store update failed: {e}"));
        }
        // 1.8.32+ hardening — the paragraph content is already durable (the
        // metadata/blob write above fsyncs per commit); flush the derived vector
        // index off the render thread so a routine save never freezes the editor
        // while the HNSW index serializes. The periodic tick and quit-path sync
        // stay synchronous, so the index still converges.
        self.store.sync_in_background();

        doc.dirty = false;
        self.span_font_cache.borrow_mut().clear();
        // 1.2.15+ Phase R.1 — buffer is clean, drop
        // its crash-rescue mirror.
        crate::crash::context().clear_mirror(&doc.rel_path);
        // Refresh the saved-lines snapshot so the bold-new-additions overlay
        // resets, and stamp last_activity to "now" so idle autosave restarts.
        // Save is the explicit "I've reviewed and accepted the
        // corrections" signal — drop the highlight + resume normal
        // autosave cadence.
        doc.saved_lines = doc.textarea.lines().to_vec();
        doc.correction_baseline = None;
        doc.last_activity = std::time::Instant::now();
        // 3.23 RESRCH-LOOP (LOOP-D) — flag cited facts the text drifted from.
        if let Some(note) = super::note_cites_after_save(&self.store, &self.hierarchy, doc.id, &doc.saved_lines) {
            self.status = note;
        }
        // Restamp loaded_mtime so `tick_external_change_check` on the
        // next loop iteration doesn't mistake our OWN save for an
        // external file edit and trigger a clean-reload (which would
        // recreate the textarea and snap the cursor to (0,0)). The
        // sibling save_doc path stamps the same way; this was missing
        // from save_current and surfaced as a cursor-jump-on-Ctrl+S
        // regression.
        let abs_for_mtime = self.layout.root.join(&doc.rel_path);
        doc.loaded_mtime = std::fs::metadata(&abs_for_mtime)
            .and_then(|m| m.modified())
            .ok();
        let words = node.word_count;
        if title_was_placeholder && node.title != PARAGRAPH_PLACEHOLDER_TITLE {
            self.status = format!(
                "saved {} ({} words) · named `{}` from first sentence",
                abs.display(),
                words,
                node.title
            );
        } else {
            self.status = format!("saved {} ({} words, re-embedded)", abs.display(), words);
        }
        // Progress event log. The book this paragraph belongs
        // to feeds per-book aggregates; project-wide events drop
        // book_id = None for the same record.
        let new_words = crate::progress::count_words(&body);
        let book_id = self.book_of_node(node.id);
        crate::progress::record_save(node.id, book_id, prev_words, new_words);
        // Auto-promote on goal-hit. Idempotent per
        // (paragraph, status) — see Goals.auto_promote_on_target
        // semantics.
        self.maybe_auto_promote_on_target(node.id, new_words);
        self.reload_hierarchy();
        self.refresh_progress_cache();
        // The save re-embedded this paragraph; an active Book-scope
        // retrieval is now grounded in pre-edit text (BOOK_RAG-1 P5).
        self.book_rag_note_possible_staleness();
        // 1.2.5+: refresh typst-syntax diagnostics on save. Pulls
        // the most-recently-saved body straight from the editor's
        // mutable doc so the next render reflects errors the user
        // just introduced (or fixed).
        self.refresh_typst_diagnostics_for_opened();
        // 1.2.12+ Phase D — re-detect paragraph language if the
        // body length has drifted enough from the last detection
        // to plausibly change the dominant-language signal.
        // No-op when the effective mode is `book_defined` (the
        // function itself short-circuits there).
        self.maybe_redetect_paragraph_language();
        // 1.7.9+ ORACLE — the conlang phonotactic guardian over the saved
        // paragraph: flag words that segment into a language's inventory but
        // break its phonotactics, as advisory Output findings. No-op unless
        // `oracle.on_save` and the project has languages.
        self.oracle_scan_saved_paragraph(node.id, &body);
        // SENTINEL-1 (CT-P5) — the continuity watch: re-check what this edit
        // touched and surface the delta. No-op unless `continuity.ambient`.
        self.continuity_scan_saved_paragraph(node.id);
        // CANON-UI-2 (CU2-P4) — impact-on-edit: this prose established decisions
        // other decisions rest on. Said once per paragraph per session.
        if was_dirty {
            self.canon_note_edit_of_source(node.id);
            // The prose changed: a decision may have drifted (or come back).
            self.invalidate_canon_findings();
        }
        Ok(())
    }

    /// F8 (1.2.6+) — open the typst-diagnostics list modal.
    /// Refreshes the diagnostic cache up-front so the modal
    /// reflects the live buffer, not the last save.
    /// 1.2.6+ — open the paragraph with `id` in the editor;
    /// also moves the tree cursor onto it so the visible
    /// state is consistent with the action that triggered.
    pub(super) fn open_paragraph_by_uuid(&mut self, id: Uuid) -> std::result::Result<(), String> {
        let node = self
            .hierarchy
            .get(id)
            .cloned()
            .ok_or_else(|| format!("node {id} missing from hierarchy"))?;
        if node.kind != NodeKind::Paragraph {
            return Err(format!("{} is not a Paragraph", node.title));
        }
        if let Some(i) = self.rows.iter().position(|(rid, _)| *rid == id) {
            self.tree_cursor = i;
        }
        self.load_paragraph(&node).map_err(|e| e.to_string())?;
        self.change_focus(Focus::Editor);
        // 1.2.6+: surface a clear next-step hint when the user
        // opens an orphan event paragraph — otherwise the only
        // visible signal that the event needs a target is the
        // `[ORPHAN]` tag in the timeline view, with no nudge
        // about which chord assigns one.
        if node.event.is_some()
            && node.tags.iter().any(|t| t.eq_ignore_ascii_case("orphan"))
        {
            self.status =
                "orphan event — Ctrl+V A to link a manuscript paragraph (target). Saving the link drops [ORPHAN].".into();
        }
        Ok(())
    }

    /// 1.2.7+ — return the current editor selection as a
    /// `String`, or `None` when no selection is active.
    /// Preserves the textarea's yank buffer (we briefly
    /// hijack it to read the selection then restore).
    pub(super) fn editor_selection_text(&mut self) -> Option<String> {
        let doc = self.opened.as_mut()?;
        if doc.textarea.selection_range().is_none() {
            return None;
        }
        let saved = doc.textarea.yank_text();
        doc.textarea.copy();
        let text = doc.textarea.yank_text();
        doc.textarea.set_yank_text(saved);
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Re-read the hierarchy from bdslib and rebuild the flattened tree-row
    /// list, preserving the cursor on the same UUID if it still exists.
    pub(super) fn reload_hierarchy(&mut self) {
        let prev_id = self.rows.get(self.tree_cursor).map(|(id, _)| *id);
        match Hierarchy::load(&self.store) {
            Ok(h) => {
                self.hierarchy = h;
                // 3.24 RESRCH-ANSWER (ANSWER-A) — the tree glyphs read these.
                self.refresh_citation_index();
                // 3.23 audit (C1) — the open documents carry the title and
                // on-disk path of their node; a rename, move or type
                // conversion elsewhere in the tree changes both, and a later
                // save through a stale `rel_path` would recreate the old file.
                // Re-resolve every open document by id here, the one place
                // every tree mutation already passes through.
                for doc in [self.opened.as_mut(), self.secondary.as_mut()].into_iter().flatten() {
                    let Some(node) = self.hierarchy.get(doc.id) else { continue };
                    if node.title != doc.title {
                        doc.title = node.title.clone();
                    }
                    if let Some(rel) = node.file.as_ref() {
                        if *rel != doc.rel_path {
                            let old = std::mem::replace(&mut doc.rel_path, rel.clone());
                            // The crash-rescue mirror is keyed by path: move it.
                            crate::crash::context().clear_mirror(&old);
                            if doc.dirty {
                                let (row, col) = doc.textarea.cursor();
                                crate::crash::context().mirror_buffer(
                                    rel.clone(),
                                    crate::crash::DirtyMirror::new(doc.textarea.lines().join("\n"), row, col),
                                );
                            }
                        }
                    }
                }
                // Prune collapsed-state for nodes that no longer exist.
                self.collapsed_nodes
                    .retain(|id| self.hierarchy.get(*id).is_some());
                self.rows = self
                    .hierarchy
                    .flatten_with_collapsed(&self.collapsed_nodes)
                    .into_iter()
                    .map(|(n, d)| (n.id, d))
                    .collect();
                if let Some(id) = prev_id {
                    if let Some(i) = self.rows.iter().position(|(rid, _)| *rid == id) {
                        self.tree_cursor = i;
                    }
                }
                if !self.rows.is_empty() {
                    self.tree_cursor = self.tree_cursor.min(self.rows.len() - 1);
                }
                // Lexicon depends on Places/Characters paragraph titles, so
                // any hierarchy change is potentially a lexicon change.
                //
                // 3.23 (audit P1) — but a save in the manuscript is not: the
                // rebuild reads every dictionary entry through the store and
                // re-parses the Mythology book's inventory into myth.duckdb,
                // which made every Ctrl+S cost O(project). Fingerprint what
                // the build reads and skip it while nothing there changed.
                let fingerprint = super::super::lexicon_build::lexicon_fingerprint(&self.hierarchy, &self.cfg);
                if fingerprint != self.lexicon_fingerprint {
                    let (lex, lang_index) =
                        build_lexicon(&self.hierarchy, &self.cfg, &self.store);
                    self.lexicon = lex;
                    // 1.8.33+ hardening — a rebuilt lexicon invalidates the editor's
                    // per-row lexicon-hit cache (keyed on this generation).
                    self.lexicon_generation = self.lexicon_generation.wrapping_add(1);
                    self.language_entries = lang_index;
                    self.lexicon_fingerprint = fingerprint;
                }
                // 1.8.24 — refresh the status-bar chip counts here (a tree change
                // is the only thing that moves them) so the chips don't rescan the
                // whole hierarchy on every idle repaint.
                self.refresh_chip_caches();
            }
            Err(e) => {
                self.status = format!("hierarchy reload failed: {e}");
            }
        }
    }

    /// Materialise the picked paragraph as a `secondary` OpenedDoc
    /// rendered in the right pane (replacing AI while in similar
    /// mode). Mirrors `load_paragraph`'s body construction; cursor
    /// memory is honoured so re-opening lands where the user left
    /// it (consistent with primary-pane behaviour).
    pub(super) fn load_secondary_paragraph(
        &mut self,
        id: Uuid,
    ) -> std::result::Result<(), String> {
        // 3.26 (audit C2) — during a right-pane key the panes are swapped:
        // un-swap for the load so it replaces the real right pane, not the
        // left one, then swap back for the caller.
        if self.panes_swapped {
            std::mem::swap(&mut self.opened, &mut self.secondary);
            self.panes_swapped = false;
            let r = self.load_secondary_paragraph(id);
            self.panes_swapped = true;
            std::mem::swap(&mut self.opened, &mut self.secondary);
            return r;
        }
        if self.opened.as_ref().is_some_and(|d| d.id == id) {
            return Err("that paragraph is already open in the left pane".into());
        }
        // 3.26 (audit C2) — never replace a right pane holding unsaved edits.
        if let Some(mut sec) = self.secondary.take() {
            if sec.dirty && !sec.read_only {
                if let Err(e) = self.save_doc(&mut sec) {
                    self.secondary = Some(sec);
                    return Err(format!("the right pane could not be saved, so it was kept — {e}"));
                }
            }
            self.secondary = Some(sec);
        }
        let node = self
            .hierarchy
            .get(id)
            .cloned()
            .ok_or_else(|| format!("paragraph {id} not in hierarchy"))?;
        if node.kind != NodeKind::Paragraph {
            return Err(format!("`{}` is not a paragraph", node.title));
        }
        let rel = node
            .file
            .as_ref()
            .ok_or_else(|| format!("paragraph `{}` has no file on disk", node.title))?;
        let abs = self.layout.root.join(rel);
        // 1.2.12+ Phase D follow-up — fall back to bdslib
        // (`store.get_content`) when the on-disk file is
        // missing.  Some paragraphs live only in the
        // document store: the prompts-editor TUI writes
        // to bdslib without touching disk, and the
        // `inkhaven import-*` flows can do the same.  The
        // primary `load_paragraph` errors on missing
        // files; for the secondary slot we'd rather show
        // bdslib content than block the pin entirely.
        // Same fallback the concordance system-book
        // filter validated.
        let body = match std::fs::read_to_string(&abs) {
            Ok(b) => b,
            Err(_) => {
                let bytes = self
                    .store
                    .get_content(node.id)
                    .map_err(|e| {
                        format!(
                            "read {}: missing on disk, and bdslib lookup failed: {e}",
                            abs.display(),
                        )
                    })?;
                let bytes = bytes.ok_or_else(|| {
                    format!(
                        "read {}: missing on disk, no bdslib record either",
                        abs.display(),
                    )
                })?;
                String::from_utf8(bytes).map_err(|e| {
                    format!(
                        "bdslib content for `{}` is not valid UTF-8: {e}",
                        node.title,
                    )
                })?
            }
        };
        let lines = body_to_lines(&body);
        let saved_lines = lines.clone();
        let mut textarea = editor_textarea(lines, self.cfg.editor.tab_width);
        let read_only = self.hierarchy.ancestors(&node).iter().any(|a| {
            a.protected && a.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_HELP)
        });
        let saved_cursor = self.paragraph_cursors.get(&node.id).copied();
        let (init_row, init_col, init_scroll_row, init_scroll_col) = match saved_cursor {
            Some(pc) => {
                let max_row = textarea.lines().len().saturating_sub(1);
                let row = pc.cursor_row.min(max_row);
                let line_len = textarea
                    .lines()
                    .get(row)
                    .map_or(0, |s| s.chars().count());
                let col = pc.cursor_col.min(line_len);
                (row, col, pc.scroll_row.min(max_row), pc.scroll_col)
            }
            None => (0, 0, 0, 0),
        };
        if init_row > 0 || init_col > 0 {
            textarea.move_cursor(CursorMove::Jump(init_row as u16, init_col as u16));
        }
        // 1.2.14+ Phase C.1 — secondary slot also
        // loads its own comments so the split-view
        // overlay paints comments on both panes.
        let comments = super::super::comments::load_from_sidecar(&abs)
            .unwrap_or_else(|_| super::super::comments::CommentsFile::new());
        self.secondary = Some(OpenedDoc {
            id: node.id,
            title: node.title.clone(),
            rel_path: rel.clone(),
            textarea,
            dirty: false,
            scroll_row: init_scroll_row,
            scroll_col: init_scroll_col,
            block_anchor: None,
            block_select_mode: false,
            last_activity: std::time::Instant::now(),
            saved_lines,
            comments,
            loaded_mtime: std::fs::metadata(&abs)
                .and_then(|m| m.modified())
                .ok(),
            split: None,
            search: None,
            read_only,
            correction_baseline: None,
            content_type: node.content_type.clone(),
            typst_diagnostics: Vec::new(),
            typst_diagnostics_checked_at: std::time::Instant::now(),
            typst_diag_last_fired: None,
            // 1.2.12+ — secondary docs (split-view, similar-mode)
            // don't drive the AI resolver; we never call
            // `active_prompt_language` against them.  Leave the
            // detection cache empty.
            detected_language: None,
            detected_language_length: 0,
            highlight_cache: None,
            lex_cache: None,
        });
        self.secondary_focused = false;
        self.status = format!(
            "similar: `{}` opened side-by-side (Tab swaps focus · Ctrl+V S exits)",
            node.title
        );
        Ok(())
    }

    /// Open the per-paragraph goal-setting modal. Pre-fills the
    /// input box with the current `target_words` (if any) so
    /// editing a goal is one keystroke; empty / `0` on Enter
    /// clears the goal.
    pub(super) fn open_paragraph_target_modal(&mut self) {
        // 1.2.4+: when the tree has multi-select active, the
        // modal opens for ALL marked paragraphs and the commit
        // applies the same target to each. Prefill is empty
        // (no single "current" to display across a set).
        if !self.tree_marked.is_empty() {
            self.modal = Modal::ParagraphTarget {
                input: TextInput::new(),
            };
            self.status = format!(
                "paragraph target × {}: type a number, Enter sets all, Esc cancels",
                self.tree_marked.len()
            );
            return;
        }
        let Some(doc) = self.opened.as_ref() else {
            self.status = "view T: no paragraph open".into();
            return;
        };
        let current = self
            .hierarchy
            .get(doc.id)
            .and_then(|n| n.target_words)
            .filter(|n| *n > 0);
        let mut input = TextInput::new();
        if let Some(n) = current {
            for c in n.to_string().chars() {
                input.insert_char(c);
            }
        }
        self.modal = Modal::ParagraphTarget { input };
        self.status =
            "paragraph target: type a number, Enter to set, empty/0 to clear, Esc to cancel"
                .into();
    }

    /// Commit `raw` as the open paragraph's `target_words`. Empty
    /// or `"0"` clears the goal (sets to None). Non-numeric input
    /// surfaces an error and leaves the existing value untouched.
    ///
    /// 1.2.4+: when `tree_marked` is non-empty, the same target
    /// is applied to every marked paragraph instead of the open
    /// one.
    pub(super) fn commit_paragraph_target(&mut self, raw: &str) {
        let new_target: Option<i32> = if raw.is_empty() || raw == "0" {
            None
        } else {
            match raw.parse::<i32>() {
                Ok(n) if n > 0 => Some(n),
                Ok(_) => {
                    self.status = "view T: target must be > 0".into();
                    return;
                }
                Err(_) => {
                    self.status = format!("view T: `{raw}` is not a number");
                    return;
                }
            }
        };
        // Multi-select path: apply the same target to every
        // marked paragraph.
        if !self.tree_marked.is_empty() {
            let ids: Vec<Uuid> = self.tree_marked.iter().copied().collect();
            let mut ok = 0usize;
            let mut fail = 0usize;
            for id in &ids {
                if self.set_paragraph_target_now(*id, new_target).is_ok() {
                    ok += 1;
                } else {
                    fail += 1;
                }
            }
            self.status = match new_target {
                Some(n) => format!(
                    "target {n} set on {ok} paragraph(s){}",
                    if fail > 0 { format!(" · {fail} failed") } else { String::new() }
                ),
                None => format!(
                    "target cleared on {ok} paragraph(s){}",
                    if fail > 0 { format!(" · {fail} failed") } else { String::new() }
                ),
            };
            return;
        }
        let Some(doc) = self.opened.as_ref() else {
            self.status = "view T: paragraph closed during input".into();
            return;
        };
        let id = doc.id;
        match self.set_paragraph_target_now(id, new_target) {
            Ok(()) => {
                self.status = match new_target {
                    Some(n) => format!("paragraph target: {} words", n),
                    None => "paragraph target: cleared".into(),
                };
            }
            Err(e) => self.status = format!("view T: {e}"),
        }
    }

    /// 1.2.8+ — Ctrl+V h. Scan the open paragraph's buffer
    /// for "hidden" characters (tabs, trailing whitespace
    /// lines, CRs) and stamp a status-bar summary. Useful
    /// for spotting import noise from Scrivener / web paste
    /// before it lands in the final manuscript. No buffer
    /// rewrite — visual editor overlay scheduled for 1.2.9.
    pub(super) fn report_hidden_chars(&mut self) {
        let Some(doc) = self.opened.as_ref() else {
            self.status = "hidden chars: no paragraph open".into();
            return;
        };
        let lines = doc.textarea.lines();
        let mut tab_count = 0usize;
        let mut trailing_ws_lines = 0usize;
        let mut cr_count = 0usize;
        for line in lines {
            tab_count += line.chars().filter(|c| *c == '\t').count();
            cr_count += line.chars().filter(|c| *c == '\r').count();
            // Trailing whitespace = ends with space or tab, and is
            // not just an entirely-blank line (those are usually
            // intentional paragraph breaks in typst).
            let trimmed = line.trim_end_matches(|c: char| c == ' ' || c == '\t');
            if !line.is_empty() && trimmed.len() < line.len() && !trimmed.is_empty() {
                trailing_ws_lines += 1;
            }
        }
        if tab_count == 0 && trailing_ws_lines == 0 && cr_count == 0 {
            self.status =
                "hidden chars: clean — no tabs, trailing whitespace, or CRs".into();
        } else {
            self.status = format!(
                "hidden chars: {tab_count} tab(s), {trailing_ws_lines} line(s) with trailing whitespace, {cr_count} CR(s)",
            );
        }
    }

    /// 1.2.8+ — Ctrl+V Shift+S. Print the hierarchy path
    /// from project root to the cursor on the status bar
    /// ("Book ▸ Chapter ▸ Subchapter ▸ Paragraph").  Pane-
    /// aware: in tree pane walks from `rows[tree_cursor]`;
    /// in editor pane walks from `opened.id`; falls through
    /// to the tree row when no doc is open.
    pub(super) fn show_cursor_breadcrumb(&mut self) {
        let cursor_id = match self.focus {
            Focus::Editor => self.opened.as_ref().map(|d| d.id),
            _ => self.rows.get(self.tree_cursor).map(|(id, _)| *id),
        };
        let Some(id) = cursor_id else {
            self.status = "breadcrumb: nothing under cursor".into();
            return;
        };
        let Some(node) = self.hierarchy.get(id) else {
            self.status = "breadcrumb: cursor row missing from hierarchy".into();
            return;
        };
        let mut chain: Vec<&str> = self
            .hierarchy
            .ancestors(node)
            .into_iter()
            .map(|n| n.title.as_str())
            .collect();
        chain.push(node.title.as_str());
        self.status = chain.join(" ▸ ");
    }

    /// Editor pane block builder. Takes a pre-built styled `Line` for
    /// the title so the renderer can mix theme colours into the header
    /// (used for the `L… C…` cursor read-out chip).
    pub(super) fn editor_block_line<'a>(&self, title: Line<'a>) -> Block<'a> {
        let border_color = if self.focus == Focus::Editor {
            let dirty = self.opened.as_ref().is_some_and(|d| d.dirty);
            let ro = self.opened.as_ref().is_some_and(|d| d.read_only);
            if ro {
                self.theme.border_readonly
            } else if dirty {
                self.theme.border_dirty
            } else {
                self.theme.border_saved
            }
        } else {
            self.theme.border_unfocused
        };
        Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(
                Style::default()
                    .fg(border_color)
                    .add_modifier(Modifier::BOLD),
            )
            .style(
                Style::default()
                    .bg(self.theme.pane_bg)
                    .fg(self.theme.pane_fg),
            )
    }

    /// 1.2.13+ Phase B.2 — `[word · POS · translation]`
    /// chip text for the editor footer when the cursor
    /// lands on a Language lexicon hit.  Returns `None`
    /// when:
    ///   * no paragraph is open;
    ///   * the cursor isn't on a lexicon hit;
    ///   * the hit isn't Language-category;
    ///   * the matched form isn't in the entry index
    ///     (pre-Phase-B body with no HJSON block — the
    ///     overlay still lights up but there's no parsed
    ///     data to chip with).
    pub(super) fn language_hit_chip(&self) -> Option<String> {
        if self.language_entries.is_empty() {
            return None;
        }
        let doc = self.opened.as_ref()?;
        let (row, col) = doc.textarea.cursor();
        let lines = doc.textarea.lines();
        let line = lines.get(row)?;
        let hits = self.lexicon.row_hits(line);
        let hit = hits.iter().find(|h| {
            // Lexicon hits are in character (not byte)
            // coordinates; the cursor's `col` from
            // tui-textarea is also character-based.
            col >= h.col_start && col < h.col_end
        })?;
        if hit.category != super::super::lexicon::LexCategory::Language {
            return None;
        }
        let matched: String = line
            .chars()
            .skip(hit.col_start)
            .take(hit.col_end - hit.col_start)
            .collect();
        let entry = self.language_entries.lookup(&matched)?;
        let lemma = entry.word.trim();
        let pos = entry.pos.trim();
        let translation = entry.translation.trim();
        // Chip is best-effort — fields the author hasn't
        // filled in get omitted rather than rendering
        // empty dots that look like a parse error.
        let mut parts: Vec<&str> = Vec::new();
        if !lemma.is_empty() {
            parts.push(lemma);
        }
        if !pos.is_empty() {
            parts.push(pos);
        }
        if !translation.is_empty() {
            parts.push(translation);
        }
        if parts.is_empty() {
            return None;
        }
        Some(format!("[{}]", parts.join(" · ")))
    }

    /// 1.4.8+ TERMS-1 — footer chip when the cursor sits on a banned synonym:
    /// `terms: "auth token" → use "access token"`. Honours the overlay toggle.
    pub(super) fn terms_hit_chip(&self) -> Option<String> {
        // The overlay must be active (master style toggle on + terms toggle on).
        let style_on = self
            .style_warnings_toggle
            .unwrap_or(self.cfg.editor.style_warnings.enabled);
        if !style_on || !self.terms_overlay_toggle.unwrap_or(true) {
            return None;
        }
        let doc = self.opened.as_ref()?;
        let (row, col) = doc.textarea.cursor();
        let lines = doc.textarea.lines();
        let line = lines.get(row)?;
        // 3.26 (audit P1) — the renderer's cached detector, not a fresh one per
        // frame (that re-read every Glossary paragraph and opened the Inner
        // Socrates database on each redraw). The editor pane fills the cache
        // when the overlay is on; until then there is simply no chip.
        let detector = self.glossary_detector_cache.as_ref()?;
        if detector.is_empty() {
            return None;
        }
        let (synonym, canonical) = detector.hint_at(line, col)?;
        Some(format!("terms: \"{synonym}\" → use \"{canonical}\""))
    }

    /// Compute the editor-pane goal footer text from the open
    /// doc + its node metadata. Returns `(breadcrumb, words,
    /// target)` when a goal is set, otherwise `None`. The
    /// breadcrumb is the human-readable title chain
    /// ("My book › Chapter one › The morning") rather than the
    /// slug path — slugs are stale after a rename until we
    /// re-derive them, and users think in titles anyway.
    pub(super) fn editor_goal_footer_text(&self) -> Option<(String, i64, i64)> {
        let doc = self.opened.as_ref()?;
        let node = self.hierarchy.get(doc.id)?;
        let target = node.target_words.filter(|n| *n > 0)? as i64;
        // Count live in-memory text via the same algorithm the
        // save path uses so the footer matches what the save
        // event will record.
        let body = doc.textarea.lines().join("\n");
        let words = crate::progress::count_words(&body);
        let breadcrumb = self.title_breadcrumb(node.id);
        Some((breadcrumb, words, target))
    }

    /// 1.2.14+ Phase Q.2 — snippet expansion driver.
    /// Fires from `handle_editor_key_inner` after
    /// the textarea has processed a trigger
    /// character (whitespace or sentence-ending
    /// punctuation).  Looks back from the cursor
    /// for a configured trigger; if found, deletes
    /// the trigger string from the buffer and
    /// inserts the resolved expansion in its
    /// place.  The triggering non-word character
    /// is left in place — typing `\dt ` produces
    /// `<date> ` with the space intact.
    pub(super) fn maybe_expand_snippet(&mut self) {
        // Short-circuits, in order of cheapest:
        if !self.cfg.editor.snippets.enabled {
            return;
        }
        if self.cfg.editor.snippets.triggers.is_empty() {
            return;
        }
        let Some(doc) = self.opened.as_ref() else {
            return;
        };
        if doc.read_only {
            return;
        }
        let (cursor_row, cursor_col) = doc.textarea.cursor();
        let lines = doc.textarea.lines();
        let Some(line) = lines.get(cursor_row) else {
            return;
        };
        let line_chars: Vec<char> = line.chars().collect();
        if cursor_col == 0 {
            // Cursor sits at column 0 — either the
            // textarea just inserted a newline (the
            // trigger char IS the newline; we want
            // to inspect the END of the previous
            // line) or no preceding chars exist.
            // For newline-driven expansion, look at
            // the previous line.
            return;
        }
        // The trigger char that fired us sits at
        // `line_chars[cursor_col - 1]`.  Look at
        // everything BEFORE that char for the
        // trigger string.
        let before_trigger_char: String =
            line_chars[..cursor_col.saturating_sub(1)]
                .iter()
                .collect();
        let triggers = &self.cfg.editor.snippets.triggers;
        let Some((trigger_str, body)) =
            super::super::snippets::find_trigger(&before_trigger_char, triggers)
        else {
            return;
        };
        let trigger_chars = trigger_str.chars().count();
        if trigger_chars == 0 || trigger_chars > cursor_col.saturating_sub(1) {
            return;
        }
        // Build the expansion context from the open
        // paragraph's metadata + selection.
        let paragraph_title = doc.title.clone();
        let paragraph_slug = self
            .hierarchy
            .get(doc.id)
            .map(|n| n.slug.clone())
            .unwrap_or_default();
        let selection_text = read_selection_text(&doc.textarea);
        let author = super::super::comments::resolve_author(
            self.cfg.editor.comment_author.as_deref(),
        );
        let ctx = super::super::snippets::ExpansionContext {
            paragraph_title,
            paragraph_slug,
            selection: selection_text,
            author,
        };
        // 1.2.16+ Phase P.6 — switched from the
        // pure `expand_placeholders` to the
        // plan-producing `analyse`.  Three cases:
        //
        //   * `Literal(s)` with the `\x00bund:`
        //     sentinel → eval the Bund program,
        //     substitute the result.
        //   * `Literal(s)` plain → today's behaviour
        //     ({cursor} split + atomic paste).
        //   * `Picker { head, kind, tail }` → paste
        //     head, open the SnippetPicker modal,
        //     stash tail.
        let plan = super::super::snippets::analyse(body, &ctx);

        // 3.23 (audit S2) — a `bund:` snippet is a program from the project's
        // `inkhaven.hjson`. It runs under the same trust decision as the
        // project's Script nodes and bootstrap: not trusted → nothing is
        // evaluated, the trigger text stays, the status line says why.
        if let super::super::snippets::ExpansionPlan::Literal(s) = &plan {
            if s.starts_with("\x00bund:")
                && !crate::scripting::scripts_trusted_for(self.store.project_root())
            {
                self.status = "bund snippet not run — this project is not trusted \
                               (run `inkhaven trust --grant` after auditing inkhaven.hjson)"
                    .to_string();
                return;
            }
        }

        // Mutate the textarea: delete trigger chars
        // backward from `cursor_col - 1`.  The
        // triggering non-word char at
        // `cursor_col - 1` stays in place.
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        use tui_textarea::CursorMove;
        doc.textarea.move_cursor(CursorMove::Back);
        for _ in 0..trigger_chars {
            doc.textarea.move_cursor(CursorMove::Back);
        }
        doc.textarea.start_selection();
        for _ in 0..trigger_chars {
            doc.textarea.move_cursor(CursorMove::Forward);
        }
        doc.textarea.cut();

        match plan {
            super::super::snippets::ExpansionPlan::Literal(s) => {
                let expansion = if let Some(program) = s.strip_prefix("\x00bund:") {
                    // Synchronous Bund eval.  On
                    // error, fall back to a status-
                    // bar warning + insert nothing
                    // (the trigger has been
                    // consumed; user re-types
                    // explicitly).
                    match self.scripting_eval(program) {
                        Ok(output) => match output.top {
                            Some(v) => crate::scripting::format_value(&v),
                            None => output.stdout,
                        },
                        Err(e) => {
                            self.status =
                                format!("bund snippet failed: {e}");
                            return;
                        }
                    }
                } else {
                    s
                };
                self.paste_expansion_with_cursor_marker(&expansion);
            }
            super::super::snippets::ExpansionPlan::Picker {
                head,
                kind,
                tail,
            } => {
                // Paste the head now.
                if !head.is_empty() {
                    doc.textarea.set_yank_text(head);
                    doc.textarea.paste();
                }
                doc.dirty = true;
                // Open the picker.  Modal completion
                // inserts the picked entry's title +
                // `tail`.
                self.open_snippet_picker(kind, tail);
                return;
            }
        }
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        doc.dirty = true;
    }

    /// 1.2.16+ Phase P.6 — open a picker modal mid-
    /// snippet-expansion.  Enumerates entries in
    /// the relevant system book (Characters /
    /// Places / Artefacts), seeds the modal's
    /// candidates, captures `tail` as the text to
    /// insert after the user's pick.
    pub(super) fn open_snippet_picker(
        &mut self,
        kind: super::super::snippets::SnippetPickerKind,
        tail: String,
    ) {
        use crate::store::{NodeKind, SYSTEM_TAG_ARTEFACTS, SYSTEM_TAG_CHARACTERS, SYSTEM_TAG_PLACES};
        let system_tag = match kind {
            super::super::snippets::SnippetPickerKind::Char => SYSTEM_TAG_CHARACTERS,
            super::super::snippets::SnippetPickerKind::Place => SYSTEM_TAG_PLACES,
            super::super::snippets::SnippetPickerKind::Artefact => SYSTEM_TAG_ARTEFACTS,
        };
        // Find the system-book root.
        let Some(book_root) = self.hierarchy.iter().find(|n| {
            n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(system_tag)
        }) else {
            self.status = format!(
                "snippet: `{}` system book not found — picker skipped (literal placeholder + tail inserted)",
                kind.label(),
            );
            self.paste_expansion_with_cursor_marker(&format!(
                "{{{}}}{tail}",
                match kind {
                    super::super::snippets::SnippetPickerKind::Char => "char_lookup",
                    super::super::snippets::SnippetPickerKind::Place => "place_lookup",
                    super::super::snippets::SnippetPickerKind::Artefact => "artefact_lookup",
                }
            ));
            if let Some(doc) = self.opened.as_mut() {
                doc.dirty = true;
            }
            return;
        };
        let candidates: Vec<String> = self
            .hierarchy
            .collect_subtree(book_root.id)
            .into_iter()
            .filter_map(|id| self.hierarchy.get(id))
            .filter(|n| n.kind == NodeKind::Paragraph)
            .map(|n| n.title.clone())
            .collect();
        if candidates.is_empty() {
            self.status = format!(
                "snippet: `{}` system book is empty — picker skipped (literal placeholder + tail inserted)",
                kind.label(),
            );
            self.paste_expansion_with_cursor_marker(&format!(
                "{{{}}}{tail}",
                match kind {
                    super::super::snippets::SnippetPickerKind::Char => "char_lookup",
                    super::super::snippets::SnippetPickerKind::Place => "place_lookup",
                    super::super::snippets::SnippetPickerKind::Artefact => "artefact_lookup",
                }
            ));
            if let Some(doc) = self.opened.as_mut() {
                doc.dirty = true;
            }
            return;
        }
        let matches: Vec<usize> = (0..candidates.len()).collect();
        self.modal = super::super::modal::Modal::SnippetPicker {
            kind,
            input: super::super::input::TextInput::new(),
            candidates,
            matches,
            cursor: 0,
            tail,
        };
        self.status = format!(
            "snippet: pick a {} (↑↓ select · Enter commit · Esc cancel)",
            kind.label(),
        );
    }

    /// 1.2.16+ Phase P.6 — modal-local key handler
    /// for the snippet picker.  Returns true if the
    /// modal consumed the key.
    pub(super) fn handle_snippet_picker_key(
        &mut self,
        key: crossterm::event::KeyEvent,
    ) -> bool {
        use crossterm::event::KeyCode;
        let super::super::modal::Modal::SnippetPicker {
            kind,
            input,
            candidates,
            matches,
            cursor,
            tail,
        } = &mut self.modal
        else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                // Cancel — insert literal
                // placeholder + tail so the user
                // can recover.
                let placeholder = match kind {
                    super::super::snippets::SnippetPickerKind::Char => "{char_lookup}",
                    super::super::snippets::SnippetPickerKind::Place => "{place_lookup}",
                    super::super::snippets::SnippetPickerKind::Artefact => "{artefact_lookup}",
                };
                let restore = format!("{placeholder}{tail}");
                self.modal = super::super::modal::Modal::None;
                self.paste_expansion_with_cursor_marker(&restore);
                if let Some(doc) = self.opened.as_mut() {
                    doc.dirty = true;
                }
                self.status = "snippet picker cancelled".into();
                true
            }
            KeyCode::Enter => {
                if matches.is_empty() {
                    return true;
                }
                let Some(idx) = matches.get(*cursor).copied() else {
                    return true;
                };
                let Some(name) = candidates.get(idx).cloned() else {
                    return true;
                };
                let tail_copy = tail.clone();
                self.modal = super::super::modal::Modal::None;
                self.paste_expansion_with_cursor_marker(&format!("{name}{tail_copy}"));
                if let Some(doc) = self.opened.as_mut() {
                    doc.dirty = true;
                }
                self.status = "snippet expansion complete".into();
                true
            }
            KeyCode::Up => {
                if *cursor > 0 {
                    *cursor -= 1;
                }
                true
            }
            KeyCode::Down => {
                if !matches.is_empty() && *cursor + 1 < matches.len() {
                    *cursor += 1;
                }
                true
            }
            KeyCode::Char(_)
            | KeyCode::Delete
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Home
            | KeyCode::End => {
                if !super::handle_text_input_key(input, key) {
                    return true;
                }
                let filter = input.as_str().to_lowercase();
                *matches = candidates
                    .iter()
                    .enumerate()
                    .filter(|(_, name)| name.to_lowercase().contains(&filter))
                    .map(|(i, _)| i)
                    .collect();
                if *cursor >= matches.len() {
                    *cursor = matches.len().saturating_sub(1);
                }
                true
            }
            KeyCode::Backspace => {
                super::handle_text_input_key(input, key);
                let filter = input.as_str().to_lowercase();
                *matches = candidates
                    .iter()
                    .enumerate()
                    .filter(|(_, name)| name.to_lowercase().contains(&filter))
                    .map(|(i, _)| i)
                    .collect();
                if *cursor >= matches.len() {
                    *cursor = matches.len().saturating_sub(1);
                }
                true
            }
            _ => false,
        }
    }

    /// 1.2.16+ Phase P.6 — extracted helper.  Paste
    /// the fully-resolved `expansion` into the
    /// editor, splitting at the first `{cursor}`
    /// marker so the cursor lands inside the
    /// snippet when one is present.  Snippets
    /// without `{cursor}` paste atomically.
    fn paste_expansion_with_cursor_marker(&mut self, expansion: &str) {
        let Some(doc) = self.opened.as_mut() else {
            return;
        };
        use tui_textarea::CursorMove;
        if let Some((head, tail)) = expansion.split_once("{cursor}") {
            if !head.is_empty() {
                doc.textarea.set_yank_text(head.to_string());
                doc.textarea.paste();
            }
            let cursor_after_head = doc.textarea.cursor();
            if !tail.is_empty() {
                doc.textarea.set_yank_text(tail.to_string());
                doc.textarea.paste();
            }
            doc.textarea.move_cursor(CursorMove::Jump(
                cursor_after_head.0 as u16,
                cursor_after_head.1 as u16,
            ));
        } else {
            doc.textarea.set_yank_text(expansion.to_string());
            doc.textarea.paste();
        }
    }
}

/// 1.2.14+ Phase Q.2 — pull the active selection
/// text out of the textarea.  Returns an empty
/// string when there's no selection (matches the
/// `{selection}` placeholder's documented
/// "empty when none" semantics).
fn read_selection_text(textarea: &tui_textarea::TextArea<'static>) -> String {
    let Some(((r1, c1), (r2, c2))) = textarea.selection_range() else {
        return String::new();
    };
    let lines = textarea.lines();
    if r1 == r2 {
        // Single-line selection.
        let Some(line) = lines.get(r1) else {
            return String::new();
        };
        let chars: Vec<char> = line.chars().collect();
        let (s, e) = if c1 <= c2 { (c1, c2) } else { (c2, c1) };
        let s = s.min(chars.len());
        let e = e.min(chars.len());
        return chars[s..e].iter().collect();
    }
    // Multi-line selection.
    let mut out = String::new();
    for r in r1..=r2 {
        let Some(line) = lines.get(r) else { break; };
        let chars: Vec<char> = line.chars().collect();
        let start = if r == r1 { c1 } else { 0 };
        let end = if r == r2 { c2 } else { chars.len() };
        let s = start.min(chars.len());
        let e = end.min(chars.len());
        out.extend(chars[s..e].iter());
        if r != r2 {
            out.push('\n');
        }
    }
    out
}

/// Undo depth of an editor buffer. tui-textarea's default is 50 edits — one
/// per keystroke, i.e. less than a sentence of typing before `Ctrl+U` stops.
pub(super) const EDITOR_UNDO_DEPTH: usize = 1000;

/// The settings every editor-pane buffer must carry: `Tab` indents by
/// `editor.tab_width` (soft tabs, as the config documents) and the undo
/// history is deep enough for real writing. Every site that builds a
/// `TextArea` for the editor pane goes through this (or [`editor_textarea`]).
pub(super) fn configure_editor_textarea(ta: &mut TextArea<'static>, tab_width: usize) {
    ta.set_tab_length(tab_width.clamp(1, 16) as u8);
    ta.set_max_histories(EDITOR_UNDO_DEPTH);
}

/// A fully configured editor-pane buffer over `lines`.
pub(super) fn editor_textarea(lines: Vec<String>, tab_width: usize) -> TextArea<'static> {
    let mut ta = TextArea::new(lines);
    ta.set_cursor_line_style(Style::default().add_modifier(Modifier::REVERSED));
    ta.set_line_number_style(Style::default().fg(Color::DarkGray));
    configure_editor_textarea(&mut ta, tab_width);
    ta
}

/// Delete the cursor's whole line — content plus its newline — so the next
/// line takes its place. On the last line the content is cleared and the (now
/// empty) line remains. The yank buffer is preserved. Returns whether the
/// buffer changed. Shared by `Ctrl+D` and the Bund word `ink.editor.delete_line`.
pub(super) fn delete_whole_line(ta: &mut TextArea<'static>) -> bool {
    let saved_yank = ta.yank_text();
    let (row, _) = ta.cursor();
    let was_empty = ta.lines().get(row).is_some_and(|l| l.is_empty());
    ta.move_cursor(CursorMove::Head);
    let mut changed = false;
    // On an empty line `delete_line_by_end` already swallows the newline (it
    // falls through to "delete next char"), and a second delete would then eat
    // the following line's first character — so clear content only when there
    // is some, and let the single `delete_next_char` take the newline.
    if !was_empty {
        changed |= ta.delete_line_by_end();
    }
    changed |= ta.delete_next_char();
    ta.set_yank_text(saved_yank);
    changed
}

/// 3.19 — the chord set every multi-line text box shares: the HJSON config
/// editor and the comment editor call this for everything that is not their
/// own command key; the paragraph editor applies the same bindings in
/// `handle_editor_key_inner` on top of its paragraph-only features (auto-pair,
/// snippets, search, block select). Arrows / `Home` / `End` / `PgUp` / `PgDn`
/// move (with `Shift` extending the selection; a page is `page` rows),
/// `Ctrl+U` / `Ctrl+Y` undo / redo, `Ctrl+K` / `Ctrl+C` / `Ctrl+P` cut / copy /
/// paste through the system clipboard when there is one, `Ctrl+A` selects all,
/// `Ctrl+D` / `Ctrl+E` / `Ctrl+W` delete the line / to its end / to its start
/// (yank buffer preserved), `Ctrl+Home` / `Ctrl+End` jump to the buffer ends,
/// `Ctrl+←` / `Ctrl+→` by word, `Ctrl+Backspace` deletes a word; anything
/// else is plain typing (`input_without_shortcuts`, so tui-textarea's emacs
/// defaults never fire).
pub(super) fn textarea_edit_key(
    textarea: &mut TextArea<'static>,
    key: KeyEvent,
    clipboard: Option<&mut arboard::Clipboard>,
    page: usize,
) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    if !alt && !ctrl {
        let (cmove, times) = match key.code {
            KeyCode::Up => (Some(CursorMove::Up), 1),
            KeyCode::Down => (Some(CursorMove::Down), 1),
            KeyCode::Left => (Some(CursorMove::Back), 1),
            KeyCode::Right => (Some(CursorMove::Forward), 1),
            KeyCode::Home => (Some(CursorMove::Head), 1),
            KeyCode::End => (Some(CursorMove::End), 1),
            KeyCode::PageUp => (Some(CursorMove::Up), page.max(1)),
            KeyCode::PageDown => (Some(CursorMove::Down), page.max(1)),
            _ => (None, 0),
        };
        if let Some(m) = cmove {
            if shift {
                if textarea.selection_range().is_none() {
                    textarea.start_selection();
                }
            } else {
                textarea.cancel_selection();
            }
            for _ in 0..times {
                textarea.move_cursor(m);
            }
            return;
        }
    }
    if ctrl {
        match key.code {
            KeyCode::Char('u') | KeyCode::Char('U') if !shift => {
                textarea.undo();
                return;
            }
            KeyCode::Char('y') | KeyCode::Char('Y') if !shift => {
                textarea.redo();
                return;
            }
            KeyCode::Char('k') | KeyCode::Char('K') if !shift => {
                if textarea.cut() {
                    if let Some(cb) = clipboard {
                        let _ = cb.set_text(textarea.yank_text());
                    }
                }
                return;
            }
            KeyCode::Char('c') | KeyCode::Char('C') if !shift => {
                textarea.copy();
                let text = textarea.yank_text();
                if !text.is_empty() {
                    if let Some(cb) = clipboard {
                        let _ = cb.set_text(text);
                    }
                }
                return;
            }
            KeyCode::Char('p') | KeyCode::Char('P') if !shift => {
                if let Some(cb) = clipboard {
                    if let Ok(text) = cb.get_text() {
                        textarea.set_yank_text(text);
                    }
                }
                textarea.paste();
                return;
            }
            KeyCode::Char('a') | KeyCode::Char('A') if !shift => {
                textarea.select_all();
                return;
            }
            KeyCode::Char('d') | KeyCode::Char('D') if !shift => {
                delete_whole_line(textarea);
                return;
            }
            KeyCode::Char('e') | KeyCode::Char('E') if !shift => {
                let yank = textarea.yank_text();
                textarea.delete_line_by_end();
                textarea.set_yank_text(yank);
                return;
            }
            KeyCode::Char('w') | KeyCode::Char('W') if !shift => {
                let yank = textarea.yank_text();
                textarea.delete_line_by_head();
                textarea.set_yank_text(yank);
                return;
            }
            KeyCode::Home => {
                textarea.move_cursor(CursorMove::Top);
                return;
            }
            KeyCode::End => {
                textarea.move_cursor(CursorMove::Bottom);
                return;
            }
            KeyCode::Left => {
                textarea.move_cursor(CursorMove::WordBack);
                return;
            }
            KeyCode::Right => {
                textarea.move_cursor(CursorMove::WordForward);
                return;
            }
            KeyCode::Backspace => {
                textarea.delete_word();
                return;
            }
            _ => {}
        }
    }
    let input: tui_textarea::Input = key.into();
    textarea.input_without_shortcuts(input);
}

#[cfg(test)]
mod textarea_chord_tests {
    use super::textarea_edit_key;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tui_textarea::{CursorMove, TextArea};

    fn ta(lines: &[&str]) -> TextArea<'static> {
        TextArea::new(lines.iter().map(|s| s.to_string()).collect())
    }
    fn key(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn ctrl_d_removes_the_line_even_when_empty() {
        let mut t = ta(&["alpha", "", "gamma"]);
        t.move_cursor(CursorMove::Jump(1, 0));
        textarea_edit_key(&mut t, key(KeyCode::Char('d'), KeyModifiers::CONTROL), None, 5);
        assert_eq!(t.lines(), &["alpha", "gamma"]);
    }

    #[test]
    fn page_keys_move_by_the_page_and_shift_selects() {
        let lines: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        let mut t = TextArea::new(lines);
        textarea_edit_key(&mut t, key(KeyCode::PageDown, KeyModifiers::NONE), None, 10);
        assert_eq!(t.cursor().0, 10);
        textarea_edit_key(&mut t, key(KeyCode::PageDown, KeyModifiers::SHIFT), None, 10);
        assert_eq!(t.cursor().0, 20);
        assert!(t.selection_range().is_some());
        textarea_edit_key(&mut t, key(KeyCode::Up, KeyModifiers::NONE), None, 10);
        assert!(t.selection_range().is_none(), "a plain move cancels the selection");
        assert_eq!(t.cursor().0, 19);
    }

    #[test]
    fn cut_copy_paste_and_kills_keep_the_yank_contract() {
        let mut t = ta(&["hello world"]);
        t.move_cursor(CursorMove::Jump(0, 6));
        textarea_edit_key(&mut t, key(KeyCode::Char('a'), KeyModifiers::CONTROL), None, 5);
        textarea_edit_key(&mut t, key(KeyCode::Char('c'), KeyModifiers::CONTROL), None, 5);
        assert_eq!(t.yank_text(), "hello world");
        // Line-targeted deletes must not clobber the yank buffer.
        t.cancel_selection();
        t.move_cursor(CursorMove::Jump(0, 6));
        textarea_edit_key(&mut t, key(KeyCode::Char('e'), KeyModifiers::CONTROL), None, 5);
        assert_eq!(t.lines(), &["hello "]);
        assert_eq!(t.yank_text(), "hello world");
        textarea_edit_key(&mut t, key(KeyCode::Char('p'), KeyModifiers::CONTROL), None, 5);
        assert_eq!(t.lines(), &["hello hello world"]);
        textarea_edit_key(&mut t, key(KeyCode::Char('u'), KeyModifiers::CONTROL), None, 5);
        assert_eq!(t.lines(), &["hello "]);
    }

    #[test]
    fn plain_typing_and_ctrl_letters_outside_the_table() {
        let mut t = ta(&[""]);
        textarea_edit_key(&mut t, key(KeyCode::Char('x'), KeyModifiers::NONE), None, 5);
        // Emacs defaults are off: Ctrl+N is not "next line", Ctrl+H not backspace.
        textarea_edit_key(&mut t, key(KeyCode::Char('h'), KeyModifiers::CONTROL), None, 5);
        assert_eq!(t.lines(), &["x"]);
    }
}

#[cfg(test)]
mod editor_buffer_tests {
    use super::{configure_editor_textarea, delete_whole_line, editor_textarea, EDITOR_UNDO_DEPTH};
    use tui_textarea::{CursorMove, TextArea};

    fn ta(lines: &[&str]) -> TextArea<'static> {
        TextArea::new(lines.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn delete_whole_line_removes_a_middle_line_and_its_newline() {
        let mut t = ta(&["alpha", "beta", "gamma"]);
        t.move_cursor(CursorMove::Jump(1, 2));
        assert!(delete_whole_line(&mut t));
        assert_eq!(t.lines(), &["alpha", "gamma"]);
        assert_eq!(t.cursor(), (1, 0));
    }

    #[test]
    fn delete_whole_line_on_an_empty_line_keeps_the_next_line_intact() {
        let mut t = ta(&["alpha", "", "gamma"]);
        t.move_cursor(CursorMove::Jump(1, 0));
        assert!(delete_whole_line(&mut t));
        assert_eq!(t.lines(), &["alpha", "gamma"]);
    }

    #[test]
    fn delete_whole_line_on_the_last_line_clears_it() {
        let mut t = ta(&["alpha", "beta"]);
        t.move_cursor(CursorMove::Jump(1, 3));
        assert!(delete_whole_line(&mut t));
        assert_eq!(t.lines(), &["alpha", ""]);
        // A lone empty last line: nothing to do, nothing reported.
        assert!(!delete_whole_line(&mut t));
        assert_eq!(t.lines(), &["alpha", ""]);
    }

    #[test]
    fn delete_whole_line_preserves_the_yank_buffer() {
        let mut t = ta(&["alpha", "beta"]);
        t.set_yank_text("kept");
        delete_whole_line(&mut t);
        assert_eq!(t.yank_text(), "kept");
    }

    #[test]
    fn editor_textarea_honours_tab_width_and_deepens_undo() {
        let t = editor_textarea(vec!["".into()], 2);
        assert_eq!(t.tab_length(), 2);
        assert_eq!(t.max_histories(), EDITOR_UNDO_DEPTH);
        let mut t = ta(&[""]);
        configure_editor_textarea(&mut t, 0);
        assert_eq!(t.tab_length(), 1, "tab_width 0 is clamped, never a dead Tab key");
        configure_editor_textarea(&mut t, 99);
        assert_eq!(t.tab_length(), 16);
    }

    #[test]
    fn tab_key_inserts_tab_width_spaces() {
        let mut t = editor_textarea(vec!["".into()], 2);
        let input: tui_textarea::Input = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        )
        .into();
        t.input_without_shortcuts(input);
        assert_eq!(t.lines()[0], "  ");
    }

    #[test]
    fn undo_covers_a_typed_sentence() {
        let mut t = editor_textarea(vec!["".into()], 2);
        let sentence = "The quick brown fox jumps over the lazy dog and keeps on running far away.";
        for c in sentence.chars() {
            t.insert_char(c);
        }
        for _ in 0..sentence.chars().count() {
            t.undo();
        }
        assert_eq!(t.lines()[0], "");
    }
}
