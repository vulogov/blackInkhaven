//! 3.25 READ-F (K2) — `@key` and `@key[locus]` on the HTML site.
//!
//! The site used to show a cite as pandoc markup (`[@smith2020, p. 12]`). Now a
//! key the Sources book knows renders as *(Smith 2020, p. 12)* — or `[3, p. 12]`
//! under `docs.html.citation_style: numeric` — linked to the matching entry on a
//! generated `bibliography.html` that lists the works the site cites. A key the
//! Sources book does not know stays visible as it was, so a typo is not hidden.
//!
//! Two passes, so the Markdown step never sees the key: [`CiteLinker::stash`]
//! swaps each resolvable cite in the Typst body for a private-use placeholder
//! (an `_` in a key would otherwise become emphasis), and
//! [`CiteLinker::restore`] puts the link in once every page is assembled — by
//! then the cited set is known, so the numeric style numbers the bibliography
//! as it is printed.

use std::collections::{BTreeMap, BTreeSet};

use crate::sources::BibEntry;

use super::markdown_html::escape_html;

/// The generated page's file name.
pub const FILE: &str = "bibliography.html";

const OPEN: char = '\u{E002}';
const CLOSE: char = '\u{E003}';

/// Resolves and links the cites of one site export.
#[derive(Debug, Default)]
pub struct CiteLinker {
    /// Sources entries by key, in bibliography order (author, then year).
    entries: BTreeMap<String, BibEntry>,
    order: Vec<String>,
    numeric: bool,
    /// One `(key, locus)` per placeholder.
    stash: Vec<(String, Option<String>)>,
}

impl CiteLinker {
    /// `entries` from the Sources book (the first of a duplicated key wins);
    /// `style` is `docs.html.citation_style`.
    pub fn new(entries: Vec<BibEntry>, style: &str) -> CiteLinker {
        let mut sorted: Vec<BibEntry> = entries.into_iter().filter(|e| !e.key.trim().is_empty()).collect();
        sorted.sort_by(|a, b| a.author.cmp(&b.author).then(a.year.cmp(&b.year)).then(a.key.cmp(&b.key)));
        let mut map = BTreeMap::new();
        let mut order = Vec::new();
        for e in sorted {
            if !map.contains_key(&e.key) {
                order.push(e.key.clone());
                map.insert(e.key.clone(), e);
            }
        }
        CiteLinker {
            entries: map,
            order,
            numeric: style.trim().eq_ignore_ascii_case("numeric"),
            stash: Vec::new(),
        }
    }

    /// Replace each resolvable `@key` / `@key[locus]` in a Typst body with a
    /// placeholder. The boundary rule is the Markdown converter's: a cite
    /// starts at the beginning, after whitespace or after an opening
    /// bracket or quote, so `a@b` is never a cite.
    /// Raw code is left as written: a `` `…` `` span, a line with a
    /// `#raw(` call, and the lines of a multi-line `#raw(` block.
    pub fn stash(&mut self, typst: &str) -> String {
        if self.entries.is_empty() || !typst.contains('@') {
            return typst.to_string();
        }
        let mut out = String::with_capacity(typst.len());
        let mut in_raw_block = false;
        for line in typst.split_inclusive('\n') {
            let t = line.trim();
            if in_raw_block {
                if t == ")" {
                    in_raw_block = false;
                }
                out.push_str(line);
                continue;
            }
            if t.contains("#raw(") {
                in_raw_block = t.starts_with("#raw(") && paren_depth(t) > 0;
                out.push_str(line);
                continue;
            }
            self.stash_line(line, &mut out);
        }
        out
    }

