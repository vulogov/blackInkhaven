//! READ-B — page- and section-aware chunking of a paper's text.
//!
//! The input is one string per PDF page (`pdf_extract::extract_text_by_pages`).
//! The output is chunks that remember the pages they span and the section they
//! sit in, with the **reference list dropped** (noise to the retriever and the
//! judge). Page numbers are the **printed** ones when the PDF carries running
//! page numbers that agree with the page order (a journal article that starts
//! at p. 436), else the PDF's own page order (1, 2, …).
//!
//! Pure — no I/O; `fulltext` reads the file and embeds the chunks.

use std::sync::LazyLock;

/// One chunk of a paper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PageChunk {
    pub text: String,
    pub page_start: u32,
    pub page_end: u32,
    /// `3.2`, `Methods`, … — empty before the first heading.
    pub section: String,
}

/// What a heading line tells the chunker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Heading {
    /// The section label: the number when numbered (`3.2`), else the title.
    pub label: String,
    /// The reference list starts here.
    pub references: bool,
    /// An appendix starts here (prose resumes after the references).
    pub appendix: bool,
}

/// The unnumbered headings papers use, compared case-insensitively.
const NAMED: &[&str] = &[
    "abstract",
    "introduction",
    "background",
    "related work",
    "literature review",
    "method",
    "methods",
    "materials and methods",
    "methodology",
    "experiments",
    "experimental setup",
    "results",
    "results and discussion",
    "discussion",
    "conclusion",
    "conclusions",
    "summary",
    "acknowledgements",
    "acknowledgments",
    "funding",
    "references",
    "bibliography",
    "works cited",
    "literature cited",
    "appendix",
    "supplementary material",
    "supplementary information",
];

const REFERENCE_TITLES: &[&str] = &["references", "bibliography", "works cited", "literature cited"];

static NUMBERED: LazyLock<regex::Regex> = LazyLock::new(|| {
    // `3`, `3.`, `3.2`, `3.2.1` — at most 2 digits per part, a capitalised
    // title of at most ~10 words, no sentence-final period.
    regex::Regex::new(r"^(\d{1,2}(?:\.\d{1,2}){0,3})\.?\s+(\p{Lu}[^.!?]{0,80})$").unwrap()
});
static APPENDIX: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^appendix(\s+[A-Z0-9]{1,3})?\b").unwrap());

/// Recognise a heading line, or `None` for prose.
pub(super) fn detect_heading(line: &str) -> Option<Heading> {
    let t = line.trim();
    if t.is_empty() || t.chars().count() > 90 {
        return None;
    }
    // Strip a leading Roman numeral (`IV. RESULTS`) or a number for the named test.
    let bare = t.trim_end_matches(':').trim();
    let lower = bare.to_lowercase();
    let unnumbered = strip_roman(&lower);
    let named_title = NAMED.iter().find(|n| unnumbered == **n).copied();
    if let Some(c) = NUMBERED.captures(bare) {
        let num = c.get(1).unwrap().as_str().to_string();
        let title = c.get(2).unwrap().as_str().trim();
        let words = title.split_whitespace().count();
        let first: u32 = num.split('.').next().and_then(|p| p.parse().ok()).unwrap_or(99);
        // `12 Monkeys` is not a heading in a methods section, but `12 Discussion`
        // is: accept low numbers, short titles, and never a sentence.
        if first <= 20 && (1..=10).contains(&words) && !title.ends_with(',') {
            let tl = title.to_lowercase();
            return Some(Heading {
                label: num,
                references: REFERENCE_TITLES.contains(&tl.as_str()),
                appendix: tl.starts_with("appendix"),
            });
        }
    }
    if APPENDIX.is_match(bare) && bare.split_whitespace().count() <= 8 {
        return Some(Heading { label: title_case(bare), references: false, appendix: true });
    }
    named_title.map(|n| Heading {
        label: title_case(n),
        references: REFERENCE_TITLES.contains(&n),
        appendix: n.starts_with("appendix") || n.starts_with("supplementary"),
    })
}

