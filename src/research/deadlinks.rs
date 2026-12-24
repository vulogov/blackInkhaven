//! RESRCH-5 (R5-F) — dead-source detection. Checks the recoverable target in a
//! fact's provenance (`web` URLs via HTTP, `document` files on disk) and reports
//! the ones that no longer resolve, so link rot in a research corpus surfaces
//! before it undermines the trust ladder.
//!
//! Conservative on purpose: only HTTP 404/410 and hard network failures count as
//! dead. 403/429 (bot-blocks) and transient 5xx are treated as "reachable" so
//! the sweep doesn't cry wolf.

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};

use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::Store;

/// One dead source found during a `/deadsources` sweep.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct DeadLink {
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
        .redirect(super::netguard::redirect_policy(5))
        .dns_resolver(super::netguard::public_resolver())
        .build()
}

/// Classify a single web URL: `None` = reachable (or blocked/transient — not our
/// call to flag); `Some(reason)` = confirmed dead.
pub(crate) async fn check_web(client: &reqwest::Client, url: &str) -> Option<String> {
    // 3.23 (audit S5) — a provenance URL naming a loopback / private / link-
    // local address is not probed at all (and not reported dead: we did not
    // look). The sweep must not become a scanner of the writer's own network.
    if let Err(why) = super::netguard::check_public_url(url).await {
        tracing::warn!(target: "inkhaven::security", "/deadsources: not checking `{url}`: {why}");
        return None;
    }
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

/// 3.23 — the input of one sweep, gathered synchronously from provenance so
/// the TUI (`/deadsources`) and the shell (`inkhaven research --deadsources`)
/// walk the same facts the same way.
pub(crate) struct Sweep {
    /// `document` sources whose file is already known to be missing.
    pub immediate: Vec<DeadLink>,
    /// `(fact location, url)` — every URL a `web` fact recorded.
    pub web: Vec<(String, String)>,
    /// How many sources the sweep examines (web URLs + document files).
    pub checked: usize,
}

/// Walk the provenance ledger and gather what a sweep has to check. `loc_of`
/// turns a fact id into the location shown in the report (its slug path when
/// the fact is still in the tree, the id otherwise).
pub(crate) fn collect(
    prov: &super::provenance::Provenance,
    root: &Path,
    loc_of: impl Fn(&str) -> String,
) -> Sweep {
    let mut immediate: Vec<DeadLink> = Vec::new();
    let mut web: Vec<(String, String)> = Vec::new();
    let mut doc_examined = 0usize;
    for (id, rec) in &prov.facts {
        match rec.origin.as_str() {
            // Web provenance detail is `Title (url), Title2 (url2)` (plus any
            // appended `· fact-check: …`); check every URL in it.
            "web" => {
                let loc = loc_of(id);
                for url in urls_in(&rec.detail) {
                    web.push((loc.clone(), url));
                }
            }
            "document" if !rec.detail.is_empty() => {
                doc_examined += 1;
                let p = Path::new(&rec.detail);
                let abs = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
                if !abs.exists() {
                    immediate.push(DeadLink {
                        loc: loc_of(id),
                        origin: "document".into(),
                        target: rec.detail.clone(),
                        reason: "file missing".into(),
                    });
                }
            }
            _ => {}
        }
    }
    let checked = web.len() + doc_examined;
    Sweep { immediate, web, checked }
}

/// Run the network half of a sweep: every web URL in turn, on one client.
pub(crate) async fn sweep(s: Sweep) -> std::result::Result<Vec<DeadLink>, String> {
    use futures_util::StreamExt;
    let client = client().map_err(|e| e.to_string())?;
    let mut dead = s.immediate;
    // 3.26 (audit P9) — each distinct URL is probed once (a URL cited by 40
    // facts was probed 40 times), eight at a time; every citing location is
    // still reported. Order of the report follows the sweep order.
    let mut urls: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, url) in &s.web {
        if seen.insert(url.clone()) {
            urls.push(url.clone());
        }
    }
    let verdicts: std::collections::HashMap<String, Option<String>> = futures_util::stream::iter(urls)
        .map(|url| {
            let client = &client;
            async move {
                let v = check_web(client, &url).await;
                (url, v)
            }
        })
        .buffer_unordered(8)
        .collect()
        .await;
    for (loc, url) in s.web {
        if let Some(Some(reason)) = verdicts.get(&url) {
            dead.push(DeadLink { loc, origin: "web".into(), target: url, reason: reason.clone() });
        }
    }
    Ok(dead)
}

/// The report both surfaces print.
pub(crate) fn render(checked: usize, dead: &[DeadLink]) -> String {
    if dead.is_empty() {
        return format!("[/deadsources] checked {checked} source(s) — all resolve. No link rot.");
    }
    let mut s = format!("[/deadsources — {} dead of {checked} checked · re-source or /upgrade]\n", dead.len());
    for d in dead {
        s.push_str(&format!("· [{}] {}  {}  ({})\n", d.origin, d.reason, d.target, d.loc));
    }
    s
}

/// 3.24 ANSWER-F — the last sweep's result, `.inkhaven/deadsources-cache.json`,
/// so `research --check` can report dead sources without touching the network.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct DeadCache {
    pub checked_at: String,
    pub checked: usize,
    pub dead: Vec<DeadLink>,
}

