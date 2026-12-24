//! EPUB import P2 — XHTML → typst prose.
//!
//! The inverse of `crate::epub::typst_to_xhtml`: walks a chapter's
//! XHTML and emits inkhaven's typst-prose subset — headings (`=`…),
//! paragraphs, `*strong*` / `_emph_`, lists, line breaks, image
//! references, and (I-2) **footnotes** — an inline `<a epub:type="noteref">`
//! is rebuilt as `#footnote[body]` from its collected `<aside>` (the epub →
//! import round-trip; the collected footnotes section is suppressed). Unknown
//! tags are dropped but their text is kept; text is typst-escaped so imported
//! prose never renders as accidental markup.
//!
//! Lenient + never-panic: a malformed document stops cleanly with
//! whatever was converted so far, rather than erroring out the import.

use quick_xml::events::Event;
use quick_xml::Reader;

/// Convert one XHTML document body to typst prose. `img` `src`s are
/// emitted verbatim as `#image("src")`; the orchestrator rewrites them
/// to the on-disk path after extracting the image.
///
/// A5 — `<blockquote>` is preserved as `#quote[…]` and `<table>` as a real
/// `#table(columns: N, …)` (its cells were previously concatenated into a
/// run-on paragraph); both were formerly flattened / garbled.
pub fn xhtml_to_typst(xhtml: &str) -> String {
    // I-2 — first pass: gather the collected footnote bodies so an inline
    // `noteref` can be rebuilt as `#footnote[body]` (the epub → import round-trip).
    let footnotes = collect_footnotes(xhtml);

    let mut reader = Reader::from_str(xhtml);
    reader.config_mut().check_end_names = false; // tolerate sloppy XHTML

    let mut buf = Vec::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut heading: Option<usize> = None;
    let mut list_stack: Vec<char> = Vec::new();
    let mut in_head = false;
    // Depth inside a footnote body / footnotes section — suppress its content in
    // the main flow (it's been hoisted inline as `#footnote[…]`).
    let mut fn_suppress = 0usize;
    // Inside an inline `<a noteref>` — suppress the superscript marker text.
    let mut in_noteref = false;
    // A5 — blockquote nesting; inner blocks accumulate here and are wrapped as
    // `#quote[…]` when the outermost blockquote closes.
    let mut quote_depth = 0usize;
    let mut quote_buf: Vec<String> = Vec::new();
    // A5 — table capture: rows of cells; `cell` is the buffer for the open td/th.
    let mut table_depth = 0usize;
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cell: Option<String> = None;
    let mut emph = Emphasis::default();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let qname = e.name();
                let name = local(qname.as_ref());
                // Enter (and suppress) a footnote body / footnotes section.
                if (name == "aside" && is_footnote_body(&e)) || is_footnotes_section(&e) {
                    fn_suppress += 1;
                    buf.clear();
                    continue;
                }
                if fn_suppress > 0 {
                    buf.clear();
                    continue;
                }
                match name {
                    "head" => in_head = true,
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line);
                        heading = Some(heading_level(name));
                    }
                    "table" => {
                        flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line);
                        table_depth += 1;
                        table_rows.clear();
                        cur_row.clear();
                        cell = None;
                    }
                    "tr" if table_depth > 0 => cur_row.clear(),
                    "td" | "th" if table_depth > 0 => cell = Some(String::new()),
                    "p" | "div" => {
                        flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line)
                    }
                    "blockquote" => {
                        flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line);
                        quote_depth += 1;
                    }
                    "em" | "i" => emph.open(&mut cell, table_depth, &mut line, '_'),
                    "strong" | "b" | "" => emph.open(&mut cell, table_depth, &mut line, '*'),
                    // Inline footnote reference → rebuild the note here.
                    "a" if is_noteref(&e) => {
                        if let Some(body) = attr(&e, "href")
                            .and_then(|h| h.strip_prefix('#').map(str::to_string))
                            .and_then(|id| footnotes.get(&id))
                        {
                            // Guard the content brackets so a `]` in the body
                            // can't close the `#footnote[…]` early.
                            // 3.26 (audit C17) — the body's text is already
                            // escaped (`escape_typst` covers `[` / `]`); a
                            // second pass made `\\[`, a literal backslash
                            // plus a live bracket.
                            let safe = body.clone();
                            push_inline_str(
                                &mut cell,
                                table_depth,
                                &mut line,
                                &format!("#footnote[{safe}]"),
                            );
                        }
                        in_noteref = true;
                    }
                    "ul" => list_stack.push('-'),
                    "ol" => list_stack.push('+'),
                    "li" => {
                        flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line);
                        let marker = list_stack.last().copied().unwrap_or('-');
                        line.push(marker);
                        line.push(' ');
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = local(qname.as_ref());
                if fn_suppress > 0 {
                    if name == "aside" || name == "section" {
                        fn_suppress = fn_suppress.saturating_sub(1);
                    }
                    buf.clear();
                    continue;
                }
                match name {
                    "head" => in_head = false,
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if let Some(lvl) = heading.take() {
                            let t = line.trim();
                            if !t.is_empty() {
                                blocks.push(format!("{} {}", "=".repeat(lvl), t));
                            }
                            line.clear();
                        }
                    }
                    "td" | "th" if table_depth > 0 => {
                        if let Some(c) = cell.take() {
                            cur_row.push(c.trim().to_string());
                        }
                    }
                    "tr" if table_depth > 0 => {
                        if !cur_row.is_empty() {
                            table_rows.push(std::mem::take(&mut cur_row));
                        }
                    }
                    "table" => {
                        table_depth = table_depth.saturating_sub(1);
                        if table_depth == 0 {
                            if let Some(tbl) = emit_table(&table_rows) {
                                blocks.push(tbl);
                            }
                            table_rows.clear();
                        }
                    }
                    "p" | "div" | "li" => {
                        flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line)
                    }
                    "blockquote" => {
                        flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line);
                        quote_depth = quote_depth.saturating_sub(1);
                        if quote_depth == 0 {
                            let body = quote_buf.join("\n\n");
                            quote_buf.clear();
                            if !body.trim().is_empty() {
                                blocks.push(format!("#quote[{body}]"));
                            }
                        }
                    }
                    "em" | "i" | "strong" | "b" | "" => emph.close(&mut cell, table_depth, &mut line),
                    "a" if in_noteref => in_noteref = false,
                    "ul" | "ol" => {
                        list_stack.pop();
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                if fn_suppress > 0 {
                    buf.clear();
                    continue;
                }
                match local(e.name().as_ref()) {
                    "br" => push_inline(&mut cell, table_depth, &mut line, ' '),
                    "img" => {
                        if let Some(src) = attr(&e, "src") {
                            // 3.26 (audit S9) — the attribute is untrusted: a `"`
                            // or `\` in it closed the Typst string and left
                            // live code after it. Only the path survives.
                            let src: String =
                                src.chars().filter(|c| !matches!(c, '"' | '\\' | '\n' | '\r' | ')')).collect();
                            push_inline_str(
                                &mut cell,
                                table_depth,
                                &mut line,
                                &format!("#image(\"{src}\")"),
                            );
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                // Suppress footnote-section text and the noteref's marker digit.
                if !in_head && fn_suppress == 0 && !in_noteref {
                    let esc = escape_typst(&crate::xml_text::text(&t));
                    emph.before_text(&mut cell, table_depth, &mut line, &esc);
                    push_text(&mut cell, table_depth, &mut line, &esc);
                }
            }
            // quick-xml 0.42 reports `&amp;` and friends as their own events.
            Ok(Event::GeneralRef(r)) => {
                if !in_head && fn_suppress == 0 && !in_noteref {
                    let esc = escape_typst(&crate::xml_text::general_ref(&r));
                    emph.before_text(&mut cell, table_depth, &mut line, &esc);
                    push_text(&mut cell, table_depth, &mut line, &esc);
                }
            }
            Ok(Event::Eof) => break,
            // Lenient: keep what we have rather than failing the import.
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    // Drain any content left open by malformed / unclosed markup so nothing is lost.
    flush_block(&mut blocks, &mut quote_buf, quote_depth, &mut line);
    if !quote_buf.is_empty() {
        blocks.push(format!("#quote[{}]", quote_buf.join("\n\n")));
    }
    if !cur_row.is_empty() {
        table_rows.push(cur_row);
    }
    if let Some(tbl) = emit_table(&table_rows) {
        blocks.push(tbl);
    }
    blocks.join("\n\n")
}

/// 3.26 (audit C17) — emphasis that touches a letter.  Typst reads a bare
/// `_` / `*` between two letters as text, so `<b>T</b>he` (a drop cap) or
/// `un<em>believ</em>able` left an unclosed delimiter and the build failed.
/// An opener right after a letter is written as `#emph[` / `#strong[`; a
/// delimiter pair whose closer turns out to be followed by a letter is
/// rewritten into that form when the next text arrives.
#[derive(Default)]
struct Emphasis {
    /// Open runs: (delimiter, written as a function?, byte index of the opener).
    open: Vec<(char, bool, usize)>,
    /// The last delimiter pair closed: (delimiter, opener index, closer index).
    last_closed: Option<(char, usize, usize)>,
}

/// `- x`, `+ x`, `= x`, `/ x` or `12. x` at a block start.
fn starts_with_block_marker(t: &str) -> bool {
    let mut c = t.chars();
    match c.next() {
        Some('-' | '+' | '=' | '/') => c.next().is_some_and(char::is_whitespace),
        Some(d) if d.is_ascii_digit() => {
            let rest = t.trim_start_matches(|x: char| x.is_ascii_digit());
            rest.starts_with(". ") || rest == "."
        }
        _ => false,
    }
}

fn emph_fn(ch: char) -> &'static str {
    if ch == '*' { "#strong[" } else { "#emph[" }
}

fn sink<'a>(cell: &'a mut Option<String>, table_depth: usize, line: &'a mut String) -> Option<&'a mut String> {
    match cell.as_mut() {
        Some(c) => Some(c),
        None if table_depth == 0 => Some(line),
        None => None,
    }
}

impl Emphasis {
    fn open(&mut self, cell: &mut Option<String>, table_depth: usize, line: &mut String, ch: char) {
        let Some(b) = sink(cell, table_depth, line) else { return };
        if b.chars().next_back().is_some_and(char::is_alphanumeric) {
            b.push_str(emph_fn(ch));
            self.open.push((ch, true, 0));
        } else {
            b.push(ch);
            self.open.push((ch, false, b.len() - 1));
        }
    }

    fn close(&mut self, cell: &mut Option<String>, table_depth: usize, line: &mut String) {
        let Some((ch, func, at)) = self.open.pop() else { return };
        let Some(b) = sink(cell, table_depth, line) else { return };
        if func {
            b.push(']');
        } else {
            b.push(ch);
            self.last_closed = Some((ch, at, b.len() - 1));
        }
    }

    fn before_text(&mut self, cell: &mut Option<String>, table_depth: usize, line: &mut String, next: &str) {
        // 3.26 (audit C17) — text that opens a block with `- `, `+ `, `= `,
        // `/ ` or `12. ` would become a list, heading or term: escape it.
        if let Some(b) = sink(cell, table_depth, line) {
            if b.trim().is_empty() && starts_with_block_marker(next.trim_start()) {
                b.push('\\');
            }
        }
        let Some((ch, open, close)) = self.last_closed.take() else { return };
        if !next.chars().next().is_some_and(char::is_alphanumeric) {
            return;
        }
        let Some(b) = sink(cell, table_depth, line) else { return };
        let bytes = b.as_bytes();
        // Only if nothing was written since, and both delimiters are still ours.
        if close + 1 == b.len() && open < close && bytes[open] == ch as u8 && bytes[close] == ch as u8 {
            b.replace_range(close..=close, "]");
            b.replace_range(open..=open, emph_fn(ch));
        }
    }
}

/// Append inline `ch` to the active sink: the open table cell if any, else the
/// main line (content between table cells is discarded).
/// Append already-escaped text to the open table cell, or to the line
/// when outside a table (between cells stray text/whitespace is dropped).
fn push_text(cell: &mut Option<String>, table_depth: usize, line: &mut String, esc: &str) {
    if let Some(c) = cell.as_mut() {
        c.push_str(esc);
    } else if table_depth == 0 {
        line.push_str(esc);
    }
}

fn push_inline(cell: &mut Option<String>, table_depth: usize, line: &mut String, ch: char) {
    if let Some(c) = cell.as_mut() {
        c.push(ch);
    } else if table_depth == 0 {
        line.push(ch);
    }
}

/// String form of [`push_inline`].
fn push_inline_str(cell: &mut Option<String>, table_depth: usize, line: &mut String, s: &str) {
    if let Some(c) = cell.as_mut() {
        c.push_str(s);
    } else if table_depth == 0 {
        line.push_str(s);
    }
}

/// Flush the current inline buffer as a block — into the quote buffer while
/// inside a `<blockquote>`, otherwise straight into the block list.
fn flush_block(
    blocks: &mut Vec<String>,
    quote_buf: &mut Vec<String>,
    quote_depth: usize,
    line: &mut String,
) {
    let t = line.trim();
    if !t.is_empty() {
        if quote_depth > 0 {
            quote_buf.push(t.to_string());
        } else {
            blocks.push(t.to_string());
        }
    }
    line.clear();
}

/// Render captured table rows as a typst `#table(columns: N, …)`. Short rows are
/// padded to the widest so the column count stays consistent. `None` if empty.
fn emit_table(rows: &[Vec<String>]) -> Option<String> {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return None;
    }
    let mut s = format!("#table(\n  columns: {cols},");
    for row in rows {
        s.push_str("\n ");
        for c in row {
            s.push_str(&format!(" [{}],", c.trim()));
        }
        for _ in row.len()..cols {
            s.push_str(" [],");
        }
    }
    s.push_str("\n)");
    Some(s)
}

