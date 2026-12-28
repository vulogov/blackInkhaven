//! 1.2.19+ X.1 — standard manuscript-format export.
//!
//! Emits a submission-ready document in **Shunn standard
//! manuscript format** — the layout agents + editors
//! expect: a monospace, double-spaced typst document with
//! a title page (contact top-left, rounded word count
//! top-right, title a third of the way down), a running
//! `Surname / KEYWORD / page` header, each chapter
//! starting a fresh page, paragraph indents, and scene
//! breaks as a centred `#`.
//!
//! The reader-facing exports (ePub, audiobook) target
//! consumption; this targets submission.  It compiles to
//! PDF through typst like every other inkhaven output.
//!
//! The pure pieces — word-count rounding, the header
//! keyword, scene-break detection, and the typst assembly
//! — are unit-tested; producing the PDF is a thin typst
//! call on the self-contained `.typ`.

/// Book-level metadata for the title page + header.
#[derive(Debug, Clone)]
pub struct ManuscriptMeta {
    pub title: String,
    /// Legal name + address block for the title-page
    /// contact corner (newline-separated lines).
    pub contact: String,
    /// Byline / pen name shown under the title.
    pub byline: String,
    /// Surname for the running header.
    pub surname: String,
    /// Exact manuscript word count (rounded for display).
    pub word_count: usize,
}

/// One chapter: title + its paragraphs (plain prose, in
/// order; a scene-break paragraph is its marker line).
#[derive(Debug, Clone)]
pub struct ManuscriptChapter {
    pub title: String,
    pub paragraphs: Vec<String>,
}

/// Round a word count the Shunn way: nearest 100 for
/// shorter work, nearest 1000 for novels (≥ 25 000).
pub fn round_word_count(n: usize) -> usize {
    let step = if n >= 25_000 { 1000 } else { 100 };
    ((n + step / 2) / step) * step
}

/// Derive the running-header keyword from the title: drop
/// a leading article, take the first significant word,
/// uppercase, strip punctuation.  "The Harbor Code" →
/// `HARBOR`; "An Inheritance of Salt" → `INHERITANCE`.
pub fn header_keyword(title: &str) -> String {
    let mut words = title.split_whitespace().peekable();
    if let Some(first) = words.peek() {
        let lc = first.to_lowercase();
        if matches!(lc.as_str(), "the" | "a" | "an") {
            words.next();
        }
    }
    words
        .next()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_uppercase()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "MANUSCRIPT".to_string())
}

/// True when a paragraph is *only* a scene-break marker:
/// 3+ copies of one of `*`, `-`, `_`, `~`, `#` (internal
/// single spaces allowed, so `* * *` and `***` both
/// match) or a lone `§`.  Rejects typst headings
/// (`= Foo`) and mixed content (`***bold***`).
///
/// The single home for scene-break detection: the
/// manuscript exporter renders a match as a centred `#`,
/// and the editor (`crate::tui::app`) uses the same
/// function for scene-break navigation.
pub fn is_scene_break(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed == "§" {
        return true;
    }
    let chars: Vec<char> =
        trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.len() < 3 {
        return false;
    }
    let first = chars[0];
    if !"*-_~#".contains(first) {
        return false;
    }
    chars.iter().all(|c| *c == first)
}

/// A1 (3.6.0) — collapse a raw typst paragraph to a single manuscript-body line,
/// **preserving** authored `*bold*` / `_italic_` emphasis so the typst and `.docx`
/// exporters' emphasis parsing (`escape_typst_prose` / `runs`) actually sees the
/// delimiters. Drops the leading `= heading` scaffold, keeps subheading text,
/// collapses intra-block newlines to spaces, and — as of A2 — **keeps**
/// `#footnote[…]` so the exporters can render real footnotes.
///
/// Distinct from the TTS-oriented [`crate::audiobook::typst_to_plain`], which
/// *strips* the `*` / `_` delimiters and *drops* footnotes (correct for speech,
/// wrong for a submission manuscript where both must render).
#[cfg(test)]
pub fn flatten_prose(raw: &str) -> String {
    flatten_prose_with(raw, crate::conlang::span::ManuscriptStyle::Italic)
}

