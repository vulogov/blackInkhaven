//! RESRCH-LOOP (LOOP-A / LOOP-B, 3.23) — the paragraph → fact link.
//!
//! Every earlier research track moved facts *into* the Facts book. This module
//! joins them to the prose: a manuscript paragraph **cites** a fact through one
//! stored relation in the edge store,
//!
//! ```text
//! Edge { src: Node(paragraph), kind: Cites, dst: Node(fact), origin: Authorial,
//!        attrs: { "fingerprint": "<hex u64 of the paragraph when cited>", "via": "picker|cli" } }
//! ```
//!
//! and everything else reads it: `/used` (which paragraphs rest on a fact), the
//! deterministic `/unsupported` scan (paragraphs that make a checkable claim and
//! cite nothing), the editor's `Ctrl+V =` list and `◆n` chip, the doctor line and
//! the `ink.research.used` / `ink.research.unsupported` Bund words.
//!
//! The fingerprint is the same hash the editor's Confront pass uses
//! (`tui::app::content_fingerprint`): CRLF / CR normalised, split on `\n`, each
//! line hashed in order. LOOP-D compares it on every save: a paragraph whose text
//! moved away from the fingerprint it was cited with gets `attrs.stale_since` on
//! the edge (never deleted — decision D3), one `research_stale` Output row, a
//! second section in `/stale`, and the headless `--stale`. Re-citing clears it.
//!
//! No LLM, no network. The claim detector is a deliberately plain heuristic
//! (decision D2 of the track): a quantity (a token that starts with a digit, or
//! a spelled-out time / distance quantity from the continuity lexicon), a date
//! (a four-digit year, alone or anchoring a dotted `1847.3.12` / `12/03/1847`), and a
//! project name — glossary term, character, place — **only in a sentence that
//! already carries a quantity or a date**. Names alone would flag every paragraph.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use anyhow::{anyhow, Result};
use uuid::Uuid;

use crate::project::ProjectLayout;
use crate::storage::edge_store::{Edge, EdgeKind, EdgeOrigin, EndpointRef};
use crate::store::hierarchy::Hierarchy;
use crate::config::Config;
use crate::store::node::{Node, NodeKind};
use crate::store::{Store, SYSTEM_TAG_FACTS, SYSTEM_TAG_SOURCES};

/// `attrs.via` for a link made in the editor's cite picker.
pub(crate) const VIA_PICKER: &str = "picker";
/// `attrs.via` for a link made from the shell (`inkhaven research --cite`).
pub(crate) const VIA_CLI: &str = "cli";
/// `attrs.stale_since` — RFC 3339, set when the citing paragraph's text no longer
/// matches the fingerprint it was cited with (LOOP-D).
pub(crate) const STALE_SINCE: &str = "stale_since";

// ───────────────────────── fingerprint ─────────────────────────

/// Hash a paragraph body exactly as the editor does: line endings normalised,
/// split on `\n`, each line hashed in order with the std `DefaultHasher`.
pub(crate) fn fingerprint_body(body: &str) -> u64 {
    let normalised = body.replace("\r\n", "\n").replace('\r', "\n");
    fingerprint_lines(normalised.split('\n'))
}

/// The editor-side form: hash the buffer's lines (already split).
pub(crate) fn fingerprint_lines<'a>(lines: impl Iterator<Item = &'a str>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for line in lines {
        line.hash(&mut h);
    }
    h.finish()
}

fn fingerprint_hex(fp: u64) -> String {
    format!("{fp:016x}")
}

fn fingerprint_of_attrs(attrs: &serde_json::Value) -> Option<u64> {
    attrs
        .get("fingerprint")
        .and_then(|v| v.as_str())
        .and_then(|s| u64::from_str_radix(s, 16).ok())
}

// ───────────────────────── the link ─────────────────────────

/// One fact a paragraph cites.
#[derive(Debug, Clone)]
pub(crate) struct CitedFact {
    pub fact: Uuid,
    pub edge: Uuid,
    pub fingerprint: Option<u64>,
    pub via: String,
    /// Set when the paragraph changed after citing (LOOP-D).
    pub stale_since: Option<String>,
}

/// One paragraph that cites a fact.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct UserRow {
    pub paragraph: String,
    pub path: String,
    pub first_line: String,
    pub via: String,
}

/// The Facts system book, if the project has one.
pub(crate) fn facts_book(h: &Hierarchy) -> Option<Uuid> {
    h.iter()
        .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(SYSTEM_TAG_FACTS))
        .map(|n| n.id)
}

fn under_book(h: &Hierarchy, book: Option<Uuid>, id: Uuid) -> bool {
    let Some(book) = book else { return false };
    let mut cur = h.get(id);
    while let Some(n) = cur {
        if n.id == book {
            return true;
        }
        cur = n.parent_id.and_then(|p| h.get(p));
    }
    false
}

/// Record that `paragraph` cites `fact`. Idempotent per (paragraph, fact): an
/// existing link is replaced so the stored fingerprint is the current one.
/// Returns `true` when the link is new, `false` when it was refreshed.
pub(crate) fn cite(
    store: &Store,
    paragraph: Uuid,
    fact: Uuid,
    fingerprint: u64,
    via: &str,
) -> Result<bool> {
    let existing: Vec<Uuid> = store
        .edges_out(paragraph, &[EdgeKind::Cites])?
        .into_iter()
        .filter(|e| matches!(e.dst, EndpointRef::Node(d) if d == fact))
        .map(|e| e.id)
        .collect();
    let edge = Edge::new(
        EndpointRef::Node(paragraph),
        EdgeKind::Cites,
        EndpointRef::Node(fact),
        EdgeOrigin::Authorial,
    )
    .with_attrs(serde_json::json!({ "fingerprint": fingerprint_hex(fingerprint), "via": via }));
    // 3.23 (audit C5) — one transaction: a failure keeps the old link.
    store.replace_edges(&existing, &[edge])?;
    Ok(existing.is_empty())
}

/// 3.24 RESRCH-ANSWER (ANSWER-A) — every manuscript paragraph that cites at
/// least one Facts-book fact: one edge query, for the tree-pane `◆` glyph.
pub(crate) fn cited_paragraph_ids(store: &Store, h: &Hierarchy) -> Result<std::collections::HashSet<Uuid>> {
    let book = facts_book(h);
    let mut out = std::collections::HashSet::new();
    for e in store.edges_of_kind(EdgeKind::Cites)? {
        let (EndpointRef::Node(para), EndpointRef::Node(fact)) = (&e.src, &e.dst) else { continue };
        if under_book(h, book, *fact) {
            out.insert(*para);
        }
    }
    Ok(out)
}

/// Whether `id` is `root` or sits below it.
pub(crate) fn under_root(h: &Hierarchy, root: Uuid, id: Uuid) -> bool {
    under_book(h, Some(root), id)
}

/// Remove the link. Returns `true` when something was removed.
pub(crate) fn uncite(store: &Store, paragraph: Uuid, fact: Uuid) -> Result<bool> {
    let existing: Vec<Uuid> = store
        .edges_out(paragraph, &[EdgeKind::Cites])?
        .into_iter()
        .filter(|e| matches!(e.dst, EndpointRef::Node(d) if d == fact))
        .map(|e| e.id)
        .collect();
    store.replace_edges(&existing, &[])?;
    Ok(!existing.is_empty())
}

/// The facts `paragraph` cites (only `Cites` edges whose destination is a node
/// inside the Facts book — snowball's work→work citations are not these).
pub(crate) fn cited_facts(store: &Store, h: &Hierarchy, paragraph: Uuid) -> Result<Vec<CitedFact>> {
    let book = facts_book(h);
    let mut out = Vec::new();
    for e in store.edges_out(paragraph, &[EdgeKind::Cites])? {
        let EndpointRef::Node(fact) = e.dst else { continue };
        if !under_book(h, book, fact) {
            continue;
        }
        out.push(CitedFact {
            fact,
            edge: e.id,
            fingerprint: fingerprint_of_attrs(&e.attrs),
            via: e.attrs.get("via").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            stale_since: e.attrs.get(STALE_SINCE).and_then(|v| v.as_str()).map(str::to_string),
        });
    }
    Ok(out)
}

// ───────────────────────── staleness (LOOP-D) ─────────────────────────

/// What a save does to one citation, given the fingerprint it was made with,
/// the paragraph's fingerprint now, and whether it is already flagged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StaleTransition {
    /// Text unchanged and unflagged, or changed and already flagged, or no
    /// fingerprint was recorded (a link from before 3.23).
    Keep,
    /// Text changed since citing: set `stale_since`.
    MarkStale,
    /// Text is back to what it was cited with: drop `stale_since`.
    Clear,
}

pub(crate) fn stale_transition(stored: Option<u64>, current: u64, already_stale: bool) -> StaleTransition {
    match stored {
        None => StaleTransition::Keep,
        Some(s) if s == current => {
            if already_stale {
                StaleTransition::Clear
            } else {
                StaleTransition::Keep
            }
        }
        Some(_) => {
            if already_stale {
                StaleTransition::Keep
            } else {
                StaleTransition::MarkStale
            }
        }
    }
}

/// Re-write an edge with new attrs (the store has no in-place update). The
/// endpoints, kind and origin are kept; the id changes. 3.23 (audit C5) —
/// delete and insert run in one transaction, so a failure leaves the old
/// edge in place instead of dropping the citation.
fn replace_edge_attrs(store: &Store, old: &Edge, attrs: serde_json::Value) -> Result<()> {
    let fresh = Edge::new(old.src.clone(), old.kind, old.dst.clone(), old.origin).with_attrs(attrs);
    store.replace_edges(&[old.id], &[fresh])?;
    Ok(())
}

/// After a save of `paragraph` whose text now hashes to `current`: flag the
/// citations the text drifted from, un-flag the ones it came back to. Returns
/// the facts that became stale on this save (for the one Output row). Decision
/// D3: a citation is never deleted here.
pub(crate) fn mark_stale(store: &Store, h: &Hierarchy, paragraph: Uuid, current: u64) -> Result<Vec<CitedFact>> {
    let book = facts_book(h);
    let mut newly = Vec::new();
    for e in store.edges_out(paragraph, &[EdgeKind::Cites])? {
        let EndpointRef::Node(fact) = e.dst else { continue };
        if !under_book(h, book, fact) {
            continue;
        }
        let stored = fingerprint_of_attrs(&e.attrs);
        let already = e.attrs.get(STALE_SINCE).is_some();
        match stale_transition(stored, current, already) {
            StaleTransition::Keep => {}
            StaleTransition::MarkStale => {
                let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                let mut attrs = e.attrs.clone();
                attrs[STALE_SINCE] = serde_json::Value::String(now.clone());
                replace_edge_attrs(store, &e, attrs)?;
                newly.push(CitedFact {
                    fact,
                    edge: e.id,
                    fingerprint: stored,
                    via: e.attrs.get("via").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    stale_since: Some(now),
                });
            }
            StaleTransition::Clear => {
                let mut attrs = e.attrs.clone();
                if let Some(o) = attrs.as_object_mut() {
                    o.remove(STALE_SINCE);
                }
                replace_edge_attrs(store, &e, attrs)?;
            }
        }
    }
    Ok(newly)
}