    fn stash_line(&mut self, line: &str, out: &mut String) {
        let chars: Vec<char> = line.chars().collect();
        let mut in_tick = false;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '`' {
                in_tick = !in_tick;
            }
            if in_tick {
                out.push(c);
                i += 1;
                continue;
            }
            let boundary = i == 0 || matches!(chars[i - 1], ' ' | '\t' | '\n' | '(' | '[' | '"' | '\u{201c}' | '\u{ab}');
            if c == '@' && boundary && chars.get(i + 1).is_some_and(|d| d.is_alphabetic()) {
                let mut j = i + 1;
                while j < chars.len() && is_key_char(chars[j]) {
                    j += 1;
                }
                let key: String = chars[i + 1..j].iter().collect();
                if self.entries.contains_key(&key) {
                    let mut end = j;
                    let mut locus = None;
                    if chars.get(j) == Some(&'[') {
                        // The locus is Typst-escaped (`§ 2\_1`, `a\]b`): skip an
                        // escaped `]` and drop the backslashes.
                        let mut k = j + 1;
                        let mut l = String::new();
                        let mut closed = false;
                        while k < chars.len() {
                            match chars[k] {
                                '\\' if k + 1 < chars.len() => {
                                    l.push(chars[k + 1]);
                                    k += 2;
                                    continue;
                                }
                                ']' => {
                                    closed = true;
                                    break;
                                }
                                d => l.push(d),
                            }
                            k += 1;
                        }
                        if closed {
                            let l = l.trim().to_string();
                            locus = (!l.is_empty()).then_some(l);
                            end = k + 1;
                        }
                    }
                    out.push(OPEN);
                    out.push_str(&self.stash.len().to_string());
                    out.push(CLOSE);
                    self.stash.push((key, locus));
                    i = end;
                    continue;
                }
            }
            out.push(c);
            i += 1;
        }
    }

    /// The keys cited so far, in bibliography order.
    pub fn used(&self) -> Vec<&BibEntry> {
        let cited: BTreeSet<&str> = self.stash.iter().map(|(k, _)| k.as_str()).collect();
        self.order.iter().filter(|k| cited.contains(k.as_str())).filter_map(|k| self.entries.get(k)).collect()
    }

    /// Put the links in place of the placeholders of a rendered page.
    pub fn restore(&self, html: &str) -> String {
        if !html.contains(OPEN) {
            return html.to_string();
        }
        let numbers: BTreeMap<&str, usize> =
            self.used().iter().enumerate().map(|(i, e)| (e.key.as_str(), i + 1)).collect();
        let mut out = String::with_capacity(html.len() + 64);
        let mut rest = html;
        while let Some(start) = rest.find(OPEN) {
            let after = &rest[start + OPEN.len_utf8()..];
            let Some(end) = after.find(CLOSE) else { break };
            let Some((key, locus)) = after[..end].parse::<usize>().ok().and_then(|n| self.stash.get(n)) else {
                out.push_str(&rest[..start + OPEN.len_utf8()]);
                rest = after;
                continue;
            };
            out.push_str(&rest[..start]);
            let number = numbers.get(key.as_str()).copied().unwrap_or(0);
            // Inside a tag — a figure caption copied into `alt="…"` — a link
            // would close the attribute: the plain label goes there instead.
            let at = html.len() - rest.len() + start;
            let before = &html[..at];
            let in_tag = before.rfind('<').is_some_and(|lt| before.rfind('>').is_none_or(|gt| lt > gt));
            if in_tag {
                out.push_str(&escape_html(&self.text(key, locus.as_deref(), number)));
            } else {
                out.push_str(&self.link(key, locus.as_deref(), number));
            }
            rest = &after[end + CLOSE.len_utf8()..];
        }
        out.push_str(rest);
        out
    }

    /// The cite as plain text: `(Quill 1848, p. 12)` / `[2, p. 12]`.
    fn text(&self, key: &str, locus: Option<&str>, number: usize) -> String {
        let tail = locus.map(|l| format!(", {l}")).unwrap_or_default();
        if self.numeric {
            format!("[{number}{tail}]")
        } else {
            format!("({}{tail})", self.entries.get(key).map(label).unwrap_or_else(|| key.to_string()))
        }
    }

    fn link(&self, key: &str, locus: Option<&str>, number: usize) -> String {
        let href = format!("{FILE}#{}", escape_html(key));
        let tail = locus.map(|l| format!(", {}", escape_html(l))).unwrap_or_default();
        if self.numeric {
            format!("<a class=\"cite\" href=\"{href}\">[{number}{tail}]</a>")
        } else {
            let label = self.entries.get(key).map(label).unwrap_or_else(|| key.to_string());
            format!("(<a class=\"cite\" href=\"{href}\">{}{tail}</a>)", escape_html(&label))
        }
    }

    /// The `bibliography.html` content: the cited works, in order. `None` when
    /// the site cites nothing the Sources book knows.
    pub fn bibliography_page(&self, heading: &str) -> Option<String> {
        let used = self.used();
        if used.is_empty() {
            return None;
        }
        let mut out = format!(
            "<h1>{}</h1>\n<div class=\"bibliography{}\">\n",
            escape_html(heading),
            if self.numeric { " numeric" } else { "" }
        );
        for (i, e) in used.iter().enumerate() {
            out.push_str(&super::companions::format_reference(e, self.numeric.then_some(i + 1)));
        }
        out.push_str("</div>\n");
        Some(out)
    }
}

