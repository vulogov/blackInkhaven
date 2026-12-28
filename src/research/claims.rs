//! 3.25 READ-C — `/claims`: read a paper into candidate facts.
//!
//! For a paper already in the corpus as full text (`/fulltext`, origin
//! `fulltext`) or as the author's library copy (`/import zotero`, origin
//! `library`), one provider call per section asks for the paper's checkable
//! claims, each with its page, in the project language. The claims land in the
//! Facts book under a chapter named for the paper, with provenance
//! `origin: fulltext | library`, `detail: doi:…` (the paper), the page as the
//! locus, the section, and `thread: claims` — so they are **untrusted** and go
//! to the `/review` queue (decision D4). A claim the Facts book already holds
//! (the `/fact` near-duplicate score) is skipped and counted.
//!
//! The plan prints first; `--dry-run` stops there. The loop here is
//! synchronous and takes the provider as a closure, so the shell runs it
//! directly and the tests stub it; the research TUI drives one call at a time
//! (and stops at the session budget) and shares the plan, the prompts, the
//! parser, the writes and the report from this module.

use std::collections::HashSet;
use std::sync::LazyLock;

use anyhow::{Result, anyhow};
use uuid::Uuid;

use super::imports::Imports;
use super::provenance::{Provenance, SourceRecord};
use super::rag::SourceHit;
use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::{InsertPosition, NodeKind, Store};

/// 3.27 RS-M — the claims `/claims` read from one paper: the facts whose
/// provenance names the paper (its `doi:` or provider id, as
/// [`super::manuscript::source_matchers`] reads it) on the `claims` thread,
/// skipping `skip`. Each as `(fact, "p. 12 · § 3 · first line")`, in tree
/// order.
pub(crate) fn claims_of_paper(
    prov: &Provenance,
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    paper: &(Option<String>, Option<String>),
    skip: &HashSet<Uuid>,
) -> Vec<(Uuid, String)> {
    let mut out: Vec<(usize, Uuid, String)> = Vec::new();
    // Hierarchy order, built only if a claim matches (audit 3.27 P11: a
    // `position()` scan per claim).
    let mut order_of: Option<std::collections::HashMap<Uuid, usize>> = None;
    for (id, rec) in &prov.facts {
        if rec.thread != THREAD {
            continue;
        }
        if super::manuscript::source_matchers(&rec.detail).as_ref() != Some(paper) {
            continue;
        }
        let Some(fact) = Uuid::parse_str(id).ok().filter(|u| !skip.contains(u)) else { continue };
        let Some(node) = h.get(fact) else { continue };
        let text = super::manuscript::paragraph_text(store, layout, node).unwrap_or_default();
        let line = super::manuscript::first_line(&text);
        let w = rec.where_label();
        let label = if w.is_empty() { line } else { format!("{w} · {line}") };
        let order = *order_of
            .get_or_insert_with(|| h.iter().enumerate().map(|(i, n)| (n.id, i)).collect())
            .get(&fact)
            .unwrap_or(&usize::MAX);
        out.push((order, fact, label));
    }
    out.sort_by_key(|(o, _, _)| *o);
    out.into_iter().map(|(_, f, l)| (f, l)).collect()
}

/// Sections read per run unless `--max` says otherwise.
pub(crate) const DEFAULT_MAX: usize = 8;
/// The provenance `thread` that puts a fact in the `/review` queue.
pub(crate) const THREAD: &str = "claims";
/// A section longer than this is read in parts (one call each).
const MAX_SECTION_CHARS: usize = 12_000;
/// A section shorter than this (a title page, a lone heading) is not read.
const MIN_SECTION_CHARS: usize = 300;
/// Claims asked for (and kept) per call.
pub(crate) const CLAIMS_PER_CALL: usize = 6;

/// One embedded chunk of the paper.
#[derive(Debug, Clone)]
pub(crate) struct Chunk {
    pub index: usize,
    pub text: String,
    pub page_start: Option<u32>,
    pub page_end: Option<u32>,
    pub section: String,
}

/// The paper a run reads.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct PaperRef {
    /// The research-source name (the sidecar key).
    pub name: String,
    /// `fulltext` or `library`.
    pub origin: String,
    /// `doi:…` / `arxiv:…` / `openalex:…` / `zotero:…`.
    pub detail: String,
    pub title: String,
}

/// One provider call: a section (or part of one) with its page-marked text.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Section {
    /// `3`, `Introduction`, `front matter`, `3 (2/3)`.
    pub label: String,
    /// The section as recorded on a fact (empty for front matter).
    pub section: String,
    /// The pages the text spans.
    pub spans: Vec<(u32, u32)>,
    #[serde(skip)]
    pub text: String,
    pub chars: usize,
}

impl Section {
    /// `p. 3` / `pp. 3–5`, empty when the source has no pages.
    pub(crate) fn locus(&self) -> String {
        super::pages::page_locus(&self.spans).unwrap_or_default()
    }