/// A citation whose paragraph changed after it was made.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct StaleLink {
    pub paragraph: String,
    pub path: String,
    pub first_line: String,
    pub fact: String,
    pub fact_path: String,
    pub fact_line: String,
    pub stale_since: String,
}

/// Every flagged citation in the project, newest flag first.
pub(crate) fn stale_links(store: &Store, layout: &ProjectLayout, h: &Hierarchy) -> Result<Vec<StaleLink>> {
    let book = facts_book(h);
    let mut rows = Vec::new();
    for e in store.edges_of_kind(EdgeKind::Cites)? {
        let (EndpointRef::Node(para), EndpointRef::Node(fact)) = (&e.src, &e.dst) else { continue };
        if !under_book(h, book, *fact) {
            continue;
        }
        let Some(since) = e.attrs.get(STALE_SINCE).and_then(|v| v.as_str()) else { continue };
        let (Some(pn), Some(fnode)) = (h.get(*para), h.get(*fact)) else { continue };
        rows.push(StaleLink {
            paragraph: para.to_string(),
            path: h.slug_path(pn),
            first_line: first_line(&paragraph_text(store, layout, pn).unwrap_or_default()),
            fact: fact.to_string(),
            fact_path: h.slug_path(fnode),
            fact_line: first_line(&paragraph_text(store, layout, fnode).unwrap_or_default()),
            stale_since: since.to_string(),
        });
    }
    rows.sort_by(|a, b| b.stale_since.cmp(&a.stale_since).then_with(|| a.path.cmp(&b.path)));
    Ok(rows)
}

/// A `model` / `web` fact older than the `/stale` threshold.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct AgingFact {
    pub age_days: i64,
    pub location: String,
    pub origin: String,
}

/// The age-based half of `/stale` (RESRCH-5 R5-F), shared by the TUI and the shell.
pub(crate) fn aging_facts(prov: &super::provenance::Provenance, h: &Hierarchy, days: i64) -> Vec<AgingFact> {
    let now = chrono::Utc::now();
    let mut rows: Vec<AgingFact> = Vec::new();
    for (id, rec) in &prov.facts {
        if !matches!(rec.origin.as_str(), "model" | "web") {
            continue;
        }
        let Ok(ts) = chrono::DateTime::parse_from_rfc3339(&rec.created_at) else { continue };
        let age = (now - ts.with_timezone(&chrono::Utc)).num_days();
        if age <= days {
            continue;
        }
        let location = Uuid::parse_str(id)
            .ok()
            .and_then(|u| h.get(u))
            .map(|n| h.slug_path(n))
            .unwrap_or_else(|| id.clone());
        rows.push(AgingFact { age_days: age, location, origin: rec.origin.clone() });
    }
    rows.sort_by(|a, b| b.age_days.cmp(&a.age_days));
    rows
}

/// Both halves of `/stale`: aging facts, then citations whose paragraph changed.
pub(crate) fn render_stale_report(days: i64, aging: &[AgingFact], changed: &[StaleLink]) -> String {
    let mut s = if aging.is_empty() {
        format!("No model/web facts older than {days} days — the corpus is fresh.\n")
    } else {
        let mut s = format!("[/stale — {} fact(s) older than {days} days · re-verify or /upgrade]\n", aging.len());
        for a in aging {
            s.push_str(&format!("· {}d  [{}]  {}\n", a.age_days, a.origin, a.location));
        }
        s
    };
    s.push('\n');
    if changed.is_empty() {
        s.push_str("No cited paragraph has changed since it was cited.\n");
    } else {
        s.push_str(&format!(
            "[changed paragraphs — {} citation{} predate{} the text {} support{} · re-cite (Ctrl+V @ → Tab) or re-run Confront]\n",
            changed.len(),
            if changed.len() == 1 { "" } else { "s" },
            if changed.len() == 1 { "s" } else { "" },
            if changed.len() == 1 { "it" } else { "they" },
            if changed.len() == 1 { "s" } else { "" },
        ));
        for r in changed {
            let day: String = r.stale_since.chars().take(10).collect();
            s.push_str(&format!("· {day}  {} → {}  — {}\n", r.path, r.fact_path, r.first_line));
        }
        // 3.24 RESRCH-ANSWER (ANSWER-C) — the flag is only the beginning.
        s.push_str(&format!(
            "{} changed paragraph{} — /drift [scope] re-judges the links (inkhaven research --drift all)\n",
            changed.iter().map(|r| r.paragraph.as_str()).collect::<std::collections::BTreeSet<_>>().len(),
            if changed.iter().map(|r| r.paragraph.as_str()).collect::<std::collections::BTreeSet<_>>().len() == 1 { "" } else { "s" },
        ));
    }
    s
}

/// `inkhaven research --stale [DAYS]`.
pub(crate) fn stale_cli(layout: &ProjectLayout, store: &Store, days: i64) -> Result<()> {
    if days < 1 {
        return Err(anyhow!("--stale takes a positive number of days"));
    }
    let h = open(layout, store)?;
    let prov = super::provenance::Provenance::load(layout);
    let aging = aging_facts(&prov, &h, days);
    let changed = stale_links(store, layout, &h)?;
    print!("{}", render_stale_report(days, &aging, &changed));
    Ok(())
}

/// Whether `id` is a node inside the Facts book.
pub(crate) fn is_fact(h: &Hierarchy, id: Uuid) -> bool {
    under_book(h, facts_book(h), id)
}

/// How many facts `paragraph` cites — the `◆n` chip. Never fails (a store
/// error reads as 0; the chip is decoration).
pub(crate) fn cited_count(store: &Store, h: &Hierarchy, paragraph: Uuid) -> usize {
    cited_facts(store, h, paragraph).map(|v| v.len()).unwrap_or(0)
}

/// The paragraphs that cite `fact`, in manuscript order (slug path).
pub(crate) fn users_of(
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    fact: Uuid,
) -> Result<Vec<UserRow>> {
    let mut rows = Vec::new();
    for e in store.edges_in(fact, &[EdgeKind::Cites, EdgeKind::SourcedFrom])? {
        let EndpointRef::Node(para) = e.src else { continue };
        let Some(node) = h.get(para) else { continue };
        // A `SourcedFrom` user is a Timeline event promoted from this fact (LOOP-E).
        let is_event = e.kind == EdgeKind::SourcedFrom;
        if is_event && e.origin != EdgeOrigin::Promoted {
            continue;
        }
        let text = paragraph_text(store, layout, node).unwrap_or_default();
        rows.push(UserRow {
            paragraph: para.to_string(),
            path: h.slug_path(node),
            first_line: if is_event { format!("[event] {}", node.title) } else { first_line(&text) },
            via: if is_event {
                "event".to_string()
            } else {
                e.attrs.get("via").and_then(|v| v.as_str()).unwrap_or("").to_string()
            },
        });
    }
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(rows)
}

// ───────────────────────── text access ─────────────────────────

/// A paragraph's prose: the on-disk file first (what the editor shows), the
/// document store as the fallback (paragraphs some import flows keep only there).
pub(crate) fn paragraph_text(store: &Store, layout: &ProjectLayout, node: &Node) -> Option<String> {
    if let Some(rel) = node.file.as_deref() {
        if let Ok(s) = std::fs::read_to_string(layout.root.join(rel)) {
            return Some(s);
        }
    }
    match store.get_content(node.id) {
        Ok(Some(bytes)) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        _ => None,
    }
}

/// The first prose line of a body — skipping a Typst `= Title` heading and blank
/// lines — capped for a picker row or a report line.
pub(crate) fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("= ") && !l.starts_with("//"))
        .unwrap_or("");
    let mut s: String = line.chars().take(90).collect();
    if line.chars().count() > 90 {
        s.push('…');
    }
    s
}

// ───────────────────────── path resolution ─────────────────────────

/// Resolve a node reference typed by the author: a UUID, an exact slug path,
/// a case-insensitive slug path, or (when `book_tag` names a system book) the
/// path with the book's own slug prefixed. `Err` carries the reason.
pub(crate) fn resolve_node(
    h: &Hierarchy,
    reference: &str,
    book_tag: Option<&str>,
) -> std::result::Result<Uuid, String> {
    let r = reference.trim().trim_matches('/');
    if r.is_empty() {
        return Err("empty path".to_string());
    }
    if let Ok(id) = Uuid::parse_str(r) {
        return h.get(id).map(|n| n.id).ok_or_else(|| format!("no node with id {r}"));
    }
    if let Some(n) = h.find_by_path(r) {
        return Ok(n.id);
    }
    let book_slug = book_tag.and_then(|tag| {
        h.iter()
            .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(tag))
            .map(|n| n.slug.clone())
    });
    let mut candidates = vec![r.to_lowercase()];
    if let Some(slug) = &book_slug {
        let lower = r.to_lowercase();
        if !lower.starts_with(&format!("{}/", slug.to_lowercase())) {
            candidates.push(format!("{}/{}", slug.to_lowercase(), lower));
        }
    }
    for n in h.iter() {
        let p = h.slug_path(n).to_lowercase();
        if candidates.iter().any(|c| *c == p) {
            return Ok(n.id);
        }
    }
    Err(match book_tag {
        Some(tag) => format!("no node at `{reference}` in the {tag} book"),
        None => format!("no node at `{reference}`"),
    })
}

/// Resolve a reference that must be a Facts-book paragraph.
pub(crate) fn resolve_fact(h: &Hierarchy, reference: &str) -> std::result::Result<Uuid, String> {
    let id = resolve_node(h, reference, Some(SYSTEM_TAG_FACTS))?;
    let node = h.get(id).ok_or_else(|| format!("no node at `{reference}`"))?;
    if node.kind != NodeKind::Paragraph {
        return Err(format!("`{reference}` is a {:?}, not a fact paragraph", node.kind));
    }
    if !under_book(h, facts_book(h), id) {
        return Err(format!("`{reference}` is not in the Facts book"));
    }
    Ok(id)
}

/// Resolve a reference that must be a paragraph in a user (non-system) book.
pub(crate) fn resolve_manuscript_paragraph(
    h: &Hierarchy,
    reference: &str,
) -> std::result::Result<Uuid, String> {
    let id = resolve_node(h, reference, None)?;
    let node = h.get(id).ok_or_else(|| format!("no node at `{reference}`"))?;
    if node.kind != NodeKind::Paragraph {
        return Err(format!("`{reference}` is a {:?}, not a paragraph", node.kind));
    }
    if h.under_system_book(id) {
        return Err(format!("`{reference}` is in a system book, not the manuscript"));
    }
    Ok(id)
}

