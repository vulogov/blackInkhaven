//! READ-A — `/fulltext`: fetch the **open-access** text of a paper and ingest it
//! as a research source.
//!
//! A target is a DOI, an OpenAlex work id (`W…`), an arXiv id or a title. The
//! work is resolved on OpenAlex (an arXiv id on arXiv), and its legal copy is
//! chosen by [`oa_copy`]: the arXiv PDF, OpenAlex's `best_oa_location.pdf_url`,
//! or (decision D2) the OA landing page read as HTML. A work with no
//! open-access copy is reported with its landing page and **nothing is
//! fetched** (D1): no proxy, no shadow library, not configurable.
//!
//! Every download goes through `netguard` (each hop public, at most
//! [`MAX_REDIRECTS`] redirects), is capped at the import cap, and a PDF must
//! carry the `%PDF-` magic. The file is cached under `.inkhaven/fulltext/` so a
//! re-run reads the disk instead of the network, then extracted with the
//! guarded `imports::read_source` and embedded through the shared
//! [`imports::ingest_chunks`] path with `origin: fulltext`.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::json;

use super::imports;
use super::scholarly::{self, Paper};
use crate::config::{Config, ScholarlyConfig};
use crate::project::ProjectLayout;
use crate::store::Store;

/// Redirect hops allowed on a download (each re-checked by `netguard`).
pub(super) const MAX_REDIRECTS: usize = 5;
/// The cap on an HTML (landing page) download.
const MAX_HTML_BYTES: u64 = 16 * 1024 * 1024;
/// The `%PDF-` header may sit anywhere in the first KiB (PDF 1.7 § 7.5.2).
const PDF_MAGIC_WINDOW: usize = 1024;

/// What the user asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    Doi(String),
    OpenAlex(String),
    Arxiv(String),
    Title(String),
}

/// Classify a `/fulltext` argument. URL forms (`https://doi.org/…`,
/// `https://openalex.org/W…`, `https://arxiv.org/abs/…`) and prefixes (`doi:`,
/// `arxiv:`) are accepted; anything else is a title search.
pub(super) fn parse_target(raw: &str) -> Target {
    let t = raw.trim();
    let lower = t.to_ascii_lowercase();
    for prefix in ["https://doi.org/", "http://doi.org/", "https://dx.doi.org/", "doi:"] {
        if lower.starts_with(prefix) {
            return Target::Doi(t[prefix.len()..].trim().to_string());
        }
    }
    if lower.starts_with("10.") && t.contains('/') && !t.contains(char::is_whitespace) {
        return Target::Doi(t.to_string());
    }
    for prefix in ["https://openalex.org/works/", "http://openalex.org/works/", "https://openalex.org/", "http://openalex.org/"] {
        if lower.starts_with(prefix) {
            let id = t[prefix.len()..].split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
            return Target::OpenAlex(id.to_ascii_uppercase());
        }
    }
    if is_openalex_id(t) {
        return Target::OpenAlex(t.to_ascii_uppercase());
    }
    for prefix in ["https://arxiv.org/abs/", "http://arxiv.org/abs/", "https://arxiv.org/pdf/", "arxiv:"] {
        if lower.starts_with(prefix) {
            let id = t[prefix.len()..].split(['?', '#']).next().unwrap_or("").trim().trim_end_matches('/');
            return Target::Arxiv(id.trim_end_matches(".pdf").to_string());
        }
    }
    if is_arxiv_id(t) {
        return Target::Arxiv(t.to_string());
    }
    Target::Title(t.to_string())
}

fn is_openalex_id(t: &str) -> bool {
    let mut c = t.chars();
    matches!(c.next(), Some('W' | 'w')) && t.len() > 3 && c.all(|ch| ch.is_ascii_digit())
}

/// New-style `2101.01234` / `2101.01234v2`, or old-style `hep-th/9901001`.
pub(super) fn is_arxiv_id(t: &str) -> bool {
    static NEW: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\d{4}\.\d{4,5}(v\d+)?$").unwrap());
    static OLD: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^[a-z\-]+(\.[A-Z]{2})?/\d{7}(v\d+)?$").unwrap());
    NEW.is_match(t) || OLD.is_match(t)
}

/// How a copy is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Pdf,
    Html,
}

impl Format {
    pub(super) fn label(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Html => "html",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Html => "txt",
        }
    }
}

/// The legal copy chosen for a paper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OaCopy {
    pub url: String,
    pub format: Format,
    pub license: String,
    pub version: String,
}