fn strip_roman(lower: &str) -> &str {
    static ROMAN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(?:[ivx]{1,4}|[a-h])\.\s+").unwrap());
    match ROMAN.find(lower) {
        Some(m) => &lower[m.end()..],
        None => lower,
    }
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// The offset from PDF page order to printed page numbers: `printed = index +
/// 1 + offset`. Votes come from a bare number on one of the first or last
/// three lines of each page; the winning offset must be backed by at least
/// half the pages (and two of them). `0` when the PDF has no consistent
/// running numbers.
pub(super) fn printed_page_offset(pages: &[String]) -> i64 {
    use std::collections::HashMap;
    if pages.len() < 2 {
        return 0;
    }
    let mut votes: HashMap<i64, usize> = HashMap::new();
    for (i, page) in pages.iter().enumerate() {
        let lines: Vec<&str> = page.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let n = lines.len();
        let mut seen = std::collections::HashSet::new();
        for (j, l) in lines.iter().enumerate() {
            if j >= 3 && j + 3 < n {
                continue;
            }
            if let Ok(v) = l.parse::<i64>() {
                if (1..=100_000).contains(&v) {
                    let off = v - (i as i64 + 1);
                    if seen.insert(off) {
                        *votes.entry(off).or_default() += 1;
                    }
                }
            }
        }
    }
    let need = (pages.len() / 2).max(2);
    votes
        .into_iter()
        .filter(|(_, c)| *c >= need)
        .max_by_key(|(off, c)| (*c, -off.abs()))
        .map(|(off, _)| off)
        .unwrap_or(0)
}

/// Split pages into chunks of at most `max_chars`, flushing at every section
/// change, recording pages, and dropping the reference list (from a
/// References heading until an appendix heading or the end). Returns the
/// chunks and how many lines the reference list held (for the report).
pub(super) fn chunk_pages(pages: &[String], max_chars: usize) -> (Vec<PageChunk>, usize) {
    let max = max_chars.max(200);
    let offset = printed_page_offset(pages);
    let mut out: Vec<PageChunk> = Vec::new();
    let mut cur = String::new();
    let mut cur_start: Option<u32> = None;
    let mut cur_end = 0u32;
    let mut section = String::new();
    let mut in_refs = false;
    let mut dropped = 0usize;

    let flush = |out: &mut Vec<PageChunk>, cur: &mut String, start: &mut Option<u32>, end: u32, section: &str| {
        let text = cur.trim().to_string();
        if let (false, Some(s)) = (text.is_empty(), *start) {
            out.push(PageChunk { text, page_start: s, page_end: end, section: section.to_string() });
        }
        cur.clear();
        *start = None;
    };

    for (i, page) in pages.iter().enumerate() {
        let printed = (i as i64 + 1 + offset).max(1) as u32;
        let page = page.replace("\r\n", "\n").replace('\r', "\n");
        for para in split_paragraphs(&page) {
            // A paragraph's first line may be a heading glued to its prose.
            let first = para.lines().next().unwrap_or("");
            let mut body = para.as_str();
            let mut opens_refs = false;
            if let Some(h) = detect_heading(first) {
                opens_refs = h.references;
                flush(&mut out, &mut cur, &mut cur_start, cur_end, &section);
                if h.references {
                    in_refs = true;
                } else if h.appendix {
                    // Only an appendix ends the list: numbered entries
                    // (`12. Smith J`) look like headings and must not.
                    in_refs = false;
                }
                section = h.label;
                body = para[first.len()..].trim_start();
            }
            if in_refs {
                // Every line of the list, not the References heading itself.
                dropped += para.lines().filter(|l| !l.trim().is_empty()).count() - usize::from(opens_refs);
                continue;
            }
            if is_page_furniture(body) {
                continue;
            }
            if body.trim().is_empty() {
                continue;
            }
            let body = body.trim();
            for piece in split_long(body, max) {
                if !cur.is_empty() && cur.chars().count() + 2 + piece.chars().count() > max {
                    flush(&mut out, &mut cur, &mut cur_start, cur_end, &section);
                }
                if cur_start.is_none() {
                    cur_start = Some(printed);
                }
                if !cur.is_empty() {
                    cur.push_str("\n\n");
                }
                cur.push_str(&piece);
                cur_end = printed;
            }
        }
    }
    flush(&mut out, &mut cur, &mut cur_start, cur_end, &section);
    (out, dropped)
}

/// Blank-line-separated paragraphs; a page with no blank lines is split at
/// lines that look like headings, so a heading is still seen first.
fn split_paragraphs(page: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for line in page.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(cur.join("\n"));
                cur.clear();
            }
            continue;
        }
        if !cur.is_empty() && detect_heading(line).is_some() {
            out.push(cur.join("\n"));
            cur.clear();
        }
        cur.push(line);
    }
    if !cur.is_empty() {
        out.push(cur.join("\n"));
    }
    out
}

/// A bare page number or a lone short line of digits/roman numerals.
fn is_page_furniture(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.len() <= 6 && t.chars().all(|c| c.is_ascii_digit() || matches!(c, 'i' | 'v' | 'x'))
}

fn split_long(s: &str, max: usize) -> Vec<String> {
    if s.chars().count() <= max {
        return vec![s.to_string()];
    }
    let chars: Vec<char> = s.chars().collect();
    chars.chunks(max).map(|c| c.iter().collect()).collect()
}