// ───────────────────────── the source key behind a fact ─────────────────────────

/// What a provenance `detail` lets us match against the Sources book: a DOI
/// (`doi:10.1000/x`) or a scholarly `source:id` pair, which auto-cite records in
/// the entry's `note` as `"<source> <id>"`. Wikidata Q-ids, geonames ids and
/// prose details match nothing — those facts have no bibliography entry.
pub(crate) fn source_matchers(detail: &str) -> Option<(Option<String>, Option<String>)> {
    // READ-B — the gates append ` · fact-check: …` / ` · triangulation: …` to a
    // gated fact's detail; the identifier is what precedes the first ` · `
    // (a DOI or provider id never contains one).
    let d = detail.split(" · ").next().unwrap_or("").trim();
    if d.is_empty() {
        return None;
    }
    if let Some(doi) = d.strip_prefix("doi:") {
        let doi = super::health::norm_doi(doi);
        return (!doi.is_empty()).then_some((Some(doi), None));
    }
    let (src, id) = d.split_once(':')?;
    let (src, id) = (src.trim(), id.trim());
    if src.is_empty() || id.is_empty() || src.contains(' ') || matches!(src, "http" | "https") {
        return None;
    }
    Some((None, Some(format!("{src} {id}").to_lowercase())))
}

/// The `@key` of the Sources-book entry a fact's provenance points at, if any.
pub(crate) fn source_key_for_detail(store: &Store, h: &Hierarchy, detail: &str) -> Option<String> {
    let (doi, note) = source_matchers(detail)?;
    let sources = h
        .iter()
        .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(SYSTEM_TAG_SOURCES))?;
    for id in h.collect_subtree(sources.id) {
        let Some(node) = h.get(id) else { continue };
        if node.kind != NodeKind::Paragraph {
            continue;
        }
        let Ok(Some(bytes)) = store.get_content(id) else { continue };
        let Ok(text) = std::str::from_utf8(&bytes) else { continue };
        let body = if text.trim_start().starts_with("= ") {
            text.splitn(2, '\n').nth(1).unwrap_or("")
        } else {
            text
        };
        let Some(e) = crate::sources::BibEntry::from_hjson(body) else { continue };
        if !e.is_valid() {
            continue;
        }
        let doi_hit = match (&doi, &e.doi) {
            (Some(want), Some(have)) => have.trim().to_lowercase() == *want,
            _ => false,
        };
        let note_hit = match (&note, &e.note) {
            (Some(want), Some(have)) => have.trim().to_lowercase() == *want,
            _ => false,
        };
        if doi_hit || note_hit {
            return Some(e.key.clone());
        }
    }
    None
}

// ───────────────────────── claims ─────────────────────────

/// What kind of checkable thing a sentence carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ClaimKind {
    Quantity,
    Date,
    Name,
}

/// One detected claim: the token that triggered it and the sentence it sits in.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Claim {
    pub kind: ClaimKind,
    pub token: String,
    pub sentence: String,
}

/// Everything the detector needs that comes from the project: the names it knows
/// (lowercased) and the continuity lexicon for spelled-out quantities in the
/// project language.
pub(crate) struct ClaimContext {
    names: Vec<String>,
    lexicon: Option<crate::continuity::ContinuityLexicon>,
}

impl ClaimContext {
    /// Build from the project: glossary surface forms, the Characters and Places
    /// rosters, and the World definition's declared places.
    pub(crate) fn build(store: &Store, layout: &ProjectLayout, h: &Hierarchy, cfg: &Config) -> Self {
        let mut names: BTreeSet<String> = BTreeSet::new();
        for e in crate::glossary::glossary_entries_from_store(store, h, None) {
            for f in e.surface_forms() {
                names.insert(f.to_lowercase());
            }
        }
        for tag in [crate::store::SYSTEM_TAG_CHARACTERS, crate::store::SYSTEM_TAG_PLACES] {
            for (_, name) in crate::continuity_intel::introduce::roster(h, tag) {
                names.insert(name.to_lowercase());
            }
        }
        if let Ok(raw) = std::fs::read_to_string(layout.root.join("world.hjson")) {
            if let Ok(def) = crate::world::types::WorldDefinition::from_hjson(&raw) {
                for p in crate::world::fact_check::declared_places(&def) {
                    names.insert(p.name.to_lowercase());
                }
            }
        }
        // Two-character "names" match inside ordinary words far too often.
        let names: Vec<String> =
            names.into_iter().filter(|n| n.trim().chars().count() >= 3).collect();
        let language = if cfg.language.trim().is_empty() { "english".to_string() } else { cfg.language.clone() };
        Self { names, lexicon: crate::continuity::built_in_lexicon(&language) }
    }

    /// A context with only the given names — for tests.
    #[cfg(test)]
    pub(crate) fn with_names(names: &[&str]) -> Self {
        Self {
            names: names.iter().map(|n| n.to_lowercase()).collect(),
            lexicon: crate::continuity::built_in_lexicon("english"),
        }
    }
}

/// Trim punctuation off both ends of a whitespace token; inner `.`/`,`/`-`/`/`
/// stay (`(1,200).` → `1,200`, `1847.3.12,` → `1847.3.12`).
fn strip_token(tok: &str) -> &str {
    tok.trim_matches(|c: char| !c.is_alphanumeric())
}

/// `1847`, `1840s`.
fn is_year(tok: &str) -> bool {
    let t = tok.strip_suffix('s').unwrap_or(tok);
    t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()) && (1000..=2999).contains(&t.parse::<u32>().unwrap_or(0))
}

/// A date-shaped token: two or three numeric segments joined by `.`, `-` or `/`
/// with a four-digit year at either end and the other segments at most two
/// digits (`1847.3.12`, `12/03/1847`). The project calendar is deliberately not
/// consulted: it reads `3.5` as year 3, month 5, and prose means a decimal.
/// Invented-calendar dates with era letters (`1A.3.15`) are not detected.
fn is_calendar_date(tok: &str) -> bool {
    if !tok.chars().any(|c| c.is_ascii_digit()) || !tok.chars().any(|c| matches!(c, '.' | '-' | '/')) {
        return false;
    }
    if !tok.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '/')) {
        return false;
    }
    let dotted: String = tok.chars().map(|c| if matches!(c, '-' | '/') { '.' } else { c }).collect();
    let segs: Vec<&str> = dotted.split('.').collect();
    (2..=3).contains(&segs.len())
        && segs.iter().all(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        && (is_year(segs[0]) || is_year(segs[segs.len() - 1]))
        && segs.iter().filter(|s| !is_year(s)).all(|s| s.len() <= 2)
}

/// A token that starts with a digit and is not a year or a date: `40`, `3.5`,
/// `1,200`, `40km`, `3rd`.
fn is_quantity(tok: &str) -> bool {
    tok.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn contains_word(haystack_lc: &str, needle_lc: &str) -> bool {
    let mut from = 0;
    while let Some(pos) = haystack_lc[from..].find(needle_lc) {
        let start = from + pos;
        let end = start + needle_lc.len();
        let before_ok = start == 0 || !haystack_lc[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric());
        let after_ok = end >= haystack_lc.len() || !haystack_lc[end..].chars().next().is_some_and(|c| c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        from = end;
        if from >= haystack_lc.len() {
            break;
        }
    }
    false
}

/// Split prose into sentences at `.`, `!` or `?` followed by whitespace or the
/// end — so `1847.3.12` and `3.5` stay whole, which `continuity::split_sentences`
/// (a plain split on the punctuation) would not keep.
fn split_claim_sentences(prose: &str) -> Vec<String> {
    let chars: Vec<char> = prose.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, c) in chars.iter().enumerate() {
        cur.push(*c);
        if matches!(c, '.' | '!' | '?') {
            let next = chars.get(i + 1);
            if next.is_none_or(|n| n.is_whitespace()) {
                let s = cur.trim().to_string();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
            }
        }
    }
    let s = cur.trim().to_string();
    if !s.is_empty() {
        out.push(s);
    }
    out
}

/// Prose only: drop Typst headings, directives and line comments.
fn prose_of(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("= ") && !l.starts_with("//") && !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The checkable claims in a paragraph body (decision D2).
pub(crate) fn claims_in(text: &str, ctx: &ClaimContext) -> Vec<Claim> {
    let prose = prose_of(text);
    if prose.trim().is_empty() {
        return Vec::new();
    }
    let sentences = split_claim_sentences(&prose);
    let spelled: Vec<crate::continuity::Quantity> = match &ctx.lexicon {
        Some(lex) => crate::continuity::extract_quantities(&sentences, lex),
        None => Vec::new(),
    };
    let mut out = Vec::new();
    for (si, sentence) in sentences.iter().enumerate() {
        let mut seen: BTreeSet<(ClaimKind, String)> = BTreeSet::new();
        let mut push = |kind: ClaimKind, token: &str, out: &mut Vec<Claim>| {
            if seen.insert((kind, token.to_lowercase())) {
                out.push(Claim { kind, token: token.to_string(), sentence: sentence.trim().to_string() });
            }
        };
        for raw in sentence.split_whitespace() {
            let tok = strip_token(raw);
            if tok.is_empty() {
                continue;
            }
            if is_year(tok) || is_calendar_date(tok) {
                push(ClaimKind::Date, tok, &mut out);
            } else if is_quantity(tok) {
                push(ClaimKind::Quantity, tok, &mut out);
            }
        }
        for q in spelled.iter().filter(|q| q.sentence == si) {
            push(ClaimKind::Quantity, q.raw.trim(), &mut out);
        }
        let has_anchor = out
            .iter()
            .any(|c| c.sentence == sentence.trim() && matches!(c.kind, ClaimKind::Quantity | ClaimKind::Date));
        if has_anchor {
            let lc = sentence.to_lowercase();
            for name in &ctx.names {
                if contains_word(&lc, name) {
                    push(ClaimKind::Name, name, &mut out);
                }
            }
        }
    }
    out
}

impl PartialOrd for ClaimKind {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for ClaimKind {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (*self as u8).cmp(&(*other as u8))
    }
}

// ───────────────────────── the unsupported scan ─────────────────────────

/// A manuscript paragraph with claims and the facts it cites.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct ClaimRow {
    pub paragraph: String,
    pub path: String,
    pub claims: usize,
    pub quantities: usize,
    pub dates: usize,
    pub names: usize,
    pub cited: usize,
    pub sample: String,
}

/// The user (non-system, root-level) books.
pub(crate) fn user_books(h: &Hierarchy) -> Vec<Uuid> {
    h.iter()
        .filter(|n| n.kind == NodeKind::Book && n.parent_id.is_none() && n.system_tag.is_none())
        .map(|n| n.id)
        .collect()
}

/// 3.23 (audit C10) — whether a paragraph sits in a book's Timeline chapter.
/// Its paragraphs are event records (dates and numbers by construction), not
/// prose that can be unsupported or turned into a research question.
pub(crate) fn under_timeline(h: &Hierarchy, node: &crate::store::node::Node) -> bool {
    h.ancestors(node).iter().any(|a| a.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_BOOK_TIMELINE))
}

