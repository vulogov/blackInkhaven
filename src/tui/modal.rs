//! `Modal` — the discriminated union over every overlay /
//! picker / prompt the TUI ever puts in front of the editor —
//! plus the picker-row data shapes its variants own. Variant
//! fields are accessed across the module boundary by `App`
//! method bodies, so the enum is `pub(super)`; its fields are
//! public-by-default through the enum visibility. Extracted
//! from `tui::app` in the 1.2.7 refactor.
//!
//! No methods on `Modal` itself — every state transition lives
//! in `App` so the dispatch table can read/write multiple
//! pieces of App state in one shot. The fns kept here are pure
//! row filters (`visible_event_entries`) used by both the modal
//! lifecycle and its draw helpers.

use std::path::PathBuf;

use tui_textarea::TextArea;
use uuid::Uuid;

use crate::store::node::NodeKind;
use crate::store::{InsertPosition, Snapshot};

use super::diff_utils::SnapshotDiffRow;
use super::file_picker::FilePicker;
use super::focus::Focus;
use super::inference::InferenceAction;
use super::input::TextInput;
use super::palette::PaletteEntry;
use super::timeline_state::TimelineViewState;

/// One entry in the `/` prompt picker. Wraps both shipping HJSON prompts
/// (`PromptSource::System`) and user-authored paragraphs under the Prompts
/// book (`PromptSource::Book`). The body is lazily fetched for book
/// paragraphs so we don't hit the store while filtering as the user types.
#[derive(Debug, Clone)]
pub(super) struct PromptCandidate {
    pub name: String,
    pub description: String,
    pub body: PromptBody,
    pub source: PromptSource,
    /// 1.2.12+ Phase C — language tag attached to this
    /// prompt, if any.  For hjson entries this is the
    /// `language` field; for Prompts-book paragraphs
    /// it's the `lang:<code>` tag value.  `None` =
    /// untagged.  Drives sectioning + chip display in
    /// the `/` picker.
    pub language: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) enum PromptBody {
    Static(String),
    BookParagraph(Uuid),
}

#[derive(Debug, Clone, Copy)]
pub(super) enum PromptSource {
    System,
    Book,
}

/// Where the `Ctrl+Z ?` script picker is sourcing entries from.
/// `A` inside the modal toggles between the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScriptPickerScope {
    /// Scripts under the cursor's nearest containing branch
    /// (subchapter / chapter / book — whichever is closest).
    Branch,
    /// Scripts under the `Scripts` system book.
    ScriptsBook,
}

/// One row in the script-picker modal.
#[derive(Debug, Clone)]
pub(super) struct ScriptPickerEntry {
    pub id: Uuid,
    pub title: String,
    pub slug_path: String,
}

/// One row in the similar-paragraph picker modal.
#[derive(Debug, Clone)]
pub(super) struct SimilarPickerEntry {
    pub id: Uuid,
    pub title: String,
    pub slug_path: String,
    pub score: f64,
    pub snippet: String,
}

/// One page of a rendered paragraph kept in the preview modal —
/// just enough state for ratatui-image to repaint it and for the
/// title bar to show "page N/M · width×height".
pub(super) struct RenderedPageProto {
    pub proto: ratatui_image::protocol::StatefulProtocol,
    pub width: u32,
    pub height: u32,
}

/// Which set of nodes the Ctrl+B ] / g tag picker applies tags
/// to when the user hits T. `Search` is the read-only mode
/// triggered by Ctrl+B }; T is a no-op there and Enter opens
/// the tag-search results instead.
#[derive(Debug, Clone)]
pub(super) enum TagPickerTarget {
    /// Editor pane: the open paragraph (carries its title for
    /// the modal's status hint).
    EditorParagraph { id: Uuid, title: String },
    /// Tree pane: the marked set (or the cursor row when marks
    /// are empty) — every paragraph-kind node in the list.
    TreeSelection(Vec<Uuid>),
    /// Search-by-tag: T / Space have no effect; Enter on a tag
    /// opens the TagSearchResults modal.
    Search,
}

/// Save-mode for the SaveRenderedPng picker. Drives whether one
/// page or every page lands on disk.
#[derive(Debug, Clone)]
pub(super) enum PagesToSave {
    /// Single page at the given 0-based index. File path is the
    /// user's input verbatim.
    Single(usize),
    /// Every page. The user's input is the *base* path
    /// (`/path/to/render` or `/path/to/render.png`); inkhaven
    /// inserts `-page-NNN` before the `.png` extension and
    /// writes one file per page.
    All,
}

/// One row in the `Ctrl+B P`-while-inside-`#image(...)` picker. The
/// `fname` is what gets inserted at the cursor — already in
/// `NN-slug.<ext>` form (Node::fs_name).
#[derive(Debug, Clone)]
pub(super) struct ImagePickerEntry {
    pub fname: String,
    pub title: String,
    pub size_bytes: u64,
}

/// One row in the `Ctrl+B 1..7` status-filter list. Carries the
/// paragraph id (for opening on Enter) plus a pre-rendered
/// breadcrumb so the user can disambiguate same-titled paragraphs
/// across chapters at a glance.
#[derive(Debug, Clone)]
pub(super) struct StatusFilterEntry {
    pub id: Uuid,
    pub title: String,
    pub breadcrumb: String,
}

/// 1.2.6+ — one entry in the Ctrl+V e event picker.
/// Snapshot built at open time so navigation is pure UI work
/// (no hierarchy reload per keystroke).
#[derive(Debug, Clone)]
pub(super) struct EventPickerEntry {
    pub id: Uuid,
    pub title: String,
    pub start_ticks: i64,
    pub start_str: String,
    pub glyph: String,
    pub track: Option<String>,
    pub is_orphan: bool,
}

/// LANG-1 P2.7b — one line in the ConLang hub overview (`Ctrl+B X`).
/// `header` rows are section labels (a language name); the rest are stats.
#[derive(Debug, Clone)]
pub(super) struct ConlangHubRow {
    pub text: String,
    pub header: bool,
}

/// 1.4.9+ REUSE-1 — one row in the snippets overview.
#[derive(Debug, Clone)]
pub(super) struct SnippetsOverviewRow {
    pub slug: String,
    pub preview: String,
    pub reference_count: usize,
    /// The snippet's source paragraph (Enter jumps here).
    pub jump: Uuid,
}

/// 1.3.8 — one rendered line in the story-bible view.
#[derive(Debug, Clone)]
pub(super) struct BibleRow {
    /// `Header` (a section label) | `Entry` (a named thing, jumpable) |
    /// `Attr` (a continuity-bible attribute under an entry).
    pub kind: BibleRowKind,
    pub text: String,
    /// The source paragraph to jump to on `Enter` (entries only).
    pub jump: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BibleRowKind {
    Header,
    Entry,
    Attr,
    /// 1.3.10 — a semantic-drift contradiction flagged under an entity.
    Drift,
}

/// Filter helper: returns refs to the entries whose `track`
/// equals `filter` (case-insensitive). `None` filter passes
/// everything through.
pub(super) fn visible_event_entries<'a>(
    entries: &'a [EventPickerEntry],
    filter: Option<&str>,
) -> Vec<&'a EventPickerEntry> {
    match filter {
        Some(t) => entries
            .iter()
            .filter(|e| {
                e.track
                    .as_deref()
                    .map(|track| track.eq_ignore_ascii_case(t))
                    .unwrap_or(false)
            })
            .collect(),
        None => entries.iter().collect(),
    }
}

/// 3.26 LANG-PROSE (LP-B) — one language's page of the gloss card.
#[derive(Debug, Clone)]
pub(super) struct GlossCardEntry {
    /// The language book's title.
    pub language: String,
    /// The root's Dictionary paragraph, for `Enter`.
    pub entry_node: Option<Uuid>,
    pub card: crate::conlang::hover::WordCard,
}

/// One cited fact as the fact card shows it (3.24 RESRCH-ANSWER, ANSWER-A).
#[derive(Debug, Clone)]
pub(super) struct FactCardEntry {
    pub fact: Uuid,
    /// `facts/<book>/<chapter>/<slug>` path of the fact.
    pub path: String,
    /// Full fact body (markdown).
    pub body: String,
    /// `SourceRecord::summary()` — origin, detail, query.
    pub provenance: String,
    /// The Sources `@key` the provenance resolves to, when any.
    pub source_key: Option<String>,
    /// How the link was made (`picker`, `cli`, `research-event` …).
    pub via: String,
    /// RFC 3339 when the paragraph was saved with different text (LOOP-D).
    pub stale_since: Option<String>,
    /// 3.27 RS-M — the claims `/claims` read from the paper this fact (or
    /// typed `@key`) cites, as `"p. 12 · first line"`.
    pub paper_claims: Vec<String>,
    /// 3.27 RS-M — the entry stands for a paper cited only by a typed
    /// `@key` (no fact link): `fact` is its first claim, and there is
    /// nothing to re-cite or uncite.
    pub typed_only: bool,
}

