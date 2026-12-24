//! Tree-sitter-driven syntax highlighting for the editor pane.
//!
//! The widget we use (`tui_textarea::TextArea`) has zero public hooks for
//! per-token coloring (its span builder is `pub(crate)`), so we use it
//! purely as a state model — lines, cursor, selection, undo — and drive
//! rendering ourselves with the data tree-sitter-highlight produces.

use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthChar;
use tree_sitter_highlight::{
    HighlightConfiguration, HighlightEvent, Highlighter as TsHighlighter,
};

/// Highlight names registered with tree-sitter-highlight. Order matters: when
/// a query captures a name like `@markup.heading.1`, tree-sitter-highlight
/// uses the longest prefix match against this list. So `markup.heading.1`
/// must appear before `markup.heading`, which must appear before `markup`.
const HIGHLIGHT_NAMES: &[&str] = &[
    "constant.numeric",
    "constant.character.escape",
    "constant.character",
    "constant.builtin.boolean",
    "constant.builtin",
    "constant",
    "string",
    "function.method",
    "function",
    "keyword.control.conditional",
    "keyword.control.repeat",
    "keyword.control.import",
    "keyword.control",
    "keyword.storage.type",
    "keyword.operator",
    "keyword",
    "operator",
    "tag",
    "variable",
    "markup.heading.marker",
    "markup.heading.1",
    "markup.heading.2",
    "markup.heading.3",
    "markup.heading.4",
    "markup.heading.5",
    "markup.heading.6",
    "markup.heading",
    "markup.bold",
    "markup.italic",
    "markup.quote",
    "markup.raw.block",
    "markup.raw",
    "markup.list",
    "comment",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation",
];

fn style_for_name(name: &str, theme: &super::theme::Theme) -> Style {
    match name {
        "comment" => Style::default()
            .fg(theme.syntax_comment)
            .add_modifier(Modifier::ITALIC),

        "string" => Style::default().fg(theme.syntax_string),

        "constant.numeric" => Style::default().fg(theme.syntax_number),
        "constant.character.escape" => Style::default().fg(theme.syntax_operator),
        "constant.character" => Style::default().fg(theme.syntax_number),
        "constant.builtin.boolean" | "constant.builtin" | "constant" => {
            Style::default().fg(theme.syntax_number)
        }

        "function" | "function.method" => Style::default().fg(theme.syntax_function),

        "keyword.control.conditional" | "keyword.control.repeat" | "keyword.control.import"
        | "keyword.control" | "keyword.storage.type" | "keyword" => Style::default()
            .fg(theme.syntax_keyword)
            .add_modifier(Modifier::BOLD),
        "keyword.operator" => Style::default().fg(theme.syntax_keyword),
        "operator" => Style::default().fg(theme.syntax_operator),

        "tag" => Style::default().fg(theme.syntax_tag),
        "variable" => Style::default(),

        "markup.heading.marker" => Style::default()
            .fg(theme.syntax_heading)
            .add_modifier(Modifier::DIM),
        "markup.heading.1" => Style::default()
            .fg(theme.syntax_heading)
            .add_modifier(Modifier::BOLD),
        "markup.heading.2" => Style::default()
            .fg(theme.syntax_heading)
            .add_modifier(Modifier::BOLD),
        "markup.heading.3" | "markup.heading.4" | "markup.heading.5" | "markup.heading.6"
        | "markup.heading" => Style::default().fg(theme.syntax_heading),
        "markup.bold" => Style::default()
            .fg(theme.syntax_bold)
            .add_modifier(Modifier::BOLD),
        "markup.italic" => Style::default()
            .fg(theme.syntax_italic)
            .add_modifier(Modifier::ITALIC),
        "markup.quote" => Style::default()
            .fg(theme.syntax_quote)
            .add_modifier(Modifier::ITALIC),
        "markup.raw.block" | "markup.raw" => {
            Style::default().fg(theme.syntax_raw).bg(Color::Reset)
        }
        "markup.list" => Style::default().fg(theme.syntax_list_marker),

        "punctuation.bracket" | "punctuation.delimiter" | "punctuation" => {
            Style::default().add_modifier(Modifier::DIM)
        }

        _ => Style::default(),
    }
}

/// A contiguous run of source characters that share a single style.
#[derive(Debug, Clone)]
pub struct StyledRun {
    pub text: String,
    pub style: Style,
}

/// Inclusive rectangular selection in source coordinates.
#[derive(Debug, Clone, Copy)]
pub struct BlockSelection {
    pub row_min: usize,
    pub row_max: usize,
    pub col_min: usize,
    pub col_max: usize,
}

impl BlockSelection {
    pub fn from_anchor_and_cursor(anchor: (usize, usize), cursor: (usize, usize)) -> Self {
        let (a_r, a_c) = anchor;
        let (c_r, c_c) = cursor;
        Self {
            row_min: a_r.min(c_r),
            row_max: a_r.max(c_r),
            col_min: a_c.min(c_c),
            col_max: a_c.max(c_c),
        }
    }