/// [`flatten_prose`] with the conlang span style chosen
/// (`manuscript.conlang`). 3.27 RS-G — a `#lang("kel")[…]` span becomes its
/// text (italic by default); before 3.27 the markup leaked into the
/// manuscript as literal `#lang(…)` text.
pub fn flatten_prose_with(raw: &str, conlang: crate::conlang::span::ManuscriptStyle) -> String {
    let raw = crate::conlang::span::for_manuscript(raw, conlang);
    let stripped = crate::typst_prose::strip_leading_heading(&raw);
    let mut blocks: Vec<String> = Vec::new();
    for block in crate::typst_prose::split_blocks(&stripped) {
        let trimmed = block.trim();
        // 3.22 — `#image(…)`, `#include "…"`, `#pagebreak()` … are layout, not prose.
        if trimmed.is_empty() || crate::typst_prose::is_directive_block(trimmed) {
            continue;
        }
        // Subheadings: keep the text, drop the `=` marks.
        let no_heading = trimmed.trim_start_matches('=').trim_start();
        // Collapse intra-block newlines to spaces (a paragraph is one line).
        let joined = no_heading
            .split('\n')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ");
        let line = joined.trim();
        if !line.is_empty() {
            blocks.push(line.to_string());
        }
    }
    blocks.join("\n")
}

