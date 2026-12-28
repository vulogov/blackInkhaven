//! 3.27 REVISE-SHIP RS-K — one citation formatter for every format outside
//! Typst.
//!
//! Typst formats `@key` and `#bibliography(…)` with hayagriva, the CSL engine
//! compiled into `typst-library`. The HTML site, the EPUB and the rendered
//! Markdown now use the same engine, the same style
//! (`sources.bibliography_style`: a built-in style name such as `ieee`, `apa`,
//! `chicago-author-date`, or a path to a `.csl` file) and the same entries (the
//! Sources book serialised to BibTeX, as Typst reads `sources.bib`), so every
//! format agrees.
//!
//! The pieces: [`style_spec`] picks the style (the retired
//! `docs.html.citation_style` still maps onto one for this release, D7),
//! [`load_style`] loads it, [`Formatter`] renders citations and a
//! bibliography, and [`write`] turns hayagriva's element tree into escaped
//! HTML, Markdown or plain text (hayagriva's own HTML writer does not escape).

use std::path::Path;

use hayagriva::citationberg::{self, IndependentStyle, Locale, LocaleCode, Style};
use hayagriva::{
    BibliographyDriver, BibliographyItem, BibliographyRequest, CitationItem, CitationRequest, ElemChild,
    ElemChildren, Entry, Library, LocatorPayload, SpecificLocator, TransparentLocator,
};

use crate::sources::BibEntry;

/// The CSL style the retired `docs.html.citation_style: author-year` maps to.
pub const LEGACY_AUTHOR_YEAR: &str = "chicago-author-date";
/// The CSL style the retired `docs.html.citation_style: numeric` maps to.
pub const LEGACY_NUMERIC: &str = "ieee";

/// The style spec for the non-Typst formats and, when it came from the retired
/// `docs.html.citation_style`, a note saying so.
pub fn style_spec(cfg: &crate::config::Config) -> (String, Option<String>) {
    match cfg.docs.html.citation_style.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(old) => {
            let mapped = if old.eq_ignore_ascii_case("numeric") { LEGACY_NUMERIC } else { LEGACY_AUTHOR_YEAR };
            (
                mapped.to_string(),
                Some(format!(
                    "note: `docs.html.citation_style: {old}` is retired — using the CSL style `{mapped}`. \
                     Remove it to use `sources.bibliography_style` (`{}`) in every format.",
                    cfg.sources.bibliography_style
                )),
            )
        }
        None => (cfg.sources.bibliography_style.clone(), None),
    }
}

/// Load a style: a path ending in `.csl` (relative to the project root), else
/// a built-in style name, as Typst's `#bibliography(style: …)` takes them.
pub fn load_style(spec: &str, project_root: &Path) -> Result<IndependentStyle, String> {
    let spec = spec.trim();
    if spec.to_ascii_lowercase().ends_with(".csl") {
        // Audit 3.27 S5: a style file stays inside the project (no absolute
        // path, no `../`, no symlink out) and is a regular file of sane size.
        let path = project_root.join(spec);
        let inside = std::fs::canonicalize(&path)
            .ok()
            .zip(std::fs::canonicalize(project_root).ok())
            .is_some_and(|(p, root)| p.starts_with(&root));
        if !inside {
            return Err(format!("CSL style {spec}: must be a file inside the project"));
        }
        let meta = std::fs::metadata(&path).map_err(|e| format!("CSL style {}: {e}", path.display()))?;
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
            return Err(format!("CSL style {}: not a regular file under 2 MiB", path.display()));
        }
        let xml = std::fs::read_to_string(&path).map_err(|e| format!("CSL style {}: {e}", path.display()))?;
        return match IndependentStyle::from_xml(&xml) {
            Ok(s) => Ok(s),
            Err(e) => Err(format!(
                "CSL style {}: not an independent CSL style ({e}); a dependent style needs its parent file",
                path.display()
            )),
        };
    }
    let archived = hayagriva::archive::ArchivedStyle::by_name(spec)
        .ok_or_else(|| format!("unknown citation style `{spec}` (a built-in name such as ieee, apa, chicago-author-date, mla, or a path to a .csl file)"))?;
    match archived.get() {
        Style::Independent(s) => Ok(s),
        Style::Dependent(_) => Err(format!("citation style `{spec}` is a dependent style")),
    }
}

