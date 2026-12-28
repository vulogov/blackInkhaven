//! RESRCH-3 (R3-B) — scholarly sources: `/openalex` and `/arxiv`. Both keyless
//! (`reqwest`), returning a paper's title / authors / year / abstract + a stable
//! **DOI / arXiv-ID**. Scholarly tier of the trust ladder — the metadata is
//! authoritative (gate skipped), and a `/fact` from a paper can auto-create a
//! SOURCES-1 `BibEntry` so the fact and a real bibliography entry land together.

use std::sync::LazyLock;

use anyhow::{Result, anyhow};
use serde_json::Value as Json;

use crate::config::ScholarlyConfig;
use crate::sources::BibEntry;

/// One resolved paper (from either provider).
#[derive(Debug, Clone)]
pub(super) struct Paper {
    pub source: &'static str, // "openalex" | "arxiv"
    pub id: String,           // OpenAlex work id (W…) or arXiv id
    pub doi: String,          // bare DOI, or empty
    pub title: String,
    pub authors: Vec<String>,
    pub year: String,
    pub abstract_: String,
    pub url: String,
    /// SNOWBALL — the OpenAlex ids of the works this paper cites (backward
    /// references). Empty for arXiv (its API doesn't expose them) and for list
    /// results we don't request them on.
    pub referenced_works: Vec<String>,
    /// READ-A — where a legal open-access copy lives (OpenAlex
    /// `open_access` + `best_oa_location`). `None` for arXiv results (the PDF
    /// URL follows from the id) and for records OpenAlex marks closed.
    pub oa: Option<OaLocation>,
}

/// READ-A — OpenAlex's open-access location for a work.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct OaLocation {
    /// A direct PDF link, when OpenAlex knows one.
    pub pdf_url: String,
    /// The OA landing page (an HTML version when there is no PDF).
    pub landing_page_url: String,
    /// e.g. `cc-by`, empty when unknown.
    pub license: String,
    /// `publishedVersion` | `acceptedVersion` | `submittedVersion`, or empty.
    pub version: String,
}

impl Paper {
    /// The provenance detail: the DOI when present, else the provider id.
    pub(super) fn cite_detail(&self) -> String {
        if !self.doi.is_empty() {
            format!("doi:{}", self.doi)
        } else {
            format!("{}:{}", self.source, self.id)
        }
    }

    /// A cite key: first author's surname + year (slug), else provider+id.
    pub(super) fn cite_key(&self) -> String {
        let surname = self
            .authors
            .first()
            .and_then(|a| a.split_whitespace().last())
            .unwrap_or(self.source);
        let base: String = format!("{surname}{}", self.year)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        // 3.26 (audit C15) — a Cyrillic / Greek / CJK surname filters to the
        // bare year (`1869`), which the Sources grammar refuses: the auto-cite
        // was then skipped silently. Fall back whenever the key is invalid.
        if crate::sources::is_valid_key(&base) {
            base
        } else {
            let id: String = self.id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
            format!("{}-{}", self.source, id.trim_matches('-'))
        }
    }

    /// Build a SOURCES-1 `BibEntry` for the auto-citation (R3-B).
    pub(super) fn to_bibentry(&self) -> BibEntry {
        BibEntry {
            key: self.cite_key(),
            entry_type: "article".to_string(),
            author: self.authors.join(" and "),
            title: self.title.clone(),
            year: self.year.clone(),
            doi: (!self.doi.is_empty()).then(|| self.doi.clone()),
            url: (!self.url.is_empty()).then(|| self.url.clone()),
            note: Some(format!("{} {}", self.source, self.id)),
            abstract_: (!self.abstract_.is_empty()).then(|| truncate(&self.abstract_, 2000)),
            ..Default::default()
        }
    }
}

pub(super) fn available(cfg: &ScholarlyConfig) -> bool {
    cfg.enabled
}

// ── OpenAlex ─────────────────────────────────────────────────────────────────