    fn holds_page(&self, a: u32, b: u32) -> bool {
        self.spans.iter().any(|&(s, e)| a >= s && b <= e)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Plan {
    pub paper: PaperRef,
    pub sections: Vec<Section>,
    pub max: usize,
    pub filter: Option<String>,
}

impl Plan {
    pub(crate) fn calls(&self) -> usize {
        self.sections.len().min(self.max)
    }
}

/// Find the source a `/claims` argument names: the exact sidecar name, else a
/// unique case-insensitive substring, else the paper identifier (`doi:…`,
/// `arxiv:…`, `zotero:…`, or a bare DOI) of an ingested chunk.
pub(crate) fn resolve_source(layout: &ProjectLayout, store: &Store, arg: &str) -> Result<(PaperRef, Vec<Chunk>)> {
    let arg = arg.trim();
    if arg.is_empty() {
        anyhow::bail!("usage: /claims <source | doi | arXiv id> [--section S] [--max N] [--dry-run]");
    }
    let sidecar = Imports::load(layout);
    let meta = store.raw().list_metadata().map_err(|e| anyhow!("read the corpus: {e}"))?;
    let name = if sidecar.sources.contains_key(arg) {
        arg.to_string()
    } else {
        let lc = arg.to_lowercase();
        let subs: Vec<&String> = sidecar.sources.keys().filter(|k| k.to_lowercase().contains(&lc)).collect();
        match subs.as_slice() {
            [one] => (*one).clone(),
            [] => {
                // A paper identifier.
                let want = if lc.contains(':') { lc.clone() } else { format!("doi:{lc}") };
                meta.iter()
                    .filter(|(_, m)| m["kind"] == super::imports::SOURCE_KIND)
                    .find_map(|(_, m)| {
                        let name = m["name"].as_str()?;
                        let d = SourceHit::from_meta(name, Some(m)).paper_detail()?;
                        (d.to_lowercase() == want).then(|| name.to_string())
                    })
                    .ok_or_else(|| anyhow!("no ingested source matches `{arg}` — /import lists them"))?
            }
            many => anyhow::bail!(
                "`{arg}` matches {} sources ({}…) — give more of the name",
                many.len(),
                many.iter().take(3).map(|s| s.as_str()).collect::<Vec<_>>().join("; ")
            ),
        }
    };
    let mut chunks = Vec::new();
    let mut paper: Option<PaperRef> = None;
    for (id, m) in meta.iter().filter(|(_, m)| m["name"] == name.as_str() && m["kind"] == super::imports::SOURCE_KIND) {
        let hit = SourceHit::from_meta(&name, Some(m));
        if paper.is_none() {
            if !matches!(hit.origin.as_str(), "fulltext" | "library") {
                anyhow::bail!(
                    "`{name}` is not a paper's text — /claims reads sources from /fulltext or /import zotero"
                );
            }
            let detail = hit
                .paper_detail()
                .ok_or_else(|| anyhow!("`{name}` carries no paper identifier (doi / arXiv / Zotero key)"))?;
            paper = Some(PaperRef {
                name: name.clone(),
                origin: hit.origin.clone(),
                detail,
                title: m["title"].as_str().unwrap_or(&name).to_string(),
            });
        }
        let Ok(Some(bytes)) = store.raw().get_content(*id) else { continue };
        chunks.push(Chunk {
            index: m["chunk"].as_u64().unwrap_or(0) as usize,
            text: String::from_utf8_lossy(&bytes).into_owned(),
            page_start: hit.page_start,
            page_end: hit.page_end,
            section: hit.section,
        });
    }
    let paper = paper.ok_or_else(|| anyhow!("`{name}` has no chunks in the corpus — re-import it"))?;
    chunks.sort_by_key(|c| c.index);
    Ok((paper, chunks))
}

/// The top-level part of a numbered section label (`3.2.1` → `3`); a named
/// one (`Introduction`) is its own top level.
fn top_level(label: &str) -> &str {
    match label.split_once('.') {
        Some((head, _)) if head.chars().all(|c| c.is_ascii_digit()) && !head.is_empty() => head,
        _ => label,
    }
}

fn in_filter(label: &str, filter: &str) -> bool {
    label.eq_ignore_ascii_case(filter) || label.to_lowercase().starts_with(&format!("{}.", filter.to_lowercase()))
}

/// Group the chunks into calls: consecutive chunks of the same top-level
/// section (`3`, `3.1`, `3.2` → `3`), or with `filter` only the chunks of that
/// section and its sub-sections. A group over [`MAX_SECTION_CHARS`] is split
/// into parts; one under [`MIN_SECTION_CHARS`] is dropped. Each chunk is
/// prefixed with its page marker (`[p. 4]`) so the model can cite the page.
pub(crate) fn plan_sections(chunks: &[Chunk], filter: Option<&str>) -> Vec<Section> {
    let filter = filter.map(str::trim).filter(|f| !f.is_empty());
    // (group key, section recorded on facts, chunks)
    let mut groups: Vec<(String, String, Vec<&Chunk>)> = Vec::new();
    for c in chunks {
        let (key, section) = match filter {
            Some(f) if in_filter(&c.section, f) => (f.to_string(), f.to_string()),
            Some(_) => continue,
            None => (top_level(&c.section).to_string(), top_level(&c.section).to_string()),
        };
        match groups.last_mut() {
            Some((k, _, v)) if *k == key => v.push(c),
            _ => groups.push((key, section, vec![c])),
        }
    }
    let mut out = Vec::new();
    for (key, section, members) in groups {
        let label = if key.is_empty() { "front matter".to_string() } else { key.clone() };
        // Split into parts of at most MAX_SECTION_CHARS (whole chunks).
        let mut parts: Vec<Vec<&Chunk>> = vec![Vec::new()];
        let mut size = 0usize;
        for c in members {
            // Characters, not bytes: a Cyrillic or CJK paper would otherwise
            // be cut into half-size parts and spend twice the calls.
            let len = c.text.chars().count();
            if size > 0 && size + len > MAX_SECTION_CHARS {
                parts.push(Vec::new());
                size = 0;
            }
            size += len;
            parts.last_mut().unwrap().push(c);
        }
        // A tail too short to read alone joins the part before it, instead of
        // being dropped under a label that says `(2/2)`.
        if parts.len() > 1 && parts.last().unwrap().iter().map(|c| c.text.chars().count()).sum::<usize>() < MIN_SECTION_CHARS {
            let tail = parts.pop().unwrap();
            parts.last_mut().unwrap().extend(tail);
        }
        let n = parts.len();
        for (i, part) in parts.into_iter().enumerate() {
            let mut text = String::new();
            let mut spans: Vec<(u32, u32)> = Vec::new();
            for c in &part {
                if let Some(a) = c.page_start {
                    let b = c.page_end.unwrap_or(a);
                    let marker = if a == b { format!("[p. {a}]") } else { format!("[pp. {a}–{b}]") };
                    text.push_str(&marker);
                    text.push('\n');
                    match spans.last_mut() {
                        Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
                        _ => spans.push((a, b)),
                    }
                }
                text.push_str(c.text.trim());
                text.push_str("\n\n");
            }
            let chars = text.trim().chars().count();
            if chars < MIN_SECTION_CHARS {
                continue;
            }
            out.push(Section {
                label: if n > 1 { format!("{label} ({}/{n})", i + 1) } else { label.clone() },
                section: section.clone(),
                spans,
                text: text.trim().to_string(),
                chars,
            });
        }
    }
    out
}

/// Build the plan for a source.
pub(crate) fn plan(layout: &ProjectLayout, store: &Store, source: &str, filter: Option<&str>, max: usize) -> Result<Plan> {
    let (paper, chunks) = resolve_source(layout, store, source)?;
    let sections = plan_sections(&chunks, filter);
    if sections.is_empty() {
        match filter {
            Some(f) => anyhow::bail!("no section `{f}` with readable text in `{}`", paper.name),
            None => anyhow::bail!("`{}` has no readable text", paper.name),
        }
    }
    Ok(Plan { paper, sections, max: max.max(1), filter: filter.map(str::to_string) })
}

/// `(system, user)` prompts for one section.
pub(crate) fn prompts(paper: &PaperRef, s: &Section, language: &str) -> (String, String) {
    let system = format!(
        "You read one section of a scholarly paper and list the paper's own checkable claims: specific \
         findings, measurements, numbers, dates, definitions or results the authors assert. Leave out what \
         the paper merely cites from other work, its speculation and its plans. Write each claim as one \
         self-contained declarative sentence in {language} that names its subject (no \"we\", no \"this \
         paper\"). The text carries page markers like [p. 4]; give the page each claim is on. Reply with \
         at most {CLAIMS_PER_CALL} lines, each exactly `p. <page> | <claim>`, and nothing else. If the \
         section makes no checkable claim, reply NONE."
    );
    let user = format!("Paper: {}\nSection: {}\n\n{}", paper.title, s.label, s.text);
    (system, user)
}

/// One claim the model returned.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct Claim {
    pub text: String,
    /// `p. 4`, or the section's pages when the reply gave none (or one
    /// outside the section).
    pub locus: String,
}

/// `p. 4 | claim`, `[pp. 3–4] claim`, `Page 12: claim`, `**p. 12** | claim`,
/// `12 | claim` (a bare number needs the `|`, so `3.5 million…` or
/// `2017 – the year…` stay text), after an optional bullet or list number.
static LINE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)^(?:[-*•]\s*|\d{1,2}[.)]\s+)?\**",
        r"(?:\[(?:pp?\.|pages?\.?)\s*(\d{1,5})(?:\s*[–-]\s*(\d{1,5}))?\]\**\s*[|:—–-]?",
        r"|(?:pp?\.|pages?\.?)\s*(\d{1,5})(?:\s*[–-]\s*(\d{1,5}))?\**\s*[|:—–-]",
        r"|(\d{1,5})(?:\s*[–-]\s*(\d{1,5}))?\**\s*\|)",
        r"\s*(.+)$"
    ))
    .unwrap()
});

