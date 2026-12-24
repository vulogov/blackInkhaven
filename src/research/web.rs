//! RESRCH-2 (R2-C) — web search & fetch. Pluggable providers (Tavily / SearXNG)
//! behind a single async `search()`; the app spawns it as a tokio task and
//! drains the result in the poll loop (mirroring the LLM stream). Tavily returns
//! page content inline; SearXNG returns URLs, fetched + stripped to text here.
//!
//! Only reached when `research.web` is configured; otherwise `/web` reports it
//! is unavailable. The HTTP client is `reqwest` (already transitive via genai).

use anyhow::{Result, anyhow};

use crate::config::WebConfig;

/// One web result: a title, its URL, and the extracted page text (or snippet).
#[derive(Debug, Clone)]
pub(super) struct WebResult {
    pub title: String,
    pub url: String,
    pub text: String,
}

/// Whether `/web` can run with the current config.
pub(super) fn available(cfg: &WebConfig) -> bool {
    if !cfg.enabled {
        return false;
    }
    match cfg.provider.as_str() {
        "tavily" => !cfg.resolved_api_key().trim().is_empty(),
        "searxng" => !cfg.endpoint.trim().is_empty(),
        _ => false,
    }
}

/// Run a web search (and, for SearXNG with `fetch`, fetch each page). Owned args
/// so it can be spawned onto a tokio task.
pub(super) async fn search(cfg: WebConfig, query: String) -> Result<Vec<WebResult>> {
    match cfg.provider.as_str() {
        "tavily" => tavily(&cfg, &query).await,
        "searxng" => searxng(&cfg, &query).await,
        other => Err(anyhow!("unknown web provider `{other}` (tavily | searxng)")),
    }
}

/// Tavily — one POST returns results with content inline (no separate fetch).
async fn tavily(cfg: &WebConfig, query: &str) -> Result<Vec<WebResult>> {
    if !cfg.api_key.trim().is_empty() {
        // 3.23 (audit S7) — a key in inkhaven.hjson is in every backup zip and
        // every copy of the project; `api_key_env` keeps it out of both.
        tracing::warn!(
            target: "inkhaven::security",
            "research.web.api_key is stored in plaintext config — prefer the {} environment variable",
            cfg.api_key_env
        );
    }
    let body = serde_json::json!({
        "api_key": cfg.resolved_api_key(),
        "query": query,
        "max_results": cfg.max_results.max(1),
        "search_depth": "basic",
        "include_raw_content": cfg.fetch,
    });
    let resp = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| anyhow!("http client: {e}"))?
        .post("https://api.tavily.com/search")
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("tavily request: {e}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!("tavily HTTP {}", resp.status()));
    }
    let json: serde_json::Value = resp.json().await.map_err(|e| anyhow!("tavily response: {e}"))?;
    Ok(parse_results(&json, true))
}