/// Query OpenAlex `works` for the top match. `mailto` (config) joins the polite
/// pool. Owned args so it can be spawned onto a tokio task.
pub(super) async fn openalex(cfg: ScholarlyConfig, query: String) -> Result<Paper> {
    let mut q: Vec<(&str, String)> =
        vec![("search", query.clone()), ("per_page", "1".to_string())];
    if !cfg.mailto.trim().is_empty() {
        q.push(("mailto", cfg.mailto.trim().to_string()));
    }
    let json: Json = client()?
        .get("https://api.openalex.org/works")
        .query(&q)
        .send()
        .await
        .map_err(|e| anyhow!("openalex request: {e}"))?
        .json()
        .await
        .map_err(|e| anyhow!("openalex decode: {e}"))?;
    parse_openalex(&json).ok_or_else(|| anyhow!("no OpenAlex result for `{query}`"))
}

/// SNOWBALL — forward citations: the works that cite `work_id`, most-cited first.
/// Owned args so the future is `'static` (spawnable / blockable headlessly).
pub(super) async fn cited_by(cfg: ScholarlyConfig, work_id: String, limit: usize) -> Result<Vec<Paper>> {
    let mut q: Vec<(&str, String)> = vec![
        ("filter", format!("cites:{work_id}")),
        ("sort", "cited_by_count:desc".to_string()),
        ("per_page", limit.clamp(1, 50).to_string()),
    ];
    if !cfg.mailto.trim().is_empty() {
        q.push(("mailto", cfg.mailto.trim().to_string()));
    }
    fetch_openalex_list(&q).await
}

/// SNOWBALL — resolve a batch of OpenAlex work ids (backward references) to
/// papers in one request (`openalex_id:W1|W2|…`). Owned args (`'static` future).
pub(super) async fn works_by_ids(cfg: ScholarlyConfig, ids: Vec<String>, limit: usize) -> Result<Vec<Paper>> {
    let take: Vec<&str> = ids.iter().take(limit.clamp(1, 50)).map(|s| s.as_str()).collect();
    if take.is_empty() {
        return Ok(Vec::new());
    }
    let mut q: Vec<(&str, String)> = vec![
        ("filter", format!("openalex_id:{}", take.join("|"))),
        ("per_page", take.len().to_string()),
    ];
    if !cfg.mailto.trim().is_empty() {
        q.push(("mailto", cfg.mailto.trim().to_string()));
    }
    fetch_openalex_list(&q).await
}

async fn fetch_openalex_list(q: &[(&str, String)]) -> Result<Vec<Paper>> {
    let json: Json = client()?
        .get("https://api.openalex.org/works")
        .query(q)
        .send()
        .await
        .map_err(|e| anyhow!("openalex request: {e}"))?
        // A 429 (throttled) or a 400 (a DOI with a `,` breaks the filter)
        // says so, instead of surfacing as a decode error.
        .error_for_status()
        .map_err(|e| anyhow!("openalex: {e}"))?
        .json()
        .await
        .map_err(|e| anyhow!("openalex decode: {e}"))?;
    Ok(json
        .get("results")
        .and_then(|r| r.as_array())
        .map(|arr| arr.iter().filter_map(parse_work).collect())
        .unwrap_or_default())
}

fn parse_openalex(json: &Json) -> Option<Paper> {
    parse_work(json.get("results")?.as_array()?.first()?)
}

