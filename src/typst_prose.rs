//! Shared typst-prose helpers for the reader-exports.
//!
//! The ePub and audiobook exporters both pre-process a
//! paragraph body the same way before their format-
//! specific rendering: drop a leading `= …` org-title
//! heading, then split the remainder into blank-line-
//! separated blocks.  Before 1.2.20 each carried its own
//! identical copy; this is now the one home.
//!
//! The book-assembly path (`crate::assemble`) keeps its
//! own heading strip — it matches any `=`-prefixed line
//! (including `==` section headings) and is whitespace-
//! aware, because it serves typst compilation rather than
//! reader-export prose.

/// Drop a leading level-1 `= …` heading (the org chapter
/// title) and the blank lines that follow it.  A `==`
/// subheading is kept — it's content, not the title.
/// Bodies without a leading `= ` heading pass through
/// unchanged.
pub(crate) fn strip_leading_heading(body: &str) -> String {
    let mut lines = body.lines();
    if let Some(first) = lines.clone().next() {
        if first.trim_start().starts_with("= ") {
            lines.next();
            let rest: Vec<&str> = lines.collect();
            return rest.join("\n").trim_start_matches('\n').to_string();
        }
    }
    body.to_string()
}

/// The title of a leading level-1 `= …` heading, trimmed, or
/// `None` when the body does not open with one. The companion
/// of `strip_leading_heading` for exporters that surface the
/// paragraph title instead of dropping it (3.22 EPUB
/// `--paragraph-headings`).
pub(crate) fn leading_heading(body: &str) -> Option<&str> {
    let first = body.lines().next()?;
    let title = first.trim_start().strip_prefix("= ")?.trim();
    (!title.is_empty()).then_some(title)
}

/// Split prose into blank-line-separated blocks, each a
/// paragraph.  Leading/trailing blanks and runs of blank
/// lines collapse to block boundaries; whitespace-only
/// blocks are dropped.
pub(crate) fn split_blocks(s: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut cur = String::new();
    for line in s.lines() {
        if line.trim().is_empty() {
            if !cur.trim().is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
        } else {
            if !cur.is_empty() {
                cur.push('\n');
            }
            cur.push_str(line);
        }
    }
    if !cur.trim().is_empty() {
        blocks.push(cur);
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_drops_leading_equals_heading() {
        let body = "= 001. Approach\n\nHelena paused.";
        assert_eq!(strip_leading_heading(body), "Helena paused.");
    }

    #[test]
    fn strip_keeps_body_without_heading() {
        let body = "Just prose here.";
        assert_eq!(strip_leading_heading(body), "Just prose here.");
    }

    #[test]
    fn strip_keeps_subheadings() {
        // `==` is a subheading, not the org title — keep it.
        let body = "== A scene\n\nProse.";
        assert_eq!(strip_leading_heading(body), "== A scene\n\nProse.");
    }

    #[test]
    fn split_blocks_separates_on_blank_lines() {
        let s = "Para one.\nstill one.\n\n\nPara two.\n";
        assert_eq!(
            split_blocks(s),
            vec![
                "Para one.\nstill one.".to_string(),
                "Para two.".to_string()
            ]
        );
    }

    #[test]
    fn split_blocks_empty_input_is_empty() {
        assert!(split_blocks("").is_empty());
        assert!(split_blocks("   \n\n  ").is_empty());
    }
}

/// 3.22 — is this block a Typst *directive* rather than prose? `#image(…)`,
/// `#figure(…)`, `#include "…"`, `#set`/`#show`/`#let`/`#import`,
/// `#pagebreak()`, `#v(…)`/`#h(…)`, `#line(…)`, `#bibliography(…)`,
/// `#outline(…)` and any other bare `#call(…)` without content brackets.
/// Typst turns these into layout (or nothing); a reader must never see their
/// source — until 3.22 the EPUB printed a literal `<p>#image("map.png")</p>`
/// and the DOCX manuscript and audiobook narration carried the line too.
/// Images reach the reader formats through `NodeKind::Image` nodes, so a
/// prose `#image(…)` has no counterpart there and is dropped. Content-bearing
/// calls (`#quote[…]`, `#footnote[…]`, `#align(center)[…]`) are not directives
/// and still flow through each converter.
pub(crate) fn is_directive_block(block: &str) -> bool {
    let Some(rest) = block.strip_prefix('#') else {
        return false;
    };
    let ident_len = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(rest.len());
    if ident_len == 0 {
        return false;
    }
    let (ident, after) = rest.split_at(ident_len);
    match ident {
        "image" | "figure" | "include" | "import" | "set" | "show" | "let" | "pagebreak"
        | "colbreak" | "v" | "h" | "line" | "bibliography" | "outline" | "counter" => true,
        _ => after.trim_start().starts_with('(') && !block.contains('['),
    }
}