/// The locus of a set of page spans: `p. 12`, `pp. 12–13`, or a compressed
/// list `pp. 3–4, 12`. `None` when there are no pages.
pub(super) fn page_locus(spans: &[(u32, u32)]) -> Option<String> {
    let mut pages: Vec<u32> = spans.iter().flat_map(|(a, b)| *a.min(b)..=*a.max(b)).collect();
    pages.sort_unstable();
    pages.dedup();
    let (&first, &last) = (pages.first()?, pages.last()?);
    if first == last {
        return Some(format!("p. {first}"));
    }
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for p in pages {
        match runs.last_mut() {
            Some((_, end)) if *end + 1 == p => *end = p,
            _ => runs.push((p, p)),
        }
    }
    let body: Vec<String> = runs
        .iter()
        .map(|(a, b)| if a == b { a.to_string() } else { format!("{a}–{b}") })
        .collect();
    Some(format!("pp. {}", body.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_are_recognised_and_prose_is_not() {
        let h = detect_heading("3.2 Training Data").unwrap();
        assert_eq!(h.label, "3.2");
        assert!(!h.references);
        assert_eq!(detect_heading("1. Introduction").unwrap().label, "1");
        assert_eq!(detect_heading("INTRODUCTION").unwrap().label, "Introduction");
        assert_eq!(detect_heading("IV. Results").unwrap().label, "Results");
        assert!(detect_heading("References").unwrap().references);
        assert!(detect_heading("7 References").unwrap().references);
        assert!(detect_heading("Appendix A").unwrap().appendix);
        // Prose, numbers in prose, sentences, captions are not headings.
        assert!(detect_heading("The results were clear.").is_none());
        assert!(detect_heading("3 of the 12 samples failed").is_none());
        assert!(detect_heading("2017 Annual Report").is_none());
        assert!(detect_heading("In 1847 the harbour froze.").is_none());
        assert!(detect_heading("").is_none());
    }

    #[test]
    fn printed_page_numbers_are_recovered_when_consistent() {
        let pages: Vec<String> = (0..4).map(|i| format!("Body text of page.\nMore text.\n{}", 436 + i)).collect();
        assert_eq!(printed_page_offset(&pages), 435);
        // No running numbers → PDF order.
        let plain: Vec<String> = (0..4).map(|_| "Body only.".to_string()).collect();
        assert_eq!(printed_page_offset(&plain), 0);
        // A stray number on one page is not enough.
        let mut stray = plain.clone();
        stray[1] = "Body.\n99".into();
        assert_eq!(printed_page_offset(&stray), 0);
    }

    #[test]
    fn a_two_page_paper_keeps_pages_and_sections_and_drops_references() {
        let pages = vec![
            "Title of the Paper\n\nAbstract\nWe study harbours.\n\n1 Introduction\nThe harbour froze in 1847 for six weeks.".to_string(),
            "2 Results\nForty ships wintered there.\n\nReferences\n[1] A. Smith. Harbours. 2001.\n[2] B. Jones. Ice. 1999.".to_string(),
        ];
        let (chunks, dropped) = chunk_pages(&pages, 2000);
        assert_eq!(dropped, 2, "two reference lines");
        let all: String = chunks.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join(" | ");
        assert!(!all.contains("Smith"), "references dropped: {all}");
        let intro = chunks.iter().find(|c| c.text.contains("froze")).unwrap();
        assert_eq!((intro.page_start, intro.page_end, intro.section.as_str()), (1, 1, "1"));
        let res = chunks.iter().find(|c| c.text.contains("Forty ships")).unwrap();
        assert_eq!((res.page_start, res.page_end, res.section.as_str()), (2, 2, "2"));
        let abs = chunks.iter().find(|c| c.text.contains("We study")).unwrap();
        assert_eq!(abs.section, "Abstract");
        // The heading line itself is not part of the chunk text.
        assert!(!intro.text.contains("Introduction"));
    }

    #[test]
    fn a_chunk_spanning_a_page_break_records_both_pages() {
        let pages = vec!["1 Methods\nFirst half of the method.".to_string(), "Second half of the method.".to_string()];
        let (chunks, _) = chunk_pages(&pages, 2000);
        assert_eq!(chunks.len(), 1);
        assert_eq!((chunks[0].page_start, chunks[0].page_end), (1, 2));
    }

    #[test]
    fn numbered_reference_entries_do_not_end_the_list() {
        let pages = vec!["References\n\n1. Smith J\n\n2. Jones K\n\n3 Harbour Ice Records".to_string()];
        let (chunks, dropped) = chunk_pages(&pages, 2000);
        assert!(chunks.is_empty(), "{chunks:?}");
        assert!(dropped >= 1);
    }

    #[test]
    fn an_appendix_after_the_references_is_kept() {
        let pages = vec!["References\n[1] X. 2001.\n\nAppendix A\nExtra harbour tables.".to_string()];
        let (chunks, dropped) = chunk_pages(&pages, 2000);
        assert_eq!(dropped, 1);
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].text.contains("Extra harbour tables"));
        assert!(chunks[0].section.starts_with("Appendix"));
    }

    #[test]
    fn page_loci_are_compressed() {
        assert_eq!(page_locus(&[(12, 12)]).as_deref(), Some("p. 12"));
        assert_eq!(page_locus(&[(12, 13)]).as_deref(), Some("pp. 12–13"));
        assert_eq!(page_locus(&[(12, 12), (13, 13)]).as_deref(), Some("pp. 12–13"));
        assert_eq!(page_locus(&[(3, 4), (12, 12)]).as_deref(), Some("pp. 3–4, 12"));
        assert_eq!(page_locus(&[]), None);
    }
}
