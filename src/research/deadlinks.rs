//! RESRCH-5 (R5-F) — dead-source detection. Checks the recoverable target in a
//! fact's provenance (`web` URLs via HTTP, `document` files on disk) and reports
//! the ones that no longer resolve, so link rot in a research corpus surfaces
//! before it undermines the trust ladder.
//!
//! Conservative on purpose: only HTTP 404/410 and hard network failures count as
//! dead. 403/429 (bot-blocks) and transient 5xx are treated as "reachable" so
//! the sweep doesn't cry wolf.

use std::time::Duration;

/// One dead source found during a `/deadsources` sweep.
pub(super) struct DeadLink {
    /// The fact's slug-path (or id) in the Facts tree.
    pub loc: String,
    /// `web` | `document`.
    pub origin: String,
    /// The URL or file path that failed.
    pub target: String,
    /// Why it's considered dead (`HTTP 404`, `unreachable`, `file missing`).
    pub reason: String,
}

/// A shared client with a bounded timeout and redirect budget.
pub(crate) fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("inkhaven-research (dead-source check)")
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
}

/// Classify a single web URL: `None` = reachable (or blocked/transient — not our
/// call to flag); `Some(reason)` = confirmed dead.
pub(crate) async fn check_web(client: &reqwest::Client, url: &str) -> Option<String> {
    match client.head(url).send().await {
        Ok(resp) => {
            // Some servers reject HEAD (405) — confirm with a GET before judging.
            if resp.status() == reqwest::StatusCode::METHOD_NOT_ALLOWED {
                match client.get(url).send().await {
                    Ok(r2) => dead_status(r2.status()),
                    Err(e) => classify_err(&e),
                }
            } else {
                dead_status(resp.status())
            }
        }
        Err(e) => classify_err(&e),
    }
}

fn dead_status(s: reqwest::StatusCode) -> Option<String> {
    if s == reqwest::StatusCode::NOT_FOUND || s == reqwest::StatusCode::GONE {
        Some(format!("HTTP {}", s.as_u16()))
    } else {
        None
    }
}

fn classify_err(e: &reqwest::Error) -> Option<String> {
    if e.is_timeout() {
        // 3.23 — a timeout is transient by this module's own policy (like a
        // 5xx): a slow host is not a dead link.
        None
    } else if e.is_connect() {
        Some("unreachable".into())
    } else {
        Some("request failed".into())
    }
}

/// 3.23 — every `http://` / `https://` URL in a provenance detail string. Web
/// provenance is recorded as `Title (url), Title2 (url2)` (plus an appended
/// `· fact-check: …`), so a `starts_with("http")` test missed nearly every web
/// fact. Tokens are split on whitespace; trailing `)` / `,` / `;` / `.` / `>`
/// punctuation is stripped. Order is kept; duplicates are dropped.
pub(super) fn urls_in(detail: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in detail.split_whitespace() {
        let token = token.trim_start_matches(['(', '<', '[']);
        let Some(start) = token.find("http://").or_else(|| token.find("https://")) else { continue };
        let mut url = &token[start..];
        // Strip trailing punctuation; a `)` only when it is unbalanced (so a
        // Wikipedia-style `Foo_(bar)` keeps its own paren).
        loop {
            let Some(last) = url.chars().last() else { break };
            let strip = match last {
                ',' | ';' | '.' | '>' | ']' => true,
                ')' => url.matches(')').count() > url.matches('(').count(),
                _ => false,
            };
            if !strip {
                break;
            }
            url = &url[..url.len() - last.len_utf8()];
        }
        if url.len() <= "https://".len() {
            continue;
        }
        if !out.iter().any(|u| u == url) {
            out.push(url.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;

    #[test]
    fn urls_in_extracts_every_url_from_web_provenance_detail() {
        let detail = "Harbor history (https://example.org/harbor), Ice records (http://ice.example.com/1821) · fact-check: ACCURATE";
        assert_eq!(
            urls_in(detail),
            vec!["https://example.org/harbor".to_string(), "http://ice.example.com/1821".to_string()]
        );
        // A bare URL (the old format) still works; trailing punctuation is stripped.
        assert_eq!(urls_in("https://example.org/a,"), vec!["https://example.org/a".to_string()]);
        // A URL with its own parentheses keeps them (only the trailing one goes).
        assert_eq!(
            urls_in("Wiki (https://en.wikipedia.org/wiki/Foo_(bar))"),
            vec!["https://en.wikipedia.org/wiki/Foo_(bar)".to_string()]
        );
        // Duplicates collapse; non-URL text yields nothing.
        assert_eq!(urls_in("x https://a.b/c and https://a.b/c").len(), 1);
        assert!(urls_in("fact-check: ACCURATE").is_empty());
        assert!(urls_in("https://").is_empty());
    }

    #[test]
    fn only_404_and_410_count_as_dead() {
        assert_eq!(dead_status(StatusCode::NOT_FOUND), Some("HTTP 404".into()));
        assert_eq!(dead_status(StatusCode::GONE), Some("HTTP 410".into()));
        // Reachable, blocked, or transient — never flagged.
        assert_eq!(dead_status(StatusCode::OK), None);
        assert_eq!(dead_status(StatusCode::FORBIDDEN), None);
        assert_eq!(dead_status(StatusCode::TOO_MANY_REQUESTS), None);
        assert_eq!(dead_status(StatusCode::INTERNAL_SERVER_ERROR), None);
        assert_eq!(dead_status(StatusCode::MOVED_PERMANENTLY), None);
    }
}