/// Scan the paragraphs under `root` (a user book or a chapter inside one) and
/// return every paragraph that carries at least one claim, with its cited-fact
/// count. The caller filters `cited == 0` for the unsupported list; the doctor
/// uses the full set for its ratio.
pub(crate) fn claim_rows(
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    ctx: &ClaimContext,
    root: Uuid,
) -> Result<Vec<ClaimRow>> {
    let mut rows = Vec::new();
    for id in h.collect_subtree(root) {
        let Some(node) = h.get(id) else { continue };
        if node.kind != NodeKind::Paragraph || under_timeline(h, node) {
            continue;
        }
        let Some(text) = paragraph_text(store, layout, node) else { continue };
        let claims = claims_in(&text, ctx);
        if claims.is_empty() {
            continue;
        }
        let cited = store
            .edges_out(id, &[EdgeKind::Cites])?
            .iter()
            .filter(|e| matches!(e.dst, EndpointRef::Node(d) if under_book(h, facts_book(h), d)))
            .count();
        let sample = claims
            .iter()
            .find(|c| matches!(c.kind, ClaimKind::Date | ClaimKind::Quantity))
            .map(|c| c.sentence.clone())
            .unwrap_or_default();
        rows.push(ClaimRow {
            paragraph: id.to_string(),
            path: h.slug_path(node),
            claims: claims.len(),
            quantities: claims.iter().filter(|c| c.kind == ClaimKind::Quantity).count(),
            dates: claims.iter().filter(|c| c.kind == ClaimKind::Date).count(),
            names: claims.iter().filter(|c| c.kind == ClaimKind::Name).count(),
            cited,
            sample: {
                let s: String = sample.chars().take(100).collect();
                if sample.chars().count() > 100 { format!("{s}…") } else { s }
            },
        });
    }
    Ok(rows)
}

/// `claim_rows` filtered to the paragraphs that cite nothing.
pub(crate) fn unsupported(
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    ctx: &ClaimContext,
    root: Uuid,
) -> Result<Vec<ClaimRow>> {
    Ok(claim_rows(store, layout, h, ctx, root)?.into_iter().filter(|r| r.cited == 0).collect())
}

/// Resolve the `--unsupported` / `/unsupported` argument: `all` (or empty) means
/// every user book; otherwise a user book or a chapter path inside one.
pub(crate) fn resolve_scan_roots(h: &Hierarchy, arg: &str) -> std::result::Result<Vec<Uuid>, String> {
    let a = arg.trim();
    if a.is_empty() || a.eq_ignore_ascii_case("all") || a == "*" {
        let books = user_books(h);
        if books.is_empty() {
            return Err("no user books in this project".to_string());
        }
        return Ok(books);
    }
    let id = resolve_node(h, a, None)?;
    let node = h.get(id).ok_or_else(|| format!("no node at `{a}`"))?;
    if node.kind == NodeKind::Paragraph {
        return Err(format!("`{a}` is a paragraph — name a book or a chapter"));
    }
    if h.under_system_book(id) || (node.kind == NodeKind::Book && node.system_tag.is_some()) {
        return Err(format!("`{a}` is a system book — the scan runs over the manuscript"));
    }
    if node.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_BOOK_TIMELINE) {
        return Err(format!("`{a}` is the Timeline chapter — its paragraphs are events, not prose"));
    }
    Ok(vec![id])
}

// ───────────────────────── questions from the manuscript (LOOP-C) ─────────────────────────

/// One line of a batch questions file: the question and its optional `→ path`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct QuestionLine {
    pub question: String,
    pub target: Option<String>,
}

/// Split a batch line at the first `→` / `->` outside double quotes (the same
/// rule `/fact "…" → path` uses). An arrow inside the quoted question is text.
///
/// 3.23 (audit C7) — a `\"` is a literal quote and does not toggle the quote
/// state (`questions_for` writes inner quotes that way), and when the line's
/// quotes do not balance the state is meaningless, so the split falls back to
/// the LAST arrow: a `→ facts/...` target never contains one, while an odd
/// quote in the question used to swallow the target.
pub(crate) fn split_arrow(line: &str) -> QuestionLine {
    let mut in_quote = false;
    let mut quotes = 0usize;
    let mut first_outside: Option<(usize, usize)> = None;
    let mut last_any: Option<(usize, usize)> = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        let arrow = match c {
            '→' => Some('→'.len_utf8()),
            '-' if line[i + 1..].starts_with('>') => Some(2),
            _ => None,
        };
        if let Some(w) = arrow {
            last_any = Some((i, w));
            if !in_quote && first_outside.is_none() {
                first_outside = Some((i, w));
            }
        } else if c == '"' && !escaped {
            in_quote = !in_quote;
            quotes += 1;
        }
        escaped = c == '\\' && !escaped;
    }
    let cut = if quotes % 2 == 1 { last_any } else { first_outside };
    match cut {
        None => QuestionLine { question: line.trim().to_string(), target: None },
        Some((i, w)) => {
            let tail = line[i + w..].trim();
            QuestionLine {
                question: line[..i].trim().to_string(),
                target: (!tail.is_empty()).then(|| tail.trim_matches('/').to_string()),
            }
        }
    }
}

/// The claim-bearing sentences of a body, in order, deduplicated.
fn claim_sentences(text: &str, ctx: &ClaimContext) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for c in claims_in(text, ctx) {
        if matches!(c.kind, ClaimKind::Quantity | ClaimKind::Date) && seen.insert(c.sentence.clone()) {
            out.push(c.sentence);
        }
    }
    out
}

/// The questions a scan root (user book or chapter) raises: one per
/// claim-bearing sentence, `Is it true that "<sentence>"?`, each targeted at
/// `facts/<book-slug>/<chapter-slug>` so the batch runner files the answer
/// beside the chapter it supports (`facts/<book-slug>` for a paragraph directly
/// under the book). Deterministic.
pub(crate) fn questions_for(
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    ctx: &ClaimContext,
    root: Uuid,
) -> Result<Vec<QuestionLine>> {
    let facts_slug = facts_book(h).and_then(|id| h.get(id)).map(|n| n.slug.clone()).unwrap_or_else(|| "facts".into());
    let mut out = Vec::new();
    for id in h.collect_subtree(root) {
        let Some(node) = h.get(id) else { continue };
        if node.kind != NodeKind::Paragraph || under_timeline(h, node) {
            continue;
        }
        let Some(text) = paragraph_text(store, layout, node) else { continue };
        let sentences = claim_sentences(&text, ctx);
        if sentences.is_empty() {
            continue;
        }
        let ancestors = h.ancestors(node);
        let book = ancestors.iter().find(|n| n.kind == NodeKind::Book);
        let chapter = ancestors.iter().find(|n| n.kind == NodeKind::Chapter);
        let target = match (book, chapter) {
            (Some(b), Some(c)) => format!("{facts_slug}/{}/{}", b.slug, c.slug),
            (Some(b), None) => format!("{facts_slug}/{}", b.slug),
            _ => facts_slug.clone(),
        };
        for s in sentences {
            // Inner quotes are escaped so the line's quote count stays balanced
            // for `split_arrow` (audit C7).
            let s = s.trim().trim_end_matches(['.', '!', '?']).replace('"', "\\\"");
            out.push(QuestionLine { question: format!("Is it true that \"{s}\"?"), target: Some(target.clone()) });
        }
    }
    Ok(out)
}

/// The batch file text: a header, then one `question → target` per line.
pub(crate) fn render_questions_file(scope: &str, lines: &[QuestionLine]) -> String {
    let mut s = format!(
        "# Research questions from {scope} — generated {} by inkhaven research --questions-from\n\
         # One question per line. `→ facts/<book>/<chapter>` files the answer beside the chapter it supports\n\
         # (the chapter is created under the Facts book on an --auto-confirm run if it does not exist).\n\
         # Run: inkhaven research --batch <this file> [--auto-confirm --confidence 0.8]\n\n",
        chrono::Utc::now().format("%Y-%m-%d")
    );
    for l in lines {
        match &l.target {
            Some(t) => s.push_str(&format!("{} → {t}\n", l.question)),
            None => s.push_str(&format!("{}\n", l.question)),
        }
    }
    s
}

/// Resolve a `→ path` that must lie inside the Facts book (any node kind: the
/// book, a chapter, a subchapter, or a paragraph to insert after).
pub(crate) fn resolve_facts_target(h: &Hierarchy, path: &str) -> std::result::Result<Uuid, String> {
    let id = resolve_node(h, path, Some(SYSTEM_TAG_FACTS))?;
    if !is_fact(h, id) {
        return Err(format!("`{path}` is not in the Facts book"));
    }
    Ok(id)
}

fn humanize(slug: &str) -> String {
    let mut out = String::new();
    for (i, w) in slug.split(['-', '_']).filter(|w| !w.is_empty()).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut cs = w.chars();
        if let Some(f) = cs.next() {
            out.extend(f.to_uppercase());
            out.push_str(cs.as_str());
        }
    }
    out
}

/// Resolve a `→ path`, creating the missing chapter (and one subchapter) under
/// the Facts book when the path is `facts/<a>[/<b>]` — the shape
/// `--questions-from` emits. Anything deeper, or outside the Facts book, is an
/// error. Reloads `h` after each creation and announces it on stderr.
pub(crate) fn ensure_facts_target(store: &Store, cfg: &Config, h: &mut Hierarchy, path: &str) -> Result<Uuid> {
    if let Ok(id) = resolve_facts_target(h, path) {
        return Ok(id);
    }
    let facts_id = facts_book(h).ok_or_else(|| anyhow!("no Facts book"))?;
    let facts_slug = h.get(facts_id).map(|n| n.slug.to_lowercase()).unwrap_or_else(|| "facts".into());
    let segs: Vec<&str> = path.trim().trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    let rest: Vec<&str> = match segs.first() {
        Some(first) if first.eq_ignore_ascii_case(&facts_slug) => segs[1..].to_vec(),
        _ => segs.clone(),
    };
    if rest.is_empty() || rest.len() > 2 {
        return Err(anyhow!("`{path}` must be facts/<chapter>[/<subchapter>] to be created"));
    }
    let mut cur = facts_id;
    for (depth, seg) in rest.iter().enumerate() {
        let want = seg.to_lowercase();
        let existing = h
            .children_of(Some(cur))
            .into_iter()
            .find(|n| n.slug.to_lowercase() == want && n.kind != NodeKind::Paragraph)
            .map(|n| n.id);
        cur = match existing {
            Some(id) => id,
            None => {
                let parent = h.get(cur).cloned().ok_or_else(|| anyhow!("parent vanished"))?;
                let kind = if depth == 0 { NodeKind::Chapter } else { NodeKind::Subchapter };
                let node = store.create_node(
                    cfg,
                    h,
                    kind,
                    &humanize(seg),
                    Some(&parent),
                    Some(seg),
                    crate::store::InsertPosition::End,
                )?;
                *h = Hierarchy::load(store)?;
                eprintln!("· created {}", h.get(node.id).map(|n| h.slug_path(n)).unwrap_or_default());
                node.id
            }
        };
    }
    Ok(cur)
}