/// Parse one OpenAlex work object into a [`Paper`].
fn parse_work(w: &Json) -> Option<Paper> {
    let id = strip_prefix_url(w.get("id")?.as_str()?, "https://openalex.org/");
    let doi = w
        .get("doi")
        .and_then(|d| d.as_str())
        .map(|d| strip_prefix_url(d, "https://doi.org/"))
        .unwrap_or_default();
    let title = w
        .get("display_name")
        .or_else(|| w.get("title"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();
    let year = w.get("publication_year").and_then(|y| y.as_i64()).map(|y| y.to_string()).unwrap_or_default();
    let authors: Vec<String> = w
        .get("authorships")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("author")?.get("display_name")?.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let abstract_ = w
        .get("abstract_inverted_index")
        .filter(|v| !v.is_null())
        .map(reconstruct_abstract)
        .unwrap_or_default();
    let url = w
        .get("primary_location")
        .and_then(|l| l.get("landing_page_url"))
        .and_then(|u| u.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if !doi.is_empty() { format!("https://doi.org/{doi}") } else { format!("https://openalex.org/{id}") }
        });
    let referenced_works: Vec<String> = w
        .get("referenced_works")
        .and_then(|r| r.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|u| strip_prefix_url(u, "https://openalex.org/"))
                .collect()
        })
        .unwrap_or_default();
    let oa = parse_oa(w);
    Some(Paper { source: "openalex", id, doi, title, authors, year, abstract_, url, referenced_works, oa })
}

/// READ-A — the work's open-access location: `best_oa_location` first, then
/// `open_access.oa_url` (OpenAlex's single best OA link). `None` unless the
/// work is open access and some URL names a copy.
fn parse_oa(w: &Json) -> Option<OaLocation> {
    let s = |v: Option<&Json>| v.and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let is_oa = w.get("open_access").and_then(|o| o.get("is_oa")).and_then(|b| b.as_bool());
    let best = w.get("best_oa_location").filter(|v| !v.is_null());
    let mut loc = OaLocation::default();
    if let Some(b) = best {
        loc.pdf_url = s(b.get("pdf_url"));
        loc.landing_page_url = s(b.get("landing_page_url"));
        loc.license = s(b.get("license"));
        loc.version = s(b.get("version"));
    }
    if loc.pdf_url.is_empty() && loc.landing_page_url.is_empty() {
        // `oa_url` is the PDF when one exists, else the landing page; without
        // `best_oa_location` we cannot tell which, so treat it as a landing page
        // and let the download's magic check decide.
        loc.landing_page_url = s(w.get("open_access").and_then(|o| o.get("oa_url")));
    }
    let named = !loc.pdf_url.is_empty() || !loc.landing_page_url.is_empty();
    // A record that says `is_oa: false` is closed whatever URL it carries; one
    // with no `open_access` block is judged by its best location alone.
    (named && is_oa != Some(false)).then_some(loc)
}

/// READ-A — resolve one work by DOI (`filter=doi:`). Owned args (`'static`).
pub(super) async fn work_by_doi(cfg: ScholarlyConfig, doi: String) -> Result<Paper> {
    let mut q: Vec<(&str, String)> =
        vec![("filter", format!("doi:{}", doi.trim())), ("per_page", "1".to_string())];
    if !cfg.mailto.trim().is_empty() {
        q.push(("mailto", cfg.mailto.trim().to_string()));
    }
    fetch_openalex_list(&q).await?.into_iter().next().ok_or_else(|| anyhow!("no OpenAlex work with DOI {doi}"))
}

/// READ-A — resolve one arXiv paper by its id (`id_list=`), not a search.
pub(super) async fn arxiv_by_id(id: String) -> Result<Paper> {
    let resp = client()?
        .get("https://export.arxiv.org/api/query")
        .query(&[("id_list", id.clone()), ("max_results", "1".to_string())])
        .send()
        .await
        .map_err(|e| anyhow!("arxiv request: {e}"))?;
    let xml = crate::research::web::read_body_truncated(resp, 16 * 1024 * 1024)
        .await
        .map_err(|e| anyhow!("arxiv decode: {e}"))?;
    parse_arxiv_atom(&xml).ok_or_else(|| anyhow!("no arXiv paper with id {id}"))
}

