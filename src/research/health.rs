//! 3.27 RS-L — source health: retractions.
//!
//! `inkhaven sources health` and `/sources health` look every Sources-book
//! entry with a DOI up on OpenAlex (the host Inkhaven already calls; decision
//! D8 keeps it the only one) and read its `is_retracted` flag. OpenAlex
//! reports retractions, not errata or corrections, so a work is `retracted`
//! or `ok`; `erratum` is a status the author may set by hand and `sources
//! check` reports, but no lookup sets it.
//!
//! - Results are cached in `.inkhaven/source-health.json` for
//!   [`TTL_DAYS`]; `--refresh` looks everything up again.
//! - A retraction is written into the entry (`status`, `checked_at`), in
//!   place, keeping the author's layout. `ok` is written only to undo a
//!   retraction a lookup wrote (one with `checked_at`); an entry with no
//!   status stays untouched (the cache records the check), and a `retracted`
//!   or `erratum` set by hand (no `checked_at`) is the author's and is never
//!   downgraded (audit 3.27 P5, C17). An edit that would leave the entry
//!   unparseable is refused and reported (C3).
//! - One failed OpenAlex batch (a 400, a 429 after retries) is reported and
//!   the rest kept and cached (C2).
//! - Every paragraph that cites a retracted work, by a typed `@key` or
//!   through a cited fact sourced from it, gets a `source_retracted` Output
//!   row (Contradiction), anchored to it. Enter opens the fact card.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::manuscript as ms;
use crate::config::Config;
use crate::project::ProjectLayout;
use crate::sources::{BibEntry, SourceStatus};
use crate::store::hierarchy::Hierarchy;
use crate::store::{NodeKind, Store, SYSTEM_TAG_SOURCES};

/// Days a looked-up status stays fresh.
pub(crate) const TTL_DAYS: i64 = 30;
/// DOIs per OpenAlex request (its `filter=doi:a|b|…` limit is 50).
const BATCH: usize = 50;

/// One cached lookup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Checked {
    /// `retracted`, `ok`, or `unknown` (OpenAlex has no work with the DOI).
    pub status: String,
    /// RFC 3339.
    pub checked_at: String,
    #[serde(default)]
    pub openalex: String,
}

/// `.inkhaven/source-health.json`: lower-cased DOI → the last lookup.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Cache {
    #[serde(default)]
    pub dois: BTreeMap<String, Checked>,
}

impl Cache {
    fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join(".inkhaven").join("source-health.json")
    }

    pub(crate) fn load(layout: &ProjectLayout) -> Cache {
        std::fs::read_to_string(Cache::path(layout))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self, layout: &ProjectLayout) -> Result<()> {
        std::fs::create_dir_all(layout.root.join(".inkhaven"))?;
        crate::io_atomic::write(&Cache::path(layout), serde_json::to_string_pretty(self)?.as_bytes())?;
        Ok(())
    }

    /// The cached lookup, while fresh.
    pub(crate) fn fresh(&self, doi: &str, now: chrono::DateTime<chrono::Utc>) -> Option<&Checked> {
        let c = self.dois.get(doi)?;
        let at = chrono::DateTime::parse_from_rfc3339(&c.checked_at).ok()?;
        ((now - at.with_timezone(&chrono::Utc)).num_days() < TTL_DAYS).then_some(c)
    }
}

/// A DOI as Inkhaven compares it: trimmed, lower-cased, no resolver prefix
/// (`https://doi.org/`, `https://dx.doi.org/`, `doi:`).
pub(crate) fn norm_doi(d: &str) -> String {
    let mut d = d.trim().to_lowercase();
    for p in ["https://", "http://"] {
        if let Some(r) = d.strip_prefix(p) {
            d = r.to_string();
        }
    }
    for p in ["dx.doi.org/", "doi.org/", "doi:"] {
        if let Some(r) = d.strip_prefix(p) {
            d = r.trim().to_string();
        }
    }
    d
}

/// One Sources-book entry with its paragraph.
#[derive(Debug, Clone)]
pub(crate) struct SourceEntry {
    pub node: Uuid,
    pub entry: BibEntry,
}

impl SourceEntry {
    pub(crate) fn doi(&self) -> Option<String> {
        self.entry.doi.as_deref().map(norm_doi).filter(|d| !d.is_empty())
    }
}

