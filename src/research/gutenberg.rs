//! RESRCH-GUTENBERG (PG-P1) — Project Gutenberg as a research source. Search the
//! **Gutendex** catalogue (keyless JSON API over the ~75k public-domain PG books,
//! metadata search) for the best match, then fetch + strip its plain text. The
//! text flows through the existing `/import` ingestion path (chunk → embed as a
//! `research_source`), so the corpus RAG surfaces the relevant **snippets**.
//!
//! `reqwest` (already present); plain text, so no HTML parser — just strip the PG
//! header/footer boilerplate.

use anyhow::{Result, anyhow};
use serde_json::Value as Json;

use crate::config::GutenbergConfig;

/// One catalogue hit with a plain-text download.
#[derive(Debug, Clone)]
pub(super) struct GutenbergBook {
    pub id: i64,
    pub title: String,
    pub authors: Vec<String>,
    pub subjects: Vec<String>,
    pub text_url: String,
}

impl GutenbergBook {
    /// PG-P3 — a SOURCES-1 `BibEntry` for the book (auto-cite). Gutendex carries
    /// no publication year, so `year` is left empty; the PG id is the note.
    pub(super) fn to_bibentry(&self) -> crate::sources::BibEntry {
        let surname: String = self
            .authors
            .first()
            .map(|a| a.split(',').next().unwrap_or(a).trim().to_ascii_lowercase())
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let key = if surname.is_empty() { format!("pg{}", self.id) } else { format!("{surname}pg{}", self.id) };
        crate::sources::BibEntry {
            key,
            entry_type: "book".to_string(),
            author: self.authors.join(" and "),
            title: self.title.clone(),
            url: Some(format!("https://www.gutenberg.org/ebooks/{}", self.id)),
            note: Some(format!("Project Gutenberg #{}", self.id)),
            ..Default::default()
        }
    }
}

pub(super) fn available(cfg: &GutenbergConfig) -> bool {
    cfg.enabled
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("inkhaven-research/1.0 (https://crates.io/crates/inkhaven)")
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| anyhow!("http client: {e}"))
}

/// Search Gutendex (or, when `query` is a bare PG id, fetch that book directly),
/// download + strip the chosen book's text, and return it with a few
/// **alternative** matches (PG-P4 picker). Owned args → spawnable.
///
/// The returned text is the **whole** stripped book (bounded only by the 64 MiB
/// read cap): `cfg.max_chars` is applied by the caller via [`cap_chars`] *after*
/// `--chapter N` selection, so late chapters of a long book stay reachable.
pub(super) async fn fetch(
    cfg: GutenbergConfig,
    query: String,
    language: String,
) -> Result<(GutenbergBook, String, Vec<GutenbergBook>)> {
    let base = cfg.endpoint.trim_end_matches('/').to_string();
    let client = client()?;

    // A bare number is a Project Gutenberg id → fetch that exact book.
    let (chosen, alternatives) = if let Ok(id) = query.trim().parse::<i64>() {
        let json: Json = client
            .get(format!("{base}/books/{id}"))
            .send()
            .await
            .map_err(|e| anyhow!("gutenberg lookup: {e}"))?
            .json()
            .await
            .map_err(|e| anyhow!("gutenberg decode: {e}"))?;
        let book = parse_book(&json)
            .ok_or_else(|| anyhow!("Project Gutenberg #{id} has no plain-text edition"))?;
        (book, Vec::new())
    } else {
        let mut books = search_books(&client, &base, &query, &language).await?;
        if books.is_empty() {
            return Err(anyhow!("no Project Gutenberg book for `{query}`"));
        }
        let chosen = books.remove(0);
        books.truncate(4);
        (chosen, books)
    };

    // 3.26 (audit S15) — `text_url` comes from the Gutendex JSON: fetch it
    // with the public-only resolver and the guarded redirect policy.
    let text_client = reqwest::Client::builder()
        .user_agent("inkhaven-research/1.0 (https://crates.io/crates/inkhaven)")
        .timeout(std::time::Duration::from_secs(60))
        .redirect(super::netguard::redirect_policy(5))
        .dns_resolver(super::netguard::public_resolver())
        .build()
        .map_err(|e| anyhow!("http client: {e}"))?;
    super::netguard::check_url_syntax(
        &reqwest::Url::parse(&chosen.text_url).map_err(|e| anyhow!("gutenberg text URL: {e}"))?,
    )
    .map_err(|e| anyhow!("gutenberg text URL refused: {e}"))?;
    let resp = text_client
        .get(&chosen.text_url)
        .send()
        .await
        .map_err(|e| anyhow!("gutenberg text: {e}"))?;
    // A 403/404 page must not be ingested as the book: check the status, and
    // refuse a body that is really HTML (an error page served with a 200).
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!(
            "text download for `{}` (PG#{}): HTTP {status}",
            chosen.title,
            chosen.id
        ));
    }
    // Truncating cap (64 MiB, far above any real PG book) so a pathological
    // response can't OOM the buffer; the caller char-caps after chapter selection.
    let raw = crate::research::web::read_body_truncated(resp, 64 * 1024 * 1024)
        .await
        .map_err(|e| anyhow!("gutenberg text decode: {e}"))?;
    if crate::research::web::looks_like_html(&raw) {
        return Err(anyhow!(
            "PG#{} returned an HTML page instead of plain text (try another match)",
            chosen.id
        ));
    }
    let stripped = strip_pg_boilerplate(&raw);
    if stripped.trim().is_empty() {
        return Err(anyhow!("PG#{} has no text body", chosen.id));
    }
    Ok((chosen, stripped, alternatives))
}

