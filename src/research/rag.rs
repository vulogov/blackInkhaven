//! RESRCH-1 (R-P8) — RAG context assembly. Reuses the existing book-scoped
//! retriever (`book_rag::retrieval::retrieve`) scoped to the **Facts book**
//! (audit correction — facts live in the Facts book + the shared HNSW, not a
//! phantom `facts.duckdb`), and prepends the author's pinned nodes (G4). The one
//! genuinely new piece is the pin prepend; the retrieval + formatting are reused.

use uuid::Uuid;

use crate::config::Config;
use crate::store::Store;
use crate::store::hierarchy::Hierarchy;

use super::thread::RagMode;

/// Assemble the RAG context block for a query, or `None` when nothing grounds it
/// (or the mode is `FullOnly`). Pinned nodes come first (always), then the
/// semantic Facts retrieval (deduplicated against the pins).
/// Cap any single retrieved passage — a huge pinned node or imported source would
/// otherwise dominate (or blow) the context window on its own.
fn clip_passage(s: &str) -> String {
    const MAX_PASSAGE_CHARS: usize = 2000;
    s.chars().take(MAX_PASSAGE_CHARS).collect()
}

pub(super) fn build_context(
    store: &Store,
    cfg: &Config,
    hierarchy: &Hierarchy,
    facts_book_id: Option<Uuid>,
    pinned: &[Uuid],
    rag_mode: RagMode,
    query: &str,
) -> (Option<String>, Vec<String>, Vec<SourceHit>) {
    if rag_mode == RagMode::FullOnly {
        return (None, Vec::new(), Vec::new());
    }
    let mut sections: Vec<String> = Vec::new();

    if let Some(book_id) = facts_book_id {
        // Pinned nodes (G4) — always included, in pin order.
        let mut pinned_block = String::new();
        for id in pinned {
            if let Ok(Some(bytes)) = store.get_content(*id) {
                let body = String::from_utf8_lossy(&bytes);
                if body.trim().is_empty() {
                    continue;
                }
                let loc = hierarchy.get(*id).map(|n| hierarchy.slug_path(n)).unwrap_or_default();
                pinned_block.push_str(&format!("[pinned: {loc}]\n{}\n\n", clip_passage(body.trim())));
            }
        }
        if !pinned_block.trim().is_empty() {
            sections.push(pinned_block.trim_end().to_string());
        }

        // Semantic Facts retrieval, deduplicated against the pins.
        if let Ok(passages) =
            crate::book_rag::retrieval::retrieve(store, hierarchy, &cfg.book_rag, book_id, query)
        {
            let fresh: Vec<_> = passages
                .into_iter()
                .filter(|p| !pinned.contains(&p.id))
                .take(cfg.research.rag_top_n.max(1))
                .collect();
            if !fresh.is_empty() {
                sections.push(crate::book_rag::compose_context_prefix(&fresh));
            }
        }
    }

    // R2-B — imported document chunks (a separate axis: standalone docs tagged
    // `research_source`, not tree nodes). Returns the contributing source names
    // so the caller can record `origin=document` provenance.
    let (sources, hits) = retrieve_sources(store, cfg, query, &mut sections);

    let combined = sections.join("\n\n");
    let ctx = if combined.trim().is_empty() { None } else { Some(combined) };
    (ctx, sources, hits)
}

/// READ-B — one imported chunk that went into an answer's context: enough to
/// tell whether every passage came from one paper and which pages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SourceHit {
    pub name: String,
    /// The chunk's `origin` (`fulltext`, `gutenberg`, … ; empty for `/import`).
    pub origin: String,
    pub doi: String,
    pub arxiv: String,
    pub openalex: String,
    /// READ-D — the Zotero item key of a `library` chunk.
    pub zotero: String,
    pub page_start: Option<u32>,
    pub page_end: Option<u32>,
    pub section: String,
}

