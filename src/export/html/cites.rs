//! 3.25 READ-F (K2) — `@key` and `@key[locus]` on the HTML site.
//! 3.27 RS-K — and in the EPUB and rendered Markdown, in one CSL style.
//!
//! A key the Sources book knows renders as a citation in
//! `sources.bibliography_style` (the style Typst uses), formatted by hayagriva
//! through [`crate::export::csl`], and links to the matching entry of a
//! generated bibliography that lists the works the export cites. A key the
//! Sources book does not know stays visible as it was, so a typo is not hidden.
//!
//! Two passes, so the Markdown step never sees the key: [`CiteLinker::stash`]
//! swaps each resolvable cite in the Typst body for a private-use placeholder
//! (an `_` in a key would otherwise become emphasis), and
//! [`CiteLinker::restore`] puts the citation in once every page is assembled —
//! by then the cited set is known, so a numeric style numbers the
//! bibliography as it is printed.
//!
//! The home-made 3.25 formatter ([`label`], `companions::format_reference`)
//! is kept for this release only as the fallback when the style cannot be
//! loaded (D7).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use crate::export::csl::{self, Cite, Formatter, Out};
use crate::sources::BibEntry;

use super::markdown_html::escape_html;

/// The generated page's file name.
pub const FILE: &str = "bibliography.html";

// Unicode noncharacters, never text: private-use markers collided with
// CSUR conlang scripts (Tengwar is U+E000–E07F) — audit 3.27 C22.
const OPEN: char = '\u{FDD0}';
const CLOSE: char = '\u{FDD1}';

/// Resolves and links the cites of one export.
#[derive(Debug, Default)]
pub struct CiteLinker {
    /// Sources entries by key, in fallback bibliography order (author, then year).
    entries: BTreeMap<String, BibEntry>,
    order: Vec<String>,
    /// Fallback only: number the cites.
    numeric: bool,
    /// The CSL formatter; `None` → the fallback formatter.
    csl: Option<Formatter>,
    /// Where a cite links to (`bibliography.html`, `bibliography.xhtml`).
    target: String,
    /// One `(key, locus)` per placeholder.
    stash: Vec<(String, Option<String>)>,
    /// The CSL rendering of the stash, recomputed when the stash grows.
    rendered: RefCell<Option<(usize, csl::Output)>>,
}

/// A bibliography entry's element id: the key with `:` as `.` — `doe:2023`
/// is not an XML NCName, which epubcheck flags (audit 3.27 C23). Keys never
/// contain `.`, so no two keys share an id.
pub(crate) fn anchor_id(key: &str) -> String {
    key.replace(':', ".")
}