/// `--rewrite`: one provider call per target group turns the templated lines
/// into real research questions. Lines keep their `→` target; a reply whose
/// count does not match the group leaves that group as it was. Returns how many
/// lines were rewritten.
pub(crate) fn rewrite_questions(
    ai: &crate::ai::AiClient,
    model: &str,
    language: &str,
    lines: &mut [QuestionLine],
) -> Result<usize> {
    use std::collections::BTreeMap;
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, l) in lines.iter().enumerate() {
        groups.entry(l.target.clone().unwrap_or_default()).or_default().push(i);
    }
    let mut rewritten = 0usize;
    for (_, idxs) in groups {
        let numbered: String = idxs
            .iter()
            .enumerate()
            .map(|(n, i)| format!("{}. {}\n", n + 1, lines[*i].question))
            .collect();
        let system = format!(
            "You turn flat claim checks from a manuscript into precise research questions a fact-checker \
             could answer from sources. Keep every number, date and name. One question per input line, \
             same order, same count, numbered exactly like the input (`1.`, `2.`, …), nothing else. \
             Write in {language}."
        );
        let reply = crate::ai::stream::collect_blocking(ai.client.clone(), model.to_string(), Some(system), numbered)
            .map_err(|e| anyhow!("rewrite: {e}"))?;
        let mut parsed: Vec<String> = Vec::new();
        for raw in reply.lines() {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            let body = t
                .split_once(|c: char| c == '.' || c == ')')
                .filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                .map(|(_, rest)| rest.trim())
                .unwrap_or(t);
            parsed.push(body.to_string());
        }
        if parsed.len() != idxs.len() {
            eprintln!("! rewrite returned {} line(s) for {} question(s); group kept as templated", parsed.len(), idxs.len());
            continue;
        }
        for (i, q) in idxs.iter().zip(parsed) {
            if !q.is_empty() {
                lines[*i].question = q;
                rewritten += 1;
            }
        }
    }
    Ok(rewritten)
}

/// `inkhaven research --questions-from <scope> [-o FILE] [--rewrite]`.
pub(crate) fn questions_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    scope: &str,
    out: Option<&str>,
    rewrite: bool,
) -> Result<()> {
    let h = open(layout, store)?;
    let roots = resolve_scan_roots(&h, scope).map_err(|e| anyhow!("{e}"))?;
    let ctx = ClaimContext::build(store, layout, &h, cfg);
    let mut lines = Vec::new();
    for root in roots {
        lines.extend(questions_for(store, layout, &h, &ctx, root)?);
    }
    let label = if scope.trim().is_empty() || scope.eq_ignore_ascii_case("all") || scope == "*" {
        "the manuscript".to_string()
    } else {
        format!("`{scope}`")
    };
    if lines.is_empty() {
        return Err(anyhow!("nothing to ask: no checkable claims in {label} (a number, a date, or a known name beside one)"));
    }
    if rewrite {
        let ai = crate::ai::AiClient::from_config(&cfg.llm).map_err(|e| anyhow!("no LLM provider: {e}"))?;
        let (model, _env) = ai.resolve_provider(&cfg.llm, None).map_err(|e| anyhow!("provider: {e}"))?;
        let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
        let n = rewrite_questions(&ai, &model, super::extract::language_name(&lang), &mut lines)?;
        eprintln!("rewrote {n} of {} question(s)", lines.len());
    }
    let text = render_questions_file(&label, &lines);
    match out {
        Some(p) => {
            std::fs::write(p, &text).map_err(|e| anyhow!("write {p}: {e}"))?;
            eprintln!("{} question(s) → {p} · run: inkhaven research --batch {p}", lines.len());
        }
        None => print!("{text}"),
    }
    Ok(())
}

// ───────────────────────── a dated fact becomes a Timeline event (LOOP-E) ─────────────────────────

/// Options for `/event` / `--event`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EventOptions<'a> {
    /// The user book whose Timeline chapter receives the event (the one user
    /// book when `None`).
    pub book: Option<&'a str>,
    /// Story track label.
    pub track: Option<&'a str>,
    /// Explicit start date; otherwise the first date-shaped token of the fact.
    pub start: Option<&'a str>,
}

/// What `promote_to_event` made.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct PromotedEvent {
    pub event: String,
    pub fact: String,
    pub fact_path: String,
    pub title: String,
    pub book: String,
    pub start: String,
    pub precision: String,
    pub date_token: String,
}

/// The first date-shaped token of a fact body, in the year-first dotted form
/// the calendar reads: a four-digit year (`1821`, `1820s` → `1820`) or a
/// calendar date (`1847.3.12`, `12/03/1847` → `1847.03.12`).
///
/// 3.23 (audit C8) — a bare four-digit number counts as a year only beside a
/// marker: a month name, an era marker (`AD`, `BC`, `CE`, `BCE`, `AH`) or a
/// temporal preposition (`in 1821`, `since 1821`, `circa 1821`); `2000 men`
/// is a quantity. A decade (`1820s`) needs no marker. A day-first date is
/// turned round, so `12/03/1847` reaches the calendar as `1847.03.12` instead
/// of being read as year 12.
pub(crate) fn first_date_token(text: &str) -> Option<String> {
    let prose = prose_of(text);
    let raw: Vec<&str> = prose.split_whitespace().collect();
    for (i, r) in raw.iter().enumerate() {
        let tok = strip_token(r);
        if tok.is_empty() {
            continue;
        }
        if is_year(tok) {
            let decade = tok.ends_with('s');
            let before = i.checked_sub(1).map(|j| strip_token(raw[j]));
            let after = raw.get(i + 1).map(|t| strip_token(t));
            if decade || before.is_some_and(year_marker_before) || after.is_some_and(year_marker_after) {
                return Some(tok.trim_end_matches('s').to_string());
            }
            continue;
        }
        if is_calendar_date(tok) {
            let dotted: String = tok.chars().map(|c| if matches!(c, '-' | '/') { '.' } else { c }).collect();
            let mut segs: Vec<&str> = dotted.split('.').collect();
            if !is_year(segs[0]) && is_year(segs[segs.len() - 1]) {
                segs.reverse();
            }
            return Some(segs.join("."));
        }
    }
    None
}

const MONTHS: &[&str] = &[
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november",
    "december", "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec",
];
const ERAS: &[&str] = &["ad", "bc", "ce", "bce", "ah", "a.d", "b.c", "c.e", "b.c.e"];
const YEAR_PREPOSITIONS: &[&str] = &[
    "in", "since", "until", "till", "by", "before", "after", "from", "circa", "c", "ca", "around", "about", "year",
    "during", "between", "of", "anno",
];

/// Whether the token before a bare four-digit number marks it as a year.
fn year_marker_before(tok: &str) -> bool {
    let t = tok.trim_end_matches('.').to_lowercase();
    MONTHS.contains(&t.as_str()) || ERAS.contains(&t.as_str()) || YEAR_PREPOSITIONS.contains(&t.as_str())
}

/// Whether the token after a bare four-digit number marks it as a year.
fn year_marker_after(tok: &str) -> bool {
    let t = tok.trim_end_matches('.').to_lowercase();
    MONTHS.contains(&t.as_str()) || ERAS.contains(&t.as_str())
}

/// Create a Timeline event from a fact through the `inkhaven event add` path
/// and record `event → fact` as a `SourcedFrom` edge (origin `Promoted`), so
/// the event's evidence is on the graph and `/used` lists the event among the
/// fact's users. Refuses when the Timeline is off or no date can be read.
pub(crate) fn promote_to_event(
    cfg: &Config,
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    fact: Uuid,
    opts: EventOptions<'_>,
) -> Result<PromotedEvent> {
    if !cfg.timeline.enabled {
        return Err(anyhow!("the Timeline is off — set `timeline.enabled: true` in inkhaven.hjson first"));
    }
    let node = h.get(fact).ok_or_else(|| anyhow!("no such fact"))?;
    if !is_fact(h, fact) || node.kind != NodeKind::Paragraph {
        return Err(anyhow!("`{}` is not a fact paragraph", h.slug_path(node)));
    }
    let text = paragraph_text(store, layout, node).unwrap_or_default();
    let start = match opts.start.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => first_date_token(&text)
            .ok_or_else(|| anyhow!("no date in `{}` — pass --start <date>", h.slug_path(node)))?,
    };
    let calendar = crate::timeline::Calendar::from_config(cfg.timeline.calendar.clone());
    let added = crate::cli::event::add_event(
        cfg, store, &calendar, &node.title, &start, None, None, opts.track, opts.book,
    )?;
    let edge = Edge::new(
        EndpointRef::Node(added.id),
        EdgeKind::SourcedFrom,
        EndpointRef::Node(fact),
        EdgeOrigin::Promoted,
    )
    .with_attrs(serde_json::json!({ "via": "research-event", "date": start }));
    store.add_edge(&edge)?;
    Ok(PromotedEvent {
        event: added.id.to_string(),
        fact: fact.to_string(),
        fact_path: h.slug_path(node),
        title: added.title,
        book: added.book,
        start: added.start,
        precision: added.precision,
        date_token: start,
    })
}

/// The `/event` reply.
pub(crate) fn render_event(p: &PromotedEvent) -> String {
    format!(
        "[/event — `{}` → Timeline of `{}` at {} (precision {}) · from `{}` · evidence edge recorded]",
        p.title, p.book, p.start, p.precision, p.fact_path
    )
}