/// Cap a (chapter or whole-book) text at `max_chars` chars (floor 1000) — the
/// `research.gutenberg.max_chars` budget, applied after `--chapter` selection.
pub(super) fn cap_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars.max(1000)).collect()
}

/// Query Gutendex `/books?search=` → the results carrying a plain-text download.
async fn search_books(
    client: &reqwest::Client,
    base: &str,
    query: &str,
    language: &str,
) -> Result<Vec<GutenbergBook>> {
    let mut q: Vec<(&str, String)> = vec![("search", query.to_string())];
    if !language.is_empty() {
        q.push(("languages", language.to_string()));
    }
    let json: Json = client
        .get(format!("{base}/books"))
        .query(&q)
        .send()
        .await
        .map_err(|e| anyhow!("gutenberg search: {e}"))?
        .json()
        .await
        .map_err(|e| anyhow!("gutenberg decode: {e}"))?;
    Ok(json
        .get("results")
        .and_then(|r| r.as_array())
        .map(|a| a.iter().filter_map(parse_book).collect())
        .unwrap_or_default())
}

/// One Gutendex book object (with a plain-text download) → a `GutenbergBook`.
fn parse_book(r: &Json) -> Option<GutenbergBook> {
    Some(GutenbergBook {
        id: r.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
        title: r.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled").to_string(),
        authors: r
            .get("authors")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.get("name")?.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
        subjects: r
            .get("subjects")
            .and_then(|s| s.as_array())
            .map(|s| s.iter().filter_map(|x| x.as_str().map(str::to_string)).take(4).collect())
            .unwrap_or_default(),
        text_url: text_url_of(r)?,
    })
}

/// PG-P4 — split a book's stripped text into chapters on heading lines
/// (`CHAPTER …`, `PART …`, `BOOK …`, or a standalone roman/arabic numeral). A
/// best-effort heuristic; returns the whole text as a single chapter when no
/// heading is found. Chapters are 1-indexed by the caller.
pub(super) fn split_chapters(text: &str) -> Vec<String> {
    let mut starts: Vec<usize> = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if is_chapter_heading(line.trim()) {
            starts.push(offset);
        }
        offset += line.len();
    }
    if starts.is_empty() {
        return vec![text.to_string()];
    }
    // Preamble before the first heading (title page etc.) is dropped.
    let mut chapters = Vec::new();
    for (i, &s) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(text.len());
        let seg = text[s..end].trim();
        if !seg.is_empty() {
            chapters.push(seg.to_string());
        }
    }
    chapters
}