/// Rebuild an abstract from OpenAlex's `{word: [positions]}` inverted index.
fn reconstruct_abstract(inv: &Json) -> String {
    let Some(obj) = inv.as_object() else { return String::new() };
    let mut positioned: Vec<(u64, &str)> = Vec::new();
    for (word, positions) in obj {
        if let Some(arr) = positions.as_array() {
            for p in arr {
                if let Some(i) = p.as_u64() {
                    positioned.push((i, word.as_str()));
                }
            }
        }
    }
    positioned.sort_by_key(|(i, _)| *i);
    positioned.iter().map(|(_, w)| *w).collect::<Vec<_>>().join(" ")
}

// ── arXiv ────────────────────────────────────────────────────────────────────

/// Query the arXiv Atom API for the top match (crate-free XML extraction).
pub(super) async fn arxiv(query: String) -> Result<Paper> {
    let resp = client()?
        .get("https://export.arxiv.org/api/query")
        .query(&[("search_query", format!("all:{query}")), ("max_results", "1".to_string())])
        .send()
        .await
        .map_err(|e| anyhow!("arxiv request: {e}"))?;
    // Truncating cap (16 MiB) so a pathological response can't OOM the buffer.
    let xml = crate::research::web::read_body_truncated(resp, 16 * 1024 * 1024)
        .await
        .map_err(|e| anyhow!("arxiv decode: {e}"))?;
    parse_arxiv_atom(&xml).ok_or_else(|| anyhow!("no arXiv result for `{query}`"))
}

static ENTRY: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?s)<entry>(.*?)</entry>").unwrap());
static TAG_TITLE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?s)<title>(.*?)</title>").unwrap());
static TAG_SUMMARY: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?s)<summary>(.*?)</summary>").unwrap());
static TAG_PUBLISHED: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?s)<published>(.*?)</published>").unwrap());
static TAG_ID: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?s)<id>(.*?)</id>").unwrap());
static TAG_NAME: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?s)<name>(.*?)</name>").unwrap());
static TAG_DOI: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?s)<arxiv:doi[^>]*>(.*?)</arxiv:doi>").unwrap());
static WS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+").unwrap());

fn parse_arxiv_atom(xml: &str) -> Option<Paper> {
    // arXiv reports a malformed query as a feed whose single entry is titled
    // `Error` with an `/api/errors` id — not a paper; skip such entries.
    let entry = ENTRY
        .captures_iter(xml)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .find(|e| !is_arxiv_error_entry(e))?;
    let title = cap(&TAG_TITLE, entry).unwrap_or_default();
    let abstract_ = cap(&TAG_SUMMARY, entry).unwrap_or_default();
    let published = cap(&TAG_PUBLISHED, entry).unwrap_or_default();
    let year = published.chars().take(4).collect::<String>();
    let id_url = cap(&TAG_ID, entry).unwrap_or_default();
    let id = id_url.rsplit("/abs/").next().unwrap_or(&id_url).to_string();
    let doi = cap(&TAG_DOI, entry).unwrap_or_default();
    let authors: Vec<String> =
        TAG_NAME.captures_iter(entry).filter_map(|c| c.get(1).map(|m| clean(m.as_str()))).collect();
    if title.is_empty() {
        return None;
    }
    Some(Paper { source: "arxiv", id, doi, title, authors, year, abstract_, url: id_url, referenced_works: Vec::new(), oa: None })
}

/// Whether an Atom `<entry>` body is arXiv's error placeholder
/// (`<title>Error</title>` + an `http://export.arxiv.org/api/errors#…` id).
fn is_arxiv_error_entry(entry: &str) -> bool {
    cap(&TAG_TITLE, entry).is_some_and(|t| t.eq_ignore_ascii_case("error"))
        && cap(&TAG_ID, entry).is_some_and(|id| id.contains("/api/errors"))
}

fn cap(re: &regex::Regex, s: &str) -> Option<String> {
    re.captures(s).and_then(|c| c.get(1)).map(|m| clean(m.as_str()))
}

/// Decode a few XML entities and collapse whitespace.
fn clean(s: &str) -> String {
    let d = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'");
    WS.replace_all(&d, " ").trim().to_string()
}