    pub fn contains(&self, row: usize, col: usize) -> bool {
        row >= self.row_min && row <= self.row_max && col >= self.col_min && col <= self.col_max
    }
}

/// A wrapped visual row: a subset of one source line's styled runs, along
/// with the source-character column at which this visual row starts. Used by
/// the word-wrap editor path so selection / cursor logic can map between
/// source and visual coordinates.
#[derive(Debug, Clone)]
pub struct VisualRow {
    pub runs: Vec<StyledRun>,
    pub src_row: usize,
    /// Character index in the source line where this visual row begins.
    pub src_col_start: usize,
    /// Total characters on this visual row (sum of run lengths).
    pub width_chars: usize,
}

/// Word-wrap one source line's runs to fit within `width` terminal columns.
/// Prefers breaking at whitespace (last space within the segment); falls back
/// to hard-breaking when a single token exceeds the width. Always returns at
/// least one row, even for an empty source line.
/// R4 — terminal cell width of a char: 2 for CJK / wide, 0 for combining marks,
/// 1 for the rest. So the editor's cursor / click / wrap column math lines up
/// with what the terminal actually draws. For 1-cell text (Latin, Cyrillic) this
/// equals the char count, so nothing changes there.
pub(in crate::tui) fn char_cells(c: char) -> usize {
    UnicodeWidthChar::width(c).unwrap_or(0)
}

/// R4 — cell width of a slice of chars (prefix-sum of [`char_cells`]).
pub(in crate::tui) fn cells_of(chars: &[char]) -> usize {
    chars.iter().copied().map(char_cells).sum()
}

pub fn wrap_line(runs: &[StyledRun], src_row: usize, width: usize) -> Vec<VisualRow> {
    if width == 0 {
        return vec![VisualRow {
            runs: runs.to_vec(),
            src_row,
            src_col_start: 0,
            width_chars: runs.iter().map(|r| r.text.chars().count()).sum(),
        }];
    }

    // Flatten to (char, style) so wrap boundaries can fall mid-run.
    let chars: Vec<(char, Style)> = runs
        .iter()
        .flat_map(|r| r.text.chars().map(move |c| (c, r.style)))
        .collect();

    if chars.is_empty() {
        return vec![VisualRow {
            runs: Vec::new(),
            src_row,
            src_col_start: 0,
            width_chars: 0,
        }];
    }

    let mut out: Vec<VisualRow> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        // R4 — take as many chars as fit in `width` CELLS (a CJK char is 2
        // cells, a combining mark 0), not `width` chars, so a wrapped row never
        // overflows the pane. Always take ≥ 1 char to avoid an infinite loop when
        // a single wide char is wider than the pane.
        let mut take = 0usize;
        let mut cells = 0usize;
        for (c, _) in &chars[i..] {
            let cw = char_cells(*c);
            if take > 0 && cells + cw > width {
                break;
            }
            cells += cw;
            take += 1;
        }
        let take = take.max(1);
        let mut end = i + take;
        // If we didn't consume the rest of the line, try to break on a space.
        if end < chars.len() {
            if let Some(rel) = chars[i..end]
                .iter()
                .rposition(|(c, _)| c.is_whitespace())
            {
                // Break AFTER the whitespace.
                end = i + rel + 1;
            }
        }
        let segment = &chars[i..end];
        // Compress segment back into runs by merging adjacent identical styles.
        let mut row_runs: Vec<StyledRun> = Vec::new();
        for (c, style) in segment {
            if let Some(last) = row_runs.last_mut() {
                if last.style == *style {
                    last.text.push(*c);
                    continue;
                }
            }
            row_runs.push(StyledRun {
                text: c.to_string(),
                style: *style,
            });
        }
        out.push(VisualRow {
            runs: row_runs,
            src_row,
            src_col_start: i,
            width_chars: end - i,
        });
        i = end;
    }
    out
}

/// Per-character "added since last save" bitmap for a single source line.
/// True means the char is new (will be rendered bold).
pub type AddedFlags<'a> = Option<&'a [bool]>;

/// One regex hit projected onto a single source row, used by the renderer
/// to paint matches red. `is_current` marks the hit that the cursor is
/// parked on (gets a brighter highlight).
#[derive(Debug, Clone, Copy)]
pub struct RowHit {
    pub col_start: usize,
    pub col_end: usize,
    pub is_current: bool,
}

/// 1.2.14+ Phase C.1.1 — return the comment-span
/// style modifier for `col`, or `None` if no
/// comment touches this column.  Active
/// (unresolved) comments use
/// `theme.comment_span_modifier` (default
/// `underline+italic`); resolved comments use a
/// dim modifier so historical context stays
/// visible without active-noise.
fn comment_style_at(
    comment_hits: &[super::comments::RowHit],
    col: usize,
    theme: &super::theme::Theme,
) -> Option<Style> {
    for hit in comment_hits {
        if col >= hit.col_start && col < hit.col_end {
            return Some(if hit.resolved {
                Style::default().add_modifier(Modifier::DIM)
            } else {
                Style::default().add_modifier(theme.comment_span_modifier)
            });
        }
    }
    None
}