/// Whether a trimmed line looks like a chapter heading.
fn is_chapter_heading(line: &str) -> bool {
    // Count chars, not bytes — a Cyrillic heading is ~2 bytes/char and would be
    // rejected far too early under a byte cap.
    if line.is_empty() || line.chars().count() > 60 {
        return false;
    }
    // Unicode uppercase so accented / Cyrillic headings fold correctly.
    let upper = line.to_uppercase();
    // Heading words across the supported project languages (en/ru/fr/de/es).
    const HEADS: &[&str] = &[
        "CHAPTER ", "PART ", "BOOK ", // en
        "ГЛАВА ", "ЧАСТЬ ", "КНИГА ", // ru
        "CHAPITRE ", "PARTIE ", "LIVRE ", // fr
        "KAPITEL ", "TEIL ", "BUCH ", // de
        "CAPÍTULO ", "CAPITULO ", "PARTE ", "LIBRO ", // es
    ];
    if HEADS.iter().any(|h| upper.starts_with(h)) {
        return true;
    }
    // A numbered heading: a well-formed uppercase roman numeral (`I`, `IV`,
    // `XII`) or an arabic number as the WHOLE first token (optionally followed
    // by `.` / `:`), then at most two title-cased / uppercase words. Prose that
    // happens to start with a numeral-shaped word (`I did.`, `Mix well.`) is
    // rejected: a lowercase or sentence-punctuated remainder is not a title.
    let mut words = line.split_whitespace();
    let head = words.next().unwrap_or("");
    let rest: Vec<&str> = words.collect();
    if rest.len() > 2 {
        return false;
    }
    let numeral = head.strip_suffix(['.', ':']).unwrap_or(head);
    let is_numeral = is_roman_numeral(numeral)
        || (!numeral.is_empty() && numeral.len() <= 4 && numeral.chars().all(|c| c.is_ascii_digit()));
    if !is_numeral {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    if line.ends_with(['.', ',', ';', '!', '?']) {
        return false;
    }
    rest.iter().all(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        w.chars().next().is_some_and(char::is_uppercase)
    })
}