/// Every valid entry in the Sources book.
pub(crate) fn source_entries(store: &Store, h: &Hierarchy) -> Vec<SourceEntry> {
    let Some(book) = h.iter().find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(SYSTEM_TAG_SOURCES)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for id in h.collect_subtree(book.id) {
        if h.get(id).is_none_or(|n| n.kind != NodeKind::Paragraph) {
            continue;
        }
        let Ok(Some(bytes)) = store.get_content(id) else { continue };
        let text = String::from_utf8_lossy(&bytes);
        let (_, body) = split_heading(&text);
        if let Some(entry) = BibEntry::from_hjson(body).filter(|e| e.is_valid()) {
            out.push(SourceEntry { node: id, entry });
        }
    }
    out
}

/// `(heading line incl. newline, HJSON body)` of a Sources paragraph.
fn split_heading(text: &str) -> (&str, &str) {
    if text.trim_start().starts_with("= ") {
        match text.find('\n') {
            Some(i) => (&text[..=i], &text[i + 1..]),
            None => (text, ""),
        }
    } else {
        ("", text)
    }
}

/// What a lookup learned. `asked` holds the DOIs whose request was answered
/// (found or not); a DOI in a failed batch is in neither map and is not
/// cached, so the next run asks again.
#[derive(Debug, Clone, Default)]
pub(crate) struct Found {
    /// `doi → (is_retracted, openalex id)`.
    pub hits: BTreeMap<String, (bool, String)>,
    pub asked: BTreeSet<String>,
    /// One line per failed batch.
    pub errors: Vec<String>,
}

impl Found {
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

/// The OpenAlex client: public addresses only, few redirects, a timeout.
fn openalex_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("inkhaven-research/1.0 (https://crates.io/crates/inkhaven)")
        .timeout(std::time::Duration::from_secs(30))
        .dns_resolver(super::netguard::public_resolver())
        .redirect(super::netguard::redirect_policy(3))
        .build()
        .map_err(|e| anyhow!("http client: {e}"))
}

/// Largest OpenAlex answer read (a 50-work page is a few KB).
const MAX_BODY: usize = 4 * 1024 * 1024;

/// GET one URL as JSON, retrying a 429 / 503 with backoff. `Ok(None)` is a
/// 404 (no such work).
async fn get_json(client: &reqwest::Client, url: reqwest::Url) -> Result<Option<serde_json::Value>> {
    use futures_util::StreamExt;
    let mut wait = std::time::Duration::from_millis(1000);
    for attempt in 0..4 {
        let resp = client.get(url.clone()).send().await.map_err(|e| anyhow!("openalex request: {e}"))?;
        let st = resp.status();
        if (st.as_u16() == 429 || st.as_u16() == 503) && attempt < 3 {
            tokio::time::sleep(wait).await;
            wait *= 2;
            continue;
        }
        if st.as_u16() == 404 {
            return Ok(None);
        }
        let resp = resp.error_for_status().map_err(|e| anyhow!("openalex: {e}"))?;
        if resp.content_length().is_some_and(|n| n as usize > MAX_BODY) {
            return Err(anyhow!("openalex: answer too large"));
        }
        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| anyhow!("openalex read: {e}"))?;
            if buf.len() + chunk.len() > MAX_BODY {
                return Err(anyhow!("openalex: answer too large"));
            }
            buf.extend_from_slice(&chunk);
        }
        return serde_json::from_slice(&buf).map(Some).map_err(|e| anyhow!("openalex decode: {e}"));
    }
    Err(anyhow!("openalex: still rate-limited after retries"))
}