fn match_style_at(
    row_hits: &[RowHit],
    col: usize,
    theme: &super::theme::Theme,
) -> Option<Style> {
    for hit in row_hits {
        if col >= hit.col_start && col < hit.col_end {
            return Some(if hit.is_current {
                Style::default()
                    .bg(theme.search_current_bg)
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().bg(theme.search_match_bg).fg(Color::Black)
            });
        }
    }
    None
}

/// Foreground style for a Place/Character lexicon hit at the given column,
/// Style override at `col` for any lexicon hit covering that column,
/// or None when no hit applies. Precedence on overlap (rare; the
/// builder dedupes case-insensitive titles across categories before
/// they reach here):
///
///   Place > Character > Artefact > Note
///
/// Higher categories paint over lower so a name catalogued as both a
/// Place and a Note shows in the Place style.
fn lex_style_at(
    hits: &[super::lexicon::LexHit],
    col: usize,
    theme: &super::theme::Theme,
) -> Option<Style> {
    use super::lexicon::LexCategory;
    fn rank(c: LexCategory) -> u8 {
        match c {
            LexCategory::Place => 5,
            LexCategory::Character => 4,
            LexCategory::Artefact => 3,
            // 1.2.13+ — Language hits rank just above
            // Notes so they win the per-cell style
            // dispatch against the dim Note underline.
            // Could go higher if invented-language
            // overlay is more important to the author
            // than character / place chips; users
            // tune via Phase D's per-category
            // priority HJSON knobs.
            LexCategory::Language => 2,
            LexCategory::Note => 1,
            // MYTH-1 — symbols rank above notes/language but below the named
            // entities, so a place/character name still wins a contested cell.
            LexCategory::Symbol => 2,
        }
    }
    let mut chosen: Option<LexCategory> = None;
    for hit in hits {
        if col >= hit.col_start && col < hit.col_end {
            chosen = Some(match chosen {
                Some(prev) if rank(prev) >= rank(hit.category) => prev,
                _ => hit.category,
            });
        }
    }
    chosen.map(|cat| match cat {
        LexCategory::Place => Style::default()
            .fg(theme.places_fg)
            .add_modifier(Modifier::BOLD),
        LexCategory::Character => Style::default()
            .fg(theme.characters_fg)
            .add_modifier(Modifier::BOLD),
        LexCategory::Artefact => Style::default()
            .fg(theme.artefacts_fg)
            .add_modifier(Modifier::BOLD),
        LexCategory::Note => Style::default()
            .fg(theme.notes_underline_fg)
            .add_modifier(Modifier::UNDERLINED),
        // 1.2.13+ — invented-language dictionary
        // hits.  Italic + colour (default soft
        // teal-mauve) distinguishes them from the
        // bold place / character chips.  Italic is
        // mnemonic for "this is a word in another
        // language" — same convention typesetters
        // use for foreign-language inclusions in
        // English prose.
        LexCategory::Language => Style::default()
            .fg(theme.language_word_fg)
            .add_modifier(Modifier::ITALIC),
        // MYTH-1 — declared symbol vocabulary, lavender. Bold like the named
        // entities, but its own hue so symbolic density reads at a glance.
        LexCategory::Symbol => Style::default()
            .fg(theme.myth_symbol_fg)
            .add_modifier(Modifier::BOLD),
    })
}

/// 1.2.9+ — style-warning overlay.  Returns the colour
/// to patch onto a span when `col` falls inside a hit.
/// Style is a foreground + underline; we don't override
/// modifiers other than UNDERLINED so the warning
/// composes cleanly with bold (added-since-save) /
/// italic / etc.
fn style_warning_style_at(
    hits: &[super::style_warnings::StyleHit],
    col: usize,
    theme: &super::theme::Theme,
) -> Option<Style> {
    use super::style_warnings::StyleWarningKind;
    let kind = hits
        .iter()
        .find(|h| col >= h.col_start && col < h.col_end)
        .map(|h| h.kind)?;
    // 1.2.12+ — per-detector modifier comes from the
    // theme so users can override the default
    // UNDERLINED on terminals where it reads faint
    // (or doesn't read at all).
    Some(match kind {
        StyleWarningKind::FilterWord => Style::default()
            .fg(theme.style_warning_filter_word_fg)
            .add_modifier(theme.style_warning_filter_word_modifier),
        StyleWarningKind::RepeatedPhrase => Style::default()
            .fg(theme.style_warning_repeated_phrase_fg)
            .add_modifier(theme.style_warning_repeated_phrase_modifier),
        StyleWarningKind::ShowDontTell => Style::default()
            .fg(theme.style_warning_show_dont_tell_fg)
            .add_modifier(theme.style_warning_show_dont_tell_modifier),
        // 1.2.20+ C.1.b — the echo overlay has its own
        // colour: a cross-paragraph echo and a
        // within-paragraph repeat are different findings,
        // so they must not read as the same overlay.
        StyleWarningKind::Echo => Style::default()
            .fg(theme.style_warning_echo_fg)
            .add_modifier(theme.style_warning_echo_modifier),
        // 1.3.9 — anachronism gets its own warm amber-orange "wrong era"
        // hue (live editor underline + Editorial Pass), distinct from the
        // show-don't-tell teal it borrowed in 1.3.8.
        StyleWarningKind::Anachronism => Style::default()
            .fg(theme.style_warning_anachronism_fg)
            .add_modifier(theme.style_warning_show_dont_tell_modifier),
        // 1.4.8+ TERMS-1 — banned synonym: a red "wrong term" underline,
        // distinct from the anachronism amber.
        StyleWarningKind::BannedSynonym => Style::default()
            .fg(theme.style_warning_banned_synonym_fg)
            .add_modifier(theme.style_warning_show_dont_tell_modifier),
    })
}