fn heading_level(local: &str) -> usize {
    match local {
        "h1" => 1,
        "h2" => 2,
        "h3" => 3,
        "h4" => 4,
        "h5" => 5,
        _ => 6,
    }
}

/// Escape the typst-markup-significant characters in plain text so an
/// imported sentence containing `*`, `_`, `#`, … doesn't render as
/// accidental markup. The delimiters we emit ourselves (for em/strong)
/// are written separately and aren't escaped.
fn escape_typst(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    // 3.22 — also `[`/`]` (an unmatched `]` is a syntax error, and table
    // cells are wrapped in `[…]`) and the second `/` of `//` (a line comment
    // that swallowed the rest of a URL's line).
    let mut prev = '\0';
    for c in s.chars() {
        if matches!(c, '\\' | '#' | '*' | '_' | '`' | '$' | '@' | '<' | '>' | '[' | ']')
            || (c == '/' && prev == '/')
        {
            out.push('\\');
        }
        out.push(c);
        prev = c;
    }
    out
}

/// Strip an XML namespace prefix (`xhtml:p` → `p`).
fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attr(e: &quick_xml::events::BytesStart, key: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if local(a.key.as_ref()) == key {
            return Some(a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map(|c| c.into_owned()).unwrap_or_else(|_| a.value.to_string()));
        }
    }
    None
}