/// The Sources entries as a hayagriva library, through the same BibTeX Typst
/// reads. An entry hayagriva cannot read is left out and named in the second
/// value, so one bad entry does not take the bibliography with it.
pub fn library(entries: &[BibEntry]) -> (Library, Vec<String>) {
    let mut lib = Library::new();
    let mut problems = Vec::new();
    for e in entries.iter().filter(|e| e.is_valid()) {
        match hayagriva::io::from_biblatex_str(&e.to_bibtex()) {
            Ok(parsed) => {
                for entry in parsed.iter() {
                    if lib.get(entry.key()).is_none() {
                        lib.push(entry);
                    }
                }
            }
            Err(errs) => problems.push(format!("@{}: {}", e.key, errs.first().map(|x| format!("{x:?}")).unwrap_or_default())),
        }
    }
    (lib, problems)
}

/// One cite in reading order: the key and the `@key[locus]` supplement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cite {
    pub key: String,
    pub locus: Option<String>,
}

/// What [`Formatter::render`] returns: one rendered citation per input cite
/// (`None` for a key the library lacks) and the bibliography, in the style's
/// order.
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub citations: Vec<Option<ElemChildren>>,
    pub items: Vec<BibliographyItem>,
}

/// A loaded style + locales + library.
pub struct Formatter {
    style: IndependentStyle,
    locales: Vec<Locale>,
    locale: Option<LocaleCode>,
    library: Library,
}

impl std::fmt::Debug for Formatter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Formatter").field("entries", &self.library.len()).finish_non_exhaustive()
    }
}

impl Formatter {
    /// `language` is the project's working language (`english`, `ru`, …): it
    /// picks the locale of the style's terms (`p.`, `and`, `et al.`).
    pub fn new(style: IndependentStyle, entries: &[BibEntry], language: &str) -> (Formatter, Vec<String>) {
        let (library, problems) = library(entries);
        let iso = crate::ai::prompts::iso_from_long(language);
        let locale = (!iso.trim().is_empty()).then(|| LocaleCode(iso.to_string()));
        (Formatter { style, locales: hayagriva::archive::locales(), locale, library }, problems)
    }

    /// Render `cites` in order. With `all`, every library entry is in the
    /// bibliography (a full reference list), not only the cited ones.
    /// Whether the library holds `key` (an entry hayagriva parsed and whose
    /// key passed `is_valid_key`).
    pub fn knows(&self, key: &str) -> bool {
        self.library.get(key).is_some()
    }

    pub fn render(&self, cites: &[Cite], all: bool) -> Output {
        let mut driver: BibliographyDriver<'_, Entry> = BibliographyDriver::new();
        let mut slots: Vec<Option<usize>> = Vec::with_capacity(cites.len());
        let mut pushed = 0usize;
        for c in cites {
            let Some(entry) = self.library.get(&c.key) else {
                slots.push(None);
                continue;
            };
            let locator = c
                .locus
                .as_deref()
                .filter(|l| !l.trim().is_empty())
                // As Typst does: the style places the locator, the supplement
                // text is ours (a `Str` payload is reparsed: `p. 3` → `p.3`).
                .map(|l| {
                    SpecificLocator(
                        citationberg::taxonomy::Locator::Custom,
                        LocatorPayload::Transparent(TransparentLocator::new(l.to_string())),
                    )
                });
            driver.citation(CitationRequest::new(
                vec![CitationItem::with_locator(entry, locator)],
                &self.style,
                self.locale.clone(),
                &self.locales,
                None,
            ));
            slots.push(Some(pushed));
            pushed += 1;
        }
        if all && !self.library.is_empty() {
            let items = self.library.iter().map(|e| CitationItem::new(e, None, None, true, None)).collect();
            driver.citation(CitationRequest::new(items, &self.style, self.locale.clone(), &self.locales, None));
        }
        if pushed == 0 && !all {
            return Output { citations: vec![None; cites.len()], items: Vec::new() };
        }
        let rendered = driver.finish(BibliographyRequest::new(&self.style, self.locale.clone(), &self.locales));
        let citations = slots
            .into_iter()
            .map(|s| s.and_then(|i| rendered.citations.get(i)).map(|c| c.citation.clone()))
            .collect();
        Output { citations, items: rendered.bibliography.map(|b| b.items).unwrap_or_default() }
    }
}

/// What [`write`] produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Out {
    Html,
    Markdown,
    Plain,
}

/// Render hayagriva's element tree as escaped HTML, Markdown or plain text.
pub fn write(children: &ElemChildren, out: Out) -> String {
    write_with(children, out, None)
}

/// [`write`] for a citation whose `@key[supplement]` the style places.
pub fn write_with(children: &ElemChildren, out: Out, supplement: Option<&str>) -> String {
    let mut s = String::new();
    for c in &children.0 {
        write_child(c, out, supplement, &mut s);
    }
    s
}