/// Compute which characters in `current` differ from `saved`, returning a
/// bool-per-char vector aligned with `current`. Uses the longest common
/// prefix + suffix method: characters between the two unchanged regions are
/// marked added. Works well for the common case of typing inside one line;
/// for cross-line inserts the per-line index alignment may misattribute, but
/// the next save resets the snapshot so drift is bounded.
pub fn diff_added(saved: &str, current: &str) -> Vec<bool> {
    let s: Vec<char> = saved.chars().collect();
    let c: Vec<char> = current.chars().collect();
    let prefix = s.iter().zip(c.iter()).take_while(|(a, b)| a == b).count();
    let s_rem = &s[prefix..];
    let c_rem = &c[prefix..];
    let suffix = s_rem
        .iter()
        .rev()
        .zip(c_rem.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut flags = vec![false; c.len()];
    let end = c.len().saturating_sub(suffix);
    for f in &mut flags[prefix..end] {
        *f = true;
    }
    flags
}

/// Build spans for a wrapped visual row. Unlike `build_row_spans`, no
/// horizontal scrolling applies (the row already fits the viewport). Selection
/// is in source coordinates and intersected with this row's source range.
pub fn build_visual_row_spans(
    row: &VisualRow,
    selection: Option<((usize, usize), (usize, usize))>,
    block: Option<BlockSelection>,
    added: AddedFlags,
    matches: &[RowHit],
    lex_hits: &[super::lexicon::LexHit],
    style_hits: &[super::style_warnings::StyleHit],
    comment_hits: &[super::comments::RowHit],
    correction: AddedFlags,
    bracket_match: Option<[(usize, usize); 2]>,
    theme: &super::theme::Theme,
) -> Vec<ratatui::text::Span<'static>> {
    use ratatui::text::Span;

    let sel_range_in_row: Option<(usize, usize)> = selection.and_then(|((r1, c1), (r2, c2))| {
        let row_start = row.src_col_start;
        let row_end = row.src_col_start + row.width_chars;
        if row.src_row < r1 || row.src_row > r2 {
            return None;
        }
        let sel_start = if row.src_row == r1 { c1 } else { 0 };
        let sel_end = if row.src_row == r2 { c2 } else { usize::MAX };
        let s = sel_start.max(row_start);
        let e = sel_end.min(row_end);
        if s >= e {
            None
        } else {
            // Convert to relative-to-row indices.
            Some((s - row_start, e - row_start))
        }
    });

    // Process per-char so the "added" bitmap can give different styles to
    // adjacent characters. Sibling spans merge when their styles match, so
    // the cell count is at most O(chars).
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut visual_col = 0usize;
    for run in &row.runs {
        for c in run.text.chars() {
            let src_col = row.src_col_start + visual_col;
            let is_selected =
                sel_range_in_row.is_some_and(|(s, e)| visual_col >= s && visual_col < e);
            let is_block = block.is_some_and(|b| b.contains(row.src_row, src_col));
            let is_added = added
                .and_then(|flags| flags.get(src_col).copied())
                .unwrap_or(false);
            let mut style = run.style;
            if is_added {
                style = style.add_modifier(Modifier::BOLD);
            }
            if let Some(lex_style) = lex_style_at(lex_hits, src_col, theme) {
                style = style.patch(lex_style);
            }
            if let Some(sw_style) = style_warning_style_at(style_hits, src_col, theme) {
                style = style.patch(sw_style);
            }
            // Grammar-correction changes paint the foreground in the
            // theme's grammar_change colour. Applied after lex so a
            // newly-introduced character name in a correction still
            // reads as a correction; before search match so an active
            // search highlight still wins.
            let is_corrected = correction
                .and_then(|flags| flags.get(src_col).copied())
                .unwrap_or(false);
            if is_corrected {
                style = style
                    .fg(theme.grammar_change_fg)
                    .add_modifier(Modifier::BOLD);
            }
            if let Some(match_style) = match_style_at(matches, src_col, theme) {
                style = style.patch(match_style);
            }
            // 1.2.14+ Phase C.1.1 — comment span overlay.
            if let Some(comment_style) =
                comment_style_at(comment_hits, src_col, theme)
            {
                style = style.patch(comment_style);
            }
            // R2 — underline both cells of the matched bracket pair.
            if bracket_match
                .is_some_and(|pair| pair.iter().any(|&(r, cc)| r == row.src_row && cc == src_col))
            {
                style = style.add_modifier(Modifier::UNDERLINED | Modifier::BOLD);
            }
            if is_selected || is_block {
                style = style.add_modifier(Modifier::REVERSED);
            }
            if let Some(last) = out.last_mut() {
                if last.style == style {
                    last.content.to_mut().push(c);
                    visual_col += 1;
                    continue;
                }
            }
            out.push(Span::styled(c.to_string(), style));
            visual_col += 1;
        }
    }
    out
}