/// Choose the open-access copy of a paper, or `None` when there is none (D1).
/// Order: arXiv's own PDF, OpenAlex's OA PDF, an arXiv DOI's PDF, then the OA
/// landing page as HTML (D2 — sections, no pages).
pub(super) fn oa_copy(p: &Paper) -> Option<OaCopy> {
    let arxiv_pdf = |id: &str| OaCopy {
        url: format!("https://arxiv.org/pdf/{id}"),
        format: Format::Pdf,
        license: String::new(),
        version: "submittedVersion".to_string(),
    };
    if p.source == "arxiv" && !p.id.is_empty() {
        return Some(arxiv_pdf(&p.id));
    }
    let oa = p.oa.as_ref();
    if let Some(o) = oa.filter(|o| !o.pdf_url.is_empty()) {
        return Some(OaCopy {
            url: o.pdf_url.clone(),
            format: Format::Pdf,
            license: o.license.clone(),
            version: o.version.clone(),
        });
    }
    // arXiv mints DOIs `10.48550/arXiv.<id>`; that copy is open by definition.
    let doi_lc = p.doi.to_ascii_lowercase();
    if let Some(id) = doi_lc.strip_prefix("10.48550/arxiv.") {
        return Some(arxiv_pdf(&p.doi[p.doi.len() - id.len()..]));
    }
    oa.filter(|o| !o.landing_page_url.is_empty()).map(|o| OaCopy {
        url: o.landing_page_url.clone(),
        format: Format::Html,
        license: o.license.clone(),
        version: o.version.clone(),
    })
}

/// `true` when `bytes` carries the PDF header in its first KiB.
pub(super) fn is_pdf(bytes: &[u8]) -> bool {
    let window = &bytes[..bytes.len().min(PDF_MAGIC_WINDOW)];
    window.windows(5).any(|w| w == b"%PDF-")
}

/// The cache directory, `<project>/.inkhaven/fulltext`.
pub(super) fn cache_dir(root: &Path) -> PathBuf {
    root.join(".inkhaven").join("fulltext")
}

/// The cache file stem: the slug of the paper's identifier (`doi-10-…`,
/// `arxiv-2101-01234`), not its cite key — two papers can share `smith2020`,
/// two identifiers cannot — plus a short hash of the identifier itself, since
/// the slug folds `.`, `_`, `/` and `-` together (`10.1/a.b` and `10.1/a_b`)
/// and is cut at 120 characters.
pub(super) fn cache_stem(p: &Paper) -> String {
    let s = legacy_stem(p);
    format!("{s}-{:08x}", fnv1a(p.cite_detail().to_lowercase().as_bytes()))
}

/// The stem 3.25's first builds used; a file cached under it is still read.
fn legacy_stem(p: &Paper) -> String {
    let s = slug::slugify(p.cite_detail());
    let s: String = s.chars().take(120).collect();
    if s.is_empty() { "paper".to_string() } else { s }
}

fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))
}

fn cache_path(root: &Path, p: &Paper, f: Format) -> PathBuf {
    let path = cache_dir(root).join(format!("{}.{}", cache_stem(p), f.ext()));
    let legacy = cache_dir(root).join(format!("{}.{}", legacy_stem(p), f.ext()));
    if !path.exists() && legacy.exists() { legacy } else { path }
}

/// The research-source name an ingest is recorded under (stable per paper, so
/// a re-run replaces the earlier chunks).
pub(super) fn source_name(p: &Paper) -> String {
    let title: String = p.title.chars().take(80).collect();
    let title = if p.title.chars().count() > 80 { format!("{}…", title.trim_end()) } else { title };
    format!("{} ({})", title.trim(), p.cite_detail())
}

/// A paper whose text was read (from the network or the cache).
#[derive(Debug, Clone)]
pub(super) struct Fetched {
    pub paper: Paper,
    pub copy: OaCopy,
    /// The cached file (absolute).
    pub cache: PathBuf,
    pub text: String,
    /// READ-B — the PDF's text page by page (empty for an HTML version).
    pub pages: Vec<String>,
    pub from_cache: bool,
}

/// The result of [`acquire`].
#[derive(Debug, Clone)]
pub(super) enum Acquired {
    Read(Box<Fetched>),
    /// The work has no open-access copy; nothing was fetched.
    Closed(Paper),
}