/// Parse `/event <fact> [--book <name>] [--track <name>] [--start <date>]`.
/// Returns the fact reference (may be empty → the selected fact) and the options.
pub(crate) fn parse_event_args(raw: &str) -> (String, Option<String>, Option<String>, Option<String>) {
    let toks: Vec<&str> = raw.split_whitespace().collect();
    let (mut book, mut track, mut start) = (None, None, None);
    let mut fact_parts: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match toks[i] {
            "--book" | "--track" | "--start" if i + 1 < toks.len() => {
                let v = Some(toks[i + 1].to_string());
                match toks[i] {
                    "--book" => book = v,
                    "--track" => track = v,
                    _ => start = v,
                }
                i += 2;
            }
            t => {
                fact_parts.push(t);
                i += 1;
            }
        }
    }
    (fact_parts.join(" "), book, track, start)
}

/// `inkhaven research --event <fact> [--book] [--track] [--start]`.
pub(crate) fn event_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    fact: &str,
    opts: EventOptions<'_>,
) -> Result<()> {
    let h = open(layout, store)?;
    let fact_id = resolve_fact(&h, fact).map_err(|e| anyhow!("{e}"))?;
    let p = promote_to_event(cfg, store, layout, &h, fact_id, opts)?;
    println!("{}", render_event(&p));
    Ok(())
}

// ───────────────────────── entity mentions (LOOP-F) ─────────────────────────

/// A project name the corpus can be asked about: a glossary term, a character,
/// a place, or a place declared in `world.hjson`.
#[derive(Debug, Clone)]
pub(crate) struct Entity {
    pub kind: &'static str,
    /// Display label (the entry's own spelling).
    pub label: String,
    /// Lowercased surface forms that count as a mention.
    pub forms: Vec<String>,
}

/// Every name the project knows, from the same sources the claim detector uses.
pub(crate) fn entity_index(store: &Store, layout: &ProjectLayout, h: &Hierarchy) -> Vec<Entity> {
    let mut out: Vec<Entity> = Vec::new();
    let mut push = |kind: &'static str, label: String, forms: Vec<String>| {
        let forms: Vec<String> =
            forms.into_iter().map(|f| f.trim().to_lowercase()).filter(|f| f.chars().count() >= 3).collect();
        if !forms.is_empty() && !label.trim().is_empty() {
            out.push(Entity { kind, label: label.trim().to_string(), forms });
        }
    };
    for e in crate::glossary::glossary_entries_from_store(store, h, None) {
        push("term", e.term.clone(), e.surface_forms());
    }
    for (_, name) in crate::continuity_intel::introduce::roster(h, crate::store::SYSTEM_TAG_CHARACTERS) {
        push("character", name.clone(), vec![name]);
    }
    for (_, name) in crate::continuity_intel::introduce::roster(h, crate::store::SYSTEM_TAG_PLACES) {
        push("place", name.clone(), vec![name]);
    }
    if let Ok(raw) = std::fs::read_to_string(layout.root.join("world.hjson")) {
        if let Ok(def) = crate::world::types::WorldDefinition::from_hjson(&raw) {
            for p in crate::world::fact_check::declared_places(&def) {
                push("world-place", p.name.clone(), vec![p.name.clone()]);
            }
        }
    }
    out
}

/// The entities a body mentions (whole-word, case-insensitive, prose only).
pub(crate) fn mentions_in<'a>(text: &str, index: &'a [Entity]) -> Vec<&'a Entity> {
    let lc = prose_of(text).to_lowercase();
    if lc.is_empty() {
        return Vec::new();
    }
    index.iter().filter(|e| e.forms.iter().any(|f| contains_word(&lc, f))).collect()
}

fn declared_ref(e: &Entity) -> EndpointRef {
    EndpointRef::Extern(crate::storage::edge_store::ExternRef::Declared { kind: e.kind.to_string(), label: e.label.clone() })
}

/// Write `fact → Declared{kind,label}` `Mentions` edges (origin `Derived`) for
/// `text`, replacing the fact's previous derived mentions. Returns how many.
pub(crate) fn index_mentions(store: &Store, fact: Uuid, text: &str, index: &[Entity]) -> Result<usize> {
    let stale: Vec<Uuid> = store
        .edges_out(fact, &[EdgeKind::Mentions])?
        .into_iter()
        .filter(|e| e.origin == EdgeOrigin::Derived)
        .map(|e| e.id)
        .collect();
    let hits = mentions_in(text, index);
    let edges: Vec<Edge> = hits
        .iter()
        .map(|e| {
            Edge::new(EndpointRef::Node(fact), EdgeKind::Mentions, declared_ref(e), EdgeOrigin::Derived)
                .with_attrs(serde_json::json!({ "via": "mentions" }))
        })
        .collect();
    // 3.23 (audit C5) — the previous mentions go only when the new ones land.
    store.replace_edges(&stale, &edges)?;
    if !edges.is_empty() {
        remember_indexed_empty(store, false);
    }
    Ok(edges.len())
}

/// Index one freshly inserted fact (every insert path calls this through
/// `insert::insert_paragraph`).
pub(crate) fn index_fact_mentions(store: &Store, layout: &ProjectLayout, h: &Hierarchy, fact: Uuid, text: &str) -> Result<usize> {
    let index = entity_index(store, layout, h);
    index_mentions(store, fact, text, &index)
}

/// Re-index every fact. Returns `(facts scanned, mention edges written)`.
pub(crate) fn reindex_mentions(store: &Store, layout: &ProjectLayout, h: &Hierarchy) -> Result<(usize, usize)> {
    let Some(book) = facts_book(h) else {
        remember_indexed_empty(store, true);
        return Ok((0, 0));
    };
    let index = entity_index(store, layout, h);
    let (mut facts, mut edges) = (0usize, 0usize);
    for id in h.collect_subtree(book) {
        let Some(node) = h.get(id) else { continue };
        if node.kind != NodeKind::Paragraph {
            continue;
        }
        let text = paragraph_text(store, layout, node).unwrap_or_default();
        facts += 1;
        edges += index_mentions(store, id, &text, &index)?;
    }
    remember_indexed_empty(store, edges == 0);
    Ok((facts, edges))
}

/// Projects (by root) whose mention index was rebuilt and came out empty
/// (audit C10). Cleared the moment any fact gains a mention edge.
fn indexed_empty_set() -> &'static std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>> =
        std::sync::OnceLock::new();
    SET.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

fn indexed_empty_known(store: &Store) -> bool {
    indexed_empty_set().lock().map(|s| s.contains(store.project_root())).unwrap_or(false)
}

fn remember_indexed_empty(store: &Store, empty: bool) {
    if let Ok(mut s) = indexed_empty_set().lock() {
        if empty {
            s.insert(store.project_root().to_path_buf());
        } else {
            s.remove(store.project_root());
        }
    }
}

/// One fact in an `/about` report.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct AboutFact {
    pub fact: String,
    pub path: String,
    pub first_line: String,
    pub origin: String,
    pub age_days: Option<i64>,
    pub users: Vec<UserRow>,
}

/// The `/about <name>` report.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct About {
    pub name: String,
    pub kinds: Vec<String>,
    pub facts: Vec<AboutFact>,
    /// Set when the project had no mention edges yet and was indexed first.
    pub indexed_first: Option<(usize, usize)>,
}

/// Everything the corpus knows about `name`: the facts whose derived
/// `Mentions` edge points at an entity matching the name (label or any
/// surface form, case-insensitive), each with its provenance and the
/// paragraphs (and events) that rest on it. Indexes the corpus first when no
/// mention edge exists yet.
pub(crate) fn about(store: &Store, layout: &ProjectLayout, h: &Hierarchy, name: &str) -> Result<About> {
    let want = name.trim().to_lowercase();
    if want.is_empty() {
        return Err(anyhow!("usage: /about <name>"));
    }
    let index = entity_index(store, layout, h);
    let matched: Vec<&Entity> =
        index.iter().filter(|e| e.label.to_lowercase() == want || e.forms.iter().any(|f| *f == want)).collect();
    let labels: BTreeSet<String> = if matched.is_empty() {
        std::iter::once(want.clone()).collect()
    } else {
        matched.iter().map(|e| e.label.to_lowercase()).collect()
    };
    let kinds: Vec<String> = {
        let mut k: Vec<String> = matched.iter().map(|e| e.kind.to_string()).collect();
        k.sort();
        k.dedup();
        k
    };
    let mut edges = store.edges_of_kind(EdgeKind::Mentions)?;
    let mut indexed_first = None;
    // 3.23 (audit C10) — "no derived edge yet" used to re-index the whole
    // corpus on every call when the corpus simply mentions nothing; the
    // indexed-but-empty state is remembered per project for this process.
    if !edges.iter().any(|e| e.origin == EdgeOrigin::Derived) && !indexed_empty_known(store) {
        indexed_first = Some(reindex_mentions(store, layout, h)?);
        edges = store.edges_of_kind(EdgeKind::Mentions)?;
    }
    let mut fact_ids: Vec<Uuid> = Vec::new();
    for e in &edges {
        if e.origin != EdgeOrigin::Derived {
            continue;
        }
        let EndpointRef::Node(fact) = e.src else { continue };
        let EndpointRef::Extern(crate::storage::edge_store::ExternRef::Declared { label, .. }) = &e.dst else { continue };
        if labels.contains(&label.to_lowercase()) && is_fact(h, fact) && !fact_ids.contains(&fact) {
            fact_ids.push(fact);
        }
    }
    let prov = super::provenance::Provenance::load(layout);
    let now = chrono::Utc::now();
    let mut facts = Vec::new();
    for id in fact_ids {
        let Some(node) = h.get(id) else { continue };
        let rec = prov.for_node(&id.to_string());
        let age_days = rec
            .and_then(|r| chrono::DateTime::parse_from_rfc3339(&r.created_at).ok())
            .map(|ts| (now - ts.with_timezone(&chrono::Utc)).num_days());
        facts.push(AboutFact {
            fact: id.to_string(),
            path: h.slug_path(node),
            first_line: first_line(&paragraph_text(store, layout, node).unwrap_or_default()),
            origin: rec.map(|r| r.origin.clone()).unwrap_or_else(|| "manual".to_string()),
            age_days,
            users: users_of(store, layout, h, id).unwrap_or_default(),
        });
    }
    facts.sort_by(|a, b| a.path.cmp(&b.path));
    let display = matched.first().map(|e| e.label.clone()).unwrap_or_else(|| name.trim().to_string());
    Ok(About { name: display, kinds, facts, indexed_first })
}

/// The `/about` reply.
pub(crate) fn render_about(a: &About) -> String {
    let kinds = if a.kinds.is_empty() { String::new() } else { format!(" ({})", a.kinds.join(", ")) };
    let mut s = if a.facts.is_empty() {
        format!("[/about {}{kinds} — no fact mentions it yet]\n", a.name)
    } else {
        format!(
            "[/about {}{kinds} — {} fact{}]\n",
            a.name,
            a.facts.len(),
            if a.facts.len() == 1 { "" } else { "s" }
        )
    };
    if let Some((f, e)) = a.indexed_first {
        s.push_str(&format!("(indexed {f} fact{} first — {e} mention{} recorded)\n", if f == 1 { "" } else { "s" }, if e == 1 { "" } else { "s" }));
    }
    for f in &a.facts {
        let age = f.age_days.map(|d| format!(" · {d}d")).unwrap_or_default();
        s.push_str(&format!("· [{}{age}] {}  — {}\n", f.origin, f.path, f.first_line));
        for u in &f.users {
            s.push_str(&format!("    ↳ {}  — {}\n", u.path, u.first_line));
        }
    }
    s
}