impl DeadCache {
    fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join(".inkhaven").join("deadsources-cache.json")
    }

    pub(crate) fn load(layout: &ProjectLayout) -> Option<DeadCache> {
        let raw = std::fs::read_to_string(DeadCache::path(layout)).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub(crate) fn save(&self, layout: &ProjectLayout) -> Result<()> {
        let dir = layout.root.join(".inkhaven");
        std::fs::create_dir_all(&dir)?;
        crate::io_atomic::write(&DeadCache::path(layout), serde_json::to_string_pretty(self)?.as_bytes())?;
        Ok(())
    }
}

/// Run a sweep synchronously (the runtime is entered by `main`) and record it
/// in the cache. Shared by `--deadsources` and `--check --probe`.
pub(crate) fn probe_and_cache(layout: &ProjectLayout, s: Sweep) -> Result<DeadCache> {
    let checked = s.checked;
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = tx.send(sweep(s).await);
    });
    let dead = rx
        .blocking_recv()
        .map_err(|_| anyhow!("the dead-source sweep ended without a result (it panicked or was cancelled)"))?
        .map_err(|e| anyhow!("deadsources: {e}"))?;
    let cache = DeadCache { checked_at: chrono::Utc::now().to_rfc3339(), checked, dead };
    if let Err(e) = cache.save(layout) {
        tracing::warn!(target: "inkhaven::research", "deadsources cache not written: {e}");
    }
    Ok(cache)
}

/// `inkhaven research --deadsources [--json]` — the headless twin of
/// `/deadsources`. Prints the report (or a JSON object) and, like
/// `inkhaven docs links`, exits non-zero when anything is dead so it fits a CI
/// step. A corpus with no external sources is a clean pass, not an error.
pub(crate) fn deadsources_cli(layout: &ProjectLayout, store: &Store, json: bool) -> Result<()> {
    let h = Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?;
    let prov = super::provenance::Provenance::load(layout);
    let loc_of = |id: &str| {
        uuid::Uuid::parse_str(id)
            .ok()
            .and_then(|u| h.get(u))
            .map(|n| h.slug_path(n))
            .unwrap_or_else(|| id.to_string())
    };
    let s = collect(&prov, &layout.root, loc_of);
    let checked = s.checked;
    if checked == 0 {
        if json {
            println!("{}", serde_json::json!({ "checked": 0, "dead": [] }));
        } else {
            println!("No web or document sources to check — the corpus has no external links.");
        }
        return Ok(());
    }
    let dead = probe_and_cache(layout, s)?.dead;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "checked": checked, "dead": dead }))?
        );
    } else {
        print!("{}", render(checked, &dead));
        if !dead.is_empty() {
            println!();
        }
    }
    if !dead.is_empty() {
        bail!("{} dead source(s) of {checked} checked", dead.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;

    fn record(origin: &str, detail: &str) -> super::super::provenance::SourceRecord {
        super::super::provenance::SourceRecord {
            origin: origin.into(),
            detail: detail.into(),
            query: String::new(),
            thread: String::new(),
            created_at: "2026-01-01T00:00:00Z".into(),
            locus: String::new(),
            section: String::new(),
        }
    }

    #[test]
    fn collect_gathers_web_urls_and_missing_documents_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("present.pdf"), b"%PDF").unwrap();
        let mut prov = super::super::provenance::Provenance::default();
        prov.facts.insert("w1".into(), record("web", "Harbor (https://example.org/h), Ice (http://ice.example/1821)"));
        prov.facts.insert("d1".into(), record("document", "present.pdf"));
        prov.facts.insert("d2".into(), record("document", "gone.pdf"));
        prov.facts.insert("m1".into(), record("model", ""));
        prov.facts.insert("q1".into(), record("wikidata", "Q42"));
        let s = collect(&prov, dir.path(), |id| format!("facts/{id}"));
        assert_eq!(s.web, vec![
            ("facts/w1".to_string(), "https://example.org/h".to_string()),
            ("facts/w1".to_string(), "http://ice.example/1821".to_string()),
        ]);
        // Two documents examined, one already dead; model/wikidata never counted.
        assert_eq!(s.checked, 4);
        assert_eq!(s.immediate.len(), 1);
        assert_eq!(s.immediate[0].target, "gone.pdf");
        assert_eq!(s.immediate[0].reason, "file missing");
        assert_eq!(s.immediate[0].loc, "facts/d2");
    }

    #[test]
    fn collect_of_an_offline_corpus_has_nothing_to_check() {
        let dir = tempfile::tempdir().unwrap();
        let mut prov = super::super::provenance::Provenance::default();
        prov.facts.insert("m1".into(), record("model", ""));
        let s = collect(&prov, dir.path(), |id| id.to_string());
        assert_eq!(s.checked, 0);
        assert!(s.web.is_empty() && s.immediate.is_empty());
    }

    #[test]
    fn render_reports_each_dead_source_or_a_clean_pass() {
        assert_eq!(render(3, &[]), "[/deadsources] checked 3 source(s) — all resolve. No link rot.");
        let dead = vec![DeadLink {
            loc: "facts/harbor/freeze".into(),
            origin: "web".into(),
            target: "https://example.org/h".into(),
            reason: "HTTP 404".into(),
        }];
        let out = render(3, &dead);
        assert!(out.starts_with("[/deadsources — 1 dead of 3 checked"), "{out}");
        assert!(out.contains("· [web] HTTP 404  https://example.org/h  (facts/harbor/freeze)"), "{out}");
    }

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