// ── shared ───────────────────────────────────────────────────────────────────

pub(super) fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("inkhaven-research/1.0 (https://crates.io/crates/inkhaven)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| anyhow!("http client: {e}"))
}

fn strip_prefix_url(s: &str, prefix: &str) -> String {
    s.strip_prefix(prefix).unwrap_or(s).to_string()
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max).collect::<String>() + "…" }
}

/// Render a paper as the chat body: title, authors · year, identifiers, abstract.
pub(super) fn render(p: &Paper) -> String {
    let mut s = p.title.clone();
    s.push('\n');
    let who = if p.authors.is_empty() { "unknown authors".to_string() } else { p.authors.join(", ") };
    s.push_str(&format!("{who}{}\n", if p.year.is_empty() { String::new() } else { format!(" · {}", p.year) }));
    let ident = if !p.doi.is_empty() { format!("doi:{}", p.doi) } else { format!("{}:{}", p.source, p.id) };
    s.push_str(&format!("{ident}\n"));
    if !p.abstract_.is_empty() {
        s.push_str(&format!("\n{}\n", truncate(&p.abstract_, 1200)));
    }
    s.push_str(&format!("\nSource: {} · {}", p.source, p.url));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openalex_parse_and_abstract() {
        let j = serde_json::json!({"results":[{
            "id":"https://openalex.org/W123","doi":"https://doi.org/10.1/x",
            "display_name":"Roman Aqueducts","publication_year":2012,
            "authorships":[{"author":{"display_name":"Jane Roe"}},{"author":{"display_name":"John Doe"}}],
            "abstract_inverted_index":{"Water":[0],"flows":[1],"downhill":[2]},
            "primary_location":{"landing_page_url":"https://example.org/a"}
        }]});
        let p = parse_openalex(&j).unwrap();
        assert_eq!(p.id, "W123");
        assert_eq!(p.doi, "10.1/x");
        assert_eq!(p.year, "2012");
        assert_eq!(p.authors, vec!["Jane Roe", "John Doe"]);
        assert_eq!(p.abstract_, "Water flows downhill");
        assert_eq!(p.cite_detail(), "doi:10.1/x");
        let b = p.to_bibentry();
        assert_eq!(b.key, "roe2012");
        assert_eq!(b.author, "Jane Roe and John Doe");
        assert_eq!(b.doi.as_deref(), Some("10.1/x"));
        assert!(b.is_valid());
    }

    #[test]
    fn arxiv_atom_parse() {
        let xml = r#"<feed><title>ArXiv Query</title>
          <entry>
            <id>http://arxiv.org/abs/1706.03762v5</id>
            <published>2017-06-12T17:57:34Z</published>
            <title>Attention Is All You Need</title>
            <summary>The dominant sequence models use recurrence.</summary>
            <author><name>Ashish Vaswani</name></author>
            <author><name>Noam Shazeer</name></author>
          </entry></feed>"#;
        let p = parse_arxiv_atom(xml).unwrap();
        assert_eq!(p.source, "arxiv");
        assert_eq!(p.id, "1706.03762v5");
        assert_eq!(p.year, "2017");
        assert_eq!(p.title, "Attention Is All You Need");
        assert_eq!(p.authors, vec!["Ashish Vaswani", "Noam Shazeer"]);
        assert!(p.abstract_.contains("recurrence"));
        assert_eq!(p.cite_detail(), "arxiv:1706.03762v5");
        assert_eq!(p.to_bibentry().key, "vaswani2017");
    }

    #[test]
    fn arxiv_error_feed_is_not_a_paper() {
        let err = r#"<feed><title>ArXiv Query: search_query=all:</title>
          <entry>
            <id>http://export.arxiv.org/api/errors#incorrect_id_format_for_x</id>
            <title>Error</title>
            <summary>incorrect id format for x</summary>
            <updated>2024-01-01T00:00:00Z</updated>
            <link href="http://export.arxiv.org/api/errors#incorrect_id_format_for_x" rel="alternate" type="text/html"/>
            <author><name>arXiv api core</name></author>
          </entry></feed>"#;
        assert!(parse_arxiv_atom(err).is_none());
        // A real paper titled "Error" (plausible in statistics) is still accepted
        // because its id is a /abs/ one.
        let real = r#"<feed><entry>
            <id>http://arxiv.org/abs/2401.00001v1</id>
            <published>2024-01-02T00:00:00Z</published>
            <title>Error</title>
            <summary>On the nature of error.</summary>
            <author><name>A. Author</name></author>
          </entry></feed>"#;
        assert_eq!(parse_arxiv_atom(real).unwrap().id, "2401.00001v1");
        // An error entry followed by a real one → the real one.
        let mixed = format!(
            "<feed>{}{}</feed>",
            &err[err.find("<entry>").unwrap()..err.find("</entry>").unwrap() + 8],
            &real[real.find("<entry>").unwrap()..real.find("</entry>").unwrap() + 8]
        );
        assert_eq!(parse_arxiv_atom(&mixed).unwrap().id, "2401.00001v1");
    }

    #[test]
    fn render_has_identifier_and_source() {
        let p = Paper {
            source: "arxiv", id: "1.2".into(), doi: String::new(), title: "T".into(),
            authors: vec!["A B".into()], year: "2020".into(), abstract_: "x".into(),
            url: "http://a".into(), referenced_works: Vec::new(), oa: None,
        };
        let r = render(&p);
        assert!(r.contains("arxiv:1.2"));
        assert!(r.contains("Source: arxiv"));
    }

    /// READ-A — `parse_work` reads the open-access location.
    #[test]
    fn openalex_open_access_location() {
        let base = serde_json::json!({
            "id":"https://openalex.org/W9","doi":"https://doi.org/10.1/oa",
            "display_name":"Open Paper","publication_year":2020,
        });
        // No OA data → None.
        assert_eq!(parse_work(&base).unwrap().oa, None);
        // best_oa_location with a PDF.
        let mut w = base.clone();
        w["open_access"] = serde_json::json!({"is_oa": true, "oa_url": "https://r.org/p.pdf"});
        w["best_oa_location"] = serde_json::json!({
            "pdf_url": "https://r.org/p.pdf", "landing_page_url": "https://r.org/p",
            "license": "cc-by", "version": "acceptedVersion"
        });
        let oa = parse_work(&w).unwrap().oa.unwrap();
        assert_eq!(oa.pdf_url, "https://r.org/p.pdf");
        assert_eq!(oa.landing_page_url, "https://r.org/p");
        assert_eq!((oa.license.as_str(), oa.version.as_str()), ("cc-by", "acceptedVersion"));
        // best_oa_location null, oa_url only → a landing page to try.
        let mut w2 = base.clone();
        w2["open_access"] = serde_json::json!({"is_oa": true, "oa_url": "https://r.org/landing"});
        w2["best_oa_location"] = serde_json::Value::Null;
        let oa2 = parse_work(&w2).unwrap().oa.unwrap();
        assert_eq!((oa2.pdf_url.as_str(), oa2.landing_page_url.as_str()), ("", "https://r.org/landing"));
        // A record that says closed is closed, whatever URL it carries.
        let mut w3 = w.clone();
        w3["open_access"]["is_oa"] = serde_json::json!(false);
        assert_eq!(parse_work(&w3).unwrap().oa, None);
        // Null fields inside the location are tolerated.
        let mut w4 = base;
        w4["best_oa_location"] = serde_json::json!({"pdf_url": null, "landing_page_url": "https://r.org/x", "license": null, "version": null});
        let oa4 = parse_work(&w4).unwrap().oa.unwrap();
        assert_eq!((oa4.pdf_url.as_str(), oa4.license.as_str()), ("", ""));
    }
}