/// A list number (`3. `, `2) `) — only with a space after, so `3.5 million`
/// keeps its figure.
static LIST_NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\d{1,2}[.)]\s+").unwrap());

/// A reply line that says there is nothing to report, in any wording the
/// models use: `NONE — the section only describes the method.`, `There are no
/// checkable claims…`, `Note: …`.
fn is_refusal(line: &str) -> bool {
    let l = line.trim_start_matches(['-', '*', '•', ' ']).trim_matches('*').trim().to_lowercase();
    let starts_word = |w: &str| l.strip_prefix(w).is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric()));
    starts_word("none")
        || starts_word("n/a")
        || starts_word("note")
        || l.starts_with("there are no ")
        || l.starts_with("there is no ")
        || l.starts_with("this section does not ")
        || l.starts_with("this section contains no ")
        || l.contains("no checkable claim")
}

/// Parse a reply into claims: `p. 4 | claim` lines (bullets, numbering and
/// `[p. 4]` tolerated); a line without a page keeps the section's pages;
/// preamble (`Here are…:`), `NONE` and fragments under 20 characters are
/// dropped. At most [`CLAIMS_PER_CALL`].
pub(crate) fn parse_claims(reply: &str, s: &Section) -> Vec<Claim> {
    let mut out: Vec<Claim> = Vec::new();
    for raw in reply.lines() {
        let line = raw.trim().trim_matches('`').trim();
        if line.is_empty() || line.ends_with(':') || is_refusal(line) {
            continue;
        }
        let (text, locus) = match LINE.captures(line) {
            Some(c) => {
                let num = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
                let a: u32 = num(1).or(num(3)).or(num(5)).unwrap_or(0);
                let b: u32 = num(2).or(num(4)).or(num(6)).unwrap_or(a);
                let locus = if s.spans.is_empty() || !s.holds_page(a, b.max(a)) {
                    s.locus()
                } else {
                    super::pages::page_locus(&[(a, b.max(a))]).unwrap_or_default()
                };
                (c[7].trim().to_string(), locus)
            }
            None => {
                let t = line.trim_start_matches(['-', '*', '•']).trim();
                let t = match LIST_NUMBER.find(t) {
                    Some(m) => t[m.end()..].trim(),
                    None => t,
                };
                (t.to_string(), s.locus())
            }
        };
        let text = text.trim_matches('"').trim().to_string();
        if text.chars().count() < 20 || out.iter().any(|c| c.text == text) {
            continue;
        }
        out.push(Claim { text, locus });
        if out.len() >= CLAIMS_PER_CALL {
            break;
        }
    }
    out
}

