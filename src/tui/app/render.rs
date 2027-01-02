//! Rendering core for `App`. Houses the `draw_modal` dispatcher
//! (the big match that routes each `Modal` variant to its painter)
//! and the `render_template` text-substitution helper. The actual
//! painters live in two child sub-modules — see `modals` for
//! every `draw_*_modal` (overlays, pickers, prompts) and `panes`
//! for the four pane painters + status / footer / search chrome.
//! Originally extracted from `tui::app` in 1.2.7 Phase 3; further
//! split in Phase 4.

mod modals;
mod panes;

// 1.8.33+ — shared buffer-hash helper (editor caches + POV chip use one hasher).
pub(in crate::tui::app) use panes::buffer_content_hash;

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};


use crate::store::InsertPosition;

use super::super::modal::Modal;

/// Smallest frame on which a modal is painted at all (see `draw_modal`).
pub(in crate::tui::app) const MODAL_MIN_WIDTH: u16 = 32;
pub(in crate::tui::app) const MODAL_MIN_HEIGHT: u16 = 8;

impl super::App {

    pub(super) fn render_template(&self, template: &str) -> String {
        let selection = self.current_selection_or_paragraph();
        let context = self.current_context_breadcrumb();
        template
            .replace("{{selection}}", &selection)
            .replace("{{context}}", &context)
            .trim()
            .to_string()
    }