/// A bibliography item: the first field (`[1]`, when the style aligns it),
/// a space, then the entry.
pub fn write_item(item: &BibliographyItem, out: Out) -> (Option<String>, String) {
    let first = item.first_field.as_ref().map(|f| {
        let mut s = String::new();
        write_child(f, out, None, &mut s);
        s
    });
    (first, write(&item.content, out))
}

/// A URL safe to make a live link: `http`, `https` or `doi` (audit 3.27 S6:
/// `javascript:` from a bibliography entry became a live link).
pub(crate) fn safe_link(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://") || u.starts_with("doi:")
}

/// A URL for a Markdown link target: the characters that would end it encoded.
fn md_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            _ => out.push(c),
        }
    }
    out
}

fn write_child(c: &ElemChild, out: Out, sup: Option<&str>, s: &mut String) {
    match c {
        ElemChild::Text(t) => write_text(&t.text, &t.formatting, out, s),
        ElemChild::Elem(e) => {
            for c in &e.children.0 {
                write_child(c, out, sup, s);
            }
        }
        ElemChild::Markup(m) => s.push_str(&escape(m, out)),
        // Audit 3.27 S6: only http(s) and doi links are live; a URL goes into
        // Markdown percent-encoded where it would end the link.
        ElemChild::Link { text, url } if !safe_link(url) => write_text(&text.text, &text.formatting, out, s),
        ElemChild::Link { text, url } => match out {
            Out::Html => {
                s.push_str(&format!("<a href=\"{}\">", escape(url, Out::Html)));
                write_text(&text.text, &text.formatting, out, s);
                s.push_str("</a>");
            }
            Out::Markdown => {
                let mut inner = String::new();
                write_text(&text.text, &text.formatting, out, &mut inner);
                let enc = md_url(url);
                if inner == escape(url, Out::Markdown) || text.text == *url {
                    s.push_str(&format!("<{enc}>"));
                } else {
                    s.push_str(&format!("[{inner}]({enc})"));
                }
            }
            Out::Plain => write_text(&text.text, &text.formatting, out, s),
        },
        ElemChild::Transparent { format, .. } => {
            if let Some(t) = sup {
                write_text(t, format, out, s);
            }
        }
    }
}

fn write_text(text: &str, f: &hayagriva::Formatting, out: Out, s: &mut String) {
    use citationberg::{FontStyle, FontVariant, FontWeight, VerticalAlign};
    let body = escape(text, out);
    if out == Out::Plain || body.is_empty() {
        s.push_str(&body);
        return;
    }
    let italic = f.font_style == FontStyle::Italic;
    let bold = f.font_weight == FontWeight::Bold;
    let small_caps = f.font_variant == FontVariant::SmallCaps;
    let (sup, sub) = (f.vertical_align == VerticalAlign::Sup, f.vertical_align == VerticalAlign::Sub);
    match out {
        Out::Html => {
            let mut open = String::new();
            let mut close = String::new();
            for (on, o, c) in [
                (italic, "<i>", "</i>"),
                (bold, "<b>", "</b>"),
                (small_caps, "<span style=\"font-variant: small-caps\">", "</span>"),
                (sup, "<sup>", "</sup>"),
                (sub, "<sub>", "</sub>"),
            ] {
                if on {
                    open.push_str(o);
                    close.insert_str(0, c);
                }
            }
            s.push_str(&open);
            s.push_str(&body);
            s.push_str(&close);
        }
        Out::Markdown => {
            // Delimiters hug the text: surrounding spaces stay outside.
            let lead = &body[..body.len() - body.trim_start().len()];
            let trail = &body[body.trim_end().len()..];
            let core = body.trim();
            let mark = match (italic, bold) {
                (true, true) => "***",
                (false, true) => "**",
                (true, false) => "*",
                _ => "",
            };
            s.push_str(lead);
            if core.is_empty() || mark.is_empty() {
                s.push_str(core);
            } else {
                s.push_str(&format!("{mark}{core}{mark}"));
            }
            s.push_str(trail);
        }
        Out::Plain => unreachable!(),
    }
}