/// What became of one call.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct Row {
    pub label: String,
    pub found: usize,
    pub inserted: Vec<String>,
    pub duplicates: usize,
    pub failed: usize,
}

/// The Facts chapter a paper's claims go to (created on first use), titled
/// by the paper (at most 60 characters).
fn paper_chapter(store: &Store, cfg: &Config, h: &Hierarchy, paper: &PaperRef) -> Result<(Uuid, Uuid)> {
    let book = super::manuscript::facts_book(h).ok_or_else(|| anyhow!("this project has no Facts book"))?;
    let title = short_title(&paper.title, 60);
    if let Some(ch) = h
        .children_of(Some(book))
        .into_iter()
        .find(|n| n.kind == NodeKind::Chapter && n.title.eq_ignore_ascii_case(&title))
    {
        return Ok((book, ch.id));
    }
    let book_node = h.get(book).ok_or_else(|| anyhow!("Facts book missing"))?.clone();
    let ch = store
        .create_node(cfg, h, NodeKind::Chapter, &title, Some(&book_node), None, InsertPosition::End)
        .map_err(|e| anyhow!("create the paper's chapter: {e}"))?;
    Ok((book, ch.id))
}

/// Cut at a word boundary to at most `n` characters.
fn short_title(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        return s.to_string();
    }
    let cut: String = s.chars().take(n).collect();
    match cut.rfind(' ') {
        Some(i) if i > n / 2 => cut[..i].trim_end_matches([',', ';', ':']).to_string(),
        _ => cut,
    }
}

static NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\d+(?:[.,]\d+)*").unwrap());

/// The figures a sentence states (`28.4`, `1,200`, `2017`).
fn numbers(text: &str) -> HashSet<String> {
    NUMBER.find_iter(text).map(|m| m.as_str().replace(',', "")).collect()
}

/// Is `text` already in the Facts book? The `/fact` near-duplicate score
/// (`research.dedup_warn_score`) — but since `/fact` only warns and this
/// skips silently, a near neighbour counts only when it states the same
/// figures: "BLEU 28.4 on EN-DE" and "BLEU 41.8 on EN-FR" embed almost alike
/// and are two facts. An exact (whitespace-normalised) match always counts.
fn is_duplicate(store: &Store, h: &Hierarchy, cfg: &Config, text: &str) -> bool {
    let Some(book) = super::manuscript::facts_book(h) else { return false };
    let Ok(passages) = crate::book_rag::retrieval::retrieve(store, h, &cfg.book_rag, book, text) else {
        return false;
    };
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let want = norm(text);
    let figures = numbers(text);
    passages.iter().any(|p| {
        p.is_hit
            && (norm(&p.body).contains(&want)
                || (p.score >= cfg.research.dedup_warn_score && figures.is_subset(&numbers(&p.body))))
    })
}