impl SourceHit {
    pub(super) fn from_meta(name: &str, m: Option<&serde_json::Value>) -> SourceHit {
        let s = |k: &str| m.and_then(|m| m.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let n = |k: &str| m.and_then(|m| m.get(k)).and_then(|v| v.as_u64()).map(|v| v as u32);
        SourceHit {
            name: name.to_string(),
            origin: s("origin"),
            doi: s("doi"),
            arxiv: s("arxiv"),
            openalex: s("openalex"),
            zotero: s("zotero"),
            page_start: n("page_start"),
            page_end: n("page_end"),
            section: s("section"),
        }
    }

    /// The paper's provenance detail (`doi:` first, as `Paper::cite_detail`).
    pub(super) fn paper_detail(&self) -> Option<String> {
        if !self.doi.is_empty() {
            Some(format!("doi:{}", self.doi))
        } else if !self.arxiv.is_empty() {
            Some(format!("arxiv:{}", self.arxiv))
        } else if !self.openalex.is_empty() {
            Some(format!("openalex:{}", self.openalex))
        } else if !self.zotero.is_empty() {
            Some(format!("zotero:{}", self.zotero))
        } else {
            None
        }
    }

    /// `p. 12` / `pp. 12–13`, or `None` when the chunk has no pages.
    pub(super) fn page_locus(&self) -> Option<String> {
        let a = self.page_start?;
        super::pages::page_locus(&[(a, self.page_end.unwrap_or(a))])
    }

    /// The passage header: `[source: name · p. 12 · § 3.2]`.
    fn header(&self) -> String {
        let mut h = format!("[source: {}", self.name);
        if let Some(l) = self.page_locus() {
            h.push_str(&format!(" · {l}"));
        }
        if !self.section.is_empty() {
            h.push_str(&format!(" · § {}", self.section));
        }
        h.push(']');
        h
    }
}

/// READ-B (decision D3) — when **every** passage behind an answer came from
/// the text of one paper, the fact's provenance: `(origin, detail, locus,
/// section)`. The origin is `fulltext` (fetched open access) or, READ-D,
/// `library` when every passage came from the author's Zotero copy. The locus
/// covers the pages of all those passages (`p. 12`, `pp. 12–13`,
/// `pp. 3–4, 12`), empty when they carry no pages (an HTML version); the
/// section is set only when all passages share it. `None` for no passages or
/// mixed sources — the caller keeps `document`.
pub(super) fn single_paper_locus(hits: &[SourceHit]) -> Option<(&'static str, String, String, String)> {
    let first = hits.first()?;
    let detail = first.paper_detail()?;
    let paper_text = |h: &SourceHit| matches!(h.origin.as_str(), "fulltext" | "library");
    if !hits.iter().all(|h| paper_text(h) && h.paper_detail().as_deref() == Some(detail.as_str())) {
        return None;
    }
    let origin = if hits.iter().all(|h| h.origin == "library") { "library" } else { "fulltext" };
    let spans: Vec<(u32, u32)> =
        hits.iter().filter_map(|h| h.page_start.map(|a| (a, h.page_end.unwrap_or(a)))).collect();
    let locus = super::pages::page_locus(&spans).unwrap_or_default();
    let section = if hits.iter().all(|h| h.section == first.section) { first.section.clone() } else { String::new() };
    Some((origin, detail, locus, section))
}

/// Pull the top imported-document chunks for `query`, append a cited block to
/// `sections`, and return the distinct source names that contributed.
fn retrieve_sources(
    store: &Store,
    cfg: &Config,
    query: &str,
    sections: &mut Vec<String>,
) -> (Vec<String>, Vec<SourceHit>) {
    let want = cfg.research.rag_top_n.max(1);
    let hits = match store.search_text(query, want * 4 + 8) {
        Ok(h) => h,
        Err(_) => return (Vec::new(), Vec::new()),
    };
    let mut block = String::new();
    let mut names: Vec<String> = Vec::new();
    let mut used: Vec<SourceHit> = Vec::new();
    for v in hits {
        let meta = v.get("metadata");
        let is_source = meta
            .and_then(|m| m.get("kind"))
            .and_then(|k| k.as_str())
            .map(|k| k == super::imports::SOURCE_KIND)
            .unwrap_or(false);
        if !is_source {
            continue;
        }
        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("source")
            .to_string();
        let body = v.get("document").and_then(|d| d.as_str()).unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let hit = SourceHit::from_meta(&name, meta);
        block.push_str(&format!("{}\n{}\n\n", hit.header(), clip_passage(body)));
        used.push(hit);
        if !names.contains(&name) {
            names.push(name);
        }
        // Stop at `want` sources — or at `2 × want` passages, so a corpus of
        // one paper does not put its whole retrieved window (`4 × want + 8`)
        // into the context and every one of those pages into the locus.
        if names.len() >= want || used.len() >= want * 2 {
            break;
        }
    }
    if !block.trim().is_empty() {
        sections.push(format!("Imported research sources:\n{}", block.trim_end()));
    }
    (names, used)
}

/// SCHOLAR P2 — one ingested source chunk as a structured passage.
pub(crate) struct SourcePassage {
    pub name: String,
    pub body: String,
}

/// SCHOLAR P2 — retrieve the `k` ingested source chunks nearest `query` as
/// STRUCTURED passages (unlike `retrieve_sources`, which side-effects a context
/// string and returns names). Feeds the graded-relation judge.
pub(crate) fn retrieve_source_passages(store: &Store, query: &str, k: usize) -> Vec<SourcePassage> {
    let hits = match store.search_text(query, k * 4 + 8) {
        Ok(h) => h,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for v in hits {
        let meta = v.get("metadata");
        let is_source = meta
            .and_then(|m| m.get("kind"))
            .and_then(|kk| kk.as_str())
            .map(|kk| kk == super::imports::SOURCE_KIND)
            .unwrap_or(false);
        if !is_source {
            continue;
        }
        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("source")
            .to_string();
        let body = v.get("document").and_then(|d| d.as_str()).unwrap_or("").trim().to_string();
        if body.is_empty() {
            continue;
        }
        out.push(SourcePassage { name, body });
        if out.len() >= k {
            break;
        }
    }
    out
}

#[cfg(test)]
mod read_b_tests {
    use super::*;

    fn hit(origin: &str, doi: &str, pages: Option<(u32, u32)>, section: &str) -> SourceHit {
        SourceHit {
            name: "Paper (doi:x)".into(),
            origin: origin.into(),
            doi: doi.into(),
            page_start: pages.map(|p| p.0),
            page_end: pages.map(|p| p.1),
            section: section.into(),
            ..Default::default()
        }
    }

    #[test]
    fn one_paper_gives_doi_and_locus() {
        let hits = [hit("fulltext", "10.1/x", Some((12, 12)), "3.2"), hit("fulltext", "10.1/x", Some((13, 13)), "3.2")];
        assert_eq!(
            single_paper_locus(&hits),
            Some(("fulltext", "doi:10.1/x".into(), "pp. 12–13".into(), "3.2".into()))
        );
        let one = [hit("fulltext", "10.1/x", Some((5, 5)), "2")];
        assert_eq!(single_paper_locus(&one).unwrap().2, "p. 5");
        // Different sections → no section, pages kept.
        let mixed_sec = [hit("fulltext", "10.1/x", Some((5, 5)), "2"), hit("fulltext", "10.1/x", Some((9, 9)), "4")];
        assert_eq!(single_paper_locus(&mixed_sec), Some(("fulltext", "doi:10.1/x".into(), "pp. 5, 9".into(), String::new())));
        // An HTML version: the paper, no page.
        let html = [hit("fulltext", "10.1/x", None, "")];
        assert_eq!(single_paper_locus(&html), Some(("fulltext", "doi:10.1/x".into(), String::new(), String::new())));
    }

    #[test]
    fn mixed_sources_keep_document_provenance() {
        let two_papers = [hit("fulltext", "10.1/x", Some((1, 1)), ""), hit("fulltext", "10.1/y", Some((2, 2)), "")];
        assert_eq!(single_paper_locus(&two_papers), None);
        let with_import = [hit("fulltext", "10.1/x", Some((1, 1)), ""), hit("", "", None, "")];
        assert_eq!(single_paper_locus(&with_import), None);
        let gutenberg = [hit("gutenberg", "", None, "")];
        assert_eq!(single_paper_locus(&gutenberg), None);
        assert_eq!(single_paper_locus(&[]), None);
    }

    #[test]
    fn library_copies_record_library_origin() {
        let lib = |pages| SourceHit { origin: "library".into(), zotero: "BBBB2222".into(), ..hit("library", "", pages, "") };
        let hits = [lib(Some((3, 3))), lib(Some((4, 4)))];
        assert_eq!(single_paper_locus(&hits), Some(("library", "zotero:BBBB2222".into(), "pp. 3–4".into(), String::new())));
        // The same DOI read once open access and once from the library: one paper.
        let both = [hit("fulltext", "10.1/x", Some((1, 1)), ""), hit("library", "10.1/x", Some((2, 2)), "")];
        assert_eq!(single_paper_locus(&both).unwrap().0, "fulltext");
    }

    #[test]
    fn passage_header_names_page_and_section() {
        assert_eq!(hit("fulltext", "10.1/x", Some((12, 12)), "3.2").header(), "[source: Paper (doi:x) · p. 12 · § 3.2]");
        assert_eq!(hit("", "", None, "").header(), "[source: Paper (doi:x)]");
    }
}