pub(super) enum Modal {
    None,
    Adding {
        kind: NodeKind,
        parent_id: Option<Uuid>,
        parent_label: String,
        input: TextInput,
        /// Where in the parent's children list the new node lands.
        position: InsertPosition,
    },
    Deleting {
        root_id: Uuid,
        root_kind: NodeKind,
        title: String,
        descendant_count: usize,
        /// STRUCT-2 (B-1) — total words across the paragraph leaves being
        /// deleted, surfaced in the confirmation so the author sees what's lost.
        word_count: u64,
        ids: Vec<Uuid>,
        /// CANON-2 (CG-P5) — the pre-cut guard: advisory lines naming the canon
        /// decisions these paragraphs established and how much rests on them, shown
        /// in the confirmation. Empty when no paragraph here sources a decision.
        canon_note: Vec<String>,
    },
    Renaming {
        node_id: Uuid,
        kind: NodeKind,
        input: TextInput,
    },
    /// STRUCT-2 — `i` in the Tree pane: pick a structural paragraph subtype
    /// (code / admonition / math / procedure / table). On Enter the chosen
    /// index is stashed in `App.pending_structural_type` and the standard
    /// `Adding` title prompt opens. `cursor` indexes `STRUCTURAL_TYPES`.
    StructuralTypePicker {
        cursor: usize,
    },
    /// Ctrl+Z E — one-shot Bund eval. The user types an
    /// expression; Enter runs it against Adam and pops the
    /// result onto the status bar. Esc cancels.
    BundEval {
        input: TextInput,
    },
    /// Generic input modal opened by the `ink.input` Bund word.
    /// Shows `prompt`, reads a single line of text, and on Enter
    /// fires the named hook with the typed string on the stack
    /// (`scripting::hooks::fire(hook, [Value::String])`). Esc
    /// closes without firing. Hook-driven rather than synchronous
    /// because a blocking modal would freeze autosave + inference
    /// polling for the duration of the prompt.
    BundInput {
        prompt: String,
        input: TextInput,
        hook: String,
    },
    /// Floating Bund output pane. Opened by `ink.pane.show`,
    /// receives every subsequent `print`/`println` output until
    /// `ink.pane.close` (or Esc). While this is open, the print
    /// buffer that normally drains to the status bar is bypassed
    /// and text lands here instead — letting scripts emit long /
    /// multi-line output without clobbering the status line.
    BundPane {
        title: String,
        lines: Vec<String>,
        scroll: usize,
    },
    /// Ctrl+Z ? — pick + execute a Bund script. `scope`
    /// switches between the cursor's containing branch and the
    /// global `Scripts` system book via the `A` key.
    ScriptPicker {
        scope: ScriptPickerScope,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// Ctrl+V G — writing-progress overview. Renders the cached
    /// snapshot (today/streak/per-book/status ladder) plus a
    /// 30-day sparkline. Read-only; refresh on open.
    Progress {
        scroll: usize,
    },
    /// 3.24 RESRCH-ANSWER (ANSWER-A) — the fact card: the fact behind a
    /// paragraph, readable without leaving it. Opened by Enter on a
    /// `facts_behind` / `research_stale` / `research_drift` Output row, or
    /// directly by `Ctrl+V =` when the paragraph cites exactly one fact.
    /// `Enter` jumps to the fact, `r` re-cites (refreshes the fingerprint,
    /// clears the stale flag), `u` twice uncites, `n`/`p` page through the
    /// paragraph's facts, `Esc` closes. The fact body is read-only here.
    FactCard {
        /// The citing paragraph.
        paragraph: Uuid,
        entries: Vec<FactCardEntry>,
        index: usize,
        scroll: usize,
        /// `u` was pressed once; the next `u` uncites.
        confirm_uncite: bool,
    },
    /// 3.26 LANG-PROSE (LP-B) — `Ctrl+B ;` on a word: what it is in each
    /// project language that knows it. `Enter` opens the entry, `p` toggles
    /// the full paradigm, `n`/`Tab` pages languages, `Esc` closes.
    GlossCard {
        entries: Vec<GlossCardEntry>,
        index: usize,
        scroll: usize,
        show_paradigm: bool,
    },
    /// Ctrl+V T — set / clear the per-paragraph word-count goal.
    /// Empty or `0` clears the target. Lives in the same input-
    /// modal family as BundEval / HelpQuery.
    ParagraphTarget {
        input: TextInput,
    },
    /// 1.3.35 — in-app editor for the project-wide writing goals
    /// (`goals.daily_words` / `goals.active_minutes_daily` /
    /// `goals.streak_grace_per_week`). Opened with `e` from the
    /// Ctrl+V g progress modal. Commit writes only the changed keys
    /// back into `inkhaven.hjson` through the comment-preserving
    /// surgical-splice pipeline (versioned backup + atomic write),
    /// so hand-written comments and unrelated stanzas survive.
    GoalsEditor {
        /// Editable digit buffers, one per field, in field order
        /// (see `GOALS_EDITOR_FIELDS` in app.rs).
        values: Vec<String>,
        /// Values as loaded, so commit writes only what changed.
        original: Vec<String>,
        /// Selected field index.
        cursor: usize,
    },
    /// Ctrl+V 1/2 save-as modal (1.2.4+). Pre-filled with the
    /// default markdown destination — Enter writes; Esc cancels.
    /// `body` is the markdown bytes computed before the modal
    /// opened; `label` is the human-readable name used for any
    /// fallback default path computation.
    SaveMarkdown {
        input: TextInput,
        body: String,
        label: String,
    },
    /// Ctrl+V L (1.2.4+) — linked-paragraphs floating modal.
    /// Lists the open paragraph's outgoing `linked_paragraphs`
    /// metadata entries. `D` on a row removes the link.
    LinkPicker {
        owner: Uuid,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// Ctrl+V K (1.2.4+) — backlinks floating modal. Reverse of
    /// LinkPicker: lists paragraphs whose `linked_paragraphs`
    /// contains `target`. `D` removes the source's outgoing
    /// link to `target` (mutates the source paragraph).
    BacklinkPicker {
        target: Uuid,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// Ctrl+V M (1.2.4+) — bookmark picker. Lists every
    /// paragraph with `bookmark = true`. Enter opens; D
    /// clears the bookmark flag.
    BookmarkPicker {
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// 3.9 — Ctrl+Z k conversation library: reopen / save / delete named AI
    /// chats. Reuses `ScriptPickerEntry`: `title` holds the file stem (the
    /// name), `slug_path` a "N turns · date" descriptor; `id` is unused (nil).
    /// Enter reopens · `s` saves the current chat · `d` deletes · `n` new.
    Conversations {
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// Ctrl+V P (1.2.4+) — fuzzy paragraph picker. The
    /// `entries` field is pre-computed from every paragraph
    /// node; the input box narrows the visible list as the
    /// user types.
    FuzzyParagraphPicker {
        input: TextInput,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// 1.4.5+ SOURCES-1 — Ctrl+V @ cite picker. Reuses
    /// `ScriptPickerEntry`: `title` holds the `@key`, `slug_path`
    /// the "year · author — title" descriptor; `id` is unused
    /// (`Uuid::nil()`). Enter inserts `@<title>` into the editor.
    /// 3.23 RESRCH-LOOP — Tab swaps `entries` with `alt`: the **Facts** list,
    /// where `id` is the fact node, `title` its first line and `slug_path`
    /// `◆ [origin] facts/path`; Enter there records a paragraph → fact link.
    CitePicker {
        input: TextInput,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
        facts: bool,
        alt: Vec<ScriptPickerEntry>,
    },
    /// 1.6.15+ TYPST-UNIVERSE — Ctrl+V # package import picker. Reuses
    /// `ScriptPickerEntry`: `title` holds the `@preview/<name>:<version>` spec,
    /// `slug_path` the "★stars · description" descriptor; `id` is unused
    /// (`Uuid::nil()`). Enter inserts a `#import "<spec>": *` line.
    UniversePicker {
        input: TextInput,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// 1.6.15+ XREF-2 — Ctrl+V & cross-reference label picker. Reuses
    /// `ScriptPickerEntry`: `title` holds a label name (`fig:flux`), `slug_path`
    /// the "figure · where" descriptor; `id` is unused (`Uuid::nil()`). Enter
    /// inserts `@<label>` at the cursor.
    XrefPicker {
        input: TextInput,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// 1.4.9+ REUSE-1 — Ctrl+V x snippet `#include` insert/replace picker
    /// (distinct from the text-expansion `SnippetPicker`). Reuses
    /// `ScriptPickerEntry`: `title` holds the snippet slug, `slug_path` the
    /// description preview. Enter inserts (or replaces) a `#include` for the
    /// chosen snippet; `mode` carries Insert vs Replace-span.
    SnippetIncludePicker {
        input: TextInput,
        entries: Vec<ScriptPickerEntry>,
        cursor: usize,
        scroll: usize,
        mode: super::state::SnippetPickerMode,
    },
    /// 1.4.9+ REUSE-1 — Ctrl+V Shift+X snippets overview: every defined snippet
    /// with its reference count, Enter jumps to the source paragraph.
    SnippetsOverview {
        rows: Vec<SnippetsOverviewRow>,
        cursor: usize,
        scroll: usize,
    },
    /// 1.3.34+ — Ctrl+B $ AI cost dashboard: a scrollable read-only panel of
    /// today's LLM call tallies per capped subsystem (computed on render).
    CostDashboard { scroll: usize },
    /// 1.3.33+ — Ctrl+Shift+P command palette. `entries` is the
    /// projection of the live keybinding registry (see
    /// `tui::palette::collect`); the input box fuzzy-filters by
    /// command name / chord / description, Enter runs the
    /// selection via `run_action`.
    CommandPalette {
        input: TextInput,
        entries: Vec<PaletteEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// F6 picker → `V` opens a two-pane diff of the cursor's
    /// snapshot against the open paragraph's current buffer.
    /// Read-only; Esc returns to the snapshot picker.
    SnapshotDiff {
        paragraph_title: String,
        when: String,
        /// Aligned line pairs: `(left_label, left_text,
        /// right_label, right_text, kind)` per row. `kind`
        /// drives the row colour.
        rows: Vec<SnapshotDiffRow>,
        scroll: usize,
        /// Stashed snapshot picker we came from, so `Esc`
        /// restores it intact instead of closing both layers.
        return_to: Box<Modal>,
    },
    /// Ctrl+V S — pick a paragraph similar to the current buffer.
    /// Result list comes from the vector index seeded with the
    /// current paragraph's text; entries always exclude the
    /// current paragraph itself.
    SimilarPicker {
        entries: Vec<SimilarPickerEntry>,
        cursor: usize,
        scroll: usize,
    },
    /// Ctrl+V Shift+Y (1.8.5) — the WordNet thesaurus for the word under the
    /// cursor. Picking a row replaces the word (bounded by row/start/end char
    /// columns) with the chosen synonym / relation.
    Thesaurus {
        panel: super::wordnet_panel::WordnetPanel,
        row: usize,
        start_col: usize,
        end_col: usize,
        scroll: usize,
    },
    /// 1.2.21+ FF.1 — Facts semantic-search modal.  Two-phase to
    /// avoid the Space-vs-space conflict (the query box accepts
    /// multi-word queries): `browsing == false` while editing the
    /// query (Enter runs the semantic search), `browsing == true`
    /// while navigating results (↑↓ move, Space marks for
    /// multi-select, Enter sends the marked facts — or the cursor's
    /// — to a targeted Facts chat, any printable returns to the
    /// query).  Reuses `SimilarPickerEntry` for the ranked rows.
    FactsSearch {
        input: super::input::TextInput,
        entries: Vec<SimilarPickerEntry>,
        cursor: usize,
        marked: std::collections::BTreeSet<Uuid>,
        browsing: bool,
    },
    FilePicker(FilePicker),
    /// Ctrl+H quick reference. Pane-aware: content is fetched from
    /// `quickref::entries_for(focus_when_opened)`.
    QuickRef {
        focus: Focus,
        scroll: usize,
    },
    /// Ctrl+B V — version, author, and credits panel. Scrollable.
    /// Content is rendered fresh each frame so it picks up the current
    /// `CARGO_PKG_VERSION` / `CARGO_PKG_AUTHORS` env vars.
    ///
    /// 1.2.5+: optional `logo` `StatefulProtocol` rendered as a
    /// banner above the text — populated from the embedded
    /// `logo.png` when the host terminal supports ratatui-image
    /// (kitty / iterm2 / sixel / unicode half-blocks). `None`
    /// when image-preview is disabled or the terminal can't
    /// negotiate a graphics protocol.
    Credits {
        scroll: usize,
        logo: Option<ratatui_image::protocol::StatefulProtocol>,
    },
    /// Ctrl+B I — current-book info panel: backup / artefacts paths,
    /// structural counts (chapters / subchapters / paragraphs /
    /// sentences / words), reading-time estimate, and rendered-PDF
    /// status. Content is recomputed each frame so the figures stay
    /// fresh as the user edits.
    BookInfo {
        scroll: usize,
    },
    /// Ctrl+B L — pick a different `llm.default` provider from the set
    /// configured in inkhaven.hjson. On commit we rewrite just the
    /// `default:` line of the HJSON file in place so user comments and
    /// the rest of the config survive.
    LlmPicker {
        providers: Vec<String>,
        cursor: usize,
        initial_default: String,
    },
    /// Ctrl+B P fired with the cursor inside `#image("…")`: pick a
    /// sibling Image node to insert. Filename gets inserted at the
    /// cursor (plus a closing `"` when the call had none).
    ImagePicker {
        entries: Vec<ImagePickerEntry>,
        cursor: usize,
        /// Tells `commit_image_picker` whether to append a `"` after
        /// the filename — true when the `#image(` call was unclosed.
        close_quote: bool,
    },
    /// Enter-on-Image preview using ratatui-image. The `proto` is a
    /// resize-aware StatefulProtocol scoped to one image; it's
    /// re-encoded each frame against the modal's current rect so a
    /// terminal resize Just Works. None when the picker isn't
    /// available — caller falls back to the status-line info path.
    ImagePreview {
        title: String,
        fs_rel: String,
        size_bytes: u64,
        proto: ratatui_image::protocol::StatefulProtocol,
    },
    /// Ctrl+V R (1.2.5+) — float a rasterised PNG of the open
    /// paragraph on top of the editor. `pages` holds one
    /// ratatui-image protocol per page of the compiled
    /// document; `current_page` selects which one renders.
    /// `body` + `settings` are captured so an `S` or `A`
    /// keypress can re-render at high DPI without re-prompting.
    RenderedPreview {
        title: String,
        body: String,
        settings: crate::typst_world::WorldSettings,
        pages: Vec<RenderedPageProto>,
        current_page: usize,
        /// 1.2.6+ — pixels-per-typst-point factor used for the
        /// current page set. Initialised to 2.0 (≈ 144 dpi)
        /// when the modal first opens; `+`/`=` boost by 0.5
        /// (capped at 6.0), `-`/`_` reduce by 0.5 (floored at
        /// 0.5). Each change re-runs `render_all` with the new
        /// PPI and replaces `pages` in-place. Save flow (S /
        /// A) keeps using its own default DPI — that's the
        /// "publish" copy, not the screen preview.
        ppi: f32,
    },
    /// Ctrl+B ] (editor), `g` (tree), or Ctrl+B } (search) —
    /// 1.2.5+ project-wide tag picker. Shows every tag in use
    /// across the project; keys depend on `target` (see
    /// `TagPickerTarget`).
    TagPicker {
        target: TagPickerTarget,
        all_tags: Vec<String>,
        cursor: usize,
        /// Multi-select state — only meaningful in `EditorParagraph`
        /// and `TreeSelection` modes. Stored as a `BTreeSet` for
        /// deterministic glyph rendering in the modal.
        selected: std::collections::BTreeSet<String>,
    },
    /// `A` from `TagPicker` — prompt for a new tag name. Enter
    /// adds the tag to the project-wide set AND keeps the
    /// underlying picker's selection state via `return_to`.
    TagAddPrompt {
        input: TextInput,
        return_to: Box<Modal>,
    },
    /// A4 — `Ctrl+Z g` go-to-line prompt: a single-line number entry. Enter jumps
    /// the editor cursor to that 1-based line (centred); Esc closes.
    GotoLine {
        input: TextInput,
    },
    /// `D` from `TagPicker` — confirm + execute project-wide tag
    /// deletion. Removes the tag from every node that carries it.
    /// `affected` reports how many nodes will be touched.
    TagDeleteConfirm {
        tag: String,
        affected: usize,
        return_to: Box<Modal>,
    },
    /// `R` from `TagPicker` (1.2.6+) — project-wide rename of
    /// the cursor tag. Empty input cancels; Enter rewrites
    /// every node carrying `old_tag` to use the new name.
    /// Merges into an existing tag if the new name already
    /// exists in the project.
    TagRenamePrompt {
        input: TextInput,
        old_tag: String,
        affected: usize,
        return_to: Box<Modal>,
    },
    /// Enter from `TagPicker` in `Search` mode — show every
    /// paragraph that carries the chosen tag, with a typeable
    /// filter input that narrows the list.
    TagSearchResults {
        tag: String,
        filter: TextInput,
        all_results: Vec<ScriptPickerEntry>,
        cursor: usize,
    },
    /// F8 (1.2.6+) — floating typst-diagnostics list for the
    /// open paragraph. Pure UI: reads from `opened.typst_diagnostics`
    /// on every frame, no copy held. Enter on a row moves the
    /// editor cursor to the diagnostic's line/col.
    DiagnosticsList {
        cursor: usize,
    },
    /// Ctrl+V e (1.2.6+) — vertical event picker. `entries`
    /// is a chronological snapshot built at open-time
    /// (`open_event_picker`); the picker doesn't refresh
    /// while open. Enter jumps to the event paragraph.
    EventPicker {
        entries: Vec<EventPickerEntry>,
        cursor: usize,
        track_filter: Option<String>,
    },
    /// Ctrl+V t (1.2.6+) — swim-lane timeline view (Phase 2).
    /// Scope-aware: opens at the current paragraph's nearest
    /// Subchapter / Chapter / Book; up/down chords walk the
    /// tree. The modal builds its event snapshot at open
    /// time and rebuilds on scope changes — pure UI state
    /// the rest of the lifecycle.
    TimelineView {
        state: TimelineViewState,
    },
    /// `n` from `TimelineView` — title prompt for a new
    /// event at the cursor's tick. Enter commits to the
    /// store via the same path as `inkhaven event add`; Esc
    /// returns to the underlying TimelineView modal.
    TimelineNewEventPrompt {
        input: TextInput,
        book_id: Uuid,
        cursor_ticks: i64,
        track: Option<String>,
        return_to: Box<Modal>,
    },
    /// 1.2.6+ — `Ctrl+V Shift+I` on an event paragraph. One-line
    /// edit prompt for start / end / track, pipe-separated.
    /// Example pre-fill: `Sol 13 | Sol 14 | main`. Empty middle
    /// (`Sol 13 |  | main`) means "no end". Empty trailing track
    /// (`Sol 13 | Sol 14 |`) means "drop the track". Precision
    /// is re-derived from the start string each commit.
    TimelineEditEventPrompt {
        input: TextInput,
        event_id: Uuid,
        /// 3.22 — the `start | end` text the prompt opened with. A field the
        /// writer did not touch keeps its stored ticks and precision instead
        /// of being re-derived from the display form, which is lossy (a
        /// Season/Week/Hour precision formats as a month or day).
        prefill: (String, String),
    },
    /// 1.2.6+ — side-by-side diff review before a buffer-
    /// replacing AI apply lands. Built by `apply_inference`
    /// when `ai.diff_review_on_apply = true` (default) and
    /// the action is `Replace` or `ReplaceCorrected`. The
    /// user reviews and presses `a` (accept) / `r` (reject)
    /// / `e` (edit — accept and refocus the editor).
    AiDiffReview {
        before_lines: Vec<String>,
        after_lines: Vec<String>,
        action: InferenceAction,
        scroll: usize,
        /// 1.2.11+ — when `Some`, the apply-step
        /// creates a snapshot annotated with this
        /// string BEFORE replacing the buffer.
        /// Used by the rhythm-rewrite flow
        /// (`Ctrl+B Shift+M`) so the pre-rewrite
        /// state is preserved + labelled.  `None`
        /// for the existing grammar / critique
        /// paths.
        post_accept_snapshot: Option<String>,
        /// 1.2.11+ — total rendered row count after
        /// long-line wrapping.  Written by the
        /// renderer each frame (it owns the column
        /// width), read by the key handler to
        /// clamp scroll.  Defaults to 0; the
        /// handler falls back to source-line count
        /// until the first render populates it.
        wrapped_total: usize,
    },
    /// F5 (1.2.6+) — annotation prompt that pops before a new
    /// snapshot is committed. `body` is captured at open time
    /// so the user can keep typing in the editor without
    /// affecting what gets snapshotted. Enter commits with the
    /// typed annotation (empty allowed); Esc cancels.
    SnapshotAnnotation {
        input: TextInput,
        parent_id: Uuid,
        parent_title: String,
        body: Vec<u8>,
    },
    /// Ctrl+V W (1.2.5+) — story view: floating PNG of the
    /// current book's DOT graph, rendered via `layout-rs` +
    /// `resvg`. `proto` drives the ratatui-image widget;
    /// `png_bytes` is kept around so `S` can dump it to disk
    /// without re-running the layout.
    StoryView {
        book_title: String,
        width: u32,
        height: u32,
        png_bytes: Vec<u8>,
        proto: ratatui_image::protocol::StatefulProtocol,
    },
    /// `S` from `StoryView` — save-as picker for the rendered
    /// PNG. Same shape as `SaveRenderedPng`; Esc restores the
    /// `StoryView` modal via `return_to`.
    SaveStoryPng {
        input: TextInput,
        png_bytes: Vec<u8>,
        book_title: String,
        return_to: Box<Modal>,
    },
    /// `S` (current page) or `A` (all pages) from
    /// `RenderedPreview` — save-as path picker for the full-DPI
    /// PNG(s). Enter writes the file(s); Esc restores the
    /// underlying `RenderedPreview` so navigation state survives
    /// a cancelled save.
    SaveRenderedPng {
        input: TextInput,
        body: String,
        settings: crate::typst_world::WorldSettings,
        title: String,
        pages: PagesToSave,
        /// Stash of the underlying preview modal so Esc returns
        /// to it. Same `return_to: Box<Modal>` pattern the
        /// snapshot-diff picker uses.
        return_to: Box<Modal>,
    },
    /// Ctrl+B F (editor pane) — Typst function picker. The filter
    /// input narrows the baked-in list as the user types; Enter
    /// inserts `#<name>(|)` at the cursor with the editor cursor
    /// positioned between the parens (Phase 1 = markup-mode default).
    FunctionPicker {
        filter: TextInput,
        cursor: usize,
    },
    /// Ctrl+F in AI-fullscreen — query string entry for the chat-
    /// history search. Enter commits the query into
    /// `App::chat_search`; Esc cancels with no search.
    ChatSearchPrompt {
        input: TextInput,
    },
    /// Ctrl+B 1..7 — list paragraphs whose `status` matches the
    /// chord's target value (1 = Ready, 2 = Final, …, 7 = None),
    /// scoped to the tree cursor's enclosing branch (or the whole
    /// project when the cursor sits at the root). Actions inside the
    /// modal:
    ///   Enter → jump tree cursor + open the paragraph
    ///   r / R → cycle the highlighted paragraph's status forward
    ///           (if it no longer matches, the row disappears from
    ///           the list and the next one slides up)
    ///   - / Backspace → cycle status backward
    StatusFilter {
        status_label: &'static str,
        scope: String,
        entries: Vec<StatusFilterEntry>,
        cursor: usize,
    },
    /// F1 help-manual query. Asks a free-form question against the Help
    /// system book (RAG), then streams the constrained LLM answer into the
    /// AI pane. Esc cancels; Enter submits.
    HelpQuery {
        input: TextInput,
    },
    /// Find / replace prompt. `replace` is None for Ctrl+F search-only mode
    /// and Some for Ctrl+R replace mode (Tab switches focus between the two
    /// input fields when present).
    FindReplace {
        search_input: TextInput,
        replace_input: Option<TextInput>,
        focus_replace: bool,
        /// 1.2.22 R.3 — when true, committing scans the whole book and
        /// opens a [`Modal::ReplaceReview`] instead of searching the
        /// open paragraph.  Toggled with `Ctrl+B` in the modal.
        scope_book: bool,
    },
    /// 1.2.22 R.3 — review the project-wide replace matches before
    /// applying.  Each match is individually skippable (`Space`);
    /// `Enter` applies the non-skipped ones, snapshotting every touched
    /// paragraph first.  Whole-word literal matching is the default;
    /// `w`/`i`/`x` toggle whole-word / ignore-case / regex (re-scanning).
    ReplaceReview {
        pattern: String,
        replacement: String,
        /// The active matching options — toggled in the modal (`w`/`i`/
        /// `x`); each toggle re-runs the scan.
        opts: crate::replace::ReplaceOpts,
        matches: Vec<crate::replace::ParaMatches>,
        /// `(para index, hit index)` flattened, for cursor navigation.
        flat: Vec<(usize, usize)>,
        cursor: usize,
        /// Matches the user has skipped — default empty, so every match
        /// applies unless explicitly skipped.
        skipped: std::collections::HashSet<(usize, usize)>,
    },
    /// 1.3.0 PDF-1 — `Ctrl+B Q` imposition preview for the current book's
    /// built PDF.  `Enter` imposes (→ `out`); `Esc` cancels.
    ImpositionPreview {
        source: std::path::PathBuf,
        out: std::path::PathBuf,
        profile: String,
        params: crate::pdf::impose::ImpositionParams,
        /// Pre-rendered preview lines (RFC App. D).
        lines: Vec<String>,
    },
    /// 1.3.1 SUBMISSION-1 — `Ctrl+V u` submission tracker.  Lists the
    /// `.inkhaven/submissions.json` records; `Space`/`s` cycles the
    /// selected record's status, `d` removes it (both persist), `Esc`
    /// closes.
    SubmissionsTracker {
        records: Vec<crate::submissions::SubmissionRecord>,
        cursor: usize,
    },
    /// 1.3.1 SUBMISSION-1 P3.3 — `Ctrl+V q` submission-package generator
    /// picker.  `Enter` fires the selected generator into the AI pane using
    /// the book's cached digest (`context`); `Esc` cancels.
    SubmissionGenPicker {
        cursor: usize,
        /// The cached `BookDigest::as_context()` for the current book.
        context: String,
    },
    /// 1.3.2 PLANNING-1 P2 — `Ctrl+V Shift+K` structure outline: the
    /// `plan check` report for the current book, rendered as a position /
    /// coverage bar per beat + act pacing.  `↑↓` navigate; `Esc` closes.
    PlanOutline {
        book_title: String,
        book_slug: String,
        framework: String,
        report: crate::planning::PlanReport,
        cursor: usize,
        /// `Some(chapter_cursor)` when picking a chapter to map the
        /// `cursor` beat to; `None` while browsing beats.
        picking: Option<usize>,
        /// `Some(thread_cursor)` when picking threads to link to the
        /// `cursor` beat (Space toggles); `None` otherwise. (1.3.4 P2)
        thread_pick: Option<usize>,
        /// The Planning book's scene cards (1.3.4 P4) — for the `v`
        /// scene-view sub-mode.
        scenes: Vec<crate::planning::Scene>,
        /// When true, the modal shows the scene board instead of the
        /// beats/tension view (toggled by `v`).
        scene_view: bool,
        /// Cursor within the scene list while in scene view.
        scene_cursor: usize,
    },
    /// 1.3.6 EDITORIAL-1 — `Ctrl+V Shift+R` Editorial Pass: the ranked
    /// revision worklist (every detector unified). `↑↓` navigate, `[`/`]`
    /// cycle the category filter, `Enter` jumps to the location, `Esc`
    /// closes.
    EditorialPass {
        findings: Vec<crate::editorial::EditorialFinding>,
        cursor: usize,
        scroll: usize,
        /// Active category filter (`None` = all); cycled by `[` / `]`.
        filter: Option<String>,
        /// 3.3.0 E2 — active response-kind filter (✎ Rewrite / ⇄ Decision /
        /// ✉ Brief; `None` = all); cycled by `r`. AND-ed with the category filter.
        kind_filter: Option<crate::editorial::ResponseKind>,
        /// 3.27 RS-E — the inbox filters: reader (`g`), chapter (`c`), new only
        /// (`n`), judged shown (`J`). `findings` holds judged ones too.
        extra: crate::editorial::PassFilters,
    },
    /// REDLINE-1 (RD-P3) — the guided-decision prompt for a judgment finding the
    /// author must resolve (a continuity break, an unpaid setup, …). The author
    /// types what's actually true / how to resolve it; on Enter REDLINE reconciles
    /// the anchored paragraph through the confirmed-diff contract. `Esc` cancels.
    RevisionDecision {
        finding: crate::editorial::EditorialFinding,
        paragraph: Uuid,
        input: String,
    },
    /// 3.27 RS-F — after `i` (intended) in the Editorial Pass: the offered
    /// CANON decision, pre-filled from the finding. Typing edits the gist, Tab
    /// cycles the kind, ↑↓ the commitment level, Enter records it, Esc skips.
    /// `back` is the pass, restored either way.
    CanonOffer {
        finding: crate::editorial::EditorialFinding,
        gist: String,
        kind: crate::canon::NarrativeKind,
        level: smysl::Commitment,
        back: Box<Modal>,
    },
    /// 1.3.8 WORLD-1 — `Ctrl+V Shift+L` story bible: a consolidated,
    /// navigable view of the world (characters + continuity-bible
    /// attributes, places, artefacts, facts). `↑↓` navigate, `Enter` jumps
    /// to the source, `Esc` closes.
    StoryBible {
        rows: Vec<BibleRow>,
        cursor: usize,
    },
    /// LANG-1 P2.7b — the ConLang hub overview (`Ctrl+B X`): a read-only,
    /// scrollable summary of every language. `↑↓` scroll, `Esc` closes.
    ConlangHub {
        rows: Vec<ConlangHubRow>,
        cursor: usize,
    },
    /// WORLD-4 — the World overview (`Ctrl+B W`): a read-only, scrollable
    /// summary of the project's world definition + compiled astronomy +
    /// materialization status. `↑↓` scroll, `Esc` closes; `C` compiles, `P`
    /// opens the proposal queue.
    WorldOverview {
        rows: Vec<String>,
        cursor: usize,
    },
    /// WORLD-4 — the proposal queue (`Ctrl+B W` → `P`): the compiler's pending
    /// Place proposals. `↑↓` navigate, `Enter` accept (commits the Place), `r`
    /// reject, `Esc` back.
    WorldProposals {
        proposals: Vec<crate::world::proposals::PlaceProposal>,
        cursor: usize,
    },
    /// INNER_SOCRATES-1 — the Inner Socrates overview (`Ctrl+B J`): the active
    /// Reader Persona, recent Socratic questions, and the intent ledger. `↑↓`
    /// scroll, `Esc` closes; `F` fast-checks the open paragraph, `S` selects a
    /// persona, `L` views the ledger, `A` toggles the ambient auto-check.
    InnerSocratesOverview {
        rows: Vec<String>,
        cursor: usize,
    },
    /// POEM-3 (PO-P6) — the Inner Poet overview (`Ctrl+B J → P`): `F` fast-scans
    /// the open verse paragraph's metre + rhyme to Output, `E` engages the LLM
    /// slow track to the Thoughts pane, `D` declares a form, `Esc` closes.
    InnerPoetOverview,
    /// CHORUS CH-P7b — the Inner Stylist overview (`Ctrl+B J → Y`): `F` runs the
    /// voice-at-scale synthesis to Output, `E` engages the LLM coaching to the
    /// Thoughts pane, `R` opens the report dashboard, `Esc` closes.
    InnerStylistOverview,
    /// CHORUS CH-P8 — the book-scale voice report dashboard (scrollable): the
    /// narrator profile, the cast + distinctiveness, and the Stylist findings.
    StyleReport {
        rows: Vec<String>,
        cursor: usize,
    },
    /// SENTINEL-1 (CT-P6) — the continuity ledger dashboard (`Ctrl+B Shift+S`):
    /// the ranked deterministic findings grouped by kind. `↑↓` scroll, Enter jumps
    /// to the finding's paragraph when it has one, Esc closes. `anchors` is
    /// parallel to `rows` (a header/blank row carries `None`).
    ContinuityLedger {
        rows: Vec<String>,
        anchors: Vec<Option<Uuid>>,
        cursor: usize,
    },
    /// LECTOR-1 (LR-P5b) — the read-through dashboard (`Ctrl+B Shift+A`): the
    /// measured intensity curve, the per-chapter scene/sequel beat, and the ranked
    /// reader findings. `↑↓` scroll, Enter jumps to the chapter/finding, `k` runs
    /// the LLM synthetic first-read, Esc closes. `anchors` parallels `rows`.
    ReadThrough {
        rows: Vec<String>,
        anchors: Vec<Option<Uuid>>,
        cursor: usize,
    },
    /// CHRONICLE-1 (2.5, CH-P4) — the draft-history dashboard (`Ctrl+B Shift+U`):
    /// the trend since the last milestone + the cleared/introduced split. `↑↓`
    /// scroll, Enter jumps to an introduced finding's paragraph, `m` marks this
    /// draft, Esc closes. `anchors` parallels `rows` (only introduced-finding rows
    /// carry a jump target).
    Chronicle {
        rows: Vec<String>,
        anchors: Vec<Option<Uuid>>,
        cursor: usize,
    },
    /// CANON-LEDGER-1 (CL-P8) — the canon dashboard (reader hub → Canon): the
    /// story's development-ledger decisions with kind + commitment, plus any
    /// commitment forks. `↑↓` scroll, Enter jumps to the decision's source
    /// paragraph, Esc closes. `anchors` parallels `rows` (header/blank rows carry
    /// `None`). CANON-2 (CG-P3): `decisions` parallels `rows` with each row's canon
    /// decision id (for `g` grounding); `grounding` holds the source row while the
    /// author picks a target to ground it on.
    Canon {
        rows: Vec<String>,
        anchors: Vec<Option<Uuid>>,
        decisions: Vec<Option<smysl::Uid>>,
        cursor: usize,
        grounding: Option<usize>,
        /// CANON-3 (3.14) — `t` toggles between the flat decision list (false) and
        /// the indented grounds-DAG view (true). Both share the row/anchor/decision
        /// machinery, so Enter-jump / `g` / `h` work in either.
        graph: bool,
    },
    /// CANON-UI-2 (CU2-P1) — the commitment picker for one canon decision
    /// (`c` in the Canon pane or the Canon dashboard): `↑↓` choose a level,
    /// Enter records it as the author, Esc cancels. `back` restores the
    /// dashboard (cursor, graph view) the picker was opened from; `None` when it
    /// came from the pane.
    CanonCommit {
        uid: smysl::Uid,
        gist: String,
        current: Option<smysl::Commitment>,
        cursor: usize,
        back: Option<(usize, bool)>,
    },
    /// KEN-1 (2.6, KEN-P5) — the knowledge dashboard (`Ctrl+B Shift+Z`): the
    /// epistemic-continuity findings (who knows what, when) grouped by kind. `↑↓`
    /// scroll, Enter jumps to the offending paragraph, Esc closes. `anchors`
    /// parallels `rows` (a header/blank row carries `None`).
    Knowledge {
        rows: Vec<String>,
        anchors: Vec<Option<Uuid>>,
        cursor: usize,
        /// D-1 (3.5) — `false` shows the epistemic-break findings, `true` shows the
        /// knowledge *ledger* (who could know what, when). Toggled by `l`.
        ledger: bool,
    },
    /// BONDS-1 (3.1, BD-P4) — the relationship dashboard (`Ctrl+V Shift+O`): the
    /// relationship-continuity findings (are declared bonds earned on the page?)
    /// grouped by kind (unwritten_bond, unearned_shift, dropped_bond). `↑↓` scroll,
    /// Enter jumps to the offending paragraph, Esc closes. `anchors` parallels
    /// `rows` (a header/blank row carries `None`). KEN's sibling.
    Bonds {
        rows: Vec<String>,
        anchors: Vec<Option<Uuid>>,
        cursor: usize,
    },
    /// H-1 (3.5) — the reader hub (`Ctrl+B *`): a launcher menu of every reader
    /// dashboard, each with its live finding-count. `↑↓` scroll, Enter opens the
    /// selected reader (dispatched via its `Action`), Esc closes. `actions`
    /// parallels `rows`.
    ReaderHub {
        rows: Vec<String>,
        actions: Vec<crate::tui::keybind::Action>,
        /// 3.27 RS-E — each row's finding `source` (`None` = a reader with its
        /// own view); `p` opens the Editorial Pass filtered to it.
        sources: Vec<Option<String>>,
        cursor: usize,
    },
    /// ENSEMBLE (3.2, EN-P4) — the Dramatis Personae dashboard (graph hub → `c`):
    /// the book's cast joined with their bonds + arc state. `↑↓` scroll, Enter
    /// jumps to a character's bible node, Esc closes. `anchors` parallels `rows`
    /// (a member header carries their node; bond/blank rows carry `None`).
    Cast {
        rows: Vec<String>,
        anchors: Vec<Option<Uuid>>,
        cursor: usize,
    },
    /// POEM-TUI (PO-P12) — the form picker (`Ctrl+B J → P → D`): choose one of
    /// the built-in forms and attach its `poem:` block to the open verse
    /// paragraph as a sidecar leaf. `cursor` indexes `FormsLibrary::all()`;
    /// `verse_id` is the stanza the block will describe. `↑↓` select, Enter
    /// attach, Esc cancel.
    PoemFormPicker {
        verse_id: Uuid,
        cursor: usize,
    },
    /// POEM-TUI (PO-P15) — the two-column translation view (`Ctrl+B J → P → T`):
    /// a `para:verse-translation` paragraph's source and translation side by
    /// side, with the Form/Sound trilemma beneath. Read-only review; `Esc`
    /// closes. `verse_id` is the paired-translation paragraph.
    VerseTranslationView {
        verse_id: Uuid,
    },
    /// INNER_EDITOR-1 — the Inner Editor overview (`Ctrl+V O`): status, tuning,
    /// active categories, today's usage, recent observations. `↑↓` scroll,
    /// `Esc` closes; `E` engages the open paragraph, `A` toggles the ambient
    /// auto-engage, `F` jumps to the findings in Output.
    InnerEditorOverview {
        rows: Vec<String>,
        cursor: usize,
    },
    /// LANG-1 P2.7c — the `:lang:` inline-insertion picker. Typing `:<lang>:`
    /// in the editor opens it; type to filter, `↑↓` move, `Enter` inserts the
    /// word in place of the trigger, `Esc` leaves the literal text.
    LangInsert {
        language: String,
        /// `(headword, gloss)` pairs.
        entries: Vec<(String, String)>,
        query: TextInput,
        cursor: usize,
        /// The `:lang:` trigger span to replace: `(row, start_col, end_col)`.
        trigger: (usize, usize, usize),
    },
    SnapshotPicker {
        /// Kept for potential refresh ops after future snapshot mutations.
        #[allow(dead_code)]
        paragraph_id: Uuid,
        paragraph_title: String,
        snapshots: Vec<Snapshot>,
        cursor: usize,
    },
    /// 1.3.36 — `Ctrl+F6` project-wide snapshot browser. Lists every
    /// snapshot across all paragraphs (newest first), each paired
    /// with its parent paragraph's title. `/` filters by annotation
    /// or paragraph title; `V` diffs the selection against its
    /// paragraph's current text; `Enter` opens that paragraph + its
    /// F6 picker. The counterpart to the per-paragraph `SnapshotPicker`.
    SnapshotBrowser {
        /// (parent_title, snapshot), newest first.
        entries: Vec<(String, Snapshot)>,
        cursor: usize,
        scroll: usize,
        /// Annotation / title substring filter (case-insensitive).
        filter: TextInput,
        /// Whether the `/` filter input has focus.
        filter_focused: bool,
    },
    /// 1.2.8+ — `Ctrl+V Shift+U` picker over the deleted-
    /// paragraph kill-ring. Renders each entry as title +
    /// original parent breadcrumb + first-line preview.
    /// Enter restores the cursor selection (removes from
    /// ring); Esc cancels. State carries only the cursor
    /// index — the entries live on `App.kill_ring`, read
    /// fresh each frame.
    KillRingPicker {
        cursor: usize,
    },
    /// 1.2.8+ — `Ctrl+Z o` floating shell pane.  Hosts an
    /// embedded nushell engine living on `App.shell_engine`;
    /// renders the turn buffer from `App.shell_history` +
    /// reads typed input from `input`.  `selection_mode`
    /// flips the pane into history-selection (Phase 6)
    /// where `↑↓` walks turns and `c` / `i` copy / insert.
    /// `scroll` is the line offset into the rendered turn
    /// buffer (anchored to the bottom by default so the
    /// most-recent output is visible).
    ShellPane {
        input: TextInput,
        /// Index into `App.shell_command_history` while the
        /// user is walking with Up/Down.  `None` when the
        /// user has typed something fresh (Down past the
        /// newest entry resets this to None and clears the
        /// input — same as the AI prompt history pattern).
        command_history_cursor: Option<usize>,
        /// 3.19 — the command being typed when `↑` first recalled history;
        /// `↓` past the newest entry restores it (see `input::recall_older`).
        command_draft: Option<String>,
        /// Selection mode: false = normal shell, true =
        /// "history selection mode" where `↑↓` walks turns,
        /// `c` copies, `i` inserts the selected output into
        /// the editor as a typst raw block.  Toggled by
        /// `Ctrl+Z h`.
        selection_mode: bool,
        /// Cursor index into `App.shell_history` while in
        /// selection mode.  Ignored when `selection_mode =
        /// false`.
        selection_cursor: usize,
        /// Scroll position into the turn-list rendering
        /// (lines from the bottom).  `0` keeps the newest
        /// output flush with the bottom of the pane.
        /// PgUp / PgDown bump this in 10-line steps; Home
        /// jumps to the top of the buffer, End back to the
        /// newest output.  Reset to `0` whenever a new turn
        /// is appended (so fresh output is auto-visible).
        /// Render clamps to the valid range; the field
        /// itself is allowed to grow past max_scroll without
        /// being written back.
        scroll: usize,
        /// 1.2.8+ — when `true`, an overlay renders on top
        /// of the pane listing chord + command basics.
        /// Toggled by `Ctrl+B H` while inside the pane.
        /// Other keys (Esc, any key) dismiss the overlay.
        /// Engine + history + scroll + input cursor all
        /// preserve underneath.
        show_help: bool,
    },
    /// 1.2.8+ — full-screen HJSON config editor for
    /// `<project_root>/inkhaven.hjson`.  Reuses the same
    /// `tui-textarea` widget as the paragraph editor, but
    /// stripped of all per-paragraph chrome (no gutter
    /// markers, no typst diagnostics, no lexicon hits, no
    /// match overlays).  Saving writes the buffer to disk
    /// and — when the saved bytes differ from the bytes
    /// loaded on open — flips `restart_required` so the
    /// renderer pops a "config changed; restart inkhaven"
    /// overlay on top.  The overlay is informational
    /// only; closing the modal returns to the main editor
    /// (which keeps running with the OLD config until the
    /// user actually quits + relaunches).  Esc closes the
    /// modal; a status-line warning fires when closing with
    /// unsaved edits.
    HjsonEditor {
        textarea: TextArea<'static>,
        /// Bytes loaded from disk at open time.  Used to
        /// (a) detect "buffer dirty since open" for Esc
        /// warnings and (b) decide whether the restart
        /// overlay fires after Ctrl+S.
        original_content: String,
        /// Absolute path to the HJSON file.  Captured at
        /// open time so a `cd` in another modal doesn't
        /// re-target the save.
        path: PathBuf,
        /// Set after a save whose written bytes != the
        /// pre-open original.  Render uses this to draw
        /// the centered restart-required overlay.  Any key
        /// dismisses the overlay (keeping the modal open).
        restart_required: bool,
        /// 3.19 — set by the first `Esc` on a dirty buffer; a second `Esc`
        /// (with no other key in between) discards the edits. Any other key
        /// clears it.
        discard_armed: bool,
        /// Vertical scroll into the editor lines (in rows).
        /// tui-textarea handles cursor + selection state
        /// internally; we own scroll because the editor's
        /// `widget()` path doesn't fit the custom-render
        /// styling we apply.
        scroll_row: usize,
        /// Horizontal scroll into the editor lines.
        scroll_col: usize,
    },
    /// 1.2.8+ — Ctrl+Q confirmation modal.  Opened only
    /// when `editor.confirm_quit = true` in HJSON.
    /// Y / Enter proceeds with the existing
    /// `request_quit` flow; N / Esc cancels.  No fields —
    /// the modal is fully transient.
    ConfirmQuit,
    /// 1.2.20+ Phase G — quit-time warning when the
    /// project's git working tree has uncommitted changes
    /// (`editor.warn_uncommitted_on_exit`).  Shown after
    /// the open buffer is autosaved; `count` is the number
    /// of changed/untracked paths.  Y / Enter quits
    /// anyway; N / Esc cancels.
    ConfirmQuitUncommitted {
        count: usize,
    },
    /// 1.2.9+ — TTS unavailable / disabled modal.  Opens
    /// when `Ctrl+B S` fires while either the feature is
    /// disabled in HJSON (`editor.tts.enabled = false`)
    /// or the TTS engine couldn't initialise on this
    /// platform.  `reason` is the user-facing text;
    /// `title` distinguishes "TTS disabled" from
    /// "TTS unavailable" in the modal header.  Any key
    /// dismisses.
    TtsUnavailable {
        title: String,
        reason: String,
    },
    /// 3.28 VL-H — the built-in voice is not installed and the engine is
    /// `auto` or `local`: offer to download it (the licence is shown).
    /// `y` starts the download in the background; `n` / Esc goes on with
    /// the current engine for this session (`after` is then run).
    TtsInstallOffer {
        after: crate::tui::app::TtsAfter,
        download: String,
    },
    /// 1.2.9+ — writing-streak heatmap modal (Ctrl+B
    /// Shift+G).  GitHub-style 13×7 grid of the last 91
    /// days of project-wide word deltas, plus the
    /// current streak, longest streak in the window,
    /// and per-month totals.  Data captured at open
    /// time so the modal doesn't re-query DuckDB every
    /// frame.  Esc closes.
    WritingStreakHeatmap {
        /// Project-wide word deltas, oldest first.
        /// Length 91 (13 weeks × 7 days).
        daily_words: Vec<i64>,
        /// Current consecutive-writing-days streak.
        streak_days: u32,
        /// Longest streak in the 91-day window.
        longest_streak: u32,
        /// Today (UTC) as `(year, month, day)` so the
        /// render can label months / paint today's
        /// cell with a marker without re-parsing.
        today_ymd: (i32, u32, u32),
    },
    /// 1.2.9+ — TTS save-as-audio path picker.  Opens
    /// when the user presses Ctrl+B Shift+R; the
    /// default path lands as `<project>/audio/<slug>.aiff`
    /// pre-filled in the input.  Enter spawns
    /// `say -o <path>` with the configured voice + rate;
    /// Esc cancels.  `body` carries the paragraph text;
    /// `voice` + `wpm` are captured at open time so a
    /// subsequent HJSON edit doesn't change what gets
    /// written.
    TtsSaveAsAudio {
        input: super::input::TextInput,
        body: String,
        voice: String,
        wpm: u16,
        voice_label: String,
        /// 3.28 VL-K — the engine writes WAV, so Tab can switch the
        /// path between `.wav` and `.mp3` (encoded in process).
        mp3_ok: bool,
    },
    /// 1.2.9+ — TTS playback modal.  Opens when
    /// `Ctrl+B S` successfully kicks off speech via
    /// `tts-rs`.  The actual TTS engine handle lives on
    /// `App.tts_engine` (lazy-init, reused across
    /// playbacks).  `started_at` drives the elapsed-time
    /// counter; `preview` is the first ~80 chars of the
    /// paragraph for the modal title.  The render loop
    /// polls `tts.is_speaking()` each frame and closes
    /// the modal automatically when playback ends.  Any
    /// key calls `tts.stop()` and closes the modal.
    TtsPlayback {
        started_at: std::time::Instant,
        preview: String,
        voice_label: String,
    },
    /// 1.2.9+ — sentence-rhythm gauge modal
    /// (Ctrl+B Shift+H).  Built once at open time
    /// from the open paragraph's body; the render
    /// loop reads cached stats and paints a per-
    /// sentence bar list + outlier callouts.  Esc
    /// closes; PgUp/PgDn/↑/↓ scroll the per-
    /// sentence list.
    SentenceRhythm {
        stats: super::sentence_rhythm::RhythmStats,
        scroll: usize,
    },
    /// 1.2.9+ — project-wide concordance modal
    /// (Ctrl+B Shift+L).  Built once at open time from
    /// the in-memory hierarchy + paragraph bodies; the
    /// render loop just slices `data.entries` against
    /// the live `filter` text.  Esc closes, arrow keys
    /// move the cursor, `s` toggles sort, typing
    /// narrows by prefix (or substring once a `*` is
    /// in the filter).
    Concordance {
        data: super::concordance::ConcordanceData,
        filter: super::input::TextInput,
        cursor: usize,
        scroll: usize,
        sort: super::concordance::SortMode,
        /// Cached "visible" view that mirrors `entries`
        /// under the current filter.  Rebuilt by
        /// `App::concordance_refilter` whenever filter
        /// text or sort mode change.  Stores indices
        /// into `data.entries`.
        visible: Vec<usize>,
    },
    /// 1.2.13+ Phase C.2 — `Ctrl+B Q` / `Ctrl+B Shift+Q`
    /// disambiguation picker.  Pops only when 2+ Language
    /// sub-books exist; with 0 the chord errors out, with
    /// exactly 1 the translation kicks off directly without
    /// the modal.  Carries the parsed source body + title
    /// + direction so the commit handler can spawn the
    /// inference without re-reading editor state (the editor
    /// may have moved between open and commit).
    TranslationLanguagePicker {
        /// (language-sub-book uuid, display name) pairs in
        /// canonical hierarchy order — matches the order the
        /// per-language sub-letter sub-chord will assume in
        /// a future iteration.
        entries: Vec<(Uuid, String)>,
        cursor: usize,
        direction: TranslationDirection,
        source_title: String,
        source_body: String,
    },
    /// 1.2.14+ Phase A.2 — `Ctrl+V Shift+H` picker.
    /// Lists every plot-thread paragraph under the
    /// `Threads` system book with summary columns.
    /// `↑↓` navigate; `Enter` open in editor;
    /// `Shift+Enter` pin to secondary; `w` open the
    /// weave-view sub-modal; `/` filter by typed
    /// substring; `Esc` close.
    ThreadsPicker {
        /// Summary rows materialised at open time so
        /// scrolling doesn't re-parse HJSON.  Built by
        /// `App::collect_thread_picker_entries`.
        entries: Vec<ThreadsPickerEntry>,
        cursor: usize,
        /// Substring filter typed via `/`.  Empty →
        /// every entry visible.  Match is
        /// case-insensitive against name + status +
        /// weight.
        filter: super::input::TextInput,
        /// True while `/` filter input is active —
        /// keystrokes go to the filter, `Enter` /
        /// `Esc` exit filter mode (not the modal).
        filter_active: bool,
        /// Cached indices into `entries` matching the
        /// current filter.  Rebuilt on filter edits.
        visible: Vec<usize>,
    },
    /// 1.2.14+ Phase C.2 — project-wide comments
    /// panel.  Materialises every paragraph's
    /// `.comments.json` sidecar at open time so
    /// scrolling is pure cursor math; resolve /
    /// delete / unresolve write through to disk
    /// IMMEDIATELY (no batch-on-close) so a
    /// crash mid-review doesn't lose decisions.
    /// Pops on `Ctrl+V Shift+C` from any pane.
    CommentsPanel {
        /// All comments, paragraph-grouped, in
        /// hierarchy / created-at order.
        entries: Vec<CommentsPanelEntry>,
        cursor: usize,
        /// Substring filter typed via `/`.  Empty
        /// → every visible entry.  Match is
        /// case-insensitive against the comment
        /// text + author + paragraph breadcrumb.
        filter: super::input::TextInput,
        /// True while `/` filter input is active —
        /// keystrokes go to the filter, `Enter` /
        /// `Esc` exit filter mode (not the
        /// modal).
        filter_active: bool,
        /// When true, resolved comments are
        /// hidden.  Toggled with `R`.  Default
        /// `true` — focused on actionable work.
        hide_resolved: bool,
        /// Cached indices into `entries` after
        /// applying the `filter` + `hide_resolved`
        /// pass.
        visible: Vec<usize>,
    },
    /// 1.2.14+ Phase Q.3 — `Ctrl+V f` inline
    /// footnote editor.  Multi-line text input
    /// (like `Modal::CommentEditor` but the body
    /// becomes `#footnote[…]` Typst markup or
    /// `[^id]` markdown at the cursor on commit
    /// instead of writing a sidecar).
    FootnoteEditor {
        textarea: tui_textarea::TextArea<'static>,
        paragraph_id: Uuid,
        /// 3.19 — first `Esc` on a non-empty body arms the discard; the
        /// second cancels. Any other key clears it.
        discard_armed: bool,
    },
    /// 1.2.14+ Phase Q.4 — `Ctrl+V Shift+G`
    /// project goal modal.  Materialises the
    /// word-count math at open time so the
    /// render path is pure read.  Esc-only —
    /// the modal doesn't mutate config.
    ProjectGoalModal {
        data: super::project_goal::ProjectGoalData,
    },
    /// 1.2.14+ Phase Q.4 — `Ctrl+V y` style
    /// transfer picker.  Pops first; on a
    /// commit, the source paragraph is rewritten
    /// in the picked reference paragraph's style
    /// via the AI pane stream.
    StyleTransferPicker {
        entries: Vec<(Uuid, String)>,
        cursor: usize,
        filter: super::input::TextInput,
        filter_active: bool,
        visible: Vec<usize>,
        /// Paragraph being rewritten — UUID
        /// captured at open time so a mid-flight
        /// paragraph switch doesn't confuse the
        /// commit handler.
        target_paragraph_id: Uuid,
    },
    /// 1.2.14+ Phase C.1 — comment editor.  Pops on
    /// `Ctrl+V c` once the anchor span has been
    /// resolved (selection range or word-at-cursor).
    /// Multi-line TextArea for the comment body;
    /// `Ctrl+S` / `Esc` commit, `Esc` (when buffer
    /// empty) cancels.  On commit, a new `Comment`
    /// is appended to the open paragraph's sidecar
    /// JSON file with the anchor span, current
    /// author, and `created_at: now`.
    CommentEditor {
        /// Multi-line buffer for the comment body.
        textarea: tui_textarea::TextArea<'static>,
        /// 3.19 — first `Esc` on a non-empty comment arms the discard; the
        /// second cancels. Any other key clears it.
        discard_armed: bool,
        /// Character span the comment anchors to in
        /// the underlying paragraph body.
        anchor_start: usize,
        anchor_end: usize,
        /// Snippet of the anchor span's text (≤80
        /// chars) for the modal header so the
        /// author sees what they're commenting on.
        anchor_preview: String,
        /// Paragraph UUID the comment belongs to —
        /// used to dispatch the save to the right
        /// OpenedDoc when the modal commits.
        paragraph_id: Uuid,
    },
    /// 1.2.14+ Phase D.4 — TUI thread doctor.
    /// Matches `inkhaven thread doctor` output:
    /// status + weight distributions + average
    /// tension + three blind-spot detector
    /// passes.  Read-only; `Esc` closes.
    ThreadDoctor {
        data: ThreadDoctorData,
    },
    /// 1.2.15+ Phase D.3 — project-wide doctor
    /// panel.  TUI surface for `inkhaven doctor
    /// --scan` + `--autofix` (D.1/D.2).  Cursor-
    /// driven table of findings; `r` applies the
    /// highlighted finding's repair, `R` applies
    /// every repair, `Esc` closes.  Status messages
    /// after each repair land on the regular
    /// status bar so the user can see what
    /// happened without scrolling the modal.
    DoctorPanel {
        findings: Vec<crate::cli::doctor_scan::ScanFinding>,
        cursor: usize,
        scroll: usize,
        last_status: Option<String>,
    },
    /// 1.2.16+ Phase P.6 — snippet picker
    /// placeholder modal.  Pushed mid-expansion
    /// by `maybe_expand_snippet` when the snippet
    /// body contains `{char_lookup}` /
    /// `{place_lookup}` / `{artefact_lookup}`.
    /// The editor has already pasted the head;
    /// on Enter we insert the picked entry's
    /// title + the stashed `tail`.  On Esc we
    /// insert the literal placeholder string +
    /// tail so the user sees what was there and
    /// can fix it manually.
    /// 1.2.16+ Phase A.2 — manuscript intelligence
    /// dashboard.  Opened via `Ctrl+V Shift+J`
    /// (View layer, J for Journal).  Snapshot
    /// data computed once at open; `↑↓` scrolls,
    /// `e` exports to markdown, `Esc` closes.
    Journal {
        snapshot: super::journal::JournalSnapshot,
        scroll: usize,
        last_status: Option<String>,
    },
    /// 1.2.17+ T.6 — TTS voice picker (`Ctrl+B Shift+V`).
    /// Opened via `App::open_tts_voice_picker`.  Modal-
    /// local key handler:
    ///   * `↑↓` / `PgUp` / `PgDn` / `Home` / `End` —
    ///     navigate.
    ///   * Printable chars — extend the filter; the
    ///     selected row falls back to the first match.
    ///   * `Backspace` — pop the filter.
    ///   * `Enter` — download (if not present) and set
    ///     the runtime voice.  Blocks the UI for the
    ///     download (~5–30s on a fast connection).
    ///   * `d` — remove a downloaded voice + update the
    ///     LRU index.
    ///   * `Esc` — close.
    TtsVoicePicker {
        state: super::voice_picker::TtsVoicePickerState,
    },
    /// 1.2.18+ R.4 — reader-pace preview
    /// (`Ctrl+B Shift+E`).  Teleprompter that advances a
    /// highlight through the open paragraph at
    /// `editor.reading_wpm`.  Modal-local keys: `Space`
    /// pause/resume, `←/→` step the highlight, `r`
    /// restart, `Esc` close.  The advance is driven by
    /// `App::tick_reader_pace` from the main loop —
    /// `started_at` + `accumulated` give the elapsed
    /// reading time across pause/resume cycles.
    ReaderPace {
        /// Tokenised prose (whitespace-split words).
        words: Vec<String>,
        /// When the current play segment started.  Only
        /// meaningful while `!paused`.
        started_at: std::time::Instant,
        /// Reading time accumulated across prior play
        /// segments (frozen on pause, resumed on play).
        accumulated: std::time::Duration,
        /// True while paused (highlight frozen).
        paused: bool,
        /// Words-per-minute snapshot (from config at
        /// open time).
        wpm: u32,
    },
    SnippetPicker {
        kind: super::snippets::SnippetPickerKind,
        /// Type-to-filter input.
        input: super::input::TextInput,
        /// All system-book entry titles for
        /// `kind`.  Built once at modal open.
        candidates: Vec<String>,
        /// Indices into `candidates` that match
        /// the current filter.  Rebuilt on every
        /// `input` change.
        matches: Vec<usize>,
        /// Index into `matches` for the
        /// highlighted row.
        cursor: usize,
        /// Text to insert after the picked entry.
        /// Captured at modal-open time.
        tail: String,
    },
    /// 1.2.14+ Phase A.2 — swim-lane weave view.
    /// Pushed by `w` from inside `ThreadsPicker`;
    /// `Esc` returns to the picker (stored in
    /// `return_to`).  Rendered as a row-per-thread
    /// table with one column per Chapter across every
    /// user book; each cell shows a count of
    /// paragraphs in that chapter that link to the
    /// thread, with `Enter` jumping to the first
    /// linking paragraph in the cell.
    ThreadWeaveView {
        /// Threads down the side, in the same order
        /// the picker showed them.
        threads: Vec<ThreadsPickerEntry>,
        /// Chapter columns across the top, in
        /// canonical hierarchy order.  `(chapter_id,
        /// book_title, chapter_title)`.
        chapters: Vec<(Uuid, String, String)>,
        /// `grid[thread_idx][chapter_idx]` is the set
        /// of paragraph UUIDs in that chapter that
        /// link to that thread.  Pre-computed at
        /// open time so navigation is pure cursor
        /// math.
        grid: Vec<Vec<Vec<Uuid>>>,
        cursor_row: usize,
        cursor_col: usize,
        scroll_row: usize,
        scroll_col: usize,
        return_to: Box<Modal>,
    },
    /// OUTLINE-1 — the full-screen manuscript Outline pane (`Ctrl+2` /
    /// `Ctrl+B Shift+O`). A lightweight open/closed marker: the persisted view
    /// state (expand flags, cursor, scroll, filter) lives on `App.outline_state`
    /// so it survives close/reopen and round-trips to the sidecar. (The inline
    /// `/` filter editing state lands in O-P5.)
    Outline,
    /// DIALOG-1 — the per-character dialogue fingerprint view (`Ctrl+V Shift+Q`).
    /// `rows` are pre-rendered text lines (header + ASCII metric bars + a
    /// compare line); scrollable, read-only.
    DialogueFingerprint {
        rows: Vec<String>,
        cursor: usize,
    },
    /// CHAR-1 — the per-character arc view (`Ctrl+V Shift+N`). `rows` are
    /// pre-rendered text lines (declaration + chapter state chain + agency +
    /// stalls + checks + planning gaps); scrollable, read-only.
    CharacterArc {
        rows: Vec<String>,
        cursor: usize,
    },
    /// SEMNET — the knowledge-graph neighbourhood view (graph hub → `n`) for the
    /// open paragraph. `rows` are the pre-rendered `render_neighbourhood` tree;
    /// scrollable, read-only.
    GraphNeighbourhood {
        rows: Vec<String>,
        cursor: usize,
    },
    /// GRAPHMIND — the knowledge-graph hub (`Ctrl+B z`): a tiny menu onto the
    /// graph (`n` neighbourhood, `i` inbox).
    GraphHub,
    /// GRAPHMIND — the edge inbox (graph hub → `i`): the advisory `Judged` stance
    /// edges awaiting triage. Each row is `(edge id, rendered line)`; the cursor
    /// row is promotable (`P`) / dismissable (`d`).
    GraphEdgeInbox {
        rows: Vec<(uuid::Uuid, String)>,
        cursor: usize,
    },
}

/// 1.2.14+ Phase C.2 — one row of the project-
/// wide comments panel.  Snapshots the comment
/// data + the surrounding paragraph metadata so
/// the panel can render + navigate without
/// re-walking the hierarchy / re-reading
/// sidecars per keystroke.
#[derive(Debug, Clone)]
pub(super) struct CommentsPanelEntry {
    pub paragraph_id: Uuid,
    /// Paragraph slug-path breadcrumb shown in the
    /// panel ("manuscript-en/chapter-3/03-rain").
    pub paragraph_breadcrumb: String,
    /// Absolute path to the paragraph's `.typ` —
    /// resolved once at open time so the resolve /
    /// delete dispatchers can re-load + re-write
    /// the sidecar without walking the hierarchy
    /// again.
    pub typ_abs_path: std::path::PathBuf,
    /// Index of this comment inside the sidecar's
    /// `comments` Vec.  Used by the
    /// resolve / delete dispatchers to locate the
    /// right comment when the sidecar is
    /// reloaded.
    pub comment_index: usize,
    pub author: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub resolved: bool,
    pub text: String,
    pub char_start: usize,
    /// Span end character offset.  Reserved for a
    /// future "open paragraph + SELECT span" jump
    /// (Enter currently positions the cursor at
    /// char_start; it doesn't select the range).
    #[allow(dead_code)]
    pub char_end: usize,
    /// One-indexed position of this comment among
    /// its paragraph's comments (`(2, 5)` means
    /// the 2nd of 5).  Drives the per-row
    /// `(N/M in ¶)` dense indicator in the panel.
    pub paragraph_position: usize,
    pub paragraph_total_comments: usize,
}

/// 1.2.14+ Phase D.4 — TUI thread doctor
/// snapshot.  Computed at modal-open time;
/// renderer is pure read.  Identical math to the
/// CLI `inkhaven thread doctor`.
#[derive(Debug, Clone)]
pub(super) struct ThreadDoctorData {
    pub thread_count: usize,
    pub avg_tension: f32,
    pub status_distribution: Vec<(String, usize)>,
    pub weight_distribution: Vec<(String, usize)>,
    pub zero_links: Vec<String>,
    pub payoff_unfired: Vec<String>,
    pub dormant: Vec<String>,
}

/// 1.2.14+ Phase A.2 — one row of the Threads
/// picker.  Mirrors the summary fields the CLI
/// `inkhaven thread list` reads.  Built once at
/// picker-open time + cached for the lifetime of
/// the modal so HJSON parsing happens only once
/// per session.
#[derive(Debug, Clone)]
pub(super) struct ThreadsPickerEntry {
    pub id: Uuid,
    /// Paragraph slug-derived title — what the tree
    /// pane shows.
    pub name: String,
    /// `title:` field from the HJSON body.  Falls
    /// back to `name` when the HJSON lacks one.
    pub title_field: String,
    pub status: String,
    pub weight: String,
    pub tension: i32,
    pub character_count: usize,
    pub place_count: usize,
    /// Reverse-link count — paragraphs anywhere in
    /// the project whose `linked_paragraphs`
    /// includes this thread's UUID.
    pub link_count: usize,
}

/// 1.2.13+ Phase C.2 — direction the translation flow runs in.
/// `ToInvented` is the headline `Ctrl+B Q` ("translate INTO the
/// invented language for the manuscript"); `FromInvented` is the
/// reverse-direction `Ctrl+B Shift+Q` for roundtrip testing
/// ("does the LLM understand its own grammar?").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TranslationDirection {
    /// Working language → invented language.
    ToInvented,
    /// Invented language → working language.
    FromInvented,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, ticks: i64, track: Option<&str>) -> EventPickerEntry {
        EventPickerEntry {
            id: Uuid::nil(),
            title: title.into(),
            start_ticks: ticks,
            start_str: format!("{ticks}"),
            glyph: "●".into(),
            track: track.map(str::to_owned),
            is_orphan: false,
        }
    }

    #[test]
    fn filter_none_passes_all() {
        let es = vec![
            entry("A", 0, Some("main")),
            entry("B", 1, Some("flashback")),
        ];
        assert_eq!(visible_event_entries(&es, None).len(), 2);
    }

    #[test]
    fn filter_track_case_insensitive() {
        let es = vec![
            entry("A", 0, Some("main")),
            entry("B", 1, Some("flashback")),
            entry("C", 2, None),
        ];
        let hits = visible_event_entries(&es, Some("MAIN"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "A");
    }
}