/// Insert one call's claims. Returns the row.
pub(crate) fn insert_claims(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    plan: &Plan,
    s: &Section,
    claims: &[Claim],
    seen: &mut HashSet<String>,
) -> Row {
    let mut row = Row { label: s.label.clone(), found: claims.len(), ..Default::default() };
    // 3.26 (audit P4) — one tree load carried across claims (refreshed after
    // each insert, which also gives the new path), not three per claim.
    let Ok(mut h) = Hierarchy::load(store) else {
        row.failed = claims.len();
        return row;
    };
    for c in claims {
        let key = c.text.to_lowercase();
        if seen.contains(&key) || is_duplicate(store, &h, cfg, &c.text) {
            row.duplicates += 1;
            continue;
        }
        let inserted = paper_chapter(store, cfg, &h, &plan.paper).and_then(|(book, ch)| {
            let h = Hierarchy::load(store)?;
            let id = super::insert::insert_paragraph(store, cfg, &h, book, Some(ch), &short_title(&c.text, 60), &c.text)?;
            let rec = SourceRecord::new(
                &plan.paper.origin,
                &plan.paper.detail,
                &format!("claims: {} § {}", plan.paper.title, s.label),
                THREAD,
                chrono::Utc::now().to_rfc3339(),
            )
            .with_locus(&c.locus, &s.section);
            Provenance::record(layout, &id.to_string(), rec)?;
            Ok(id)
        });
        match inserted {
            Ok(id) => {
                seen.insert(key);
                if let Ok(fresh) = Hierarchy::load(store) {
                    h = fresh;
                }
                row.inserted.push(h.get(id).map(|n| h.slug_path(n)).unwrap_or_default());
            }
            Err(_) => row.failed += 1,
        }
    }
    row
}

/// The synchronous loop: one call per section up to `max`; a failed call
/// (a provider error) stops the run, since the next would fail the same way.
pub(crate) fn run_all<C>(layout: &ProjectLayout, cfg: &Config, store: &Store, plan: &Plan, mut call: C) -> (Vec<Row>, Option<String>)
where
    C: FnMut(&Section) -> std::result::Result<String, String>,
{
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for s in plan.sections.iter().take(plan.max) {
        match call(s) {
            Ok(reply) => {
                let claims = parse_claims(&reply, s);
                rows.push(insert_claims(layout, cfg, store, plan, s, &claims, &mut seen));
            }
            Err(e) => return (rows, Some(format!("provider failed on § {}: {e}", s.label))),
        }
    }
    (rows, None)
}

pub(crate) fn render_plan(p: &Plan) -> String {
    let n = p.sections.len();
    let mut s = format!(
        "[/claims {} — {n} section{} · {} call{} (--max {})]\n",
        p.paper.name,
        if n == 1 { "" } else { "s" },
        p.calls(),
        if p.calls() == 1 { "" } else { "s" },
        p.max
    );
    for (i, sec) in p.sections.iter().enumerate() {
        if i >= p.max {
            s.push_str(&format!("  … and {} more beyond --max\n", n - p.max));
            break;
        }
        let loc = sec.locus();
        s.push_str(&format!(
            "  § {}{}  ({} chars)\n",
            sec.label,
            if loc.is_empty() { String::new() } else { format!(" · {loc}") },
            sec.chars
        ));
    }
    s.push_str(&format!(
        "Claims land in Facts under the paper's chapter as {} · {} with their page, untrusted — /review takes them.\n",
        p.paper.origin, p.paper.detail
    ));
    s
}

#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct Tally {
    pub calls: usize,
    pub found: usize,
    pub inserted: usize,
    pub duplicates: usize,
    pub failed: usize,
    pub not_reached: usize,
}

pub(crate) fn tally(p: &Plan, rows: &[Row]) -> Tally {
    Tally {
        calls: rows.len(),
        found: rows.iter().map(|r| r.found).sum(),
        inserted: rows.iter().map(|r| r.inserted.len()).sum(),
        duplicates: rows.iter().map(|r| r.duplicates).sum(),
        failed: rows.iter().map(|r| r.failed).sum(),
        not_reached: p.sections.len().saturating_sub(rows.len()),
    }
}

pub(crate) fn render_row(r: &Row) -> String {
    let mut s = format!(
        "  § {} — {} claim{}, {} new, {} already in Facts{}\n",
        r.label,
        r.found,
        if r.found == 1 { "" } else { "s" },
        r.inserted.len(),
        r.duplicates,
        if r.failed > 0 { format!(", {} failed", r.failed) } else { String::new() }
    );
    for p in &r.inserted {
        s.push_str(&format!("      + {p}\n"));
    }
    s
}