/// True for a footnote *body* element — an `<aside epub:type="footnote">` (or
/// `role="doc-footnote"`), the form `crate::epub` emits and readers popup.
fn is_footnote_body(e: &quick_xml::events::BytesStart) -> bool {
    attr(e, "type").as_deref() == Some("footnote")
        || attr(e, "role").as_deref() == Some("doc-footnote")
}

/// True for the collected footnotes container (`<section epub:type="footnotes">`).
fn is_footnotes_section(e: &quick_xml::events::BytesStart) -> bool {
    attr(e, "type").as_deref() == Some("footnotes")
        || attr(e, "role").as_deref() == Some("doc-endnotes")
}

/// True for an inline footnote *reference* (`<a epub:type="noteref">`).
fn is_noteref(e: &quick_xml::events::BytesStart) -> bool {
    attr(e, "type").as_deref() == Some("noteref")
        || attr(e, "role").as_deref() == Some("doc-noteref")
}

/// I-2 — pre-scan for the collected footnote bodies, keyed by their `id`, so a
/// `noteref` encountered inline can be rebuilt as a typst `#footnote[body]`. The
/// body is the aside's prose minus the leading superscript marker and the trailing
/// back-link anchor (both `crate::epub` adds on export). Keeps `*`/`_` emphasis.
fn collect_footnotes(xhtml: &str) -> std::collections::BTreeMap<String, String> {
    let mut reader = Reader::from_str(xhtml);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut map = std::collections::BTreeMap::new();
    let mut cur_id: Option<String> = None;
    let mut body = String::new();
    let mut skip_inline = 0usize; // inside <sup> (marker) or the doc-backlink <a>
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let qname = e.name();
                let name = local(qname.as_ref());
                if name == "aside" && is_footnote_body(&e) {
                    cur_id = attr(&e, "id");
                    body.clear();
                    skip_inline = 0;
                } else if cur_id.is_some() {
                    if name == "sup"
                        || (name == "a" && attr(&e, "role").as_deref() == Some("doc-backlink"))
                    {
                        skip_inline += 1;
                    } else if name == "em" || name == "i" {
                        // 3.26 (audit C17) — function form: safe inside a word.
                        body.push_str("#emph[");
                    } else if name == "strong" || name == "b" || name.is_empty() {
                        body.push_str("#strong[");
                    }
                }
            }
            Ok(Event::End(e)) => {
                if cur_id.is_none() {
                    buf.clear();
                    continue;
                }
                match local(e.name().as_ref()) {
                    "aside" => {
                        if let Some(id) = cur_id.take() {
                            let t = body.trim().to_string();
                            if !t.is_empty() {
                                map.insert(id, t);
                            }
                        }
                    }
                    "sup" | "a" => skip_inline = skip_inline.saturating_sub(1),
                    "em" | "i" | "strong" | "b" | "" => body.push(']'),
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if cur_id.is_some() && skip_inline == 0 {
                    body.push_str(&escape_typst(&crate::xml_text::text(&t)));
                }
            }
            Ok(Event::GeneralRef(r)) => {
                if cur_id.is_some() && skip_inline == 0 {
                    body.push_str(&escape_typst(&crate::xml_text::general_ref(&r)));
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emphasis_touching_a_letter_becomes_a_function() {
        // 3.26 (audit C17)
        let typ = xhtml_to_typst("<body><p><strong>T</strong>he road, un<em>believ</em>able, was <em>long</em>.</p></body>");
        assert!(typ.contains("#strong[T]he road"), "{typ}");
        assert!(typ.contains("un#emph[believ]able"), "{typ}");
        assert!(typ.contains("was _long_."), "{typ}");
    }

    #[test]
    fn footnote_brackets_are_escaped_once() {
        // 3.26 (audit C17)
        let x = "<body><p>Bell<a epub:type=\"noteref\" href=\"#fn-1\"><sup>1</sup></a>.</p><section epub:type=\"footnotes\"><aside epub:type=\"footnote\" id=\"fn-1\"><p>see [1]</p></aside></section></body>";
        let typ = xhtml_to_typst(x);
        assert!(typ.contains("#footnote[see \\[1\\]]"), "{typ}");
    }

    #[test]
    fn urls_and_brackets_are_escaped_for_typst() {
        let typ = xhtml_to_typst("<p>See https://x.y/z and a ] bracket</p>");
        assert!(typ.contains("https:/\\/x.y/z"), "{typ}");
        assert!(typ.contains("a \\] bracket"), "{typ}");
    }

    #[test]
    fn headings_paragraphs_and_inline() {
        let xhtml = "<html><body>\
            <h1>Chapter One</h1>\
            <p>The road was <strong>long</strong> and <em>cold</em>.</p>\
            <p>Second paragraph.</p>\
            </body></html>";
        let typ = xhtml_to_typst(xhtml);
        assert!(typ.contains("= Chapter One"));
        assert!(typ.contains("The road was *long* and _cold_."));
        // Blocks separated by a blank line.
        assert!(typ.contains("\n\nSecond paragraph."));
    }

    #[test]
    fn lists_and_images() {
        let xhtml = "<body><ul><li>alpha</li><li>beta</li></ul>\
            <p>see <img src=\"img/x.png\"/> here</p></body>";
        let typ = xhtml_to_typst(xhtml);
        assert!(typ.contains("- alpha"));
        assert!(typ.contains("- beta"));
        assert!(typ.contains("#image(\"img/x.png\")"));
    }

    #[test]
    fn text_is_typst_escaped() {
        // A sentence with literal markup chars must be escaped.
        let typ = xhtml_to_typst("<body><p>cost is #5 *not* a list_item</p></body>");
        assert!(typ.contains("\\#5"), "got: {typ}");
        assert!(typ.contains("\\*not\\*"), "got: {typ}");
        assert!(typ.contains("list\\_item"), "got: {typ}");
    }

    #[test]
    fn footnote_noteref_is_rebuilt_and_section_suppressed() {
        // I-2 — the exact shape `crate::epub` emits: an inline noteref + a
        // collected <aside> in a footnotes <section>.
        let xhtml = "<body><p>The bell rang<a epub:type=\"noteref\" role=\"doc-noteref\" id=\"fnref-1\" href=\"#fn-1\"><sup>1</sup></a> once.</p><section epub:type=\"footnotes\" role=\"doc-endnotes\"><aside epub:type=\"footnote\" role=\"doc-footnote\" id=\"fn-1\"><p><sup>1</sup> At dawn. <a href=\"#fnref-1\" role=\"doc-backlink\">\u{21a9}</a></p></aside></section></body>";
        let typ = xhtml_to_typst(xhtml);
        assert!(typ.contains("The bell rang#footnote[At dawn.] once."), "got: {typ:?}");
        // The collected footnotes section must NOT leak as a stray paragraph, and
        // the noteref marker digit must be gone.
        assert!(!typ.contains("At dawn.\n\n"), "note body not duplicated: {typ:?}");
        assert!(!typ.contains('\u{21a9}'), "backlink arrow dropped: {typ:?}");
    }

    #[test]
    fn blockquote_becomes_quote() {
        // A5 — a <blockquote> keeps quote semantics as #quote[…], not a flat para.
        let xhtml = "<body><p>He said:</p>\
            <blockquote><p>The sea is <em>wide</em>.</p><p>And deep.</p></blockquote>\
            <p>Then left.</p></body>";
        let typ = xhtml_to_typst(xhtml);
        assert!(typ.contains("#quote[The sea is _wide_.\n\nAnd deep.]"), "got: {typ}");
        // The surrounding prose is untouched.
        assert!(typ.contains("He said:") && typ.contains("Then left."), "got: {typ}");
    }

    #[test]
    fn table_becomes_typst_table() {
        // A5 — <table> cells become a real #table, not a run-on paragraph.
        let xhtml = "<body><table>\
            <tr><th>Name</th><th>Age</th></tr>\
            <tr><td>Ada</td><td>36</td></tr>\
            </table></body>";
        let typ = xhtml_to_typst(xhtml);
        assert!(typ.contains("#table("), "got: {typ}");
        assert!(typ.contains("columns: 2"), "got: {typ}");
        assert!(typ.contains("[Name],") && typ.contains("[Age],"), "got: {typ}");
        assert!(typ.contains("[Ada],") && typ.contains("[36],"), "got: {typ}");
        // No run-on paragraph gluing the cells together.
        assert!(!typ.contains("NameAge"), "cells not concatenated: {typ}");
    }

    #[test]
    fn blockquote_round_trips_through_export() {
        // typst #quote → xhtml <blockquote> → typst #quote.
        let xhtml = crate::epub::typst_to_xhtml("#quote[A borrowed line.]\n");
        assert!(xhtml.contains("<blockquote>"), "export emits blockquote: {xhtml}");
        let back = xhtml_to_typst(&xhtml);
        assert!(back.contains("#quote[A borrowed line.]"), "round-trip: {xhtml:?} -> {back:?}");
    }

    #[test]
    fn footnote_round_trips_through_export() {
        // The true round-trip: a #footnote survives typst → xhtml → typst.
        let xhtml = crate::epub::typst_to_xhtml("A claim#footnote[The source.] stands.\n");
        let back = xhtml_to_typst(&xhtml);
        assert!(back.contains("#footnote[The source.]"), "round-trip: {xhtml:?} -> {back:?}");
    }

    #[test]
    fn head_content_is_dropped() {
        let xhtml = "<html><head><title>meta</title></head><body><p>body text</p></body></html>";
        let typ = xhtml_to_typst(xhtml);
        assert!(!typ.contains("meta"));
        assert!(typ.contains("body text"));
    }

    use proptest::prelude::*;
    proptest! {
        /// Arbitrary input must never panic the converter (untrusted
        /// XHTML from an imported file).
        #[test]
        fn never_panics(s in "\\PC{0,400}") {
            let _ = xhtml_to_typst(&s);
        }

        /// A tag-salad of the elements we key on, interleaved with
        /// prose, must also stay panic-free.
        #[test]
        fn tag_salad_never_panics(
            toks in proptest::collection::vec(
                proptest::sample::select(vec![
                    "<p>", "</p>", "<h1>", "</h1>", "<strong>", "</strong>",
                    "<em>", "<ul>", "<li>", "</li>", "</ul>", "<br/>",
                    "<blockquote>", "</blockquote>", "<table>", "</table>",
                    "<tr>", "</tr>", "<td>", "</td>", "<th>", "</th>",
                    "<img src=\"x\"/>", "word", " ", "&amp;", "<", ">",
                ]),
                0..200,
            ),
        ) {
            let _ = xhtml_to_typst(&toks.concat());
        }
    }
}