/// Build the Spans for a single visible row, applying horizontal scroll and
/// the selection overlay (REVERSED modifier). `selection` is the result of
/// `TextArea::selection_range()`.
pub fn build_row_spans(
    runs: &[StyledRun],
    row: usize,
    scroll_col: usize,
    width: usize,
    selection: Option<((usize, usize), (usize, usize))>,
    block: Option<BlockSelection>,
    added: AddedFlags,
    matches: &[RowHit],
    lex_hits: &[super::lexicon::LexHit],
    style_hits: &[super::style_warnings::StyleHit],
    comment_hits: &[super::comments::RowHit],
    correction: AddedFlags,
    bracket_match: Option<[(usize, usize); 2]>,
    theme: &super::theme::Theme,
) -> Vec<ratatui::text::Span<'static>> {
    use ratatui::text::Span;

    if width == 0 {
        return Vec::new();
    }

    // Compute the selected char range for this row, if any.
    let sel_range: Option<(usize, usize)> = selection.and_then(|((r1, c1), (r2, c2))| {
        if row < r1 || row > r2 {
            return None;
        }
        let start = if row == r1 { c1 } else { 0 };
        let end = if row == r2 { c2 } else { usize::MAX };
        if start >= end {
            None
        } else {
            Some((start, end))
        }
    });

    let mut out: Vec<Span<'static>> = Vec::new();
    let mut col = 0usize;
    let viewport_end = scroll_col.saturating_add(width);

    for run in runs {
        let chars: Vec<char> = run.text.chars().collect();
        let run_start = col;
        let run_end = col + chars.len();

        if run_end <= scroll_col {
            col = run_end;
            continue;
        }
        if run_start >= viewport_end {
            break;
        }

        let chunk_start = run_start.max(scroll_col);
        let chunk_end = run_end.min(viewport_end);

        for src_col in chunk_start..chunk_end {
            let rel = src_col - run_start;
            let ch = chars[rel];
            let is_selected = sel_range.is_some_and(|(s, e)| src_col >= s && src_col < e);
            let is_block = block.is_some_and(|b| b.contains(row, src_col));
            let is_added = added
                .and_then(|flags| flags.get(src_col).copied())
                .unwrap_or(false);
            let mut style = run.style;
            if is_added {
                style = style.add_modifier(Modifier::BOLD);
            }
            if let Some(lex_style) = lex_style_at(lex_hits, src_col, theme) {
                style = style.patch(lex_style);
            }
            if let Some(sw_style) = style_warning_style_at(style_hits, src_col, theme) {
                style = style.patch(sw_style);
            }
            let is_corrected = correction
                .and_then(|flags| flags.get(src_col).copied())
                .unwrap_or(false);
            if is_corrected {
                style = style
                    .fg(theme.grammar_change_fg)
                    .add_modifier(Modifier::BOLD);
            }
            if let Some(match_style) = match_style_at(matches, src_col, theme) {
                style = style.patch(match_style);
            }
            // 1.2.14+ Phase C.1.1 — comment span overlay.
            if let Some(comment_style) =
                comment_style_at(comment_hits, src_col, theme)
            {
                style = style.patch(comment_style);
            }
            // R2 — underline both cells of the matched bracket pair.
            if bracket_match.is_some_and(|pair| pair.iter().any(|&(r, c)| r == row && c == src_col))
            {
                style = style.add_modifier(Modifier::UNDERLINED | Modifier::BOLD);
            }
            if is_selected || is_block {
                style = style.add_modifier(Modifier::REVERSED);
            }
            if let Some(last) = out.last_mut() {
                if last.style == style {
                    last.content.to_mut().push(ch);
                    continue;
                }
            }
            out.push(Span::styled(ch.to_string(), style));
        }
        col = run_end;
    }

    out
}