/// SearXNG — JSON search, then fetch + strip each page when `fetch` is on.
async fn searxng(cfg: &WebConfig, query: &str) -> Result<Vec<WebResult>> {
    let base = cfg.endpoint.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        // SearXNG returns arbitrary result URLs which we then fetch; bound the
        // redirect chain and refuse any hop to a non-public address
        // (169.254.169.254 / localhost / … — SSRF). 3.23 (audit S5): the
        // result URLs themselves pass `netguard::check_public_url` below.
        .redirect(super::netguard::redirect_policy(5))
        .build()
        .map_err(|e| anyhow!("http client: {e}"))?;
    let resp = client
        .get(format!("{base}/search"))
        .query(&[("q", query), ("format", "json")])
        .send()
        .await
        .map_err(|e| anyhow!("searxng request: {e}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!("searxng HTTP {}", resp.status()));
    }
    let json: serde_json::Value = resp.json().await.map_err(|e| anyhow!("searxng response: {e}"))?;
    let mut results = parse_results(&json, false);
    results.truncate(cfg.max_results.max(1));
    if cfg.fetch {
        // 3.26 (audit S12) — result pages are untrusted URLs: a separate
        // client whose resolver refuses non-public addresses on every hop.
        // (The SearXNG endpoint itself is the author's and may be local.)
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(super::netguard::redirect_policy(5))
            .dns_resolver(super::netguard::public_resolver())
            .build()
            .map_err(|e| anyhow!("http client: {e}"))?;
        for r in results.iter_mut() {
            if let Err(why) = super::netguard::check_public_url(&r.url).await {
                tracing::warn!(target: "inkhaven::security", "/web: not fetching `{}`: {why}", r.url);
                continue;
            }
            if let Ok(page) = client.get(&r.url).send().await {
                if let Some(html) = read_capped_text(page).await {
                    let text = html_to_text(&html);
                    if text.len() > r.text.len() {
                        r.text = text;
                    }
                }
            }
        }
    }
    Ok(results)
}

/// Read an HTTP response body as UTF-8 text with a hard byte cap, so a hostile
/// or huge fetched page — or a missing / lying `Content-Length` — can't stream
/// unbounded bytes into memory (the 30s timeout bounds duration, not size).
/// Read an HTTP body as UTF-8 text, TRUNCATED to `max_bytes`. Unlike
/// [`read_capped_text`] (which drops an over-cap page — right for an untrusted
/// arbitrary URL), this keeps what fits, which is what a trusted host whose
/// result we char-cap anyway wants: it only guards against a pathological
/// multi-GB body OOMing the buffer, never rejecting a legitimate large book.
pub(crate) async fn read_body_truncated(
    resp: reqwest::Response,
    max_bytes: usize,
) -> anyhow::Result<String> {
    use futures_util::StreamExt;
    // The declared charset (if any) decides how a non-UTF-8 body is decoded.
    let charset = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(charset_of_content_type);
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| anyhow!("body read: {e}"))?;
        let room = max_bytes.saturating_sub(buf.len());
        if room == 0 {
            break;
        }
        let take = room.min(chunk.len());
        buf.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            break; // hit the cap — stop reading
        }
    }
    Ok(decode_text_body(&buf, charset.as_deref()))
}

/// The `charset=` parameter of a `Content-Type` header value, lower-cased
/// and unquoted (`text/plain; charset="ISO-8859-1"` → `iso-8859-1`).
pub(crate) fn charset_of_content_type(value: &str) -> Option<String> {
    value
        .split(';')
        .skip(1)
        .map(|p| p.trim())
        .find_map(|p| {
            let (k, v) = p.split_once('=')?;
            if k.trim().eq_ignore_ascii_case("charset") {
                let v = v.trim().trim_matches('"').trim().to_ascii_lowercase();
                (!v.is_empty()).then_some(v)
            } else {
                None
            }
        })
}

/// Decode a plain-text body to a `String`.
///
/// Valid UTF-8 (which covers plain ASCII) is taken as is. Otherwise the
/// declared `charset` is honoured, then a Project Gutenberg
/// `Character set encoding: …` header line in the first 4 KiB, and finally
/// windows-1252 (a superset of Latin-1, the usual case for an undeclared
/// 8-bit edition). The old behaviour — reading every body lossily as UTF-8 —
/// turned each accented letter of a Latin-1 edition into `U+FFFD`.
pub(crate) fn decode_text_body(bytes: &[u8], charset: Option<&str>) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => return s.to_owned(),
        // 3.26 (audit C24) — UTF-8 cut mid-character by a byte cap is still
        // UTF-8: keep the valid prefix rather than decode the whole body as
        // windows-1252 (which garbled every non-ASCII letter).
        // Only with evidence it is UTF-8: no other charset declared and real
        // multi-byte text before the cut (a Latin-1 `Caf\xe9` also ends in
        // an "incomplete" sequence).
        Err(e)
            if e.error_len().is_none()
                && e.valid_up_to() + 4 > bytes.len()
                && charset.is_none_or(|c| c.eq_ignore_ascii_case("utf-8") || c.eq_ignore_ascii_case("utf8"))
                && !bytes[..e.valid_up_to()].is_ascii() =>
        {
            return String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned();
        }
        Err(_) => {}
    }
    let declared = charset
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
        .filter(|e| *e != encoding_rs::UTF_8);
    let sniffed = || {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
        head.lines().find_map(|l| {
            let (_, rest) = l.split_once("Character set encoding:")?;
            encoding_rs::Encoding::for_label(rest.trim().as_bytes())
        })
    };
    let enc = declared
        .or_else(sniffed)
        .filter(|e| *e != encoding_rs::UTF_8)
        .unwrap_or(encoding_rs::WINDOWS_1252);
    let (text, _, _) = enc.decode(bytes);
    text.into_owned()
}