/// Unclosed `(` on a line (a multi-line `#raw(` opener).
fn paren_depth(line: &str) -> i64 {
    line.chars().fold(0, |d, c| match c {
        '(' => d + 1,
        ')' => d - 1,
        _ => d,
    })
}

fn is_key_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | ':')
}

/// *Smith 2020*, *Smith and Jones 2020*, *Smith et al. 2020*; the title when
/// the entry names no author; *n.d.* for no year.
pub fn label(e: &BibEntry) -> String {
    let mut authors: Vec<String> = e
        .author
        .split(" and ")
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(family_name)
        .collect();
    // BibTeX's `and others` is an et al. of its own.
    let others = authors.last().is_some_and(|a| a.eq_ignore_ascii_case("others"));
    if others {
        authors.pop();
    }
    let who = match (authors.len(), others) {
        (0, _) => e.title.trim().to_string(),
        (1, false) => authors[0].clone(),
        (2, false) => format!("{} and {}", authors[0], authors[1]),
        _ => format!("{} et al.", authors[0]),
    };
    let year = if e.year.trim().is_empty() { "n.d." } else { e.year.trim() };
    if who.is_empty() { year.to_string() } else { format!("{who} {year}") }
}

/// `Smith, Jane` → `Smith`; `Jane Smith` → `Smith`; `{World Health Organization}`
/// → `World Health Organization`.
fn family_name(name: &str) -> String {
    let n = name.trim();
    if let Some(inner) = n.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        return inner.trim().to_string();
    }
    match n.split_once(',') {
        Some((family, _)) => family.trim().to_string(),
        None => n.split_whitespace().last().unwrap_or(n).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, author: &str, year: &str) -> BibEntry {
        BibEntry { key: key.into(), author: author.into(), title: format!("Title of {key}"), year: year.into(), ..Default::default() }
    }

    fn linker(style: &str) -> CiteLinker {
        CiteLinker::new(
            vec![
                entry("quill1848", "Quill, Mara", "1848"),
                entry("ash_2012", "Ada Ash and Ben Birch", "2012"),
                entry("vale2020", "Vale, A. and Wren, B. and Yew, C.", ""),
            ],
            style,
        )
    }

    #[test]
    fn labels_follow_author_year_conventions() {
        assert_eq!(label(&entry("k", "Quill, Mara", "1848")), "Quill 1848");
        assert_eq!(label(&entry("k", "Ada Ash and Ben Birch", "2012")), "Ash and Birch 2012");
        assert_eq!(label(&entry("k", "Vale, A. and Wren, B. and Yew, C.", "")), "Vale et al. n.d.");
        assert_eq!(label(&entry("k", "{World Health Organization}", "2019")), "World Health Organization 2019");
        assert_eq!(label(&entry("k", "", "2001")), "Title of k 2001");
    }

    /// The whole chain: stash → the site's Markdown renderer → restore. A key
    /// with `_` survives emphasis, a locus is kept, an unknown key and a stray
    /// `a@b` stay as they were.
    #[test]
    fn cites_link_to_the_bibliography_through_the_renderer() {
        let mut l = linker("author-year");
        let typst = "As @quill1848[p. 12] says, and @ash_2012 _agrees_; see @nobody2000 or mail a@b.\n";
        let stashed = l.stash(typst);
        assert!(!stashed.contains("@quill1848"), "{stashed}");
        let html = l.restore(&super::super::render::render_body(&[], &stashed, &Default::default()));
        assert!(
            html.contains("As (<a class=\"cite\" href=\"bibliography.html#quill1848\">Quill 1848, p. 12</a>) says"),
            "{html}"
        );
        assert!(html.contains("(<a class=\"cite\" href=\"bibliography.html#ash_2012\">Ash and Birch 2012</a>) <em>agrees</em>"), "{html}");
        assert!(html.contains("[@nobody2000]"), "an unresolved key stays visible: {html}");
        assert!(html.contains("a@b"), "{html}");
        // Bibliography: cited works only, in author order, ids for the anchors.
        let page = l.bibliography_page("Bibliography").unwrap();
        assert!(page.starts_with("<h1>Bibliography</h1>\n<div class=\"bibliography\">"), "{page}");
        let (ash, quill) = (page.find("id=\"ash_2012\"").unwrap(), page.find("id=\"quill1848\"").unwrap());
        assert!(ash < quill, "author order: {page}");
        assert!(!page.contains("vale2020"), "uncited works are left out: {page}");
    }

    #[test]
    fn numeric_style_numbers_in_bibliography_order() {
        let mut l = linker("numeric");
        // Cited Quill first, but Ash sorts first in the bibliography.
        let a = l.stash("First @quill1848[pp. 3–4].");
        let b = l.stash("Then @ash_2012.");
        assert_eq!(l.restore(&a), "First <a class=\"cite\" href=\"bibliography.html#quill1848\">[2, pp. 3–4]</a>.");
        assert_eq!(l.restore(&b), "Then <a class=\"cite\" href=\"bibliography.html#ash_2012\">[1]</a>.");
        let page = l.bibliography_page("Bibliography").unwrap();
        assert!(page.contains("<div class=\"bibliography numeric\">"), "{page}");
        assert!(page.contains("<span class=\"ref-num\">[1]</span> <span class=\"ref-author\">Ada Ash and Ben Birch"), "{page}");
    }

    /// Stability pass — no link inside an attribute, raw code untouched, a
    /// Typst-escaped locus read whole, `and others`, anchors without the
    /// placeholder number.
    #[test]
    fn attributes_code_escapes_and_anchors() {
        let mut l = linker("author-year");
        let fig = "#figure(image(\"map.png\"), caption: [The harbour after @quill1848])\n";
        let stashed = l.stash(fig);
        let html = l.restore(&super::super::render::render_body(&[], &stashed, &Default::default()));
        assert!(!html.contains("alt=\"The harbour after (<a"), "no tag inside alt: {html}");
        assert!(html.contains("alt=\"The harbour after (Quill 1848)\""), "{html}");
        let code = "Mail `@quill1848` and\n#raw(\n@quill1848 stays\n)\nbut @quill1848 links.\n";
        let stashed = l.stash(code);
        assert_eq!(stashed.matches('\u{E002}').count(), 1, "{stashed:?}");
        let loc = l.stash("See @quill1848[§ 2\\_1] and @quill1848[a\\]b] there.");
        let out = l.restore(&loc);
        assert!(out.contains(">Quill 1848, § 2_1</a>)") && out.contains(">Quill 1848, a]b</a>) there."), "{out}");
        assert_eq!(label(&entry("k", "Smith, J. and others", "2020")), "Smith et al. 2020");
        assert_eq!(super::super::markdown_html::slugify(&l.stash("Views of @quill1848")), "views-of");
    }

    #[test]
    fn nothing_cited_means_no_page_and_no_change() {
        let mut l = linker("author-year");
        assert_eq!(l.stash("No cites here, only @fig-map.\n"), "No cites here, only @fig-map.\n");
        assert!(l.bibliography_page("Bibliography").is_none());
        let mut empty = CiteLinker::new(Vec::new(), "author-year");
        assert_eq!(empty.stash("@quill1848"), "@quill1848");
    }
}