/// Typst's three "modes" that determine whether a function call
/// needs a leading `#`. Markup wraps the whole document by default;
/// `[...]` content blocks and rendered text are markup-mode. `{...}`
/// code blocks, function-call arguments, `let` RHS, `set` / `show`
/// rules are code-mode. `$...$` is math-mode (no `#` either).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypstMode {
    Markup,
    Code,
    Math,
}

impl TypstMode {
    /// Prefix to put in front of a function call so it dispatches as
    /// code. `#` only in markup mode; bare in code / math.
    pub fn call_prefix(self) -> &'static str {
        match self {
            TypstMode::Markup => "#",
            TypstMode::Code | TypstMode::Math => "",
        }
    }
}

/// Parse `source` with tree-sitter-typst and decide what mode the
/// cursor at `byte_offset` is in. Walks up the AST from the
/// smallest node containing the cursor; the first ancestor that
/// implies a mode wins. Falls back to Markup on any parse failure
/// (the worst that does is insert a stray `#` the user can delete).
pub fn typst_mode_at(source: &str, byte_offset: usize) -> TypstMode {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(crate::grammar::language())
        .is_err()
    {
        return TypstMode::Markup;
    }
    let Some(tree) = parser.parse(source, None) else {
        return TypstMode::Markup;
    };
    let byte = byte_offset.min(source.len());
    let mut node = tree
        .root_node()
        .descendant_for_byte_range(byte, byte)
        .unwrap_or(tree.root_node());
    loop {
        match node.kind() {
            // Math first so it shadows the markup label on the
            // surrounding equation.
            "math" | "fraction" | "attach" | "align" | "prime" => {
                return TypstMode::Math;
            }
            // Code-mode-implying nodes. `flow` / `block` / `branch`
            // are typst's internal grouping for control flow.
            "code" | "flow" | "block" | "branch" | "call" | "lambda" | "let"
            | "set" | "show" | "if" | "for" | "while" | "return" | "import"
            | "include" | "context" => {
                return TypstMode::Code;
            }
            // Markup-implying nodes. Hitting `source_file` means we
            // reached the document root without finding a code
            // ancestor — still markup.
            "content" | "text" | "heading" | "emph" | "strong" | "item"
            | "term" | "section" | "source_file" => {
                return TypstMode::Markup;
            }
            _ => {}
        }
        match node.parent() {
            Some(p) => node = p,
            None => return TypstMode::Markup,
        }
    }
}

pub struct TypstHighlighter {
    inner: TsHighlighter,
    config: HighlightConfiguration,
}

impl TypstHighlighter {
    pub fn new() -> Result<Self, String> {
        let highlights = include_str!("../../assets/typst/highlights.scm");
        let mut config =
            HighlightConfiguration::new(crate::grammar::language(), highlights, "", "")
                .map_err(|e| format!("tree-sitter-typst highlights query: {e}"))?;
        config.configure(HIGHLIGHT_NAMES);
        Ok(Self {
            inner: TsHighlighter::new(),
            config,
        })
    }

    /// Highlight `source` and return one `Vec<StyledRun>` per source line
    /// (split on `\n`). Lines are never wrapped or trimmed.
    ///
    /// On parse failure or any unexpected highlighter error, falls back to
    /// returning unhighlighted runs so the editor stays usable.
    pub fn highlight_lines(
        &mut self,
        source: &str,
        theme: &super::theme::Theme,
    ) -> Vec<Vec<StyledRun>> {
        match self.try_highlight(source, theme) {
            Ok(lines) => lines,
            Err(_) => plain_lines(source),
        }
    }

    fn try_highlight(
        &mut self,
        source: &str,
        theme: &super::theme::Theme,
    ) -> Result<Vec<Vec<StyledRun>>, String> {
        let bytes = source.as_bytes();
        let events = self
            .inner
            .highlight(&self.config, bytes, None, |_| None)
            .map_err(|e| format!("highlight: {e}"))?;

        let mut stack: Vec<Style> = Vec::new();
        let mut current_style = Style::default();
        // Per-line runs we're building up.
        let mut lines: Vec<Vec<StyledRun>> = vec![Vec::new()];

        let push_text = |lines: &mut Vec<Vec<StyledRun>>, text: &str, style: Style| {
            for (i, segment) in text.split('\n').enumerate() {
                if i > 0 {
                    lines.push(Vec::new());
                }
                if segment.is_empty() {
                    continue;
                }
                let line = lines.last_mut().unwrap();
                if let Some(last) = line.last_mut() {
                    if last.style == style {
                        last.text.push_str(segment);
                        continue;
                    }
                }
                line.push(StyledRun {
                    text: segment.to_string(),
                    style,
                });
            }
        };

        for event in events {
            match event.map_err(|e| format!("highlight event: {e}"))? {
                HighlightEvent::Source { start, end } => {
                    let text = std::str::from_utf8(&bytes[start..end])
                        .map_err(|e| format!("non-utf8 source: {e}"))?;
                    push_text(&mut lines, text, current_style);
                }
                HighlightEvent::HighlightStart(h) => {
                    stack.push(current_style);
                    let name = HIGHLIGHT_NAMES
                        .get(h.0)
                        .copied()
                        .unwrap_or("");
                    let inherited = style_for_name(name, theme);
                    current_style = merge(current_style, inherited);
                }
                HighlightEvent::HighlightEnd => {
                    current_style = stack.pop().unwrap_or_default();
                }
            }
        }

        // tree-sitter-highlight may emit an empty trailing line when the
        // source ends with `\n`; normalize to match `&str::split('\n')` output.
        if lines.len() > 1 && lines.last().map_or(false, |l| l.is_empty()) {
            // Keep it — `lines().join("\n")` round-trip expects this.
        }

        Ok(lines)
    }
}