/// Look DOIs up, in batches of [`BATCH`]. A DOI with a `,` or `|` (which the
/// batch filter cannot carry) is looked up alone by its `/works/doi:` path.
/// A failed batch is recorded and the rest go on.
pub(crate) async fn lookup(cfg: crate::config::ScholarlyConfig, dois: Vec<String>) -> Result<Found> {
    let client = openalex_client()?;
    let mut out = Found::new();
    let (odd, plain): (Vec<String>, Vec<String>) = dois.into_iter().partition(|d| d.contains(',') || d.contains('|'));
    let mailto = cfg.mailto.trim().to_string();
    let mut first = true;
    for batch in plain.chunks(BATCH) {
        if !first {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
        first = false;
        let mut url = reqwest::Url::parse("https://api.openalex.org/works").expect("static url");
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("filter", &format!("doi:{}", batch.join("|")));
            q.append_pair("per_page", &batch.len().max(1).to_string());
            q.append_pair("select", "id,doi,is_retracted");
            if !mailto.is_empty() {
                q.append_pair("mailto", &mailto);
            }
        }
        match get_json(&client, url).await {
            Ok(json) => {
                if let Some(json) = json {
                    out.hits.extend(parse_lookup(&json));
                }
                out.asked.extend(batch.iter().cloned());
            }
            Err(e) => out.errors.push(format!("{} DOI(s): {e}", batch.len())),
        }
    }
    for d in odd {
        let mut url = reqwest::Url::parse("https://api.openalex.org/works").expect("static url");
        url.path_segments_mut().expect("http url").push(&format!("doi:{d}"));
        if !mailto.is_empty() {
            url.query_pairs_mut().append_pair("mailto", &mailto);
        }
        match get_json(&client, url).await {
            Ok(json) => {
                if let Some(work) = json {
                    out.hits.extend(parse_lookup(&serde_json::json!({ "results": [work] })));
                }
                out.asked.insert(d);
            }
            Err(e) => out.errors.push(format!("{d}: {e}")),
        }
    }
    if out.asked.is_empty() && !out.errors.is_empty() {
        return Err(anyhow!("{}", out.errors.join("; ")));
    }
    Ok(out)
}

/// The `results` of a lookup, by normalised DOI. Pure.
pub(crate) fn parse_lookup(json: &serde_json::Value) -> BTreeMap<String, (bool, String)> {
    let mut out = BTreeMap::new();
    for w in json.get("results").and_then(|r| r.as_array()).into_iter().flatten() {
        let Some(doi) = w.get("doi").and_then(|d| d.as_str()).map(norm_doi) else { continue };
        let retracted = w.get("is_retracted").and_then(|b| b.as_bool()).unwrap_or(false);
        let id = w.get("id").and_then(|i| i.as_str()).unwrap_or("").trim_start_matches("https://openalex.org/").to_string();
        out.insert(doi, (retracted, id));
    }
    out
}

/// One retracted work and who cites it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Retracted {
    pub key: String,
    pub title: String,
    pub doi: String,
    /// `(paragraph, slug path, how: "@key" | fact path)`.
    pub cited_by: Vec<(Uuid, String, String)>,
}

/// What a run found.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Report {
    pub sources: usize,
    pub with_doi: usize,
    pub looked_up: usize,
    pub from_cache: usize,
    /// DOIs OpenAlex has no work for.
    pub unknown: Vec<String>,
    pub retracted: Vec<Retracted>,
    /// Entries whose `status` was written (`key: old → new`).
    pub updated: Vec<String>,
    /// Entries marked `erratum` by hand.
    pub erratum: Vec<String>,
    /// Entries whose status could not be written (the edit would have broken
    /// the entry's HJSON): `@key: why`.
    pub skipped: Vec<String>,
    pub rows: usize,
    /// Set when no lookup could be made (scholarly sources off, or the
    /// network failed); the counts are then the cache's.
    pub offline: Option<String>,
}