/// Whether a body that was supposed to be plain text is really an HTML page
/// (an error / "item not found" page served with a 200, a captcha wall, …).
/// Looks at the first 512 chars only.
pub(crate) fn looks_like_html(body: &str) -> bool {
    let head: String = body.chars().take(512).collect::<String>().to_ascii_lowercase();
    head.contains("<html") || head.contains("<!doctype html")
}

async fn read_capped_text(resp: reqwest::Response) -> Option<String> {
    use futures_util::StreamExt;
    const MAX_PAGE_BYTES: usize = 5 * 1024 * 1024; // 5 MiB
    // Fast-reject a body that already declares itself oversized.
    if resp.content_length().is_some_and(|len| len as usize > MAX_PAGE_BYTES) {
        return None;
    }
    let charset = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(charset_of_content_type);
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if buf.len() + chunk.len() > MAX_PAGE_BYTES {
            return None; // over the cap — drop the page rather than risk OOM
        }
        buf.extend_from_slice(&chunk);
    }
    // 3.26 (audit C24) — a windows-1251 / Latin-1 / Shift-JIS page is decoded
    // by its declared charset, not dropped to its snippet.
    Some(decode_text_body(&buf, charset.as_deref()))
}

/// Parse a `{ results: [ { title, url, content, raw_content } ] }` payload
/// (shared by both providers). `prefer_raw` uses `raw_content` when present.
fn parse_results(json: &serde_json::Value, prefer_raw: bool) -> Vec<WebResult> {
    let Some(arr) = json.get("results").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|r| {
            let url = r.get("url").and_then(|u| u.as_str())?.to_string();
            let title = r.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string();
            let raw = r.get("raw_content").and_then(|c| c.as_str());
            let content = r.get("content").and_then(|c| c.as_str()).unwrap_or("");
            let text = if prefer_raw { raw.unwrap_or(content) } else { content }.trim().to_string();
            Some(WebResult { title, url, text })
        })
        .collect()
}

/// Crude HTML → text: drop script/style, strip tags, decode a few entities,
/// collapse whitespace. Good enough for research extraction without an
/// HTML-parser crate.
pub(super) fn html_to_text(html: &str) -> String {
    // Remove <script>…</script> and <style>…</style> (case-insensitive, DOTALL).
    let stripped = SCRIPT_STYLE.replace_all(html, " ");
    // Strip remaining tags.
    let no_tags = TAGS.replace_all(&stripped, " ");
    let decoded = no_tags
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&rsquo;", "'")
        .replace("&ldquo;", "\"")
        .replace("&rdquo;", "\"");
    // Collapse runs of whitespace.
    WS.replace_all(&decoded, " ").trim().to_string()
}