/// `html` without its `<a …>` / `</a>` tags (their text stays).
fn strip_links(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tag = &rest[i..];
        let is_a = tag.starts_with("<a ") || tag.starts_with("<a>") || tag.starts_with("</a>");
        match tag.find('>') {
            Some(j) if is_a => rest = &tag[j + 1..],
            _ => {
                out.push('<');
                rest = &tag[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

impl CiteLinker {
    /// The 3.25 formatter: author-year or numeric. Used when no CSL style
    /// loads, and by the tests that pin the fallback.
    pub fn legacy(entries: Vec<BibEntry>, numeric: bool) -> CiteLinker {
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
        CiteLinker { entries: map, order, numeric, target: FILE.into(), ..Default::default() }
    }

    /// Format with a loaded CSL style. `language` picks the style's locale.
    pub fn with_style(entries: Vec<BibEntry>, style: hayagriva::citationberg::IndependentStyle, language: &str) -> (CiteLinker, Vec<String>) {
        let (f, problems) = Formatter::new(style, &entries, language);
        let mut l = CiteLinker::legacy(entries, false);
        // Only keys the style's library holds become citations: a cite to an
        // entry it dropped (a non-ASCII key, an unparseable entry) linked to an
        // anchor that was never written (audit 3.27 C11). It stays plain text.
        l.entries.retain(|k, _| f.knows(k));
        l.order.retain(|k| f.knows(k));
        l.csl = Some(f);
        (l, problems)
    }

    /// The project's linker: the style from [`csl::style_spec`], falling back
    /// to the 3.25 author-year formatter (with a note) when it cannot load.
    /// The second value holds notes for the user.
    pub fn for_project(entries: Vec<BibEntry>, cfg: &crate::config::Config, root: &std::path::Path) -> (CiteLinker, Vec<String>) {
        let (spec, mut notes) = {
            let (s, n) = csl::style_spec(cfg);
            (s, n.into_iter().collect::<Vec<_>>())
        };
        if entries.is_empty() {
            return (CiteLinker::legacy(entries, false), notes);
        }
        match csl::load_style(&spec, root) {
            Ok(style) => {
                let (l, problems) = CiteLinker::with_style(entries, style, &cfg.language);
                notes.extend(problems.into_iter().map(|p| format!("note: citation entry skipped — {p}")));
                (l, notes)
            }
            Err(e) => {
                notes.push(format!("note: {e}; citations use the built-in author-year format"));
                (CiteLinker::legacy(entries, false), notes)
            }
        }
    }

    /// Link cites to `file` instead of [`FILE`] (the EPUB's bibliography chapter).
    pub fn set_target(&mut self, file: &str) {
        self.target = file.to_string();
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
        if self.csl.is_some() {
            let order = self.with_rendered(|o| o.items.iter().map(|i| i.key.clone()).collect::<Vec<_>>());
            return order.iter().filter(|k| cited.contains(k.as_str())).filter_map(|k| self.entries.get(k)).collect();
        }
        self.order.iter().filter(|k| cited.contains(k.as_str())).filter_map(|k| self.entries.get(k)).collect()
    }

    /// Run `f` on the CSL rendering of the current stash.
    fn with_rendered<R>(&self, f: impl FnOnce(&csl::Output) -> R) -> R {
        let fmt = self.csl.as_ref().expect("with_rendered needs a CSL formatter");
        let mut slot = self.rendered.borrow_mut();
        if slot.as_ref().is_none_or(|(n, _)| *n != self.stash.len()) {
            let cites: Vec<Cite> = self.stash.iter().map(|(k, l)| Cite { key: k.clone(), locus: l.clone() }).collect();
            *slot = Some((self.stash.len(), fmt.render(&cites, false)));
        }
        f(&slot.as_ref().expect("just rendered").1)
    }

    /// Put the links in place of the placeholders of a rendered HTML / XHTML page.
    pub fn restore(&self, html: &str) -> String {
        self.restore_as(html, Out::Html)
    }

    /// Put the citations in place of the placeholders: linked HTML, or plain
    /// Markdown text (`Out::Markdown`), which has no bibliography anchors.
    pub fn restore_as(&self, text: &str, out: Out) -> String {
        if !text.contains(OPEN) {
            return text.to_string();
        }
        let numbers: BTreeMap<&str, usize> =
            self.used().iter().enumerate().map(|(i, e)| (e.key.as_str(), i + 1)).collect();
        let mut res = String::with_capacity(text.len() + 64);
        let mut rest = text;
        while let Some(start) = rest.find(OPEN) {
            let after = &rest[start + OPEN.len_utf8()..];
            let Some(end) = after.find(CLOSE) else { break };
            let Some((n, (key, locus))) =
                after[..end].parse::<usize>().ok().and_then(|n| self.stash.get(n).map(|c| (n, c)))
            else {
                res.push_str(&rest[..start + OPEN.len_utf8()]);
                rest = after;
                continue;
            };
            res.push_str(&rest[..start]);
            let number = numbers.get(key.as_str()).copied().unwrap_or(0);
            if out == Out::Markdown {
                res.push_str(&self.cite_text(n, key, locus.as_deref(), number, Out::Markdown));
            } else {
                // Inside a tag — a figure caption copied into `alt="…"` — a link
                // would close the attribute: the plain label goes there instead.
                let at = text.len() - rest.len() + start;
                let before = &text[..at];
                let in_tag = before.rfind('<').is_some_and(|lt| before.rfind('>').is_none_or(|gt| lt > gt));
                if in_tag {
                    res.push_str(&escape_html(&self.cite_text(n, key, locus.as_deref(), number, Out::Plain)));
                } else {
                    res.push_str(&self.link(n, key, locus.as_deref(), number));
                }
            }
            rest = &after[end + CLOSE.len_utf8()..];
        }
        res.push_str(rest);
        res
    }

    /// 3.28 VL-F — the placeholders as plain in-text citations for speech. A
    /// citation with no words in it (a numeric `[2]`) is dropped: a listener
    /// cannot look the number up.
    pub fn restore_spoken(&self, text: &str) -> String {
        if !text.contains(OPEN) {
            return text.to_string();
        }
        let numbers: BTreeMap<&str, usize> =
            self.used().iter().enumerate().map(|(i, e)| (e.key.as_str(), i + 1)).collect();
        let mut res = String::with_capacity(text.len() + 64);
        let mut rest = text;
        while let Some(start) = rest.find(OPEN) {
            let after = &rest[start + OPEN.len_utf8()..];
            let Some(end) = after.find(CLOSE) else { break };
            res.push_str(&rest[..start]);
            if let Some((n, (key, locus))) =
                after[..end].parse::<usize>().ok().and_then(|n| self.stash.get(n).map(|c| (n, c)))
            {
                let number = numbers.get(key.as_str()).copied().unwrap_or(0);
                let cite = self.cite_text(n, key, locus.as_deref(), number, Out::Plain);
                if cite.chars().any(char::is_alphabetic) {
                    res.push_str(&cite);
                }
            }
            rest = &after[end + CLOSE.len_utf8()..];
        }
        res.push_str(rest);
        res
    }

    /// The CSL citation of placeholder `n` in `out`, or `None` (fallback).
    fn csl_cite(&self, n: usize, out: Out) -> Option<String> {
        self.csl.as_ref()?;
        let locus = self.stash.get(n).and_then(|(_, l)| l.as_deref());
        self.with_rendered(|o| o.citations.get(n).cloned().flatten()).map(|c| csl::write_with(&c, out, locus))
    }

    /// The cite as text: CSL, else `(Quill 1848, p. 12)` / `[2, p. 12]`.
    fn cite_text(&self, n: usize, key: &str, locus: Option<&str>, number: usize, out: Out) -> String {
        if let Some(c) = self.csl_cite(n, out) {
            return c;
        }
        let tail = locus.map(|l| format!(", {l}")).unwrap_or_default();
        if self.numeric {
            format!("[{number}{tail}]")
        } else {
            format!("({}{tail})", self.entries.get(key).map(label).unwrap_or_else(|| key.to_string()))
        }
    }

    fn link(&self, n: usize, key: &str, locus: Option<&str>, number: usize) -> String {
        let href = format!("{}#{}", escape_html(&self.target), escape_html(&anchor_id(key)));
        if let Some(c) = self.csl_cite(n, Out::Html) {
            // A link inside a citation would nest `<a>` in `<a>` (invalid
            // XHTML): keep its text only (audit 3.27 C23).
            return format!("<a class=\"cite\" href=\"{href}\">{}</a>", strip_links(&c));
        }
        let tail = locus.map(|l| format!(", {}", escape_html(l))).unwrap_or_default();
        if self.numeric {
            format!("<a class=\"cite\" href=\"{href}\">[{number}{tail}]</a>")
        } else {
            let label = self.entries.get(key).map(label).unwrap_or_else(|| key.to_string());
            format!("(<a class=\"cite\" href=\"{href}\">{}{tail}</a>)", escape_html(&label))
        }
    }

    /// The bibliography page content: the cited works, in the style's order.
    /// `None` when the export cites nothing the Sources book knows.
    pub fn bibliography_page(&self, heading: &str) -> Option<String> {
        let body = self.bibliography_body()?;
        Some(format!("<h1>{}</h1>\n{body}", escape_html(heading)))
    }

    /// The `<div class="bibliography">` of the cited works, without a heading.
    pub fn bibliography_body(&self) -> Option<String> {
        let used = self.used();
        if used.is_empty() {
            return None;
        }
        if self.csl.is_some() {
            let items = self.with_rendered(|o| o.items.clone());
            return Some(csl_reference_list(&items));
        }
        let mut out = format!("<div class=\"bibliography{}\">\n", if self.numeric { " numeric" } else { "" });
        for (i, e) in used.iter().enumerate() {
            out.push_str(&super::companions::format_reference(e, self.numeric.then_some(i + 1)));
        }
        out.push_str("</div>\n");
        Some(out)
    }

    /// The cited works as a Markdown section, or `None` when nothing is cited.
    pub fn bibliography_markdown(&self, heading: &str) -> Option<String> {
        let used = self.used();
        if used.is_empty() {
            return None;
        }
        let mut out = format!("\n## {heading}\n\n");
        if self.csl.is_some() {
            for item in self.with_rendered(|o| o.items.clone()) {
                let (first, body) = csl::write_item(&item, Out::Markdown);
                match first {
                    Some(f) => out.push_str(&format!("{f} {body}\n\n")),
                    None => out.push_str(&format!("{body}\n\n")),
                }
            }
        } else {
            for e in used {
                out.push_str(&format!("{}. {}\n\n", label(e), e.title));
            }
        }
        Some(out)
    }
}

/// hayagriva bibliography items as `<p class="ref" id="key">…</p>` rows, with
/// a `ref-num` span when the style aligns a first field (`[1]`).
pub fn csl_reference_list(items: &[hayagriva::BibliographyItem]) -> String {
    let numeric = items.iter().any(|i| i.first_field.is_some());
    let mut out = format!("<div class=\"bibliography{}\">\n", if numeric { " numeric" } else { "" });
    for item in items {
        let (first, body) = csl::write_item(item, Out::Html);
        out.push_str(&format!("<p class=\"ref\" id=\"{}\">", escape_html(&anchor_id(&item.key))));
        if let Some(f) = first {
            out.push_str(&format!("<span class=\"ref-num\">{f}</span> "));
        }
        out.push_str(&body);
        out.push_str("</p>\n");
    }
    out.push_str("</div>\n");
    out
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

    fn sample() -> Vec<BibEntry> {
        vec![
            entry("quill1848", "Quill, Mara", "1848"),
            entry("ash_2012", "Ada Ash and Ben Birch", "2012"),
            entry("vale2020", "Vale, A. and Wren, B. and Yew, C.", ""),
        ]
    }

    /// The 3.25 fallback formatter (used when no CSL style loads).
    fn linker(style: &str) -> CiteLinker {
        CiteLinker::legacy(sample(), style == "numeric")
    }

    fn csl_linker(style: &str) -> CiteLinker {
        let st = crate::export::csl::load_style(style, std::path::Path::new(".")).unwrap();
        CiteLinker::with_style(sample(), st, "english").0
    }

    /// RS-K — the CSL path: the same stash → render → restore chain, with
    /// hayagriva formatting the cite and the bibliography.
    #[test]
    fn csl_cites_link_and_number_like_typst() {
        let mut l = csl_linker("ieee");
        let a = l.stash("First @quill1848[p. 3] then @ash_2012 and @nobody.");
        let html = l.restore(&a);
        assert!(html.contains("<a class=\"cite\" href=\"bibliography.html#quill1848\">[1, p. 3]</a>"), "{html}");
        assert!(html.contains("<a class=\"cite\" href=\"bibliography.html#ash_2012\">[2]</a>"), "{html}");
        assert!(html.contains("@nobody"), "{html}");
        let page = l.bibliography_page("Bibliography").unwrap();
        assert!(page.contains("<div class=\"bibliography numeric\">"), "{page}");
        assert!(page.contains("id=\"quill1848\"><span class=\"ref-num\">[1]</span>"), "{page}");
        assert!(!page.contains("vale2020"), "{page}");
        // Markdown: the citation text, no link.
        assert_eq!(l.restore_as(&a, Out::Markdown), "First [1, p. 3] then [2] and @nobody.");
        let md = l.bibliography_markdown("Bibliography").unwrap();
        assert!(md.starts_with("\n## Bibliography\n\n[1] "), "{md}");

        let mut l = csl_linker("chicago-author-date");
        l.set_target("bibliography.xhtml");
        let st = l.stash("As @quill1848 says.");
        let html = l.restore(&st);
        assert!(html.contains("href=\"bibliography.xhtml#quill1848\">(Quill 1848)</a>"), "{html}");
    }

    #[test]
    fn a_retired_html_style_maps_to_csl_and_a_bad_style_falls_back() {
        let mut cfg = crate::config::Config::default();
        let (spec, note) = crate::export::csl::style_spec(&cfg);
        assert_eq!((spec.as_str(), note), ("ieee", None));
        cfg.docs.html.citation_style = Some("author-year".into());
        let (spec, note) = crate::export::csl::style_spec(&cfg);
        assert_eq!(spec, "chicago-author-date");
        assert!(note.unwrap().contains("retired"));
        cfg.docs.html.citation_style = None;
        cfg.sources.bibliography_style = "no-such-style".into();
        let (mut l, notes) = CiteLinker::for_project(sample(), &cfg, std::path::Path::new("."));
        assert!(notes.iter().any(|n| n.contains("no-such-style")), "{notes:?}");
        let st = l.stash("See @quill1848.");
        let out = l.restore(&st);
        assert!(out.contains(">Quill 1848</a>)"), "fallback formatter: {out}");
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
        assert_eq!(stashed.matches('\u{FDD0}').count(), 1, "{stashed:?}");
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
        let mut empty = CiteLinker::legacy(Vec::new(), false);
        assert_eq!(empty.stash("@quill1848"), "@quill1848");
    }
}