fn plain_lines(source: &str) -> Vec<Vec<StyledRun>> {
    source
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                Vec::new()
            } else {
                vec![StyledRun {
                    text: line.to_string(),
                    style: Style::default(),
                }]
            }
        })
        .collect()
}

/// Merge two styles. The inner style's foreground/background/modifiers take
/// precedence when set; otherwise the outer style's values survive.
fn merge(outer: Style, inner: Style) -> Style {
    let fg = inner.fg.or(outer.fg);
    let bg = inner.bg.or(outer.bg);
    let modifier = outer.add_modifier | inner.add_modifier;
    Style::default()
        .add_modifier(modifier)
        .patch(Style {
            fg,
            bg,
            ..Style::default()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ThemeConfig;

    fn t() -> super::super::theme::Theme {
        super::super::theme::Theme::from_config(&ThemeConfig::default())
    }

    fn run(s: &str) -> Vec<StyledRun> {
        vec![StyledRun { text: s.to_string(), style: Style::default() }]
    }

    #[test]
    fn char_cells_counts_display_width() {
        // R4 — Latin/Cyrillic = 1 cell, CJK/wide = 2, combining marks = 0.
        assert_eq!(char_cells('a'), 1);
        assert_eq!(char_cells('я'), 1);
        assert_eq!(char_cells('中'), 2);
        assert_eq!(char_cells('\u{301}'), 0); // combining acute
        // For 1-cell text, cells_of == the char count (so nothing changes there).
        assert_eq!(cells_of(&"hello".chars().collect::<Vec<_>>()), 5);
        assert_eq!(cells_of(&"中a".chars().collect::<Vec<_>>()), 3);
    }

    #[test]
    fn wrap_line_budgets_by_cells_not_chars() {
        // Three 2-cell chars in a width-4 pane → 2 per row (4 cells), then 1.
        let rows = wrap_line(&run("中中中"), 0, 4);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].width_chars, 2, "first row holds 2 wide chars (4 cells)");
        assert_eq!(rows[1].width_chars, 1);
        // A single char wider than the pane still takes ≥1 (no infinite loop).
        let narrow = wrap_line(&run("中"), 0, 1);
        assert_eq!(narrow.len(), 1);
        assert_eq!(narrow[0].width_chars, 1);
        // 1-cell text is unchanged: 5 chars in width 3 → 3 + 2 (char == cell).
        let ascii = wrap_line(&run("abcde"), 0, 3);
        assert_eq!(ascii.iter().map(|r| r.width_chars).collect::<Vec<_>>(), vec![3, 2]);
    }

    #[test]
    fn heading_gets_highlighted() {
        let mut h = TypstHighlighter::new().unwrap();
        let theme = t();
        let lines = h.highlight_lines("= Hello world\n\nplain text", &theme);
        assert!(!lines.is_empty(), "highlight produced no lines");
        let line0 = &lines[0];
        assert!(!line0.is_empty(), "heading line had no runs: {:?}", line0);
        let has_color = line0.iter().any(|r| r.style.fg.is_some());
        assert!(has_color, "expected a colored run in `= Hello world`, got {:?}", line0);
    }

    #[test]
    fn comment_recognized() {
        let mut h = TypstHighlighter::new().unwrap();
        let theme = t();
        let lines = h.highlight_lines("// a comment", &theme);
        let line0 = &lines[0];
        let expected = theme.syntax_comment;
        let has_themed = line0
            .iter()
            .any(|r| r.text.contains("comment") && r.style.fg == Some(expected));
        assert!(has_themed, "expected themed comment colour, got {:?}", line0);
    }

    #[test]
    fn empty_input_one_empty_line() {
        let mut h = TypstHighlighter::new().unwrap();
        let theme = t();
        let lines = h.highlight_lines("", &theme);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].is_empty());
    }

    #[test]
    fn mode_at_file_scope_is_markup() {
        // Cursor at the start of an otherwise empty buffer.
        assert_eq!(typst_mode_at("", 0), TypstMode::Markup);
        // Cursor inside plain prose.
        let src = "Hello world.";
        assert_eq!(typst_mode_at(src, 6), TypstMode::Markup);
    }

    #[test]
    fn mode_at_inside_code_block_is_code() {
        // Cursor inside `{ ... }`.
        let src = "Some text. #{ }";
        // Position immediately after the `{`.
        let pos = src.find('{').unwrap() + 1;
        assert_eq!(typst_mode_at(src, pos), TypstMode::Code);
    }

    #[test]
    fn mode_at_inside_function_args_is_code() {
        // Inside the parens of a markup-mode function call, we're in
        // code mode (typst evaluates each argument as an expression).
        let src = "Prose. #text(size: 12pt)";
        // Cursor between `(` and `size`.
        let pos = src.find('(').unwrap() + 1;
        assert_eq!(typst_mode_at(src, pos), TypstMode::Code);
    }

    #[test]
    fn mode_at_inside_content_block_is_markup() {
        // `#text[hello, |world]` — cursor inside the content block
        // is markup mode again (despite being nested inside a code-
        // mode call).
        let src = "#text[hello, world]";
        let pos = src.find("hello").unwrap();
        assert_eq!(typst_mode_at(src, pos), TypstMode::Markup);
    }

    #[test]
    fn mode_at_inside_math_is_math() {
        // Inline math: `$x^2$`. Cursor between the dollars.
        let src = "Prose. $x^2$ more.";
        let pos = src.find("x^").unwrap();
        assert_eq!(typst_mode_at(src, pos), TypstMode::Math);
    }

    #[test]
    fn call_prefix_for_each_mode() {
        assert_eq!(TypstMode::Markup.call_prefix(), "#");
        assert_eq!(TypstMode::Code.call_prefix(), "");
        assert_eq!(TypstMode::Math.call_prefix(), "");
    }
}