fn escape(s: &str, out: Out) -> String {
    match out {
        Out::Plain => s.to_string(),
        Out::Html => s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;"),
        Out::Markdown => {
            let mut o = String::with_capacity(s.len());
            let mut chars = s.chars().peekable();
            while let Some(c) = chars.next() {
                // Brackets stay as they are: `[1]` without a reference
                // definition is not a link, and readers see it raw — except a
                // `](` that would make one (audit 3.27 S6: a title carried
                // `[x](javascript:…)`).
                let link_close = c == ']' && chars.peek() == Some(&'(');
                if matches!(c, '\\' | '*' | '_' | '`' | '<') || link_close {
                    o.push('\\');
                }
                o.push(c);
            }
            o
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_live_only_for_safe_schemes_and_a_style_stays_in_the_project() {
        assert!(safe_link("https://x.org/a") && safe_link("doi:10.1/x"));
        assert!(!safe_link("javascript:alert(1)") && !safe_link("file:///etc/passwd"));
        assert_eq!(md_url("https://x.org/a (b)"), "https://x.org/a%20%28b%29");
        assert_eq!(escape("see [x](javascript:y)", Out::Markdown), "see [x\\](javascript:y)");
        let dir = tempfile::tempdir().unwrap();
        assert!(load_style("/etc/passwd.csl", dir.path()).unwrap_err().contains("inside the project"));
        assert!(load_style("../outside.csl", dir.path()).unwrap_err().contains("inside the project"));
    }

    fn entries() -> Vec<BibEntry> {
        vec![
            BibEntry {
                key: "quill1848".into(),
                entry_type: "book".into(),
                author: "Quill, Mara".into(),
                title: "Tides & Towers".into(),
                year: "1848".into(),
                publisher: Some("Harbour Press".into()),
                ..Default::default()
            },
            BibEntry {
                key: "ash2012".into(),
                entry_type: "article".into(),
                author: "Ash, Ada and Birch, Ben".into(),
                title: "On Salt".into(),
                year: "2012".into(),
                journal: Some("Marsh Review".into()),
                ..Default::default()
            },
        ]
    }

    fn fmt(style: &str) -> Formatter {
        Formatter::new(load_style(style, Path::new(".")).unwrap(), &entries(), "english").0
    }

    fn cite(k: &str, l: Option<&str>) -> Cite {
        Cite { key: k.into(), locus: l.map(str::to_string) }
    }

    #[test]
    fn styles_load_by_name_and_unknown_ones_are_named() {
        assert!(load_style("ieee", Path::new(".")).is_ok());
        assert!(load_style("chicago-author-date", Path::new(".")).is_ok());
        let e = load_style("no-such-style", Path::new(".")).unwrap_err();
        assert!(e.contains("no-such-style"), "{e}");
        let e = load_style("missing.csl", Path::new("/nonexistent")).unwrap_err();
        assert!(e.contains("missing.csl"), "{e}");
    }

    #[test]
    fn author_date_citations_carry_the_locus_and_numeric_numbers_by_bibliography() {
        let f = fmt("chicago-author-date");
        let out = f.render(&[cite("quill1848", Some("p. 12")), cite("nobody", None), cite("ash2012", None)], false);
        let first = write_with(out.citations[0].as_ref().unwrap(), Out::Plain, Some("p. 12"));
        assert!(first.contains("Quill") && first.contains("1848") && first.contains("12"), "{first}");
        assert!(out.citations[1].is_none(), "an unknown key renders nothing");
        assert_eq!(out.items.len(), 2, "cited works only");

        let f = fmt("ieee");
        let out = f.render(&[cite("quill1848", None), cite("ash2012", None)], false);
        assert_eq!(write(out.citations[0].as_ref().unwrap(), Out::Plain), "[1]");
        assert_eq!(write(out.citations[1].as_ref().unwrap(), Out::Plain), "[2]");
        let (first, body) = write_item(&out.items[0], Out::Html);
        assert_eq!(first.as_deref(), Some("[1]"));
        assert!(body.contains("Tides &amp; Towers"), "HTML is escaped: {body}");
    }

    #[test]
    fn a_full_reference_list_includes_uncited_works() {
        let f = fmt("apa");
        let out = f.render(&[], true);
        assert_eq!(out.items.len(), 2);
        let md: Vec<String> = out.items.iter().map(|i| write_item(i, Out::Markdown).1).collect();
        assert!(md.iter().any(|m| m.contains("Ash")), "{md:?}");
        assert!(md.iter().any(|m| m.contains('*')), "italic titles become Markdown emphasis: {md:?}");
        assert!(f.render(&[], false).items.is_empty());
    }

    #[test]
    fn escaping_per_format() {
        assert_eq!(escape("a <b> & \"c\"", Out::Html), "a &lt;b&gt; &amp; &quot;c&quot;");
        assert_eq!(escape("a_b*c[d]", Out::Markdown), "a\\_b\\*c[d]");
        assert_eq!(escape("a_b", Out::Plain), "a_b");
    }
}