/// `inkhaven research --about <name> [--json]`.
pub(crate) fn about_cli(layout: &ProjectLayout, store: &Store, name: &str, json: bool) -> Result<()> {
    let h = open(layout, store)?;
    let a = about(store, layout, &h, name)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&a)?);
    } else {
        print!("{}", render_about(&a));
    }
    Ok(())
}

/// `inkhaven research --reindex-mentions`.
pub(crate) fn reindex_cli(layout: &ProjectLayout, store: &Store) -> Result<()> {
    let h = open(layout, store)?;
    let (facts, edges) = reindex_mentions(store, layout, &h)?;
    eprintln!("indexed {facts} fact(s) · {edges} mention edge(s)");
    Ok(())
}

// ───────────────────────── rendering ─────────────────────────

/// The `/used` report body.
pub(crate) fn render_used(fact_path: &str, rows: &[UserRow]) -> String {
    if rows.is_empty() {
        return format!("[/used — no paragraph cites `{fact_path}` yet · Ctrl+V @ then Tab in the editor]");
    }
    let mut s = format!(
        "[/used — {} paragraph{} rest{} on `{fact_path}`]\n",
        rows.len(),
        if rows.len() == 1 { "" } else { "s" },
        if rows.len() == 1 { "s" } else { "" }
    );
    for r in rows {
        s.push_str(&format!("· {}  — {}\n", r.path, r.first_line));
    }
    s
}

/// The `/unsupported` report body.
pub(crate) fn render_unsupported(scope: &str, rows: &[ClaimRow]) -> String {
    if rows.is_empty() {
        return format!("[/unsupported — every claim in {scope} cites a fact (or there are no checkable claims)]");
    }
    let mut s = format!(
        "[/unsupported — {} paragraph{} in {scope} make{} a claim and cite{} no fact]\n",
        rows.len(),
        if rows.len() == 1 { "" } else { "s" },
        if rows.len() == 1 { "s" } else { "" },
        if rows.len() == 1 { "s" } else { "" }
    );
    for r in rows {
        s.push_str(&format!(
            "· {}  {} claim{} · 0 facts  \"{}\"\n",
            r.path,
            r.claims,
            if r.claims == 1 { "" } else { "s" },
            r.sample
        ));
    }
    s
}

// ───────────────────────── headless ─────────────────────────

fn open(layout: &ProjectLayout, store: &Store) -> Result<Hierarchy> {
    let _ = layout;
    Hierarchy::load(store).map_err(|e| anyhow!("{e}"))
}

/// `inkhaven research --cite <paragraph> <fact>`.
pub(crate) fn cite_cli(layout: &ProjectLayout, store: &Store, paragraph: &str, fact: &str) -> Result<()> {
    let h = open(layout, store)?;
    let para = resolve_manuscript_paragraph(&h, paragraph).map_err(|e| anyhow!("{e}"))?;
    let fact_id = resolve_fact(&h, fact).map_err(|e| anyhow!("{e}"))?;
    let node = h.get(para).ok_or_else(|| anyhow!("paragraph vanished"))?;
    let text = paragraph_text(store, layout, node).unwrap_or_default();
    let fresh = cite(store, para, fact_id, fingerprint_body(&text), VIA_CLI)?;
    let fact_node = h.get(fact_id).ok_or_else(|| anyhow!("fact vanished"))?;
    eprintln!(
        "{} {} → {}",
        if fresh { "cited" } else { "re-cited" },
        h.slug_path(node),
        h.slug_path(fact_node)
    );
    Ok(())
}

/// `inkhaven research --uncite <paragraph> <fact>`.
pub(crate) fn uncite_cli(layout: &ProjectLayout, store: &Store, paragraph: &str, fact: &str) -> Result<()> {
    let h = open(layout, store)?;
    let para = resolve_manuscript_paragraph(&h, paragraph).map_err(|e| anyhow!("{e}"))?;
    let fact_id = resolve_fact(&h, fact).map_err(|e| anyhow!("{e}"))?;
    if uncite(store, para, fact_id)? {
        eprintln!("uncited {} → {}", paragraph, fact);
        Ok(())
    } else {
        Err(anyhow!("`{paragraph}` does not cite `{fact}`"))
    }
}

/// `inkhaven research --used <fact> [--json]`.
pub(crate) fn used_cli(layout: &ProjectLayout, store: &Store, fact: &str, json: bool) -> Result<()> {
    let h = open(layout, store)?;
    let fact_id = resolve_fact(&h, fact).map_err(|e| anyhow!("{e}"))?;
    let rows = users_of(store, layout, &h, fact_id)?;
    let fact_path = h.get(fact_id).map(|n| h.slug_path(n)).unwrap_or_else(|| fact.to_string());
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "fact": fact_path, "users": rows }))?);
    } else {
        print!("{}", render_used(&fact_path, &rows));
        if rows.is_empty() {
            println!();
        }
    }
    Ok(())
}