    pub(super) fn draw_modal(&mut self, f: &mut ratatui::Frame, area: Rect) {
        // 3.19 — a frame too small for any panel: draw a one-line notice
        // instead of letting a clipped overlay index outside the buffer
        // (every painter below fits its rect to `area`, but their inner
        // layouts assume at least this much room).
        if area.width < MODAL_MIN_WIDTH || area.height < MODAL_MIN_HEIGHT {
            if matches!(self.modal, Modal::None) {
                return;
            }
            let rect = Rect {
                x: area.x,
                y: area.y + area.height / 2,
                width: area.width,
                height: 1.min(area.height),
            };
            f.render_widget(ratatui::widgets::Clear, rect);
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    " window too small for this panel · enlarge it or press Esc ",
                    Style::default()
                        .fg(self.theme.modal_border)
                        .add_modifier(Modifier::BOLD),
                ))),
                rect,
            );
            return;
        }
        // The file picker needs a much larger panel than the fixed
        // 80-wide / 8-high box used for confirms — give it its own renderer.
        if let Modal::FilePicker(picker) = &self.modal {
            self.draw_file_picker_modal(f, area, picker);
            return;
        }
        if let Modal::QuickRef { focus, scroll } = &self.modal {
            self.draw_quickref_modal(f, area, *focus, *scroll);
            return;
        }
        if matches!(self.modal, Modal::Credits { .. }) {
            self.draw_credits_modal(f, area);
            return;
        }
        if let Modal::BookInfo { scroll } = &self.modal {
            self.draw_book_info_modal(f, area, *scroll);
            return;
        }
        if let Modal::CostDashboard { scroll } = &self.modal {
            self.draw_cost_dashboard_modal(f, area, *scroll);
            return;
        }
        if let Modal::LlmPicker { .. } = &self.modal {
            self.draw_llm_picker_modal(f, area);
            return;
        }
        if let Modal::StructuralTypePicker { .. } = &self.modal {
            self.draw_structural_type_picker_modal(f, area);
            return;
        }
        if let Modal::PoemFormPicker { .. } = &self.modal {
            self.draw_poem_form_picker_modal(f, area);
            return;
        }
        if let Modal::VerseTranslationView { .. } = &self.modal {
            self.draw_verse_translation_modal(f, area);
            return;
        }
        if let Modal::TranslationLanguagePicker { .. } = &self.modal {
            self.draw_translation_picker_modal(f, area);
            return;
        }
        if let Modal::ThreadsPicker { .. } = &self.modal {
            self.draw_threads_picker_modal(f, area);
            return;
        }
        if let Modal::ThreadWeaveView { .. } = &self.modal {
            self.draw_thread_weave_modal(f, area);
            return;
        }
        if let Modal::ThreadDoctor { .. } = &self.modal {
            self.draw_thread_doctor_modal(f, area);
            return;
        }
        if let Modal::DoctorPanel { .. } = &self.modal {
            self.draw_doctor_panel_modal(f, area);
            return;
        }
        if let Modal::SnippetPicker { .. } = &self.modal {
            self.draw_snippet_picker_modal(f, area);
            return;
        }
        if let Modal::Journal { .. } = &self.modal {
            self.draw_journal_modal(f, area);
            return;
        }
        if let Modal::TtsVoicePicker { .. } = &self.modal {
            self.draw_tts_voice_picker_modal(f, area);
            return;
        }
        if let Modal::ReaderPace { .. } = &self.modal {
            self.draw_reader_pace_modal(f, area);
            return;
        }
        if let Modal::CommentEditor { .. } = &self.modal {
            self.draw_comment_editor_modal(f, area);
            return;
        }
        if let Modal::CommentsPanel { .. } = &self.modal {
            self.draw_comments_panel_modal(f, area);
            return;
        }
        if let Modal::FootnoteEditor { .. } = &self.modal {
            self.draw_footnote_editor_modal(f, area);
            return;
        }
        if let Modal::ProjectGoalModal { .. } = &self.modal {
            self.draw_project_goal_modal(f, area);
            return;
        }
        if let Modal::StyleTransferPicker { .. } = &self.modal {
            self.draw_style_transfer_picker_modal(f, area);
            return;
        }
        if let Modal::ImagePicker { .. } = &self.modal {
            self.draw_image_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ImagePreview { .. }) {
            self.draw_image_preview_modal(f, area);
            return;
        }
        if let Modal::FunctionPicker { .. } = &self.modal {
            self.draw_function_picker_modal(f, area);
            return;
        }
        if let Modal::StatusFilter { .. } = &self.modal {
            self.draw_status_filter_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::BundPane { .. }) {
            self.draw_bund_pane_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ScriptPicker { .. }) {
            self.draw_script_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SimilarPicker { .. }) {
            self.draw_similar_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Thesaurus { .. }) {
            self.draw_thesaurus_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Progress { .. }) {
            self.draw_progress_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::FactCard { .. }) {
            self.draw_fact_card_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::GlossCard { .. }) {
            self.draw_gloss_card_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::GoalsEditor { .. }) {
            self.draw_goals_editor_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SnapshotDiff { .. }) {
            self.draw_snapshot_diff_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::LinkPicker { .. }) {
            self.draw_link_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::BacklinkPicker { .. }) {
            self.draw_backlink_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::BookmarkPicker { .. }) {
            self.draw_bookmark_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Conversations { .. }) {
            self.draw_conversations_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::FuzzyParagraphPicker { .. }) {
            self.draw_fuzzy_paragraph_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::CitePicker { .. }) {
            self.draw_cite_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::UniversePicker { .. }) {
            self.draw_universe_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::XrefPicker { .. }) {
            self.draw_xref_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SnippetIncludePicker { .. }) {
            self.draw_snippet_include_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SnippetsOverview { .. }) {
            self.draw_snippets_overview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::CommandPalette { .. }) {
            self.draw_command_palette_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::KillRingPicker { .. }) {
            self.draw_kill_ring_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ShellPane { .. }) {
            self.draw_shell_pane_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::HjsonEditor { .. }) {
            self.draw_hjson_editor_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::WritingStreakHeatmap { .. }) {
            self.draw_writing_streak_heatmap(f, area);
            return;
        }
        if matches!(self.modal, Modal::Concordance { .. }) {
            self.draw_concordance_modal(f, area);
            return;
        }

        if matches!(self.modal, Modal::FactsSearch { .. }) {
            self.draw_facts_search_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ReplaceReview { .. }) {
            self.draw_replace_review_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ImpositionPreview { .. }) {
            self.draw_imposition_preview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SubmissionsTracker { .. }) {
            self.draw_submissions_tracker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SubmissionGenPicker { .. }) {
            self.draw_submission_gen_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::PlanOutline { .. }) {
            self.draw_plan_outline_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Outline) {
            self.draw_outline_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::DialogueFingerprint { .. }) {
            self.draw_dialogue_fingerprint_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::CharacterArc { .. }) {
            self.draw_character_arc_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::GraphNeighbourhood { .. }) {
            self.draw_graph_neighbourhood_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::GraphHub) {
            self.draw_graph_hub_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::GraphEdgeInbox { .. }) {
            self.draw_graph_inbox_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::EditorialPass { .. }) {
            self.draw_editorial_pass_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::RevisionDecision { .. }) {
            self.draw_revision_decision_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::CanonOffer { .. }) {
            self.draw_canon_offer_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::StoryBible { .. }) {
            self.draw_story_bible_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ConlangHub { .. }) {
            self.draw_conlang_hub_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::WorldOverview { .. }) {
            self.draw_world_overview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::InnerSocratesOverview { .. }) {
            self.draw_inner_socrates_overview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::InnerPoetOverview) {
            self.draw_inner_poet_overview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::InnerStylistOverview) {
            self.draw_inner_stylist_overview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::StyleReport { .. }) {
            self.draw_style_report_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ContinuityLedger { .. }) {
            self.draw_continuity_ledger_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ReadThrough { .. }) {
            self.draw_read_through_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Chronicle { .. }) {
            self.draw_chronicle_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Canon { .. }) {
            self.draw_canon_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::CanonCommit { .. }) {
            self.draw_canon_commit_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Bonds { .. }) {
            self.draw_bonds_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Cast { .. }) {
            self.draw_cast_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::ReaderHub { .. }) {
            self.draw_reader_hub_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::Knowledge { .. }) {
            self.draw_knowledge_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::InnerEditorOverview { .. }) {
            self.draw_inner_editor_overview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::WorldProposals { .. }) {
            self.draw_world_proposals_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::LangInsert { .. }) {
            self.draw_lang_insert_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SentenceRhythm { .. }) {
            self.draw_sentence_rhythm_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::RenderedPreview { .. }) {
            self.draw_rendered_preview_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SaveRenderedPng { .. }) {
            self.draw_save_rendered_png_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::StoryView { .. }) {
            self.draw_story_view_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::DiagnosticsList { .. }) {
            self.draw_diagnostics_list_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::AiDiffReview { .. }) {
            self.draw_ai_diff_review_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::EventPicker { .. }) {
            self.draw_event_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::TimelineView { .. }) {
            self.draw_timeline_view_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SaveStoryPng { .. }) {
            self.draw_save_story_png_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::TagPicker { .. }) {
            self.draw_tag_picker_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::TagSearchResults { .. }) {
            self.draw_tag_search_results_modal(f, area);
            return;
        }
        if matches!(self.modal, Modal::SnapshotBrowser { .. }) {
            self.draw_snapshot_browser_modal(f, area);
            return;
        }

        let width = area.width.saturating_sub(8).clamp(30, 80);
        // The height is set once the body is built (below): 8 rows, or as
        // many as the body needs (3.28 — the voice install offer and a long
        // "speech unavailable" reason were clipped to their first lines).
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let mut rect = Rect { x, y: area.y, width, height: 8 }.intersection(area);

        // 1.2.15+ Phase S.1 — the early-dispatch chain
        // above this match handles all "picker / pane"
        // modal variants by name; the match below only
        // builds the body for the few "simple text-
        // input" variants left.  Every other variant
        // is funneled into a single graceful catch-all
        // that logs + returns instead of `unreachable!()`-
        // panicking.  If a future Modal variant lands
        // without a matching `if let Modal::X = …`
        // early-dispatch above, the TUI silently skips
        // rendering it (visible in logs) instead of
        // crashing.  The 1.2.14 catalogue had 43 of
        // these unreachable arms — collapsed into one.
        // 3.19 — every field below windows its text to the modal width so the
        // cursor never scrolls out of sight (`TextInput::render_with_cursor_fit`).
        let fit_w = rect.width.saturating_sub(2) as usize;
        let (title, border_color, body): (String, Color, Vec<Line<'_>>) = match &self.modal {
            Modal::None => return,
            Modal::TimelineNewEventPrompt {
                input,
                cursor_ticks,
                track,
                ..
            } => {
                let calendar = crate::timeline::Calendar::from_config(
                    self.cfg.timeline.calendar.clone(),
                );
                let formatted = calendar.format(
                    crate::timeline::TimelinePoint::from_ticks(*cursor_ticks),
                    crate::timeline::Precision::Day,
                );
                let track_str = track.as_deref().unwrap_or("(default)");
                let body_lines = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" New event @ {formatted} · track: {track_str}"),
                        Style::default()
                            .fg(self.theme.tree_chapter_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter commits · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " New event — n ".to_string(),
                    self.theme.tree_chapter_fg,
                    body_lines,
                )
            }
            Modal::TimelineEditEventPrompt { input, .. } => {
                let body_lines = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Edit event — format: start | end | track",
                        Style::default()
                            .fg(self.theme.tree_chapter_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Empty middle = no end · empty trailing = drop track · Enter commits · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Edit event — Ctrl+V Shift+I ".to_string(),
                    self.theme.tree_chapter_fg,
                    body_lines,
                )
            }
            Modal::SnapshotAnnotation { input, parent_title, .. } => {
                let body_lines = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" Snapshot `{parent_title}` — annotation:"),
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter commits (empty = no note) · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Snapshot annotation — F5 ".to_string(),
                    self.theme.tree_script_fg,
                    body_lines,
                )
            }
            Modal::TagAddPrompt { input, .. } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " New tag name:",
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter adds + auto-selects · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Add tag — Ctrl+B ] then A ".to_string(),
                    self.theme.tree_script_fg,
                    body,
                )
            }
            Modal::GotoLine { input } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Go to line:",
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter jumps · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Go to line — Ctrl+Z g ".to_string(),
                    self.theme.tree_script_fg,
                    body,
                )
            }
            Modal::TagDeleteConfirm { tag, affected, .. } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" Delete tag `{tag}` project-wide?"),
                        Style::default()
                            .fg(Color::Red)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        format!("   Will be removed from {affected} paragraph(s)."),
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  y / Enter confirm · n / Esc cancel",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Delete tag — y / n ".to_string(),
                    Color::Red,
                    body,
                )
            }
            Modal::TagRenamePrompt {
                input,
                old_tag,
                affected,
                ..
            } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" Rename tag `{old_tag}` ({affected} paragraph(s)):"),
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter commits (merges if name exists) · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Rename tag — R ".to_string(),
                    self.theme.tree_script_fg,
                    body,
                )
            }
            Modal::ParagraphTarget { input } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Paragraph word-count target:",
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter sets · empty/0 clears · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Per-paragraph goal — Ctrl+V T ".to_string(),
                    self.theme.tree_script_fg,
                    body,
                )
            }
            Modal::SaveMarkdown { input, label, .. } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" Save markdown of `{label}` to:"),
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter writes (default path pre-filled) · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Save markdown — Ctrl+V ".to_string(),
                    self.theme.tree_script_fg,
                    body,
                )
            }
            Modal::HelpQuery { input } => {
                // 3.10 — the search runs on a background thread, so this frame
                // keeps repainting (is_animating) and the spinner ACTUALLY
                // animates while the embed + vector search runs.
                let body = if let Some(hs) = &self.help_search {
                    const SPIN: [&str; 10] =
                        ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
                    let f = SPIN
                        [(hs.started.elapsed().as_millis() / 80) as usize % SPIN.len()];
                    vec![
                        Line::from(""),
                        Line::from(Span::styled(
                            format!("  {f} Searching the Help book…"),
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        )),
                        Line::from(""),
                        Line::from(Span::styled(
                            "  matching your question against the help excerpts, then the answer streams into the AI pane.  Esc cancels.",
                            Style::default().add_modifier(Modifier::DIM),
                        )),
                    ]
                } else {
                    vec![
                        Line::from(""),
                        Line::from(Span::styled(
                            " Ask the Help book:",
                            Style::default().add_modifier(Modifier::BOLD),
                        )),
                        Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                        Line::from(""),
                        Line::from(Span::styled(
                            "  Enter to ask · Esc to cancel · answer streams into the AI pane",
                            Style::default().add_modifier(Modifier::DIM),
                        )),
                    ]
                };
                (" Help — F1 ".to_string(), Color::Cyan, body)
            }
            Modal::BundInput { prompt, input, hook } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" {prompt}"),
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(
                            "  Enter fires hook `{hook}` with your input · Esc cancels"
                        ),
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Bund — ink.input ".to_string(),
                    self.theme.tree_script_fg,
                    body,
                )
            }
            Modal::BundEval { input } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Bund — evaluate one expression against Adam:",
                        Style::default()
                            .fg(self.theme.tree_script_fg)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter runs · Esc cancels · result lands on the status bar",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (
                    " Bund — Ctrl+Z E ".to_string(),
                    self.theme.tree_script_fg,
                    body,
                )
            }
            Modal::ChatSearchPrompt { input } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Search chat history:",
                        Style::default().add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!(" › {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(3)))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Enter starts from the newest match · Ctrl+X advances to older · Esc cancels",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (" Chat search — Ctrl+F ".to_string(), Color::Cyan, body)
            }
            Modal::FindReplace {
                search_input,
                replace_input,
                focus_replace,
                scope_book,
            } => {
                let cursor_char = '│';
                let search_marker = if *focus_replace { " " } else { ">" };
                let replace_marker = if *focus_replace { ">" } else { " " };
                let mut body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(
                            " {} Search:  {}",
                            search_marker,
                            search_input.render_with_cursor_fit(cursor_char, fit_w.saturating_sub(12))
                        ),
                        if !*focus_replace {
                            Style::default()
                        } else {
                            Style::default().add_modifier(Modifier::DIM)
                        },
                    )),
                ];
                if let Some(r) = replace_input {
                    body.push(Line::from(Span::styled(
                        format!(
                            " {} Replace: {}",
                            replace_marker,
                            r.render_with_cursor_fit(cursor_char, fit_w.saturating_sub(12))
                        ),
                        if *focus_replace {
                            Style::default()
                        } else {
                            Style::default().add_modifier(Modifier::DIM)
                        },
                    )));
                }
                if replace_input.is_some() {
                    // 1.2.22 R.3 — scope chip (Ctrl+B toggles).
                    body.push(Line::from(Span::styled(
                        if *scope_book {
                            "   scope: whole book — every match reviewed before applying"
                        } else {
                            "   scope: this paragraph"
                        },
                        Style::default().add_modifier(if *scope_book {
                            Modifier::BOLD
                        } else {
                            Modifier::DIM
                        }),
                    )));
                }
                body.push(Line::from(""));
                let hint = if replace_input.is_some() {
                    " Enter run · Tab switch field · Ctrl+B scope (¶ ↔ book) · Esc cancel "
                } else {
                    " Enter find · Esc cancel "
                };
                body.push(Line::from(Span::styled(
                    hint,
                    Style::default().add_modifier(Modifier::DIM),
                )));
                let header = if replace_input.is_some() {
                    " Find & Replace (regex) "
                } else {
                    " Find (regex) "
                };
                (header.into(), Color::Magenta, body)
            }
            Modal::Adding {
                kind,
                parent_label,
                input,
                position,
                ..
            } => {
                let header = match position {
                    InsertPosition::End => format!(" Add {} ", kind.as_str()),
                    InsertPosition::After(_) => {
                        format!(" Insert {} after current ", kind.as_str())
                    }
                    InsertPosition::Before(_) => {
                        format!(" Insert {} before anchor ", kind.as_str())
                    }
                };
                let parent = format!(" Parent: {}", parent_label);
                let where_line = match position {
                    InsertPosition::End => "    Where: append at end".to_string(),
                    InsertPosition::After(anchor_id) => {
                        let anchor_name = self
                            .hierarchy
                            .get(*anchor_id)
                            .map(|n| n.title.clone())
                            .unwrap_or_else(|| "<gone>".to_string());
                        format!("    Where: after `{anchor_name}`")
                    }
                    InsertPosition::Before(anchor_id) => {
                        let anchor_name = self
                            .hierarchy
                            .get(*anchor_id)
                            .map(|n| n.title.clone())
                            .unwrap_or_else(|| "<gone>".to_string());
                        format!("    Where: before `{anchor_name}`")
                    }
                };
                let title_line = format!(" Title : {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(9)));
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(parent, Style::default().add_modifier(Modifier::DIM))),
                    Line::from(Span::styled(
                        where_line,
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                    Line::from(title_line),
                    Line::from(Span::styled(
                        " Enter to confirm · Esc to cancel ",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (header, Color::Green, body)
            }
            Modal::TtsSaveAsAudio { input, voice_label, mp3_ok, .. } => {
                let prompt = format!(
                    " Path: {}",
                    input.render_with_cursor_fit('│', fit_w.saturating_sub(7)),
                );
                let body = vec![
                    Line::from(""),
                    Line::from(Span::raw(prompt)),
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" voice: {voice_label}"),
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                    Line::from(Span::styled(
                        if *mp3_ok {
                            " Enter writes; Tab switches WAV / MP3; Esc cancels. Parent dir is created if missing."
                        } else {
                            " Enter writes; Esc cancels. Parent dir is created if missing."
                        },
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (" Save paragraph as audio ".into(), Color::Cyan, body)
            }
            Modal::ConfirmQuit => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Quit inkhaven?",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Open paragraph will autosave first.",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                    Line::from(Span::styled(
                        " y / Enter to confirm · n / Esc to cancel ",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (" Confirm quit ".into(), Color::Yellow, body)
            }
            Modal::ConfirmQuitUncommitted { count } => {
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" {count} uncommitted git change(s)."),
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Your open paragraph is saved, but these changes",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                    Line::from(Span::styled(
                        " aren't committed to git.  Quit anyway?",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                    Line::from(Span::styled(
                        " y / Enter to quit · n / Esc to stay ",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (" Uncommitted changes ".into(), Color::Yellow, body)
            }
            Modal::TtsUnavailable { title, reason } => {
                let mut body: Vec<Line<'_>> = vec![Line::from("")];
                for line in reason.lines() {
                    body.push(Line::from(Span::raw(format!(" {line}"))));
                }
                body.push(Line::from(""));
                body.push(Line::from(Span::styled(
                    " Press any key to dismiss ",
                    Style::default().add_modifier(Modifier::DIM),
                )));
                (title.clone(), Color::Yellow, body)
            }
            Modal::TtsInstallOffer { download, .. } => {
                let mut body: Vec<Line<'_>> = vec![
                    Line::from(""),
                    Line::from(Span::raw(format!(
                        " The built-in voice ({}) reads English, Russian, German, French",
                        crate::speech::MODEL_NAME
                    ))),
                    Line::from(Span::raw(format!(
                        " and Spanish offline. It is not installed: {download} to download, once"
                    ))),
                    Line::from(Span::raw(" per user. Until then speech uses the current engine.")),
                    Line::from(""),
                ];
                for line in crate::speech::install::LICENSE_NOTICE.lines() {
                    body.push(Line::from(Span::styled(format!(" {line}"), Style::default().add_modifier(Modifier::DIM))));
                }
                body.push(Line::from(""));
                body.push(Line::from(Span::styled(
                    " y  accept the licence and download in the background",
                    Style::default().add_modifier(Modifier::BOLD),
                )));
                body.push(Line::from(Span::styled(
                    " n  not now (this session) · Ctrl+Q quits",
                    Style::default().add_modifier(Modifier::BOLD),
                )));
                body.push(Line::from(Span::styled(
                    " editor.tts.engine: \"system\" stops this offer ",
                    Style::default().add_modifier(Modifier::DIM),
                )));
                (" Install the built-in voice? ".into(), Color::Cyan, body)
            }
            Modal::TtsPlayback { started_at, preview, voice_label } => {
                let elapsed = started_at.elapsed();
                let elapsed_str = format!(
                    "{:02}:{:02}",
                    elapsed.as_secs() / 60,
                    elapsed.as_secs() % 60,
                );
                // Spinner driven by tenths-of-seconds so it
                // moves on every render frame.  Real progress
                // is unknowable (the TTS engine doesn't
                // expose per-word callbacks), so honesty
                // beats a fake percentage.
                let spinner_frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
                let idx = (elapsed.as_millis() / 100) as usize
                    % spinner_frames.len();
                let spinner = spinner_frames[idx];
                let mut preview_show = preview.clone();
                if preview_show.chars().count() >= 80 {
                    preview_show.push('…');
                }
                let body = vec![
                    Line::from(""),
                    Line::from(vec![
                        Span::raw(" "),
                        Span::styled(
                            spinner,
                            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                        ),
                        Span::raw("  "),
                        Span::styled(
                            "reading aloud",
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(format!("  ·  voice: {voice_label}  ·  elapsed: {elapsed_str}")),
                    ]),
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" \"{preview_show}\""),
                        Style::default().add_modifier(Modifier::DIM | Modifier::ITALIC),
                    )),
                    Line::from(""),
                    // 3.28 VL-C — the local engine reads by sentence.
                    match self.tts.reading_progress() {
                        Some((at, total)) => Line::from(Span::styled(
                            format!(" sentence {at}/{total}  ·  → / n next  ·  ← / p previous  ·  any other key stops "),
                            Style::default().add_modifier(Modifier::DIM),
                        )),
                        None => Line::from(Span::styled(
                            " Press any key (Esc / Space) to stop ",
                            Style::default().add_modifier(Modifier::DIM),
                        )),
                    },
                ];
                (" Read aloud ".into(), Color::Cyan, body)
            }
            Modal::Deleting {
                root_kind,
                title,
                descendant_count,
                word_count,
                canon_note,
                ..
            } => {
                // STRUCT-2 (B-1) — show how many words are about to be lost.
                let word_str = if *word_count > 0 {
                    format!(
                        " ({} word{})",
                        word_count,
                        if *word_count == 1 { "" } else { "s" }
                    )
                } else {
                    String::new()
                };
                let prompt = if *descendant_count > 0 {
                    format!(
                        " Delete {} `{}` and {} descendant{}{}?",
                        root_kind.as_str(),
                        title,
                        descendant_count,
                        if *descendant_count == 1 { "" } else { "s" },
                        word_str
                    )
                } else {
                    format!(" Delete {} `{}`{}?", root_kind.as_str(), title, word_str)
                };
                let mut body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        prompt,
                        Style::default()
                            .fg(Color::Red)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Removes files from disk AND records from the store.",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                // CANON-2 (CG-P5) — the pre-cut guard: what canon rests on this.
                if !canon_note.is_empty() {
                    body.push(Line::from(""));
                    for (i, note) in canon_note.iter().enumerate() {
                        let style = if i == 0 {
                            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(Color::Yellow)
                        };
                        body.push(Line::from(Span::styled(format!(" {note}"), style)));
                    }
                }
                body.push(Line::from(Span::styled(
                    " y / Enter to confirm · n / Esc to cancel ",
                    Style::default().add_modifier(Modifier::DIM),
                )));
                (" Confirm delete ".into(), Color::Red, body)
            }
            Modal::Renaming { kind, input, .. } => {
                let header = format!(" Rename {} ", kind.as_str());
                let title_line = format!(" Title : {}", input.render_with_cursor_fit('│', fit_w.saturating_sub(9)));
                let body = vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!("    Renaming a {} — its slug and filesystem entry don't change.", kind.as_str()),
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                    Line::from(""),
                    Line::from(title_line),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Enter to confirm · Esc to cancel ",
                        Style::default().add_modifier(Modifier::DIM),
                    )),
                ];
                (header, Color::Blue, body)
            }
            Modal::SnapshotPicker {
                paragraph_title,
                snapshots,
                cursor,
                ..
            } => {
                // 1.2.8+ — filter snapshots by annotation
                // substring.  Index `cursor` walks visible
                // entries only; the actions resolve via
                // `visible_snapshot_indices` (snapshot_impl).
                let visible = self.visible_snapshot_indices(snapshots);
                let header = format!(" Snapshots — {} ", paragraph_title);
                let mut body: Vec<Line> = Vec::with_capacity(visible.len() + 4);
                // Filter input row.  Always shown so the affordance
                // is discoverable.  Highlighted when focused.
                let filter_text = if self.snapshot_filter_focused {
                    format!("/ {}", self.snapshot_filter.render_with_cursor('│'))
                } else if self.snapshot_filter.is_empty() {
                    "/ (filter annotations)".to_string()
                } else {
                    format!("/ {}", self.snapshot_filter.as_str())
                };
                let filter_style = if self.snapshot_filter_focused {
                    Style::default()
                        .add_modifier(Modifier::BOLD)
                        .fg(Color::Yellow)
                } else if self.snapshot_filter.is_empty() {
                    Style::default().add_modifier(Modifier::DIM)
                } else {
                    Style::default().fg(Color::Yellow)
                };
                body.push(Line::from(Span::styled(filter_text, filter_style)));
                if !self.snapshot_filter.is_empty() {
                    body.push(Line::from(Span::styled(
                        format!(
                            " ({} of {} snapshots match)",
                            visible.len(),
                            snapshots.len()
                        ),
                        Style::default().add_modifier(Modifier::DIM),
                    )));
                }
                body.push(Line::from(""));
                if visible.is_empty() {
                    body.push(Line::from(Span::styled(
                        "  (no snapshots match — clear with Esc)",
                        Style::default().add_modifier(Modifier::DIM),
                    )));
                }
                for (visible_i, abs_i) in visible.iter().enumerate() {
                    let snap = &snapshots[*abs_i];
                    let selected = visible_i == *cursor;
                    let ts = snap
                        .created_at
                        .with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S %z");
                    let preview = if snap.preview.is_empty() {
                        "(no body yet)"
                    } else {
                        snap.preview.as_str()
                    };
                    let head = format!(
                        " {ts}   {}w   {}",
                        snap.word_count, preview,
                    );
                    let style = if selected {
                        Style::default()
                            .add_modifier(Modifier::REVERSED | Modifier::BOLD)
                            .fg(Color::Cyan)
                    } else {
                        Style::default()
                    };
                    body.push(Line::from(Span::styled(head, style)));
                    // 1.2.6+ — render the user's annotation on a
                    // second indented line when present. Italics +
                    // cyan keeps it visually distinct from the
                    // preview while staying readable.
                    if !snap.annotation.trim().is_empty() {
                        let annot_style = if selected {
                            Style::default()
                                .add_modifier(Modifier::REVERSED | Modifier::ITALIC)
                                .fg(Color::Cyan)
                        } else {
                            Style::default()
                                .add_modifier(Modifier::ITALIC)
                                .fg(Color::Cyan)
                        };
                        body.push(Line::from(Span::styled(
                            format!("       ✎ {}", snap.annotation),
                            annot_style,
                        )));
                    }
                }
                body.push(Line::from(""));
                let hint = if self.snapshot_filter_focused {
                    " filter mode: type to narrow · Backspace edits · Esc exits filter "
                } else {
                    " ↑↓ navigate · Enter loads · V diff vs current · D / Del delete · / filter · Esc cancel "
                };
                body.push(Line::from(Span::styled(
                    hint,
                    Style::default().add_modifier(Modifier::DIM),
                )));
                (header, Color::Cyan, body)
            }
            // 1.2.15+ Phase S.1 — catch-all for every
            // Modal variant that has its own dedicated
            // renderer dispatched via the
            // `if let Modal::X = …` chain above this
            // match (file picker, llm picker, comments
            // panel, threads weave view, etc.).  We
            // log + return rather than panic so a
            // misplaced dispatch surfaces as a missing
            // modal frame (visible in the trace log,
            // recoverable with Esc) instead of crashing
            // the TUI.
            _other_dispatched_above => {
                tracing::error!(
                    target: "inkhaven::tui::render",
                    "draw_modal: modal variant reached the fallback match arm — \
                     an early dispatch was missed.  Rendering nothing for this frame.",
                );
                return;
            }
        };
        let height = (body.len() as u16).saturating_add(2).max(8).min(area.height);
        rect.height = height;
        rect.y = area.y + (area.height.saturating_sub(height)) / 2;
        let rect = rect.intersection(area);
        f.render_widget(ratatui::widgets::Clear, rect);

        // Generic confirms (Adding / Deleting / FindReplace / Renaming /
        // SnapshotPicker) all share this final render. Theme drives the
        // modal background + foreground; per-modal accent colour is the
        // border (passed in via `border_color`).
        f.render_widget(
            Paragraph::new(body).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(title)
                    .border_style(Style::default().fg(border_color).add_modifier(Modifier::BOLD))
                    .style(
                        Style::default()
                            .bg(self.theme.modal_bg)
                            .fg(self.theme.modal_fg),
                    ),
            ),
            rect,
        );
    }

}