/// Every manuscript paragraph that cites each DOI: through a typed `@key` of
/// an entry with that DOI, or a cited fact whose provenance names it.
pub(crate) fn citing_paragraphs(
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    entries: &[SourceEntry],
    dois: &BTreeSet<String>,
) -> BTreeMap<String, Vec<(Uuid, String, String)>> {
    let mut out: BTreeMap<String, Vec<(Uuid, String, String)>> = BTreeMap::new();
    // A `key:<k>` id (a retraction set by hand on an entry with no DOI) is
    // found by its typed `@k` (audit 3.27 C17).
    let key_doi: BTreeMap<&str, String> = entries
        .iter()
        .filter_map(|e| {
            let by_key = format!("key:{}", e.entry.key);
            e.doi().filter(|d| dois.contains(d)).or_else(|| dois.contains(&by_key).then_some(by_key)).map(|d| (e.entry.key.as_str(), d))
        })
        .collect();
    for book in ms::user_books(h) {
        for id in h.collect_subtree(book) {
            let Some(node) = h.get(id).filter(|n| n.kind == NodeKind::Paragraph) else { continue };
            if key_doi.is_empty() {
                break;
            }
            let text = ms::paragraph_text(store, layout, node).unwrap_or_default();
            for key in crate::sources::extract_cite_keys(&text) {
                if let Some(d) = key_doi.get(key.as_str()) {
                    let list = out.entry(d.clone()).or_default();
                    if !list.iter().any(|(p, _, _)| *p == id) {
                        list.push((id, h.slug_path(node), format!("@{key}")));
                    }
                }
            }
        }
    }
    let prov = super::provenance::Provenance::load(layout);
    if let Ok(edges) = store.edges_of_kind(crate::storage::edge_store::EdgeKind::Cites) {
        for e in edges {
            let (crate::storage::edge_store::EndpointRef::Node(para), crate::storage::edge_store::EndpointRef::Node(fact)) = (&e.src, &e.dst) else { continue };
            let Some(rec) = prov.for_node(&fact.to_string()) else { continue };
            let Some((Some(doi), _)) = ms::source_matchers(&rec.detail) else { continue };
            let doi = norm_doi(&doi);
            if !dois.contains(&doi) {
                continue;
            }
            let (Some(pn), Some(fnode)) = (h.get(*para), h.get(*fact)) else { continue };
            let list = out.entry(doi).or_default();
            if !list.iter().any(|(p, _, _)| p == para) {
                list.push((*para, h.slug_path(pn), h.slug_path(fnode)));
            }
        }
    }
    out
}

/// The rows a run posts: one per (retracted work, citing paragraph). Pure.
pub(crate) fn rows(store: &Store, retracted: &[Retracted], facts: &BTreeMap<(Uuid, String), Uuid>) -> Vec<crate::pane::output::reconcile::Row> {
    use crate::pane::output::{reconcile::Row, Severity};
    let mut out = Vec::new();
    for r in retracted {
        for (para, path, how) in &r.cited_by {
            let fp = store.get_content(*para).ok().flatten().map(|b| crate::editorial::text_fp(&String::from_utf8_lossy(&b)));
            let mut meta = serde_json::json!({
                "text": format!("✗ @{} “{}” is retracted (OpenAlex) — cited in {path} via {how}", r.key, r.title),
                "doi": r.doi,
                "key": r.key,
                "via": how,
                "cited_paragraph": para.to_string(),
                "category": "source_health",
            });
            if let Some(fact) = facts.get(&(*para, r.doi.clone())) {
                meta["target_paragraph"] = serde_json::json!(fact.to_string());
            }
            out.push(Row {
                key: format!("source_retracted:{}:{para}", r.doi),
                anchor: Some(*para),
                anchor_fp: fp,
                severity: Severity::Contradiction,
                metadata: meta,
            });
        }
    }
    out
}

/// Write `status` and `checked_at` into an entry's paragraph, in place.
fn write_status(store: &Store, h: &Hierarchy, node: Uuid, status: &str, day: &str) -> Result<()> {
    let n = h.get(node).ok_or_else(|| anyhow!("source paragraph {node} not found"))?;
    let Some(bytes) = store.get_content(node).map_err(|e| anyhow!("{e}"))? else {
        return Err(anyhow!("source paragraph {node} has no content"));
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (head, body) = split_heading(&text);
    let body = crate::sources::set_hjson_field_checked(body, "status", status).map_err(|e| anyhow!("{e}"))?;
    let body = crate::sources::set_hjson_field_checked(&body, "checked_at", day).map_err(|e| anyhow!("{e}"))?;
    let new = format!("{head}{body}");
    if let Some(rel) = &n.file {
        crate::io_atomic::write(&store.project_root().join(rel), new.as_bytes())?;
    }
    let mut node_mut = n.clone();
    store.update_paragraph_content(&mut node_mut, new.as_bytes()).map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

/// A DOI → `(is_retracted, OpenAlex id)` lookup result.

/// The DOIs a run would look up: every entry's, or only those the cache has
/// no fresh answer for.
pub(crate) fn pending(layout: &ProjectLayout, store: &Store, refresh: bool) -> Vec<String> {
    let Ok(h) = Hierarchy::load(store) else { return Vec::new() };
    let cache = Cache::load(layout);
    let now = chrono::Utc::now();
    let dois: BTreeSet<String> = source_entries(store, &h).iter().filter_map(SourceEntry::doi).collect();
    dois.into_iter().filter(|d| refresh || cache.fresh(d, now).is_none()).collect()
}

/// The run, headless: look up what the cache lacks (or everything,
/// `refresh`) and finish. `offline` skips the network.
pub(crate) fn run(layout: &ProjectLayout, cfg: &Config, store: &Store, refresh: bool, offline: bool) -> Result<Report> {
    run_with(layout, cfg, store, refresh, offline, |sc, ask| {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _ = tx.send(lookup(sc, ask).await);
        });
        rx.blocking_recv().map_err(|_| anyhow!("the OpenAlex lookup ended without a result"))?
    })
}