pub(crate) fn render_report(p: &Plan, rows: &[Row], stopped: Option<&str>) -> String {
    let t = tally(p, rows);
    let mut s = format!(
        "[/claims {} — {} call{}: {} new fact{}, {} already in Facts]\n",
        p.paper.name,
        t.calls,
        if t.calls == 1 { "" } else { "s" },
        t.inserted,
        if t.inserted == 1 { "" } else { "s" },
        t.duplicates
    );
    for r in rows {
        s.push_str(&render_row(r));
    }
    if let Some(why) = stopped {
        s.push_str(&format!(
            "Stopped early: {why}. A new run starts again at the first section (claims already in Facts are \
             skipped, but the sections are read and paid for again) — use --section to read only what is left.\n"
        ));
    } else if t.not_reached > 0 {
        s.push_str(&format!("{} section(s) beyond --max were not read — raise --max or name one with --section.\n", t.not_reached));
    }
    if t.inserted > 0 {
        s.push_str("The new facts are untrusted: /review steps through them (keep / delete / mark undisputed).\n");
    }
    s
}

pub(crate) fn json_report(p: &Plan, rows: &[Row], stopped: Option<&str>) -> serde_json::Value {
    serde_json::json!({ "paper": p.paper, "sections": rows, "tally": tally(p, rows), "stopped": stopped })
}

/// Parse `/claims [source] [--section S] [--max N] [--dry-run]`. A flag
/// without its value, a `--max` that is not a positive number, or an unknown
/// `--flag` is a usage error (never folded into the source name).
pub(crate) fn parse_args(rest: &str) -> Result<(String, Option<String>, Option<usize>, bool), String> {
    let toks: Vec<&str> = rest.split_whitespace().collect();
    let (mut source, mut section, mut max, mut dry) = (Vec::new(), None, None, false);
    let mut i = 0;
    while i < toks.len() {
        match toks[i] {
            "--dry-run" => dry = true,
            "--section" => {
                let v = toks.get(i + 1).filter(|v| !v.starts_with("--")).ok_or("--section needs a section (`3`, `Methods`)")?;
                section = Some(v.to_string());
                i += 1;
            }
            "--max" => {
                max = Some(parse_max(toks.get(i + 1).copied())?);
                i += 1;
            }
            t if t.starts_with("--") => return Err(format!("unknown flag `{t}`")),
            t => source.push(t),
        }
        i += 1;
    }
    Ok((source.join(" "), section, max, dry))
}

/// `--max N`: a whole number of at least 1.
pub(crate) fn parse_max(v: Option<&str>) -> Result<usize, String> {
    match v.map(str::parse::<usize>) {
        Some(Ok(n)) if n >= 1 => Ok(n),
        Some(_) => Err(format!("--max takes a whole number of at least 1 (got `{}`)", v.unwrap_or(""))),
        None => Err("--max needs a number".to_string()),
    }
}