/// Whether `s` is a well-formed uppercase roman numeral (1–3999): it must parse
/// and re-render to itself, which rejects letter soup such as `DID` or `MIX WELL`'s
/// neighbours while keeping `MIX` (1009) and every real chapter number.
fn is_roman_numeral(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let value = |c: char| match c {
        'I' => Some(1),
        'V' => Some(5),
        'X' => Some(10),
        'L' => Some(50),
        'C' => Some(100),
        'D' => Some(500),
        'M' => Some(1000),
        _ => None,
    };
    let mut total: i64 = 0;
    let mut prev = 0i64;
    for c in s.chars().rev() {
        let Some(v) = value(c) else { return false };
        if v < prev {
            total -= v;
        } else {
            total += v;
            prev = v;
        }
    }
    if !(1..=3999).contains(&total) {
        return false;
    }
    // Canonical rendering.
    const TABLE: &[(i64, &str)] = &[
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"),
        (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut n = total;
    let mut canon = String::new();
    for &(v, sym) in TABLE {
        while n >= v {
            canon.push_str(sym);
            n -= v;
        }
    }
    canon == s
}

/// The `text/plain` download URL from a Gutendex `formats` map (skips `.zip`),
/// preferring `charset=utf-8`, then bare `text/plain`, then `us-ascii`, then
/// any other charset. An 8-bit edition is decoded by its declared charset
/// (`web::decode_text_body`), so it is readable either way — the UTF-8 file is
/// simply the canonical one when several exist.
fn text_url_of(book: &Json) -> Option<String> {
    let formats = book.get("formats")?.as_object()?;
    formats
        .iter()
        .filter(|(k, _)| k.starts_with("text/plain"))
        .filter_map(|(k, v)| v.as_str().filter(|u| !u.ends_with(".zip")).map(|u| (text_format_rank(k), u)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, u)| u.to_string())
}

/// Preference order for a `text/plain…` MIME key (lower is better).
fn text_format_rank(mime: &str) -> u8 {
    let m: String = mime.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if m.contains("charset=utf-8") {
        0
    } else if m == "text/plain" {
        1
    } else if m.contains("charset=us-ascii") {
        2
    } else {
        3
    }
}

/// Strip the PG header/footer boilerplate around the book body (leaving the text
/// itself). Tolerates both `THE`/`THIS` variants; returns the whole text if the
/// markers are absent.
pub(super) fn strip_pg_boilerplate(text: &str) -> String {
    let start = text
        .find("*** START OF THE PROJECT GUTENBERG")
        .or_else(|| text.find("*** START OF THIS PROJECT GUTENBERG"))
        .and_then(|i| text[i..].find('\n').map(|j| i + j + 1))
        .unwrap_or(0);
    let end = text[start..]
        .find("*** END OF THE PROJECT GUTENBERG")
        .or_else(|| text[start..].find("*** END OF THIS PROJECT GUTENBERG"))
        .map(|e| start + e)
        .unwrap_or(text.len());
    text[start..end].trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_multilingual_chapter_headings() {
        assert!(is_chapter_heading("CHAPTER I"));
        assert!(is_chapter_heading("ГЛАВА ПЕРВАЯ")); // ru
        assert!(is_chapter_heading("глава 3")); // ru, lowercase
        assert!(is_chapter_heading("CHAPITRE II")); // fr
        assert!(is_chapter_heading("Kapitel 4")); // de
        assert!(is_chapter_heading("Capítulo V")); // es, accented
        // A long Cyrillic heading (>60 bytes but ≤60 chars) is not rejected early.
        assert!(is_chapter_heading("ЧАСТЬ первая длинное название раздела"));
        assert!(!is_chapter_heading("just some ordinary prose line here"));
    }

    #[test]
    fn numeral_headings_reject_prose() {
        // Headings.
        assert!(is_chapter_heading("XII"));
        assert!(is_chapter_heading("IV."));
        assert!(is_chapter_heading("IV. The Storm"));
        assert!(is_chapter_heading("CHAPTER IV. The Storm"));
        assert!(is_chapter_heading("III: THE RETURN"));
        assert!(is_chapter_heading("12"));
        assert!(is_chapter_heading("3. Night"));
        // Prose that merely starts with numeral letters.
        assert!(!is_chapter_heading("I did."));
        assert!(!is_chapter_heading("I did"));
        assert!(!is_chapter_heading("Mix well."));
        assert!(!is_chapter_heading("MIX WELL."));
        assert!(!is_chapter_heading("I, too."));
        assert!(!is_chapter_heading("IV. the storm")); // lowercase remainder
        assert!(!is_chapter_heading("IIII")); // malformed numeral
        assert!(!is_chapter_heading("DID")); // letter soup, not a numeral
        assert!(!is_chapter_heading("12345")); // too long for a chapter number
        assert!(!is_chapter_heading("I See The Storm Coming")); // > 3 words
    }

    #[test]
    fn roman_numeral_validation() {
        for ok in ["I", "IV", "IX", "XII", "XL", "XC", "CD", "CM", "MCMXCIX", "MMMCMXCIX", "MIX"] {
            assert!(is_roman_numeral(ok), "{ok}");
        }
        for bad in ["", "IIII", "VV", "IC", "XM", "iv", "DID", "MIXED", "MMMM"] {
            assert!(!is_roman_numeral(bad), "{bad}");
        }
    }

    #[test]
    fn prefers_utf8_plain_text_format() {
        let j = serde_json::json!({"id": 7, "title": "t", "formats": {
            "text/plain; charset=us-ascii": "https://x/7.txt",
            "text/plain; charset=iso-8859-1": "https://x/7.txt.latin1",
            "text/plain": "https://x/7.txt.plain",
            "text/plain; charset=utf-8": "https://x/7.txt.utf-8"
        }});
        assert_eq!(text_url_of(&j).as_deref(), Some("https://x/7.txt.utf-8"));
        // Without utf-8: bare text/plain beats us-ascii beats others.
        let j2 = serde_json::json!({"formats": {
            "text/plain; charset=us-ascii": "https://x/a",
            "text/plain": "https://x/plain",
            "text/plain; charset=iso-8859-1": "https://x/l1"
        }});
        assert_eq!(text_url_of(&j2).as_deref(), Some("https://x/plain"));
        let j3 = serde_json::json!({"formats": {
            "text/plain; charset=iso-8859-1": "https://x/l1",
            "text/plain; charset=us-ascii": "https://x/a"
        }});
        assert_eq!(text_url_of(&j3).as_deref(), Some("https://x/a"));
        // A utf-8 entry that is a zip is skipped in favour of the next best.
        let j4 = serde_json::json!({"formats": {
            "text/plain; charset=utf-8": "https://x/7.zip",
            "text/plain; charset=us-ascii": "https://x/a"
        }});
        assert_eq!(text_url_of(&j4).as_deref(), Some("https://x/a"));
    }

    #[test]
    fn cap_chars_floors_at_1000() {
        let long = "y".repeat(5000);
        assert_eq!(cap_chars(&long, 10).chars().count(), 1000);
        assert_eq!(cap_chars(&long, 2000).chars().count(), 2000);
        assert_eq!(cap_chars("short", 2000), "short");
    }

    #[test]
    fn strips_pg_boilerplate() {
        let doc = "The Project Gutenberg eBook of X\nlicense blah\n\
                   *** START OF THE PROJECT GUTENBERG EBOOK X ***\n\
                   Chapter I. It was a bright cold day.\n\
                   *** END OF THE PROJECT GUTENBERG EBOOK X ***\n\
                   footer blah";
        let body = strip_pg_boilerplate(doc);
        assert_eq!(body, "Chapter I. It was a bright cold day.");
        // No markers → unchanged (trimmed).
        assert_eq!(strip_pg_boilerplate("  plain body  "), "plain body");
    }

    #[test]
    fn parses_gutendex_result() {
        let j = serde_json::json!({
            "id": 1342, "title": "Pride and Prejudice",
            "authors": [{"name": "Austen, Jane"}],
            "subjects": ["England -- Fiction", "Love stories"],
            "formats": {
                "application/epub+zip": "https://x/1342.epub",
                "text/plain; charset=utf-8": "https://www.gutenberg.org/ebooks/1342.txt.utf-8"
            }
        });
        let b = parse_book(&j).unwrap();
        assert_eq!(b.id, 1342);
        assert_eq!(b.title, "Pride and Prejudice");
        assert_eq!(b.authors, vec!["Austen, Jane"]);
        assert!(b.text_url.ends_with("1342.txt.utf-8"));
    }

    #[test]
    fn skips_result_without_plaintext() {
        let audio = serde_json::json!({"id": 1, "title": "audio only", "formats": {"audio/mpeg": "https://x/a.mp3"}});
        let text = serde_json::json!({"id": 2, "title": "has text", "formats": {"text/plain": "https://x/2.txt"}});
        assert!(parse_book(&audio).is_none());
        assert_eq!(parse_book(&text).unwrap().id, 2);
    }

    #[test]
    fn book_to_bibentry() {
        let b = GutenbergBook {
            id: 1342,
            title: "Pride and Prejudice".into(),
            authors: vec!["Austen, Jane".into()],
            subjects: vec![],
            text_url: "https://x".into(),
        };
        let e = b.to_bibentry();
        assert_eq!(e.key, "austenpg1342");
        assert_eq!(e.entry_type, "book");
        assert_eq!(e.author, "Austen, Jane");
        assert_eq!(e.note.as_deref(), Some("Project Gutenberg #1342"));
        assert!(e.is_valid());
    }

    #[test]
    fn splits_chapters_on_headings() {
        let text = "Preamble matter.\nCHAPTER I\nThe first bit.\nCHAPTER II\nThe second bit.";
        let ch = split_chapters(text);
        assert_eq!(ch.len(), 2);
        assert!(ch[0].starts_with("CHAPTER I"));
        assert!(ch[1].contains("second bit"));
        // No headings → one chapter (the whole text).
        assert_eq!(split_chapters("just prose, no headings").len(), 1);
    }
}