/// The run with the lookup supplied (the research console runs it on a task
/// and hands the answer back): record what was found, write changed
/// statuses, post the rows.
pub(crate) fn run_with(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    refresh: bool,
    offline: bool,
    look: impl FnOnce(crate::config::ScholarlyConfig, Vec<String>) -> Result<Found>,
) -> Result<Report> {
    let h = Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?;
    let entries = source_entries(store, &h);
    let now = chrono::Utc::now();
    let mut cache = Cache::load(layout);
    let mut rep = Report { sources: entries.len(), ..Report::default() };
    let dois: BTreeSet<String> = entries.iter().filter_map(SourceEntry::doi).collect();
    rep.with_doi = dois.len();
    let pending: Vec<String> = dois.iter().filter(|d| refresh || cache.fresh(d, now).is_none()).cloned().collect();
    rep.from_cache = dois.len() - pending.len();
    if !pending.is_empty() {
        if offline {
            rep.offline = Some("not looked up (offline run)".into());
        } else if !super::scholarly::available(&cfg.research.scholarly) {
            rep.offline = Some("research.scholarly.enabled is off — the cache's statuses only".into());
        } else {
            match look(cfg.research.scholarly.clone(), pending.clone()) {
                Ok(found) => {
                    // Only what was asked and answered is cached: a DOI in a
                    // failed batch, or one added while the lookup ran (the
                    // TUI's list is taken when it starts), is asked next run.
                    for d in pending.iter().filter(|d| found.asked.contains(*d)) {
                        let (status, id) = match found.hits.get(d) {
                            Some((true, id)) => ("retracted", id.clone()),
                            Some((false, id)) => ("ok", id.clone()),
                            None => ("unknown", String::new()),
                        };
                        cache.dois.insert(d.clone(), Checked { status: status.into(), checked_at: now.to_rfc3339(), openalex: id });
                    }
                    rep.looked_up = found.asked.len();
                    if !found.errors.is_empty() {
                        rep.offline = Some(format!(
                            "{} OpenAlex request(s) failed ({}) — those DOIs are asked again next run",
                            found.errors.len(),
                            found.errors.join("; ")
                        ));
                    }
                    cache.save(layout)?;
                }
                Err(e) => rep.offline = Some(format!("OpenAlex unreachable ({e}) — the cache's statuses only")),
            }
        }
    }
    let day = now.format("%Y-%m-%d").to_string();
    let mut retracted_dois: BTreeSet<String> = BTreeSet::new();
    for e in &entries {
        let manual = e.entry.status.as_deref().and_then(SourceStatus::parse);
        if manual == Some(SourceStatus::Erratum) {
            rep.erratum.push(e.entry.key.clone());
        }
        let Some(doi) = e.doi() else {
            if manual == Some(SourceStatus::Retracted) {
                // A status set by hand on an entry with no DOI still counts.
                retracted_dois.insert(format!("key:{}", e.entry.key));
            }
            continue;
        };
        let found = cache.dois.get(&doi).map(|c| c.status.as_str());
        // A status a lookup wrote carries `checked_at`; one without it is the
        // author's and is never downgraded.
        let by_lookup = e.entry.checked_at.as_deref().is_some_and(|c| !c.trim().is_empty());
        let write = match found {
            Some("retracted") => manual != Some(SourceStatus::Retracted),
            // `ok` only undoes a retraction a lookup wrote.
            Some("ok") => manual == Some(SourceStatus::Retracted) && by_lookup,
            _ => false,
        };
        if found == Some("unknown") {
            rep.unknown.push(doi.clone());
        }
        let mut now_retracted = found == Some("retracted") || manual == Some(SourceStatus::Retracted);
        if write {
            let s = found.unwrap_or_default();
            match write_status(store, &h, e.node, s, &day) {
                Ok(()) => {
                    rep.updated.push(format!("{}: {} → {s}", e.entry.key, e.entry.status.as_deref().unwrap_or("—")));
                    if s == "ok" {
                        now_retracted = false;
                    }
                }
                Err(err) => rep.skipped.push(format!("@{}: {err}", e.entry.key)),
            }
        }
        if now_retracted {
            retracted_dois.insert(doi);
        }
    }
    // Who cites them.
    let citing = citing_paragraphs(store, layout, &h, &entries, &retracted_dois);
    let mut facts: BTreeMap<(Uuid, String), Uuid> = BTreeMap::new();
    let prov = super::provenance::Provenance::load(layout);
    if let Ok(edges) = store.edges_of_kind(crate::storage::edge_store::EdgeKind::Cites) {
        for e in edges {
            let (crate::storage::edge_store::EndpointRef::Node(para), crate::storage::edge_store::EndpointRef::Node(fact)) = (&e.src, &e.dst) else { continue };
            if let Some((Some(doi), _)) = prov.for_node(&fact.to_string()).and_then(|r| ms::source_matchers(&r.detail)) {
                facts.entry((*para, norm_doi(&doi))).or_insert(*fact);
            }
        }
    }
    for d in &retracted_dois {
        let (key, title, doi) = match d.strip_prefix("key:") {
            Some(k) => {
                let e = entries.iter().find(|e| e.entry.key == k);
                (k.to_string(), e.map(|e| e.entry.title.clone()).unwrap_or_default(), String::new())
            }
            None => {
                let e = entries.iter().find(|e| e.doi().as_deref() == Some(d.as_str()));
                (e.map(|e| e.entry.key.clone()).unwrap_or_default(), e.map(|e| e.entry.title.clone()).unwrap_or_default(), d.clone())
            }
        };
        let cited_by = citing.get(d).cloned().unwrap_or_default();
        rep.retracted.push(Retracted { key, title, doi, cited_by });
    }
    let rows = rows(store, &rep.retracted, &facts);
    rep.rows = match crate::pane::output::reconcile::store_for(&layout.root) {
        Some(out) => crate::pane::output::reconcile::reconcile_in(&out, crate::pane::output::kinds::SOURCE_RETRACTED, rows, |_| true),
        None => 0,
    };
    Ok(rep)
}