/// `inkhaven research --unsupported <book|book/chapter|all> [--json]`.
pub(crate) fn unsupported_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    scope: &str,
    json: bool,
) -> Result<()> {
    let h = open(layout, store)?;
    let roots = resolve_scan_roots(&h, scope).map_err(|e| anyhow!("{e}"))?;
    let ctx = ClaimContext::build(store, layout, &h, cfg);
    let mut rows = Vec::new();
    for root in roots {
        rows.extend(unsupported(store, layout, &h, &ctx, root)?);
    }
    let label = if scope.trim().is_empty() || scope.eq_ignore_ascii_case("all") || scope == "*" {
        "the manuscript".to_string()
    } else {
        format!("`{scope}`")
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "scope": scope, "unsupported": rows }))?);
    } else {
        print!("{}", render_unsupported(&label, &rows));
        if rows.is_empty() {
            println!();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_matches_the_editor_line_hash() {
        // The editor hashes `body_to_lines(body)`: CRLF → LF, split on `\n`.
        let body = "first line\r\nsecond line\n";
        let expected = fingerprint_lines(["first line", "second line", ""].into_iter());
        assert_eq!(fingerprint_body(body), expected);
        assert_ne!(fingerprint_body("first line\nsecond line\n"), fingerprint_body("first line\nsecond lin\n"));
        // Round trip through the attrs encoding.
        let fp = fingerprint_body(body);
        let attrs = serde_json::json!({ "fingerprint": fingerprint_hex(fp) });
        assert_eq!(fingerprint_of_attrs(&attrs), Some(fp));
    }

    #[test]
    fn source_matchers_read_doi_and_scholarly_ids_only() {
        assert_eq!(source_matchers("doi:10.1000/ABC"), Some((Some("10.1000/abc".into()), None)));
        assert_eq!(source_matchers("openalex:W123"), Some((None, Some("openalex w123".into()))));
        assert_eq!(source_matchers("arxiv:2401.01234"), Some((None, Some("arxiv 2401.01234".into()))));
        assert_eq!(source_matchers("Q42"), None);
        assert_eq!(source_matchers(""), None);
        assert_eq!(source_matchers("https://example.org/x"), None);
        assert_eq!(source_matchers("corroborated (was model)"), None);
        // READ-B — a gate verdict appended after ` · ` does not hide the id.
        assert_eq!(
            source_matchers("doi:10.1000/ABC · fact-check: SUPPORTED"),
            Some((Some("10.1000/abc".into()), None))
        );
        assert_eq!(
            source_matchers("arxiv:1706.03762v7 · refutation: none"),
            Some((None, Some("arxiv 1706.03762v7".into())))
        );
    }

    #[test]
    fn first_line_skips_headings_and_caps() {
        assert_eq!(first_line("= Title\n\nThe harbour held forty ships."), "The harbour held forty ships.");
        let long = "x".repeat(120);
        let got = first_line(&long);
        assert!(got.ends_with('…') && got.chars().count() == 91);
    }

    #[test]
    fn claims_find_years_numbers_dates_and_anchored_names() {
        let ctx = ClaimContext::with_names(&["Harbor", "Mara", "Ok"]);
        let text = "= Chapter one\nIn 1847 the Harbor held 40 ships. Mara walked home. \
                    The census of 1847.3.12 counted 1,200 souls in Harbor.";
        let claims = claims_in(text, &ctx);
        let kinds = |k: ClaimKind| claims.iter().filter(|c| c.kind == k).map(|c| c.token.clone()).collect::<Vec<_>>();
        assert_eq!(kinds(ClaimKind::Date), vec!["1847", "1847.3.12"]);
        assert_eq!(kinds(ClaimKind::Quantity), vec!["40", "1,200"]);
        // `Harbor` is anchored by a number in both sentences (counted once per
        // sentence); `Mara` sits in a sentence with no quantity or date; `Ok` is
        // too short to be a name at all.
        assert_eq!(kinds(ClaimKind::Name), vec!["harbor", "harbor"]);
    }

    #[test]
    fn plain_prose_has_no_claims() {
        let ctx = ClaimContext::with_names(&["Mara"]);
        assert!(claims_in("Mara walked home in the rain, thinking of nothing.", &ctx).is_empty());
        assert!(claims_in("// a comment with 1847\n= Heading 40", &ctx).is_empty());
        assert!(claims_in("", &ctx).is_empty());
    }

    #[test]
    fn spelled_out_distances_count_as_quantities() {
        let ctx = ClaimContext::with_names(&[]);
        let claims = claims_in("They rode twenty miles before dusk.", &ctx);
        assert!(claims.iter().any(|c| c.kind == ClaimKind::Quantity), "{claims:?}");
    }

    #[test]
    fn year_and_date_shapes() {
        assert!(is_year("1847") && is_year("1840s") && !is_year("847") && !is_year("3000") && !is_year("12345"));
        assert!(is_calendar_date("1847.3.12"));
        assert!(is_calendar_date("12/03/1847"));
        assert!(is_calendar_date("1847-03"));
        assert!(!is_calendar_date("3.5"), "a bare decimal is a quantity, not a date");
        assert!(!is_calendar_date("1.2.3.4"));
        assert!(!is_calendar_date("1847.300"));
        assert!(!is_calendar_date("ships"));
        assert!(is_quantity("40") && is_quantity("3rd") && is_quantity("40km") && !is_quantity("forty"));
        assert_eq!(strip_token("(1,200)."), "1,200");
        assert_eq!(strip_token("«40»"), "40");
    }

    #[test]
    fn sentence_split_keeps_dotted_numbers_whole() {
        let s = split_claim_sentences("The census of 1847.3.12 counted 3.5 souls. Then rain! Why? End");
        assert_eq!(s, vec!["The census of 1847.3.12 counted 3.5 souls.", "Then rain!", "Why?", "End"]);
    }

    #[test]
    fn stale_transitions_follow_the_fingerprint() {
        use StaleTransition::*;
        assert_eq!(stale_transition(None, 1, false), Keep);
        assert_eq!(stale_transition(None, 1, true), Keep);
        assert_eq!(stale_transition(Some(1), 1, false), Keep);
        assert_eq!(stale_transition(Some(1), 2, false), MarkStale);
        assert_eq!(stale_transition(Some(1), 2, true), Keep);
        assert_eq!(stale_transition(Some(1), 1, true), Clear);
    }

    #[test]
    fn stale_report_has_both_halves() {
        let s = render_stale_report(90, &[], &[]);
        assert!(s.contains("corpus is fresh") && s.contains("No cited paragraph has changed"));
        let aging = vec![AgingFact { age_days: 120, location: "facts/x".into(), origin: "model".into() }];
        let changed = vec![StaleLink {
            paragraph: "p".into(), path: "novel/one/freeze".into(), first_line: "In 1822…".into(),
            fact: "f".into(), fact_path: "facts/harbor/freeze".into(), fact_line: "The harbor…".into(),
            stale_since: "2026-12-16T10:00:00Z".into(),
        }];
        let s = render_stale_report(90, &aging, &changed);
        assert!(s.contains("1 fact(s) older than 90") && s.contains("120d  [model]  facts/x"));
        assert!(s.contains("1 citation predates the text it supports") && s.contains("2026-12-16  novel/one/freeze → facts/harbor/freeze"));
    }

    #[test]
    fn split_arrow_respects_quotes_and_both_arrows() {
        let l = split_arrow("Is it true that \"the harbor froze\"? → facts/novel/one");
        assert_eq!(l, QuestionLine { question: "Is it true that \"the harbor froze\"?".into(), target: Some("facts/novel/one".into()) });
        let l = split_arrow("Was \"a → b\" ever written? -> facts/x/");
        assert_eq!(l.question, "Was \"a → b\" ever written?");
        assert_eq!(l.target.as_deref(), Some("facts/x"));
        assert_eq!(split_arrow("plain question"), QuestionLine { question: "plain question".into(), target: None });
        assert_eq!(split_arrow("dangling →").target, None);
        // Audit C7 — an odd quote no longer swallows the target, and an escaped
        // quote is text.
        let l = split_arrow("Is it true that \"the 12\" gun\"? → facts/novel/one");
        assert_eq!(l.target.as_deref(), Some("facts/novel/one"));
        assert_eq!(l.question, "Is it true that \"the 12\" gun\"?");
        let l = split_arrow("Is it true that \"he said \\\"go\\\" twice\"? → facts/x");
        assert_eq!(l.target.as_deref(), Some("facts/x"));
        assert_eq!(l.question, "Is it true that \"he said \\\"go\\\" twice\"?");
    }

    #[test]
    fn questions_file_shape_and_humanize() {
        let lines = vec![
            QuestionLine { question: "Is it true that \"x\"?".into(), target: Some("facts/novel/one".into()) },
            QuestionLine { question: "Free?".into(), target: None },
        ];
        let s = render_questions_file("`novel`", &lines);
        assert!(s.starts_with("# Research questions from `novel`"));
        assert!(s.contains("Is it true that \"x\"? → facts/novel/one\nFree?\n"));
        // Every non-comment line round-trips through split_arrow.
        let back: Vec<QuestionLine> = s.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(split_arrow).collect();
        assert_eq!(back, lines);
        assert_eq!(humanize("harbor-lights"), "Harbor Lights");
        assert_eq!(humanize("one"), "One");
    }

    #[test]
    fn first_date_token_prefers_order_and_dots_the_shape() {
        assert_eq!(first_date_token("The harbor froze in January 1821 and 40 ships waited.").as_deref(), Some("1821"));
        // A day-first date reaches the calendar year-first (audit C8).
        assert_eq!(first_date_token("Counted on 12/03/1847, again in 1850.").as_deref(), Some("1847.03.12"));
        assert_eq!(first_date_token("Dated 1847.3.12 in the ledger.").as_deref(), Some("1847.3.12"));
        assert_eq!(first_date_token("In the 1820s.").as_deref(), Some("1820"));
        // A bare four-digit number is a year only beside a marker.
        assert_eq!(first_date_token("Some 2000 men marched north."), None);
        assert_eq!(first_date_token("Some 2000 men marched north in 1821.").as_deref(), Some("1821"));
        assert_eq!(first_date_token("The wall fell 1821 AD, they say.").as_deref(), Some("1821"));
        assert_eq!(first_date_token("Built circa 1200 of grey stone.").as_deref(), Some("1200"));
        assert_eq!(first_date_token("He paid 1500 florins."), None);
        assert_eq!(first_date_token("Grey basalt, quarried north of the town."), None);
        assert_eq!(first_date_token("// 1821 in a comment\n= 1822 heading"), None);
    }

    #[test]
    fn event_args_parse_options_anywhere() {
        let (f, b, t, s) = parse_event_args("facts/harbor/freeze --track ledger --start 1822.3");
        assert_eq!((f.as_str(), b, t.as_deref(), s.as_deref()), ("facts/harbor/freeze", None, Some("ledger"), Some("1822.3")));
        // Options may lead; values are single tokens (book names with spaces
        // go through the slug: `--book harbor-lights`).
        let (f, b, _, _) = parse_event_args("--book harbor-lights harbor freeze");
        assert_eq!(f, "harbor freeze");
        assert_eq!(b.as_deref(), Some("harbor-lights"));
        let (f, _, _, s) = parse_event_args("--start");
        assert_eq!((f.as_str(), s), ("--start", None));
        assert_eq!(parse_event_args("").0, "");
    }

    #[test]
    fn mentions_match_whole_words_over_prose_only() {
        let idx = vec![
            Entity { kind: "character", label: "Mara".into(), forms: vec!["mara".into()] },
            Entity { kind: "place", label: "Harbor".into(), forms: vec!["harbor".into(), "the harbour".into()] },
            Entity { kind: "term", label: "Ok".into(), forms: vec![] },
        ];
        let hits: Vec<&str> = mentions_in("Mara kept the harbour-master's ledger. The Harbor froze.", &idx).iter().map(|e| e.label.as_str()).collect();
        assert_eq!(hits, vec!["Mara", "Harbor"]);
        assert!(mentions_in("The harbormaster slept.", &idx).is_empty());
        assert!(mentions_in("// Mara in a comment", &idx).is_empty());
        let a = About { name: "Mara".into(), kinds: vec!["character".into()], facts: vec![], indexed_first: Some((4, 2)) };
        let s = render_about(&a);
        assert!(s.contains("no fact mentions it yet") && s.contains("indexed 4 facts first — 2 mentions"));
    }

    #[test]
    fn word_boundaries_for_names() {
        assert!(contains_word("the harbor held", "harbor"));
        assert!(!contains_word("the harbormaster held", "harbor"));
        assert!(contains_word("harbor.", "harbor"));
        assert!(!contains_word("", "harbor"));
    }

    #[test]
    fn render_shapes() {
        assert!(render_used("facts/x", &[]).contains("no paragraph cites"));
        let rows = vec![UserRow { paragraph: "p".into(), path: "novel/ch1/p1".into(), first_line: "In 1847…".into(), via: "cli".into() }];
        let s = render_used("facts/x", &rows);
        assert!(s.contains("1 paragraph rests on") && s.contains("novel/ch1/p1"));
        assert!(render_unsupported("`novel`", &[]).contains("every claim"));
        let rows = vec![ClaimRow { paragraph: "p".into(), path: "novel/ch1/p1".into(), claims: 2, quantities: 1, dates: 1, names: 0, cited: 0, sample: "In 1847 the harbour held 40 ships".into() }];
        let s = render_unsupported("`novel`", &rows);
        assert!(s.contains("1 paragraph in `novel` makes a claim") && s.contains("2 claims · 0 facts"));
    }

    /// Hand-built node (every other field is `#[serde(default)]`).
    fn node(kind: &str, title: &str, path: &[&str], parent: Option<Uuid>, extra: serde_json::Value) -> Node {
        let mut raw = serde_json::json!({
            "id": Uuid::now_v7(), "kind": kind, "title": title, "slug": path.last().unwrap(),
            "path": path, "parent_id": parent, "order": 0, "file": null,
            "modified_at": "2026-01-01T00:00:00Z",
        });
        if let (Some(dst), Some(src)) = (raw.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        serde_json::from_value(raw).expect("test node deserialises")
    }

    #[test]
    fn resolve_node_accepts_uuid_exact_and_case_insensitive_paths() {
        let book = node("book", "Novel", &["novel"], None, serde_json::json!({}));
        let ch = node("chapter", "One", &["novel", "one"], Some(book.id), serde_json::json!({}));
        let para = node("paragraph", "Harbour", &["novel", "one", "harbour"], Some(ch.id), serde_json::json!({}));
        let facts = node("book", "Facts", &["facts"], None, serde_json::json!({ "system_tag": SYSTEM_TAG_FACTS }));
        let fact = node("paragraph", "Ships", &["facts", "ships"], Some(facts.id), serde_json::json!({}));
        let ids = (para.id, fact.id);
        let h = Hierarchy::from_nodes_for_test(vec![book, ch, para, facts, fact]);
        assert_eq!(resolve_node(&h, &ids.0.to_string(), None), Ok(ids.0));
        assert_eq!(resolve_node(&h, "novel/one/harbour", None), Ok(ids.0));
        assert_eq!(resolve_node(&h, "Novel/One/Harbour", None), Ok(ids.0));
        assert_eq!(resolve_manuscript_paragraph(&h, "novel/one/harbour"), Ok(ids.0));
        assert!(resolve_manuscript_paragraph(&h, "facts/ships").is_err());
        assert_eq!(resolve_fact(&h, "ships"), Ok(ids.1));
        assert_eq!(resolve_fact(&h, "Facts/Ships"), Ok(ids.1));
        assert!(resolve_fact(&h, "novel/one/harbour").is_err());
        assert!(resolve_node(&h, "nowhere", None).is_err());
        assert_eq!(resolve_scan_roots(&h, "all").map(|v| v.len()), Ok(1));
        assert!(resolve_scan_roots(&h, "facts").is_err());
        assert!(resolve_scan_roots(&h, "novel/one/harbour").is_err());
    }
}