/// `inkhaven research --claims <SOURCE> [--section S] [--max N] [--dry-run] [--json]`.
/// Exits 2 when a provider failure stopped the run.
pub(crate) fn claims_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    source: &str,
    section: Option<&str>,
    max: Option<usize>,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    let p = plan(layout, store, source, section, max.unwrap_or(DEFAULT_MAX))?;
    if dry_run {
        if json {
            println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "plan": p }))?);
        } else {
            print!("{}", render_plan(&p));
        }
        return Ok(());
    }
    let ai = crate::ai::AiClient::from_config(&cfg.llm).map_err(|e| anyhow!("no LLM provider: {e}"))?;
    let (model, _env) = ai.resolve_provider(&cfg.llm, None).map_err(|e| anyhow!("provider: {e}"))?;
    let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
    let language = super::extract::language_name(&lang);
    eprint!("{}", render_plan(&p));
    let paper = p.paper.clone();
    let call = |s: &Section| -> std::result::Result<String, String> {
        eprintln!("reading § {}…", s.label);
        let (system, user) = prompts(&paper, s, language);
        crate::ai::stream::collect_blocking(ai.client.clone(), model.to_string(), Some(system), user)
    };
    let (rows, stopped) = run_all(layout, cfg, store, &p, call);
    if json {
        println!("{}", serde_json::to_string_pretty(&json_report(&p, &rows, stopped.as_deref()))?);
    } else {
        print!("{}", render_report(&p, &rows, stopped.as_deref()));
    }
    if stopped.is_some() {
        std::process::exit(2);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(i: usize, page: u32, section: &str, text: &str) -> Chunk {
        Chunk { index: i, text: text.to_string(), page_start: Some(page), page_end: Some(page), section: section.into() }
    }

    fn para(word: &str) -> String {
        format!("The {word} measurements were taken at the harbour mouth every morning. ").repeat(6)
    }

    #[test]
    fn sections_group_by_top_level_and_carry_page_markers() {
        let chunks = vec![
            chunk(0, 1, "", "Title only"),
            chunk(1, 1, "1", &para("first")),
            chunk(2, 2, "2", &para("second")),
            chunk(3, 3, "2.1", &para("third")),
            chunk(4, 5, "2.2", &para("fourth")),
            chunk(5, 6, "Appendix A", &para("fifth")),
        ];
        let plan = plan_sections(&chunks, None);
        let labels: Vec<&str> = plan.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, vec!["1", "2", "Appendix A"], "front matter under the minimum is dropped");
        let two = &plan[1];
        assert_eq!(two.spans, vec![(2, 3), (5, 5)]);
        assert_eq!(two.locus(), "pp. 2–3, 5");
        assert!(two.text.starts_with("[p. 2]\n") && two.text.contains("[p. 5]"), "{}", two.text);
        // A filter keeps one section and its sub-sections.
        let only = plan_sections(&chunks, Some("2.1"));
        assert_eq!((only.len(), only[0].label.as_str(), only[0].section.as_str()), (1, "2.1", "2.1"));
        let sub = plan_sections(&chunks, Some("2"));
        assert_eq!(sub[0].spans, vec![(2, 3), (5, 5)]);
        assert!(plan_sections(&chunks, Some("9")).is_empty());
    }

    #[test]
    fn a_long_section_is_read_in_parts() {
        let big = "x".repeat(5000);
        let chunks: Vec<Chunk> = (0..5).map(|i| chunk(i, i as u32 + 1, "3", &big)).collect();
        let plan = plan_sections(&chunks, None);
        assert_eq!(plan.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), vec!["3 (1/3)", "3 (2/3)", "3 (3/3)"]);
        assert!(plan.iter().all(|s| s.section == "3"));
    }

    fn section() -> Section {
        Section { label: "2".into(), section: "2".into(), spans: vec![(4, 6)], text: String::new(), chars: 0 }
    }

    #[test]
    fn claims_parse_with_pages_in_many_shapes() {
        let reply = "Here are the claims:\n\
            p. 4 | The harbour froze for six weeks in the winter of 1847.\n\
            - [p. 5] | Forty ships wintered inside the breakwater that year.\n\
            2. pp. 5–6: The ice was measured at thirty centimetres thick.\n\
            p. 40 | A page outside the section falls back to the section pages.\n\
            A claim with no page at all still counts as a claim here.\n\
            p. 4 | too short\n\
            p. 4 | The harbour froze for six weeks in the winter of 1847.\n\
            NONE";
        let got = parse_claims(reply, &section());
        let pairs: Vec<(&str, &str)> = got.iter().map(|c| (c.locus.as_str(), &c.text[..20])).collect();
        assert_eq!(
            pairs,
            vec![
                ("p. 4", "The harbour froze fo"),
                ("p. 5", "Forty ships wintered"),
                ("pp. 5–6", "The ice was measured"),
                ("pp. 4–6", "A page outside the s"),
                ("pp. 4–6", "A claim with no page"),
            ]
        );
        assert!(parse_claims("NONE", &section()).is_empty());
        // Stability pass — a decimal keeps its figure; refusals in other
        // words are not claims; more page shapes are read.
        let reply = "3.5 million tonnes of grain passed through the harbour each year.\n\
            2) The breakwater was rebuilt twice in the century.\n\
            NONE — the section only describes the method used.\n\
            **None.**\n\
            There are no checkable claims in this section of the paper.\n\
            Note: most of this section cites prior work on harbours.\n\
            5 | The pilots' guild set the winter tariff in 1846.\n\
            Page 6: The customs house recorded every hull by tonnage.";
        let got = parse_claims(reply, &section());
        let pairs: Vec<(&str, &str)> = got.iter().map(|c| (c.locus.as_str(), c.text.as_str())).collect();
        assert_eq!(
            pairs,
            vec![
                ("pp. 4–6", "3.5 million tonnes of grain passed through the harbour each year."),
                ("pp. 4–6", "The breakwater was rebuilt twice in the century."),
                ("p. 5", "The pilots' guild set the winter tariff in 1846."),
                ("p. 6", "The customs house recorded every hull by tonnage."),
            ]
        );
        let got = parse_claims("**p. 4** | The quay was extended by forty metres in 1839.\n[pp. 5-6] Ice cutting began each February at the outer mole.\n2017 – the year the archive was digitised is not a page.", &section());
        let pairs: Vec<(&str, String)> = got.iter().map(|c| (c.locus.as_str(), c.text.chars().take(12).collect())).collect();
        let want: Vec<(&str, String)> =
            vec![("p. 4", "The quay was".into()), ("pp. 5–6", "Ice cutting ".into()), ("pp. 4–6", "2017 – the y".into())];
        assert_eq!(pairs, want);
        let many: String = (1..=10).map(|i| format!("p. 4 | Claim number {i} about the harbour ice.\n")).collect();
        assert_eq!(parse_claims(&many, &section()).len(), CLAIMS_PER_CALL);
    }

    #[test]
    fn figures_are_read_for_the_duplicate_test() {
        let a = numbers("The big model reached 28.4 BLEU on WMT 2014 English-German.");
        let b = numbers("The big model reached 41.8 BLEU on WMT 2014 English-French.");
        assert_eq!(a, ["28.4", "2014"].into_iter().map(String::from).collect::<HashSet<_>>());
        assert!(!a.is_subset(&b));
        assert!(numbers("1,200 souls").contains("1200"));
    }

    #[test]
    fn args_parse() {
        assert_eq!(parse_args("attention --section 3.2 --max 2 --dry-run"), Ok(("attention".into(), Some("3.2".into()), Some(2), true)));
        assert_eq!(parse_args("Roman Harbours (zotero:K1)"), Ok(("Roman Harbours (zotero:K1)".into(), None, None, false)));
        // Stability pass — bad flags are usage errors, not part of the name.
        for bad in ["attention --max abc", "attention --max", "attention --max 0", "attention --section", "attention --sectoin 3"] {
            assert!(parse_args(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn short_titles_cut_at_words() {
        assert_eq!(short_title("Short", 60), "Short");
        let t = short_title("The harbour froze for six weeks in the winter of 1847, and forty ships wintered", 40);
        assert_eq!(t, "The harbour froze for six weeks in the");
    }

    /// End to end over a real store: a library paper's chunks are planned,
    /// `--dry-run` writes nothing, a stubbed run inserts claims under the
    /// paper's chapter with `thread: claims` + page, a re-run skips them as
    /// duplicates, and a provider error stops the run.
    #[test]
    fn run_inserts_reviewable_claims_and_skips_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let chunks: Vec<(String, serde_json::Value)> = vec![
            (para("ice"), serde_json::json!({ "page_start": 3, "page_end": 3, "section": "1" })),
            (para("ship"), serde_json::json!({ "page_start": 4, "page_end": 4, "section": "2" })),
        ];
        let name = "Roman Harbours (zotero:AAAA1111)";
        let (n, saved) = super::super::imports::ingest_chunks_with(
            &layout,
            &store,
            &super::super::imports::IngestSpec { name, source: "/x.pdf", thread: "", imported_at: &now },
            serde_json::json!({ "origin": "library", "title": "Roman Harbours", "doi": "10.1000/harbor", "zotero": "AAAA1111" }),
            &chunks,
        );
        saved.unwrap();
        assert_eq!(n, 2);

        // Resolved by name substring and by DOI alike.
        let p = plan(&layout, &store, "roman harb", None, DEFAULT_MAX).unwrap();
        assert_eq!((p.paper.origin.as_str(), p.paper.detail.as_str()), ("library", "doi:10.1000/harbor"));
        assert_eq!(p.sections.len(), 2);
        assert_eq!(plan(&layout, &store, "10.1000/HARBOR", None, 8).unwrap().paper.name, name);
        assert!(plan(&layout, &store, "nothing-like-this", None, 8).is_err());
        let facts_before = Hierarchy::load(&store).unwrap().iter().count();
        let _ = render_plan(&p); // dry run: the plan only
        assert_eq!(Hierarchy::load(&store).unwrap().iter().count(), facts_before, "planning writes nothing");

        let reply = |s: &Section| -> std::result::Result<String, String> {
            Ok(if s.label == "1" {
                "p. 3 | The harbour of Ostia froze solid for six weeks in the winter of 1847.".into()
            } else {
                "p. 4 | Forty merchant ships wintered inside the Ostia breakwater during 1847.\n\
                 p. 4 | Forty merchant ships wintered inside the Ostia breakwater during 1848.".into()
            })
        };
        let (rows, stopped) = run_all(&layout, &cfg, &store, &p, reply);
        assert!(stopped.is_none());
        let t = tally(&p, &rows);
        assert_eq!((t.calls, t.found, t.inserted, t.duplicates), (2, 3, 3, 0), "same words, other year: a new fact — {rows:?}");
        let h = Hierarchy::load(&store).unwrap();
        let prov = Provenance::load(&layout);
        let froze = h
            .iter()
            .find(|n| n.kind == NodeKind::Paragraph && n.title.starts_with("The harbour of Ostia"))
            .expect("fact inserted");
        let parent = h.get(froze.parent_id.unwrap()).unwrap();
        assert_eq!(parent.title, "Roman Harbours");
        let rec = prov.for_node(&froze.id.to_string()).unwrap();
        assert_eq!(
            (rec.origin.as_str(), rec.detail.as_str(), rec.thread.as_str(), rec.locus.as_str(), rec.section.as_str()),
            ("library", "doi:10.1000/harbor", "claims", "p. 3", "1")
        );

        let (again, _) = run_all(&layout, &cfg, &store, &p, reply);
        let t = tally(&p, &again);
        assert_eq!((t.inserted, t.duplicates), (0, 3), "{again:?}");

        let fail = |_: &Section| -> std::result::Result<String, String> { Err("503".into()) };
        let (rows, stopped) = run_all(&layout, &cfg, &store, &p, fail);
        assert!(rows.is_empty());
        assert!(stopped.unwrap().contains("503"));
        assert!(render_report(&p, &again, None).contains("already in Facts"));
    }

    /// A source that is not a paper's text is refused.
    #[test]
    fn only_paper_sources_are_read() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let (_, saved) = super::super::imports::ingest_chunks(
            &layout,
            &store,
            &super::super::imports::IngestSpec { name: "moby-dick", source: "pg", thread: "", imported_at: "now" },
            serde_json::json!({ "origin": "gutenberg" }),
            &[para("whale")],
        );
        saved.unwrap();
        let err = plan(&layout, &store, "moby-dick", None, 8).unwrap_err().to_string();
        assert!(err.contains("not a paper"), "{err}");
    }
}