/// How many sources the cache and the entries call retracted — no network,
/// for `research --check`. Every retracted source counts, cited or not (a
/// gate on the bibliography); `sources health` exits 1 only for a cited one
/// (a gate on the manuscript) — audit 3.27 C18.
pub(crate) fn retracted_count(layout: &ProjectLayout, store: &Store) -> usize {
    let Ok(h) = Hierarchy::load(store) else { return 0 };
    let cache = Cache::load(layout);
    source_entries(store, &h)
        .iter()
        .filter(|e| {
            let manual = e.entry.status.as_deref().and_then(SourceStatus::parse) == Some(SourceStatus::Retracted);
            let cached = e.doi().and_then(|d| cache.dois.get(&d)).map(|c| c.status.as_str());
            // As `run` decides: the lookup's retraction, or the entry's own
            // (a hand-set one is never overridden by `ok` or `unknown`).
            let by_lookup = e.entry.checked_at.as_deref().is_some_and(|c| !c.trim().is_empty());
            cached == Some("retracted") || (manual && !(cached == Some("ok") && by_lookup))
        })
        .count()
}

pub(crate) fn render(r: &Report) -> String {
    let mut s = format!(
        "sources health — {} source(s), {} with a DOI · {} looked up on OpenAlex, {} from the cache\n",
        r.sources, r.with_doi, r.looked_up, r.from_cache
    );
    if let Some(why) = &r.offline {
        s.push_str(&format!("  {why}\n"));
    }
    if r.retracted.is_empty() {
        s.push_str("\nNo retracted source.\n");
    } else {
        s.push_str(&format!("\nRetracted ({}):\n", r.retracted.len()));
        for x in &r.retracted {
            let doi = if x.doi.is_empty() { "status set by hand".to_string() } else { format!("doi:{}", x.doi) };
            s.push_str(&format!("  ✗ @{}  “{}”  ({doi})\n", x.key, x.title));
            if x.cited_by.is_empty() {
                s.push_str("      cited nowhere in the manuscript\n");
            }
            for (_, path, how) in &x.cited_by {
                s.push_str(&format!("      cited in {path}  via {how}\n"));
            }
        }
    }
    if !r.erratum.is_empty() {
        s.push_str(&format!("\nErratum (set by hand): {}\n", r.erratum.iter().map(|k| format!("@{k}")).collect::<Vec<_>>().join(", ")));
    }
    if !r.unknown.is_empty() {
        s.push_str(&format!("\nNot in OpenAlex ({}): {}\n", r.unknown.len(), r.unknown.join(", ")));
    }
    if !r.updated.is_empty() {
        s.push_str(&format!("\nStatus written into {} entr(ies):\n", r.updated.len()));
        for u in &r.updated {
            s.push_str(&format!("  {u}\n"));
        }
    }
    if !r.skipped.is_empty() {
        s.push_str(&format!("\nStatus NOT written into {} entr(ies) — set it by hand:\n", r.skipped.len()));
        for u in &r.skipped {
            s.push_str(&format!("  {u}\n"));
        }
    }
    if r.rows > 0 {
        s.push_str(&format!("\n{} `source_retracted` row(s) in the Output pane, one per citing paragraph.\n", r.rows));
    }
    s
}