use std::sync::LazyLock;
static SCRIPT_STYLE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?is)<(script|style)[^>]*>.*?</(script|style)>").unwrap());
static TAGS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?s)<[^>]+>").unwrap());
static WS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+").unwrap());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_cut_mid_character_keeps_its_valid_prefix() {
        // 3.26 (audit C24)
        let mut b = "Москва".as_bytes().to_vec();
        b.pop();
        assert_eq!(decode_text_body(&b, None), "Москв");
    }

    #[test]
    fn availability_gates() {
        let mut c = WebConfig::default();
        assert!(!available(&c)); // disabled by default
        c.enabled = true;
        c.provider = "tavily".into();
        assert!(!available(&c)); // no key
        c.api_key = "k".into();
        assert!(available(&c));
        c.provider = "searxng".into();
        c.api_key.clear();
        assert!(!available(&c)); // no endpoint
        c.endpoint = "https://searx.example".into();
        assert!(available(&c));
    }

    #[test]
    fn html_strip() {
        let h = "<html><head><style>x{}</style></head><body>Hello <b>World</b> &amp; <script>alert(1)</script>more</body></html>";
        let t = html_to_text(h);
        assert!(t.contains("Hello World"));
        assert!(t.contains("& more") || t.contains("&  more") || t.contains("more"));
        assert!(!t.contains("alert"));
        assert!(!t.contains("x{}"));
    }

    #[test]
    fn parse_prefers_raw_content() {
        let j = serde_json::json!({
            "results": [
                {"title":"T","url":"http://a","content":"snippet","raw_content":"full text"},
                {"title":"U","url":"http://b","content":"only snippet"}
            ]
        });
        let r = parse_results(&j, true);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].text, "full text");
        assert_eq!(r[1].text, "only snippet");
        // Without prefer_raw, the snippet wins.
        assert_eq!(parse_results(&j, false)[0].text, "snippet");
    }

    #[test]
    fn detects_html_masquerading_as_text() {
        assert!(looks_like_html("<!DOCTYPE html>\n<html><head><title>404</title>"));
        assert!(looks_like_html("  \n<HTML lang=\"en\"><body>Item not found"));
        assert!(!looks_like_html("CHAPTER I\n\nIt was a bright cold day in April."));
        // An `<html` mention deep in the body (past the first 512 chars) is prose.
        let prose = format!("{}<html>", "w".repeat(600));
        assert!(!looks_like_html(&prose));
    }

    #[test]
    fn charset_parameter_is_extracted_case_insensitively_and_unquoted() {
        assert_eq!(charset_of_content_type("text/plain; charset=utf-8").as_deref(), Some("utf-8"));
        assert_eq!(
            charset_of_content_type("text/plain; Charset=\"ISO-8859-1\"").as_deref(),
            Some("iso-8859-1")
        );
        assert_eq!(charset_of_content_type("text/plain").as_deref(), None);
        assert_eq!(charset_of_content_type("text/plain; charset=").as_deref(), None);
    }

    #[test]
    fn utf8_bodies_pass_through_untouched() {
        let body = "Café — Война и мир".as_bytes();
        assert_eq!(decode_text_body(body, None), "Café — Война и мир");
        // A wrong charset declaration cannot damage valid UTF-8.
        assert_eq!(decode_text_body(body, Some("iso-8859-1")), "Café — Война и мир");
    }

    #[test]
    fn latin1_body_decodes_by_declared_charset() {
        // `Café` in Latin-1: the é is the single byte 0xE9 (invalid UTF-8).
        let body = b"Caf\xe9";
        assert_eq!(decode_text_body(body, Some("iso-8859-1")), "Café");
        // Undeclared: windows-1252 is the fallback, which agrees on 0xE9.
        assert_eq!(decode_text_body(body, None), "Café");
        // The old lossy read is what we are replacing.
        assert_eq!(String::from_utf8_lossy(body), "Caf\u{FFFD}");
    }

    #[test]
    fn gutenberg_header_line_names_the_charset_when_the_server_does_not() {
        // A KOI8-R edition: `мир` is cd c9 d2 in KOI8-R, `ÍÉÒ` in windows-1252.
        let mut body = b"Title: Test\nCharacter set encoding: KOI8-R\n\n".to_vec();
        body.extend_from_slice(&[0xcd, 0xc9, 0xd2]);
        assert_eq!(decode_text_body(&body, None), "Title: Test\nCharacter set encoding: KOI8-R\n\nмир");
        // The header's own charset wins over the sniffed line.
        let latin = b"Character set encoding: KOI8-R\nCaf\xe9";
        assert_eq!(decode_text_body(latin, Some("windows-1252")), "Character set encoding: KOI8-R\nCafé");
    }
}