/// Resolve a target to a paper.
pub(super) async fn resolve(cfg: ScholarlyConfig, target: Target) -> Result<Paper> {
    match target {
        Target::Doi(d) => scholarly::work_by_doi(cfg, d).await,
        Target::OpenAlex(w) => {
            let id = w.clone();
            scholarly::works_by_ids(cfg, vec![w], 1)
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("no OpenAlex work {id}"))
        }
        Target::Arxiv(a) => scholarly::arxiv_by_id(a).await,
        Target::Title(t) => scholarly::openalex(cfg, t).await,
    }
}

/// Resolve, choose the OA copy, download it (or reuse the cache) and extract
/// its text. Owned args so it can be spawned.
pub(super) async fn acquire(cfg: ScholarlyConfig, root: PathBuf, target: String) -> Result<Acquired, String> {
    let paper = resolve(cfg, parse_target(&target)).await.map_err(|e| e.to_string())?;
    acquire_paper(root, paper).await
}

/// READ-F — [`acquire`] for a paper already resolved (a snowball neighbour):
/// choose the OA copy, download it (or reuse the cache) and extract its text.
pub(super) async fn acquire_paper(root: PathBuf, paper: Paper) -> Result<Acquired, String> {
    let Some(mut copy) = oa_copy(&paper) else {
        return Ok(Acquired::Closed(paper));
    };
    let has = |p: &Path| std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false);
    // A landing page that turned out to serve the PDF itself was cached as one.
    if copy.format == Format::Html && has(&cache_path(&root, &paper, Format::Pdf)) {
        copy.format = Format::Pdf;
    }
    let mut cache = cache_path(&root, &paper, copy.format);
    let cached = has(&cache);
    if !cached {
        let bytes = match copy.format {
            Format::Pdf => {
                let b = download(&copy.url, imports::MAX_PDF_BYTES).await?;
                if !is_pdf(&b) {
                    return Err(format!(
                        "{} is not a PDF (the host served a page instead — open it in a browser)",
                        copy.url
                    ));
                }
                b
            }
            Format::Html => {
                // OpenAlex's `oa_url` (used when there is no best location)
                // is often the PDF itself: sniff before reading it as a page.
                let b = download(&copy.url, imports::MAX_PDF_BYTES).await?;
                if is_pdf(&b) {
                    copy.format = Format::Pdf;
                    cache = cache_path(&root, &paper, Format::Pdf);
                    b
                } else if b.len() as u64 > MAX_HTML_BYTES {
                    return Err(too_large(&copy.url, MAX_HTML_BYTES));
                } else {
                    let html = crate::research::web::decode_text_body(&b, None);
                    super::web::html_to_text(&html).into_bytes()
                }
            }
        };
        std::fs::create_dir_all(cache_dir(&root)).map_err(|e| format!("create cache: {e}"))?;
        crate::io_atomic::write(&cache, &bytes).map_err(|e| format!("write {}: {e}", cache.display()))?;
    }
    let (text, pages) = match copy.format {
        Format::Pdf => {
            let path = cache.clone();
            let pages = tokio::task::spawn_blocking(move || imports::read_pdf_pages(&path))
                .await
                .map_err(|e| format!("extract task: {e}"))?
                .map_err(|e| e.to_string())?;
            (pages.join("\n\n"), pages)
        }
        Format::Html => {
            let t = std::fs::read_to_string(&cache).map_err(|e| format!("read {}: {e}", cache.display()))?;
            (t, Vec::new())
        }
    };
    if text.trim().is_empty() {
        return Err(format!(
            "no text in {} (a scanned PDF has no text layer) — cached at {}",
            copy.url,
            cache.display()
        ));
    }
    Ok(Acquired::Read(Box::new(Fetched { paper, copy, cache, text, pages, from_cache: cached })))
}