/// `inkhaven sources health [--refresh] [--offline] [--json]` — exits 1 when
/// a cited source is retracted.
pub(crate) fn health_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, refresh: bool, offline: bool, json: bool) -> Result<()> {
    let r = run(layout, cfg, store, refresh, offline)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
    } else {
        print!("{}", render(&r));
    }
    if r.retracted.iter().any(|x| !x.cited_by.is_empty()) {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dois_normalise_and_lookups_parse() {
        assert_eq!(norm_doi(" https://doi.org/10.1000/ABC "), "10.1000/abc");
        assert_eq!(norm_doi("doi:10.1/x"), "10.1/x");
        // Audit 3.27 C20: every resolver form compares equal.
        assert_eq!(norm_doi("https://dx.doi.org/10.1/X"), "10.1/x");
        assert_eq!(norm_doi("http://doi.org/10.1/x"), "10.1/x");
        assert_eq!(norm_doi("DOI: 10.1/x"), "10.1/x");
        let json = serde_json::json!({"results": [
            {"id": "https://openalex.org/W1", "doi": "https://doi.org/10.1/A", "is_retracted": true},
            {"id": "https://openalex.org/W2", "doi": "https://doi.org/10.1/b", "is_retracted": false},
            {"id": "https://openalex.org/W3"}
        ]});
        let m = parse_lookup(&json);
        assert_eq!(m.get("10.1/a"), Some(&(true, "W1".to_string())));
        assert_eq!(m.get("10.1/b"), Some(&(false, "W2".to_string())));
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn the_cache_goes_stale_after_its_ttl() {
        let now = chrono::Utc::now();
        let mut c = Cache::default();
        c.dois.insert("a".into(), Checked { status: "ok".into(), checked_at: now.to_rfc3339(), openalex: String::new() });
        let old = now - chrono::Duration::days(TTL_DAYS + 1);
        c.dois.insert("b".into(), Checked { status: "ok".into(), checked_at: old.to_rfc3339(), openalex: String::new() });
        assert!(c.fresh("a", now).is_some());
        assert!(c.fresh("b", now).is_none());
        assert!(c.fresh("c", now).is_none());
    }

    #[test]
    fn a_heading_is_kept_apart_from_the_entry_body() {
        assert_eq!(split_heading("= smith\n{ key: smith }\n"), ("= smith\n", "{ key: smith }\n"));
        assert_eq!(split_heading("{ key: smith }"), ("", "{ key: smith }"));
    }
}