/// 3.26 LP-D — the faint language badge: the `#lang("kel")[` head and the
/// closing `]` of every language span render dim and italic, so the markup
/// reads as a label on the passage rather than as code.
pub fn badge_lang_spans(lines: &mut [Vec<StyledRun>], source: &str) {
    if !source.contains("#lang(") {
        return;
    }
    // Byte offset of each line start in `source` (lines joined with `\n`).
    let mut starts = Vec::with_capacity(lines.len());
    let mut at = 0;
    for l in source.split('\n') {
        starts.push(at);
        at += l.len() + 1;
    }
    let to_rc = |byte: usize| -> (usize, usize) {
        let row = starts.partition_point(|&s| s <= byte).saturating_sub(1);
        let line_start = starts.get(row).copied().unwrap_or(0);
        let col = source.get(line_start..byte).map(|s| s.chars().count()).unwrap_or(0);
        (row, col)
    };
    let badge = Style::default().fg(ratatui::style::Color::DarkGray).add_modifier(ratatui::style::Modifier::ITALIC);
    for s in crate::conlang::span::find_spans(source) {
        for (a, b) in [(s.start, s.inner_start), (s.inner_end, s.end)] {
            let (r0, c0) = to_rc(a);
            let (r1, c1) = to_rc(b);
            for row in r0..=r1 {
                let Some(runs) = lines.get_mut(row) else { continue };
                let from = if row == r0 { c0 } else { 0 };
                let to = if row == r1 { c1 } else { usize::MAX };
                restyle_cols(runs, from, to, badge);
            }
        }
    }
}

/// Give columns `from..to` of a styled line `style`, splitting runs as needed.
fn restyle_cols(runs: &mut Vec<StyledRun>, from: usize, to: usize, style: Style) {
    if from >= to {
        return;
    }
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut col = 0;
    for r in runs.drain(..) {
        let n = r.text.chars().count();
        let (a, b) = (col, col + n);
        col = b;
        if b <= from || a >= to {
            out.push(r);
            continue;
        }
        let chars: Vec<char> = r.text.chars().collect();
        let lo = from.saturating_sub(a).min(n);
        let hi = to.saturating_sub(a).min(n);
        if lo > 0 {
            out.push(StyledRun { text: chars[..lo].iter().collect(), style: r.style });
        }
        out.push(StyledRun { text: chars[lo..hi].iter().collect(), style });
        if hi < n {
            out.push(StyledRun { text: chars[hi..].iter().collect(), style: r.style });
        }
    }
    *runs = out;
}

#[cfg(test)]
mod lang_badge_tests {
    use super::*;

    #[test]
    fn the_span_head_and_close_are_dimmed_and_the_text_is_kept() {
        let src = "He said #lang(\"kel\")[katan] ok";
        let mut lines = vec![vec![StyledRun { text: src.to_string(), style: Style::default() }]];
        badge_lang_spans(&mut lines, src);
        let joined: String = lines[0].iter().map(|r| r.text.as_str()).collect();
        assert_eq!(joined, src);
        let dim: Vec<&str> = lines[0].iter().filter(|r| r.style.add_modifier.contains(ratatui::style::Modifier::ITALIC)).map(|r| r.text.as_str()).collect();
        assert_eq!(dim, vec!["#lang(\"kel\")[", "]"]);
    }
}