/// Download `url` through `netguard`, failing (not truncating) past `max`
/// bytes — half a PDF is no PDF.
async fn download(url: &str, max: u64) -> Result<Vec<u8>, String> {
    use futures_util::StreamExt;
    super::netguard::check_public_url(url).await.map_err(|e| format!("{url}: {e}"))?;
    let client = reqwest::Client::builder()
        .user_agent("inkhaven-research/1.0 (https://crates.io/crates/inkhaven)")
        .timeout(std::time::Duration::from_secs(120))
        .redirect(super::netguard::redirect_policy(MAX_REDIRECTS))
        .dns_resolver(super::netguard::public_resolver())
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let resp = client.get(url).send().await.map_err(|e| format!("{url}: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("{url}: HTTP {status}"));
    }
    if resp.content_length().is_some_and(|n| n > max) {
        return Err(too_large(url, max));
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("{url}: body read: {e}"))?;
        if buf.len() as u64 + chunk.len() as u64 > max {
            return Err(too_large(url, max));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn too_large(url: &str, max: u64) -> String {
    format!("{url}: larger than the {} MiB cap", max / (1024 * 1024))
}

/// What an ingest did.
#[derive(Debug, Clone)]
pub(super) struct Ingested {
    pub name: String,
    pub chunks: usize,
    /// The cite key, when auto-cite is on; `cite_new` says whether the entry
    /// was created now (false = it was already in the Sources book).
    pub cite_key: Option<String>,
    pub cite_new: bool,
    /// READ-B — the printed page range the chunks cover (PDF only).
    pub page_range: Option<(u32, u32)>,
    /// READ-B — how many reference-list lines were left out of the chunks.
    pub reference_lines_dropped: usize,
    /// READ-B — distinct section labels seen.
    pub sections: usize,
}

/// Embed a fetched paper as a research source (`origin: fulltext`) and, when
/// `research.scholarly.auto_cite`, add it to the Sources book.
pub(super) fn ingest(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    thread: &str,
    f: &Fetched,
) -> Result<Ingested> {
    let max = cfg.research.import_chunk_chars.max(200);
    // READ-B — a PDF is chunked by page and section (reference list dropped);
    // an HTML version has no pages and is chunked as plain text.
    let (chunks, page_range, dropped, sections): (Vec<(String, serde_json::Value)>, _, _, _) = if f.pages.is_empty() {
        let c = imports::chunk_text(&f.text, max).into_iter().map(|t| (t, serde_json::Value::Null)).collect();
        (c, None, 0, 0)
    } else {
        let (pcs, dropped) = super::pages::chunk_pages(&f.pages, max);
        let range = pcs.iter().map(|c| c.page_start).min().zip(pcs.iter().map(|c| c.page_end).max());
        let sections = pcs.iter().map(|c| c.section.as_str()).filter(|s| !s.is_empty()).collect::<std::collections::BTreeSet<_>>().len();
        let c = pcs
            .into_iter()
            .map(|c| {
                let meta = json!({ "page_start": c.page_start, "page_end": c.page_end, "section": c.section });
                (c.text, meta)
            })
            .collect();
        (c, range, dropped, sections)
    };
    if chunks.is_empty() {
        anyhow::bail!("no text extracted from {}", f.copy.url);
    }
    let name = source_name(&f.paper);
    let now = chrono::Utc::now().to_rfc3339();
    let rel = f.cache.strip_prefix(&layout.root).unwrap_or(&f.cache).to_string_lossy().into_owned();
    let p = &f.paper;
    let extra = json!({
        "origin": "fulltext", "title": p.title, "doi": p.doi,
        "openalex": if p.source == "openalex" { p.id.as_str() } else { "" },
        "arxiv": if p.source == "arxiv" { p.id.as_str() } else { "" },
        "license": f.copy.license, "version": f.copy.version,
        "format": f.copy.format.label(), "file": rel,
    });
    // 3.26 (audit P5) — a re-run over a cached copy that is already embedded
    // under this name, from this URL, with as many chunks, re-embeds nothing
    // (it re-embedded every chunk on the UI thread).
    let already = f.from_cache
        && imports::Imports::load(layout)
            .sources
            .get(&name)
            .is_some_and(|rec| rec.path == f.copy.url && rec.chunks > 0 && rec.chunks == chunks.len());
    let n = if already {
        chunks.len()
    } else {
        let (n, saved) = imports::ingest_chunks_with(
            layout,
            store,
            &imports::IngestSpec { name: &name, source: &f.copy.url, thread, imported_at: &now },
            extra,
            &chunks,
        );
        saved?;
        n
    };
    let (mut cite_key, mut cite_new) = (None, false);
    if cfg.research.scholarly.auto_cite {
        let entry = p.to_bibentry();
        if entry.is_valid() {
            cite_new = super::app::add_bibentry(store, cfg, &entry)?;
            cite_key = Some(entry.key);
        }
    }
    Ok(Ingested {
        name,
        chunks: n,
        cite_key,
        cite_new,
        page_range,
        reference_lines_dropped: dropped,
        sections,
    })
}

fn who_year(p: &Paper) -> String {
    let who = match p.authors.len() {
        0 => "unknown authors".to_string(),
        1 => p.authors[0].clone(),
        _ => format!("{} et al.", p.authors[0]),
    };
    if p.year.is_empty() { who } else { format!("{who} · {}", p.year) }
}

/// The chat / stderr report for a work with no open-access copy.
pub(super) fn render_closed(p: &Paper) -> String {
    format!(
        "**{}**\n{}\n{}\n\nNo open-access copy is known for this work, so nothing was fetched. \
         Read it at the landing page above; if you hold a copy, `/import` the file.",
        p.title,
        who_year(p),
        p.url
    )
}

/// The chat / stderr report for an ingested paper.
pub(super) fn render_read(f: &Fetched, ing: &Ingested) -> String {
    let mut lines = vec![
        format!("Read **{}**", f.paper.title),
        who_year(&f.paper),
        format!("{} · {}", f.paper.cite_detail(), f.copy.url),
    ];
    let mut terms = vec![f.copy.format.label().to_string()];
    if !f.copy.version.is_empty() {
        terms.push(f.copy.version.clone());
    }
    if !f.copy.license.is_empty() {
        terms.push(f.copy.license.clone());
    }
    if f.from_cache {
        terms.push("from cache".into());
    }
    lines.push(terms.join(" · "));
    lines.push(String::new());
    lines.push(format!(
        "Ingested as a research source — {} chunk(s), cited `[source: {}]` when retrieved.",
        ing.chunks, ing.name
    ));
    match ing.page_range {
        Some((a, b)) => {
            let mut l = format!("Pages {a}–{b}");
            if ing.sections > 0 {
                l.push_str(&format!(" · {} section(s)", ing.sections));
            }
            if ing.reference_lines_dropped > 0 {
                l.push_str(&format!(" · reference list left out ({} lines)", ing.reference_lines_dropped));
            }
            lines.push(format!("{l} — a /fact grounded on this paper alone records its page."));
        }
        None if f.copy.format == Format::Html => {
            lines.push("An HTML version: no page numbers, so a /fact from it cites the paper without a page.".into())
        }
        None => {}
    }
    match (&ing.cite_key, ing.cite_new) {
        (Some(k), true) => lines.push(format!("Cited as `@{k}` (see /bibliography).")),
        (Some(k), false) => lines.push(format!("Already in the Sources book as `@{k}`.")),
        _ => {}
    }
    lines.join("\n")
}

/// The `--json` shape (one object, stable keys).
pub(super) fn json_report(a: &Acquired, ing: Option<&Ingested>) -> serde_json::Value {
    let paper = |p: &Paper| {
        json!({
            "title": p.title, "authors": p.authors, "year": p.year, "doi": p.doi,
            "source": p.source, "id": p.id, "landing_page": p.url, "cite_detail": p.cite_detail(),
        })
    };
    match a {
        Acquired::Closed(p) => json!({ "open_access": false, "fetched": false, "paper": paper(p) }),
        Acquired::Read(f) => json!({
            "open_access": true, "fetched": true, "paper": paper(&f.paper),
            "url": f.copy.url, "format": f.copy.format.label(), "license": f.copy.license,
            "version": f.copy.version, "cache": f.cache.to_string_lossy(), "from_cache": f.from_cache,
            "source_name": ing.map(|i| i.name.clone()), "chunks": ing.map(|i| i.chunks),
            "cite_key": ing.and_then(|i| i.cite_key.clone()), "cite_new": ing.map(|i| i.cite_new),
            "pages": ing.and_then(|i| i.page_range).map(|(a, b)| json!([a, b])),
            "sections": ing.map(|i| i.sections),
            "reference_lines_dropped": ing.map(|i| i.reference_lines_dropped),
        }),
    }
}

/// `inkhaven research --fulltext <target> [--json]` — exit 0 when the paper
/// was read or has no open-access copy (the JSON says which), non-zero on an
/// error (resolution, download, extraction).
pub(crate) fn fulltext_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    target: &str,
    as_json: bool,
) -> Result<()> {
    if !scholarly::available(&cfg.research.scholarly) {
        anyhow::bail!("scholarly sources are disabled (research.scholarly.enabled)");
    }
    let target = target.trim().to_string();
    if target.is_empty() {
        anyhow::bail!("usage: --fulltext <doi | W-id | arXiv id | title>");
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (sc, root) = (cfg.research.scholarly.clone(), layout.root.clone());
    tokio::spawn(async move {
        let _ = tx.send(acquire(sc, root, target).await);
    });
    let acquired = rx
        .blocking_recv()
        .map_err(|_| anyhow::anyhow!("the full-text task ended without a result"))?
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let ingested = match &acquired {
        Acquired::Read(f) => Some(ingest(layout, cfg, store, "", f)?),
        Acquired::Closed(_) => None,
    };
    if as_json {
        println!("{}", serde_json::to_string_pretty(&json_report(&acquired, ingested.as_ref()))?);
    } else {
        match (&acquired, &ingested) {
            (Acquired::Read(f), Some(i)) => println!("{}", render_read(f, i)),
            (Acquired::Closed(p), _) => println!("{}", render_closed(p)),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::research::scholarly::OaLocation;

    fn paper(source: &'static str, id: &str, doi: &str, oa: Option<OaLocation>) -> Paper {
        Paper {
            source,
            id: id.into(),
            doi: doi.into(),
            title: "Roman Aqueducts".into(),
            authors: vec!["Ada Smith".into()],
            year: "2012".into(),
            abstract_: String::new(),
            url: "https://example.org/landing".into(),
            referenced_works: Vec::new(),
            oa,
        }
    }

    #[test]
    fn targets_are_classified() {
        assert_eq!(parse_target("10.1000/xyz.12"), Target::Doi("10.1000/xyz.12".into()));
        assert_eq!(parse_target("doi:10.1000/ABC"), Target::Doi("10.1000/ABC".into()));
        assert_eq!(parse_target("https://doi.org/10.1/x"), Target::Doi("10.1/x".into()));
        assert_eq!(parse_target("W2741809807"), Target::OpenAlex("W2741809807".into()));
        assert_eq!(parse_target("https://openalex.org/w123"), Target::OpenAlex("W123".into()));
        assert_eq!(parse_target("1706.03762"), Target::Arxiv("1706.03762".into()));
        assert_eq!(parse_target("2101.01234v2"), Target::Arxiv("2101.01234v2".into()));
        assert_eq!(parse_target("hep-th/9901001"), Target::Arxiv("hep-th/9901001".into()));
        assert_eq!(parse_target("https://arxiv.org/pdf/1706.03762.pdf"), Target::Arxiv("1706.03762".into()));
        assert_eq!(parse_target("attention is all you need"), Target::Title("attention is all you need".into()));
        // A title that merely starts with "W" or "10." stays a title.
        assert_eq!(parse_target("Water rights"), Target::Title("Water rights".into()));
        assert_eq!(parse_target("10. Roman roads"), Target::Title("10. Roman roads".into()));
    }

    #[test]
    fn oa_copy_prefers_pdf_and_refuses_closed_works() {
        // arXiv: its own PDF.
        let a = oa_copy(&paper("arxiv", "1706.03762", "", None)).unwrap();
        assert_eq!(a.url, "https://arxiv.org/pdf/1706.03762");
        assert_eq!(a.format, Format::Pdf);
        // OpenAlex with an OA PDF.
        let loc = OaLocation {
            pdf_url: "https://repo.example.org/a.pdf".into(),
            landing_page_url: "https://repo.example.org/a".into(),
            license: "cc-by".into(),
            version: "publishedVersion".into(),
        };
        let c = oa_copy(&paper("openalex", "W1", "10.1/x", Some(loc.clone()))).unwrap();
        assert_eq!((c.url.as_str(), c.format, c.license.as_str()), ("https://repo.example.org/a.pdf", Format::Pdf, "cc-by"));
        // D2 — a landing page only → HTML.
        let html = OaLocation { pdf_url: String::new(), ..loc };
        assert_eq!(oa_copy(&paper("openalex", "W1", "10.1/x", Some(html))).unwrap().format, Format::Html);
        // An arXiv DOI with no OA block → the arXiv PDF, id case kept.
        let ax = oa_copy(&paper("openalex", "W2", "10.48550/arXiv.2101.01234", None)).unwrap();
        assert_eq!(ax.url, "https://arxiv.org/pdf/2101.01234");
        // D1 — closed: nothing.
        assert!(oa_copy(&paper("openalex", "W3", "10.1/closed", None)).is_none());
    }

    #[test]
    fn pdf_magic_is_checked_in_the_first_kib() {
        assert!(is_pdf(b"%PDF-1.7\n..."));
        let mut lead = vec![b' '; 600];
        lead.extend_from_slice(b"%PDF-1.4");
        assert!(is_pdf(&lead));
        assert!(!is_pdf(b"<!DOCTYPE html><html>"));
        let mut late = vec![b' '; 2000];
        late.extend_from_slice(b"%PDF-1.4");
        assert!(!is_pdf(&late));
        assert!(!is_pdf(b""));
    }

    #[test]
    fn cache_stem_and_name_are_keyed_by_identifier() {
        let p = paper("openalex", "W1", "10.1000/XYZ.12", None);
        assert!(cache_stem(&p).starts_with("doi-10-1000-xyz-12-"), "{}", cache_stem(&p));
        assert_eq!(source_name(&p), "Roman Aqueducts (doi:10.1000/XYZ.12)");
        let q = paper("arxiv", "1706.03762", "", None);
        assert!(cache_stem(&q).starts_with("arxiv-1706-03762-"));
        // Stability pass — identifiers the slug folds together get their own files;
        // a DOI's case does not split one paper in two.
        let a = paper("openalex", "W1", "10.1000/a.b", None);
        let b = paper("openalex", "W2", "10.1000/a_b", None);
        assert_ne!(cache_stem(&a), cache_stem(&b));
        assert_eq!(cache_stem(&a), cache_stem(&paper("openalex", "W1", "10.1000/A.B", None)));
        // A file cached under the earlier stem is still found.
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(cache_dir(tmp.path())).unwrap();
        let legacy = cache_dir(tmp.path()).join("doi-10-1000-xyz-12.pdf");
        std::fs::write(&legacy, b"%PDF-1.4").unwrap();
        assert_eq!(cache_path(tmp.path(), &p, Format::Pdf), legacy);
    }

    #[test]
    fn url_targets_drop_paths_and_queries() {
        assert_eq!(parse_target("https://openalex.org/works/W2741809807"), Target::OpenAlex("W2741809807".into()));
        assert_eq!(parse_target("https://openalex.org/W123?x=1"), Target::OpenAlex("W123".into()));
        assert_eq!(parse_target("https://arxiv.org/abs/1706.03762v7?context=cs"), Target::Arxiv("1706.03762v7".into()));
        assert_eq!(parse_target("https://arxiv.org/pdf/1706.03762.pdf#page=3"), Target::Arxiv("1706.03762".into()));
    }

    #[tokio::test]
    async fn non_public_urls_are_refused_before_any_request() {
        for url in ["http://127.0.0.1/a.pdf", "http://localhost/a.pdf", "http://10.0.0.5/a.pdf", "file:///etc/passwd"] {
            let e = download(url, 1024).await.unwrap_err();
            assert!(e.contains(url), "{e}");
        }
    }

    #[test]
    fn ingest_replaces_the_earlier_chunks_of_the_same_paper() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        cfg.research.import_chunk_chars = 200;
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let mk = |text: &str| Fetched {
            paper: paper("openalex", "W1", "10.1000/xyz", None),
            copy: OaCopy { url: "https://repo.example.org/a.pdf".into(), format: Format::Pdf, license: "cc-by".into(), version: String::new() },
            cache: cache_dir(&layout.root).join("doi-10-1000-xyz.pdf"),
            text: text.into(),
            pages: Vec::new(),
            from_cache: false,
        };
        let para = "The aqueduct carried water across the valley on three tiers of arches. ".repeat(2);
        let first = ingest(&layout, &cfg, &store, "", &mk(&format!("{para}\n\n{para}\n\n{para}"))).unwrap();
        assert!(first.chunks >= 2, "{first:?}");
        assert_eq!(first.cite_key.as_deref(), Some("smith2012"));
        assert!(first.cite_new);
        let old_ids = imports::Imports::load(&layout).sources[&first.name].doc_ids.clone();

        let second = ingest(&layout, &cfg, &store, "", &mk(&para)).unwrap();
        assert_eq!(second.name, first.name);
        assert_eq!(second.chunks, 1);
        assert!(!second.cite_new, "the Sources entry is not duplicated");
        let rec = &imports::Imports::load(&layout).sources[&second.name];
        assert_eq!(rec.chunks, 1);
        assert_eq!(rec.path, "https://repo.example.org/a.pdf");
        for id in old_ids {
            let u = uuid::Uuid::parse_str(&id).unwrap();
            assert!(store.raw().get_content(u).unwrap().is_none(), "old chunk {id} must be gone");
        }
        let meta: Vec<_> = store.raw().list_metadata().unwrap();
        let ours: Vec<_> = meta.iter().filter(|(_, m)| m["origin"] == "fulltext").collect();
        assert_eq!(ours.len(), 1);
        assert_eq!(ours[0].1["doi"], "10.1000/xyz");
        assert_eq!(ours[0].1["file"], ".inkhaven/fulltext/doi-10-1000-xyz.pdf");
    }

    /// Write a PDF whose pages hold the given lines (Helvetica, one line per
    /// text position), via lopdf.
    pub(crate) fn write_pdf(path: &std::path::Path, pages: &[&[&str]]) {
        use lopdf::content::{Content, Operation};
        use lopdf::{Document, Object, Stream, dictionary};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let resources_id = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
        let mut kids: Vec<Object> = Vec::new();
        for lines in pages {
            let mut ops = Vec::new();
            for (i, line) in lines.iter().enumerate() {
                ops.push(Operation::new("BT", vec![]));
                ops.push(Operation::new("Tf", vec!["F1".into(), 11.into()]));
                ops.push(Operation::new("Td", vec![72.into(), (760 - 28 * i as i64).into()]));
                ops.push(Operation::new("Tj", vec![Object::string_literal(*line)]));
                ops.push(Operation::new("ET", vec![]));
            }
            let content_id = doc.add_object(Stream::new(dictionary! {}, Content { operations: ops }.encode().unwrap()));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            });
            kids.push(page_id.into());
        }
        let count = kids.len() as i64;
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => count, "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        }));
        let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog_id);
        doc.save(path).unwrap();
    }

    /// READ-B — a real two-page PDF: pages are kept, sections found, the
    /// reference list dropped.
    #[test]
    fn a_two_page_pdf_is_chunked_by_page_and_section() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("paper.pdf");
        write_pdf(&path, &[
            &["1 Introduction", "The harbour froze in 1847 for six weeks."],
            &["2 Results", "Forty ships wintered in the harbour.", "References", "Smith A. Harbours. 2001."],
        ]);
        let bytes = std::fs::read(&path).unwrap();
        assert!(is_pdf(&bytes));
        let pages = imports::read_pdf_pages(&path).unwrap();
        assert_eq!(pages.len(), 2, "{pages:?}");
        let (chunks, dropped) = super::super::pages::chunk_pages(&pages, 2000);
        let froze = chunks.iter().find(|c| c.text.contains("froze")).expect("intro chunk");
        assert_eq!((froze.page_start, froze.page_end, froze.section.as_str()), (1, 1, "1"), "{chunks:?}");
        let ships = chunks.iter().find(|c| c.text.contains("Forty ships")).expect("results chunk");
        assert_eq!((ships.page_start, ships.section.as_str()), (2, "2"), "{chunks:?}");
        assert!(chunks.iter().all(|c| !c.text.contains("Smith")), "references dropped: {chunks:?}");
        assert!(dropped >= 1);
    }

    /// READ-B — ingested chunks carry `page_start` / `page_end` / `section`.
    #[test]
    fn ingest_records_pages_and_sections_per_chunk() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        cfg.research.scholarly.auto_cite = false;
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let f = Fetched {
            paper: paper("openalex", "W7", "10.1000/pages", None),
            copy: OaCopy { url: "https://r.org/p.pdf".into(), format: Format::Pdf, license: String::new(), version: String::new() },
            cache: cache_dir(&layout.root).join("doi-10-1000-pages.pdf"),
            text: String::new(),
            pages: vec![
                "1 Methods\nThe soundings began in May.".into(),
                "They ended in June.\n\nReferences\nSmith A. 2001.".into(),
            ],
            from_cache: false,
        };
        let ing = ingest(&layout, &cfg, &store, "", &f).unwrap();
        assert_eq!((ing.chunks, ing.page_range, ing.sections, ing.reference_lines_dropped), (1, Some((1, 2)), 1, 1));
        let meta = store.raw().list_metadata().unwrap();
        let m = &meta.iter().find(|(_, m)| m["origin"] == "fulltext").unwrap().1;
        assert_eq!((m["page_start"].as_u64(), m["page_end"].as_u64(), m["section"].as_str()), (Some(1), Some(2), Some("1")));
        assert!(ing.cite_key.is_none(), "auto_cite off");
    }
}