/// Index of the `]` that closes the bracket group opened just before `s` (i.e.
/// `s` is the text *after* a `[`), accounting for nested `[`…`]`. `None` if the
/// group is never closed. Shared by the typst / docx / epub footnote
/// extractors and the `#lang` span parser.
///
/// 3.27 (audit C22) — Typst-aware: a backslash escapes the next character
/// (`\]` is a literal bracket), and a raw run (`` `…` ``, ```` ```…``` ````,
/// closed by the same number of backticks) is skipped whole, so a bracket
/// inside code does not close the group. An unclosed backtick run is literal.
/// Comments are not interpreted: `//` is far more often a URL than a comment
/// inside a footnote.
pub(crate) fn matching_bracket(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'`' => {
                let run = b[i..].iter().take_while(|&&c| c == b'`').count();
                if let Some(close) = raw_close(b, i + run, run) {
                    i = close + run;
                    continue;
                }
                i += run;
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The start of the backtick run of exactly `run` that closes a raw block whose
/// body starts at `from`. Two backticks are an empty raw (`` `` ``): it closes
/// at once.
fn raw_close(b: &[u8], from: usize, run: usize) -> Option<usize> {
    if run == 2 {
        return Some(from - 2);
    }
    let mut i = from;
    while i < b.len() {
        if b[i] == b'`' {
            let n = b[i..].iter().take_while(|&&c| c == b'`').count();
            if n == run {
                return Some(i);
            }
            i += n;
        } else {
            i += 1;
        }
    }
    None
}

/// XP-2 — an inline emphasis span: a run of text that is plain, bold, or italic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emphasis {
    None,
    Bold,
    Italic,
}

pub(crate) struct Span {
    pub text: String,
    pub emphasis: Emphasis,
}

/// 3.26 (audit C18) — Typst source escapes a literal with `\` (`\$5`,
/// `\*not bold\*`). Exporters that read the source as prose must neither
/// show the backslash nor take `\*` for an emphasis delimiter: each escaped
/// ASCII punctuation mark is swapped for a Private Use placeholder before
/// parsing ([`protect_escapes`]) and restored as the bare mark afterwards
/// ([`restore_escapes`]).
pub(crate) fn protect_escapes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&n) = chars.peek() {
                if n.is_ascii_punctuation() {
                    chars.next();
                    out.push(char::from_u32(0xE000 + n as u32).unwrap_or(n));
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

/// The inverse of [`protect_escapes`]: placeholders back to the bare mark.
pub(crate) fn restore_escapes(s: &str) -> String {
    s.chars()
        .map(|c| match c as u32 {
            v @ 0xE021..=0xE07E => char::from_u32(v - 0xE000).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Split prose into emphasis spans on balanced `*bold*` / `_italic_` runs (flat,
/// non-nested — the common fiction case). An unbalanced or empty delimiter is
/// kept as literal text. Shared by the docx exporter (→ `<w:b>`/`<w:i>` runs) and
/// the Shunn-typst exporter (→ `*…*` / `_…_` markup), so authored emphasis stops
/// rendering as literal `\*bold\*`.
pub(crate) fn parse_emphasis(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let em = match c {
            '*' => Emphasis::Bold,
            '_' => Emphasis::Italic,
            _ => {
                plain.push(c);
                continue;
            }
        };
        // Greedy: read until the next matching delimiter on this line.
        let mut body = String::new();
        let mut closed = false;
        for d in chars.by_ref() {
            if d == c {
                closed = true;
                break;
            }
            body.push(d);
        }
        if closed && !body.is_empty() {
            if !plain.is_empty() {
                spans.push(Span { text: std::mem::take(&mut plain), emphasis: Emphasis::None });
            }
            spans.push(Span { text: body, emphasis: em });
        } else {
            // Unbalanced / empty → literal delimiter + whatever we consumed.
            plain.push(c);
            plain.push_str(&body);
        }
    }
    if !plain.is_empty() {
        spans.push(Span { text: plain, emphasis: Emphasis::None });
    }
    spans
}

/// Escape a line of **prose** for typst while preserving authored emphasis and
/// footnotes: `#footnote[…]` passes through as real typst markup (its body
/// recursively prose-escaped), balanced `*bold*` / `_italic_` become real typst
/// markup (delimiters kept, the content escaped), everything else is escaped
/// literally. Used for chapter body paragraphs; titles / contact blocks use the
/// plain [`escape_typst`].
fn escape_typst_prose(s: &str) -> String {
    const FN_OPEN: &str = "#footnote[";
    let mut out = String::with_capacity(s.len() + 8);
    let mut rest = s;
    while let Some(pos) = rest.find(FN_OPEN) {
        // Prose before the footnote → emphasis-escaped.
        out.push_str(&escape_prose_span(&rest[..pos]));
        let after = &rest[pos + FN_OPEN.len()..];
        match matching_bracket(after) {
            Some(end) => {
                out.push_str(FN_OPEN);
                out.push_str(&escape_typst_prose(&after[..end])); // body: emphasis + escape
                out.push(']');
                rest = &after[end + 1..];
            }
            None => {
                // Unterminated marker — treat the whole opener literally.
                out.push_str(&escape_prose_span(FN_OPEN));
                rest = after;
            }
        }
    }
    out.push_str(&escape_prose_span(rest));
    out
}

/// The emphasis-only half of [`escape_typst_prose`] (no footnote handling).
fn escape_prose_span(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for span in parse_emphasis(&protect_escapes(s)) {
        let inner = escape_typst(&restore_escapes(&span.text));
        match span.emphasis {
            Emphasis::Bold => {
                out.push('*');
                out.push_str(&inner);
                out.push('*');
            }
            Emphasis::Italic => {
                out.push('_');
                out.push_str(&inner);
                out.push('_');
            }
            Emphasis::None => out.push_str(&inner),
        }
    }
    out
}

/// Escape the characters typst treats as markup so prose
/// renders literally.
/// A title inside a content argument (`#upper[…]`): everything `escape_typst`
/// handles plus the brackets, since an unmatched `]` ends the argument
/// (3.22 — a chapter titled `Part 1]` failed the build).
fn escape_title(s: &str) -> String {
    escape_typst(s).replace('[', "\\[").replace(']', "\\]")
}

fn escape_typst(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            // 3.27 — `[` / `]` too: every `#` is escaped, so a bracket here is
            // always literal prose (`[sic]`, an escaped `\]`), and a bare one
            // opened or closed content in the generated Typst.
            '\\' | '#' | '$' | '*' | '_' | '`' | '<' | '>' | '@'
            | '=' | '-' | '+' | '/' | '"' | '[' | ']' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Build the self-contained Shunn-format typst document.
/// Pure.
pub fn build_typst(meta: &ManuscriptMeta, chapters: &[ManuscriptChapter]) -> String {
    let keyword = header_keyword(&meta.title);
    let rounded = round_word_count(meta.word_count);

    let mut s = String::new();

    // ── global formatting: monospace, double-spaced ──
    s.push_str("// Standard manuscript format (Shunn). Generated by inkhaven.\n");
    s.push_str("#set text(font: (\"Courier New\", \"Courier\"), size: 12pt)\n");
    s.push_str("#set par(leading: 1.5em, first-line-indent: 0.5in, justify: false, spacing: 1.5em)\n");
    s.push_str("#set page(paper: \"us-letter\", margin: 1in)\n\n");

    // ── title page (no header, flush-left contact) ───
    s.push_str("#[\n");
    s.push_str("  #set par(first-line-indent: 0pt, leading: 0.65em, spacing: 0.65em)\n");
    // Contact block, top-left.
    for line in meta.contact.lines() {
        s.push_str(&format!("  {}\\\n", escape_typst(line.trim())));
    }
    // Word count, top-right.
    s.push_str(&format!(
        "  #place(top + right)[about {} words]\n",
        rounded,
    ));
    // Title, ~1/3 down, centred.
    s.push_str("  #v(3in)\n");
    s.push_str("  #align(center)[\n");
    s.push_str(&format!("    #upper[{}]\n\n", escape_title(&meta.title)));
    s.push_str("    by\n\n");
    s.push_str(&format!("    {}\n", escape_typst(&meta.byline)));
    s.push_str("  ]\n");
    s.push_str("]\n");
    s.push_str("#pagebreak()\n\n");

    // ── running header from page 2 on ────────────────
    s.push_str(&format!(
        "#set page(header: context {{\n  if counter(page).get().first() > 1 {{\n    align(right)[{} / {} / #counter(page).display()]\n  }}\n}})\n\n",
        escape_typst(&meta.surname),
        escape_typst(&keyword),
    ));

    // ── chapters ─────────────────────────────────────
    for (i, ch) in chapters.iter().enumerate() {
        if i > 0 {
            s.push_str("#pagebreak()\n");
        }
        // Chapter heading ~1/3 down the page, centred.
        s.push_str("#v(12%)\n");
        s.push_str(&format!(
            "#align(center)[#upper[{}]]\n",
            escape_title(&ch.title),
        ));
        s.push_str("#v(3em)\n\n");
        for para in &ch.paragraphs {
            if is_scene_break(para) {
                s.push_str("#align(center)[\\#]\n\n");
            } else {
                s.push_str(&escape_typst_prose(para.trim()));
                s.push_str("\n\n");
            }
        }
    }

    // ── end marker ───────────────────────────────────
    s.push_str("#align(center)[\\# \\# \\#]\n");

    s
}

#[cfg(test)]
mod tests {

    #[test]
    fn matching_bracket_skips_escapes_and_raw_text() {
        use super::matching_bracket as m;
        assert_eq!(m("a [b] c] d"), Some(7), "nesting");
        assert_eq!(m("a \\] b] c"), Some(6), "an escaped bracket is literal");
        assert_eq!(m("see `x]` here] c"), Some(13), "a bracket in inline raw");
        assert_eq!(m("```\nv[0]]\n``` ok] z"), Some(16), "a bracket in a raw block");
        assert_eq!(m("``] x"), Some(2), "an empty raw closes at once");
        assert_eq!(m("a ` b] c"), Some(5), "an unclosed backtick is literal");
        assert_eq!(m("https://x.org/a] tail"), Some(15), "`//` is not a comment");
        assert_eq!(m("never closed [ ]"), None);
    }

    #[test]
    fn a_footnote_with_an_escaped_bracket_keeps_its_whole_body() {
        let out = super::escape_typst_prose("Text#footnote[a \\] b] after.");
        assert!(out.contains("#footnote[a \\] b]"), "{out}");
        assert!(out.ends_with(" after."), "{out}");
    }

    #[test]
    fn flatten_prose_drops_directive_blocks() {
        let body = "= Map\n\n#image(\"figs/map.png\", width: 80%)\n\nThe road north.\n\n#include \"../snippets/x.typ\"\n\n#pagebreak()\n\nStill prose.\n";
        assert_eq!(super::flatten_prose(body), "The road north.\nStill prose.");
    }
    use super::*;

    #[test]
    fn typst_escapes_are_literals_not_markup() {
        // 3.26 (audit C18)
        let src = "Cost \\$5, \\*not bold\\* and *bold*";
        let spans = parse_emphasis(&protect_escapes(src));
        let plain: String = spans.iter().filter(|s| s.emphasis == Emphasis::None).map(|s| restore_escapes(&s.text)).collect();
        assert_eq!(plain, "Cost $5, *not bold* and ");
        assert!(spans.iter().any(|s| s.emphasis == Emphasis::Bold && s.text == "bold"));
        // Manuscript re-escape: one backslash, not three.
        assert_eq!(escape_prose_span("Cost \\$5"), "Cost \\$5");
    }

    // ── round_word_count ──────────────────────────────

    #[test]
    fn rounds_short_to_nearest_hundred() {
        assert_eq!(round_word_count(3470), 3500);
        assert_eq!(round_word_count(3449), 3400);
        assert_eq!(round_word_count(50), 100);
        assert_eq!(round_word_count(149), 100);
    }

    #[test]
    fn rounds_novel_to_nearest_thousand() {
        assert_eq!(round_word_count(82_400), 82_000);
        assert_eq!(round_word_count(82_600), 83_000);
        assert_eq!(round_word_count(25_000), 25_000);
    }

    // ── header_keyword ────────────────────────────────

    #[test]
    fn keyword_drops_leading_article() {
        assert_eq!(header_keyword("The Harbor Code"), "HARBOR");
        assert_eq!(header_keyword("An Inheritance of Salt"), "INHERITANCE");
        assert_eq!(header_keyword("A Quiet Geometry"), "QUIET");
    }

    #[test]
    fn keyword_handles_no_article() {
        assert_eq!(header_keyword("Beneath the Slate Roofs"), "BENEATH");
    }

    #[test]
    fn keyword_strips_punctuation() {
        assert_eq!(header_keyword("\"Quoted\" Title"), "QUOTED");
    }

    #[test]
    fn keyword_fallback_when_empty() {
        assert_eq!(header_keyword(""), "MANUSCRIPT");
        assert_eq!(header_keyword("The"), "MANUSCRIPT");
    }

    // ── is_scene_break ────────────────────────────────

    #[test]
    fn detects_scene_breaks() {
        assert!(is_scene_break("* * *"));
        assert!(is_scene_break("***"));
        assert!(is_scene_break("---"));
        assert!(is_scene_break("# # #"));
        assert!(is_scene_break("§"));
        assert!(is_scene_break("~~~"));
    }

    #[test]
    fn rejects_non_scene_breaks() {
        assert!(!is_scene_break("Helena paused."));
        assert!(!is_scene_break("--")); // only 2
        assert!(!is_scene_break(""));
        assert!(!is_scene_break("a-b-c")); // mixed
    }

    // ── escape_typst ──────────────────────────────────

    #[test]
    fn escapes_typst_markup() {
        let e = escape_typst("a #b *c* _d_ $e$");
        assert!(e.contains("\\#"));
        assert!(e.contains("\\*"));
        assert!(e.contains("\\_"));
        assert!(e.contains("\\$"));
    }

    #[test]
    fn prose_escape_preserves_emphasis_but_escapes_content() {
        // XP-2 — *bold* / _italic_ become real typst markup (not literal \*bold\*),
        // while other specials inside them are still escaped.
        let e = escape_typst_prose("say *bold #x* and _soft_ now");
        assert!(e.contains("*bold \\#x*"), "bold markup kept, # escaped: {e}");
        assert!(e.contains("_soft_"), "italic markup kept: {e}");
        assert!(!e.contains("\\*"), "no escaped asterisk on balanced emphasis: {e}");
        // An unbalanced delimiter stays literal (escaped).
        let u = escape_typst_prose("2 * 3 = 6");
        assert!(u.contains("\\*"), "stray asterisk stays literal: {u}");
    }

    #[test]
    fn parse_emphasis_splits_flat_spans() {
        let spans = parse_emphasis("a *b* c _d_");
        let kinds: Vec<_> = spans.iter().map(|s| (s.text.as_str(), s.emphasis)).collect();
        assert_eq!(
            kinds,
            vec![
                ("a ", Emphasis::None),
                ("b", Emphasis::Bold),
                (" c ", Emphasis::None),
                ("d", Emphasis::Italic),
            ]
        );
    }

    // ── flatten_prose (A1) ────────────────────────────

    #[test]
    fn flatten_prose_preserves_emphasis_unlike_tts() {
        // A1 — the manuscript flattener keeps *bold* / _italic_ delimiters so the
        // exporters' emphasis parsing actually fires (the TTS path strips them).
        let raw = "She was *very* _tired_ now.";
        assert_eq!(flatten_prose(raw), "She was *very* _tired_ now.");
        assert_eq!(
            crate::audiobook::typst_to_plain(raw),
            "She was very tired now.",
            "TTS path still strips — proving the two flatteners differ",
        );
    }

    #[test]
    fn flatten_prose_unwraps_conlang_spans_instead_of_leaking_markup() {
        use crate::conlang::span::ManuscriptStyle;
        let raw = "= Ford\n\nThe ferryman said #lang(\"kel\")[katan sino]\nand pointed.";
        assert_eq!(flatten_prose(raw), "The ferryman said _katan sino_ and pointed.");
        assert_eq!(flatten_prose_with(raw, ManuscriptStyle::Plain), "The ferryman said katan sino and pointed.");
        let typ = build_typst(
            &ManuscriptMeta { title: "T".into(), contact: "C".into(), byline: "B".into(), surname: "S".into(), word_count: 5 },
            &[ManuscriptChapter { title: "One".into(), paragraphs: vec![flatten_prose(raw)] }],
        );
        assert!(!typ.contains("lang("), "{typ}");
        assert!(typ.contains("katan sino"), "{typ}");
    }

    #[test]
    fn flatten_prose_drops_heading_keeps_footnotes_collapses_lines() {
        let raw = "= Chapter\nA line#footnote[a note]\nwrapped here.";
        // Leading heading dropped, newlines collapsed — footnote KEPT (A2).
        assert_eq!(flatten_prose(raw), "A line#footnote[a note] wrapped here.");
        // A scene-break line survives intact (still detected downstream).
        assert_eq!(flatten_prose("* * *"), "* * *");
        assert!(is_scene_break(&flatten_prose("* * *")));
    }

    #[test]
    fn typst_prose_passes_footnotes_through_and_escapes_body() {
        // A2 — #footnote[…] becomes a real typst footnote; the body is prose-escaped
        // (its `#` escaped, its emphasis kept), and prose around it still escapes.
        let e = escape_typst_prose("a claim#footnote[see *p. #5*] and on");
        assert!(e.contains("#footnote[see *p. \\#5*]"), "{e}");
        // The outer `#` of a stray hashtag is still escaped literally.
        let s = escape_typst_prose("plain #tag here");
        assert!(s.contains("\\#tag"), "{s}");
        // Unterminated marker stays literal (`#` and `[` escaped), no panic.
        let u = escape_typst_prose("oops #footnote[unclosed");
        assert!(u.contains("\\#footnote\\[unclosed"), "{u}");
    }

    // ── build_typst structure ─────────────────────────

    fn sample() -> (ManuscriptMeta, Vec<ManuscriptChapter>) {
        let meta = ManuscriptMeta {
            title: "The Harbor Code".into(),
            contact: "Jane Author\n12 Wharf Lane\njane@example.com".into(),
            byline: "Jane Author".into(),
            surname: "Author".into(),
            word_count: 82_417,
        };
        let chapters = vec![
            ManuscriptChapter {
                title: "Arrivals".into(),
                paragraphs: vec![
                    "Helena paused at the threshold.".into(),
                    "* * *".into(),
                    "Marcus waited below.".into(),
                ],
            },
            ManuscriptChapter {
                title: "The Wharf".into(),
                paragraphs: vec!["The tide had turned.".into()],
            },
        ];
        (meta, chapters)
    }

    #[test]
    fn typst_has_shunn_essentials() {
        let (m, c) = sample();
        let out = build_typst(&m, &c);
        // Monospace + double-space + margins.
        assert!(out.contains("Courier"));
        assert!(out.contains("leading: 1.5em"));
        assert!(out.contains("margin: 1in"));
        // Title page: rounded word count + title + byline.
        assert!(out.contains("about 82000 words"));
        assert!(out.contains("#upper[The Harbor Code]"));
        assert!(out.contains("by"));
        // Running header keyword + surname.
        assert!(out.contains("Author / HARBOR /"));
        // Chapter headings + pagebreak between them.
        assert!(out.contains("#upper[Arrivals]"));
        assert!(out.contains("#upper[The Wharf]"));
        assert!(out.contains("#pagebreak()"));
        // Scene break rendered as centred #.
        assert!(out.contains("#align(center)[\\#]"));
        // End marker.
        assert!(out.contains("\\# \\# \\#"));
    }

    #[test]
    fn typst_escapes_prose_markup_but_keeps_emphasis() {
        let meta = ManuscriptMeta {
            title: "Test".into(),
            contact: "X".into(),
            byline: "X".into(),
            surname: "X".into(),
            word_count: 100,
        };
        let chapters = vec![ManuscriptChapter {
            title: "One".into(),
            paragraphs: vec!["A #hashtag and *stars* here.".into()],
        }];
        let out = build_typst(&meta, &chapters);
        // A non-emphasis special is still escaped literally…
        assert!(out.contains("\\#hashtag"));
        // …but XP-2 keeps authored *bold* as real typst markup (renders bold),
        // rather than the old over-escaped literal `\*stars\*`.
        assert!(out.contains("*stars*"), "{out}");
        assert!(!out.contains("\\*stars"), "emphasis no longer escaped: {out}");
    }
}
