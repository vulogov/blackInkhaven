//! RESRCH-6 (snowball) — citation-following. Given a seed paper (a title, DOI, or
//! topic), it resolves the seed on OpenAlex and follows its citations both ways:
//! **backward** to the works it references, and **forward** to the works that
//! cite it — the seed's citation neighborhood. The neighbourhood is reported (not
//! auto-ingested), each paper with its OpenAlex id, so the author chooses which to
//! bring in as a Source (`research --openalex "<id>"`) — keeping the research
//! corpus curated rather than flooded, the same discipline the agentic loop uses.
//!
//! Built on `scholarly.rs` (OpenAlex, keyless). Gated by `research.scholarly`.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};

use crate::config::Config;
use crate::project::ProjectLayout;
use crate::storage::edge_store::{Edge, EdgeKind, EdgeOrigin, EndpointRef, ExternRef, Registry};
use crate::store::Store;

use super::scholarly::{self, Paper};

/// How many papers to follow per direction (backward references / forward citers).
const LIMIT: usize = 10;

/// READ-F — how many open-access neighbours `--fulltext` reads by default.
pub(crate) const DEFAULT_READ_MAX: usize = 5;

/// READ-F — what the read pass did with one neighbour (keyed by its id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ReadMark {
    /// Ingested: chunks and, for a PDF, the printed page range.
    Read { chunks: usize, pages: Option<(u32, u32)> },
    /// The fetch or the extraction failed; the reason.
    Failed(String),
    /// Open access, but past `--max`.
    Deferred,
    /// Already a research source (read by an earlier run or `--fulltext`):
    /// not read again and not counted against `--max`.
    Already,
}

/// The papers of one `read_queue` split.
type Split<'a> = (Vec<&'a Paper>, Vec<&'a Paper>, Vec<&'a Paper>);

/// READ-F — the open-access neighbours in report order (references, then
/// citers), each id once: those already read (`already`), then the rest split
/// at `max` into those to read and those deferred — so a re-run moves on to
/// the next ones instead of re-reading the first `max`.
fn read_queue<'a>(backward: &'a [Paper], forward: &'a [Paper], max: usize, already: impl Fn(&Paper) -> bool) -> Split<'a> {
    let mut seen = std::collections::BTreeSet::new();
    let (done, open): (Vec<&Paper>, Vec<&Paper>) = backward
        .iter()
        .chain(forward.iter())
        .filter(|p| !p.id.is_empty() && super::fulltext::oa_copy(p).is_some())
        .filter(|p| seen.insert(p.id.clone()))
        .partition(|p| already(p));
    let cut = max.min(open.len());
    (open[..cut].to_vec(), open[cut..].to_vec(), done)
}

/// Run a snowball pass from `seed_query`. `out` is the report path (stdout when
/// `None`). The citation neighbourhood is also persisted into the project graph
/// as `Cites` edges (`store`), so the latent citation graph accumulates instead
/// of being rendered and discarded.
/// `read = Some(max)` (READ-F, `--fulltext`) also reads up to `max`
/// open-access neighbours.
pub(crate) fn run(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    seed_query: &str,
    out: Option<&str>,
    read: Option<usize>,
) -> Result<()> {
    if !scholarly::available(&cfg.research.scholarly) {
        return Err(anyhow!(
            "scholarly sources are disabled — set `research.scholarly.enabled: true` in inkhaven.hjson"
        ));
    }
    let seed_query = seed_query.trim();
    if seed_query.is_empty() {
        return Err(anyhow!("give a seed paper to snowball from (a title, DOI, or topic)"));
    }
    let sc = cfg.research.scholarly.clone();

    eprintln!("» snowball: resolving seed \"{seed_query}\"…");
    let seed = block_on_async(scholarly::openalex(sc.clone(), seed_query.to_string()))
        .map_err(|e| anyhow!("could not resolve a seed paper for `{seed_query}`: {e}"))?;
    eprintln!("· seed: {} ({})", seed.title, seed.id);

    // Backward (works the seed references) + forward (works that cite the seed).
    let backward =
        block_on_async(scholarly::works_by_ids(sc.clone(), seed.referenced_works.clone(), LIMIT))
            .unwrap_or_default();
    let forward =
        block_on_async(scholarly::cited_by(sc.clone(), seed.id.clone(), LIMIT)).unwrap_or_default();

    // SEMNET — persist the citation neighbourhood as durable `Cites` edges (the
    // paths() citation-chain query reads these). Best-effort — never fails the
    // report.
    match store.persist_cites(&cites_edges(&seed, &backward, &forward)) {
        Ok(n) if n > 0 => eprintln!("· graph: +{n} cites edge(s)"),
        Ok(_) => {}
        Err(e) => eprintln!("note: could not persist cites edges to the graph: {e}"),
    }

    // READ-F — read the open-access neighbours, one at a time; a failure is
    // reported on its row and never stops the pass.
    let mut marks: BTreeMap<String, ReadMark> = BTreeMap::new();
    if let Some(max) = read {
        let sources = super::imports::Imports::load(layout);
        let (queue, deferred, done) =
            read_queue(&backward, &forward, max, |p| sources.sources.contains_key(&super::fulltext::source_name(p)));
        for p in done {
            marks.insert(p.id.clone(), ReadMark::Already);
        }
        if queue.is_empty() && deferred.is_empty() && marks.is_empty() {
            eprintln!("· fulltext: no neighbour has an open-access copy — nothing to read");
        }
        for (i, p) in queue.iter().enumerate() {
            eprintln!("» reading {}/{}: {}…", i + 1, queue.len(), p.title);
            let (root, paper) = (layout.root.clone(), (*p).clone());
            let got = block_on_async(async move {
                super::fulltext::acquire_paper(root, paper).await.map_err(|e| anyhow!(e))
            });
            let mark = match got {
                Ok(super::fulltext::Acquired::Read(f)) => match super::fulltext::ingest(layout, cfg, store, "", &f) {
                    Ok(ing) => ReadMark::Read { chunks: ing.chunks, pages: ing.page_range },
                    Err(e) => ReadMark::Failed(format!("{e:#}")),
                },
                Ok(super::fulltext::Acquired::Closed(_)) => ReadMark::Failed("no open-access copy".into()),
                Err(e) => ReadMark::Failed(format!("{e:#}")),
            };
            if let ReadMark::Failed(why) = &mark {
                eprintln!("  ! {why}");
            }
            marks.insert(p.id.clone(), mark);
        }
        for p in deferred {
            marks.insert(p.id.clone(), ReadMark::Deferred);
        }
    }

    let report = render(&seed, &backward, &forward, &marks);
    match out {
        Some(p) => {
            std::fs::write(p, &report).map_err(|e| anyhow!("write {p}: {e}"))?;
            eprintln!("report → {p}");
        }
        None => print!("{report}"),
    }
    eprintln!(
        "✓ snowball complete — {} reference(s), {} citer(s). Bring any into your Sources \
         with `/openalex <query>` in the research TUI.",
        backward.len(),
        forward.len()
    );
    if read.is_some() {
        eprintln!("{}", read_summary(&marks));
    }
    Ok(())
}

/// Drive one owned, `Send + 'static` fallible future to completion from this
/// (in-runtime, multi-thread) sync context: spawn it and block on the result —
/// the same mechanism `ai::stream::collect_blocking` relies on. A task that
/// panics or is cancelled before replying surfaces as an error, not a panic here.
fn block_on_async<F, T>(fut: F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = tx.send(fut.await);
    });
    rx.blocking_recv()
        .map_err(|_| anyhow!("the snowball lookup task ended without a result (it panicked or was cancelled)"))?
}

/// READ-F — `· read 3 of 4 open-access neighbour(s) (1 failed, 2 past --max)`.
fn read_summary(marks: &BTreeMap<String, ReadMark>) -> String {
    let read = marks.values().filter(|m| matches!(m, ReadMark::Read { .. })).count();
    let failed = marks.values().filter(|m| matches!(m, ReadMark::Failed(_))).count();
    let deferred = marks.values().filter(|m| **m == ReadMark::Deferred).count();
    let already = marks.values().filter(|m| **m == ReadMark::Already).count();
    let mut extra: Vec<String> = Vec::new();
    if already > 0 {
        extra.push(format!("{already} already a source"));
    }
    if failed > 0 {
        extra.push(format!("{failed} failed"));
    }
    if deferred > 0 {
        extra.push(format!("{deferred} past --max"));
    }
    let tail = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
    format!("· fulltext: read {read} of {} open-access neighbour(s){tail}", marks.len())
}

fn render(seed: &Paper, backward: &[Paper], forward: &[Paper], marks: &BTreeMap<String, ReadMark>) -> String {
    let line = |p: &Paper| {
        let who = if p.authors.is_empty() {
            String::new()
        } else {
            let mut a = p.authors.first().cloned().unwrap_or_default();
            if p.authors.len() > 1 {
                a.push_str(" et al.");
            }
            format!(" — {a}")
        };
        let yr = if p.year.is_empty() { String::new() } else { format!(", {}", p.year) };
        // READ-A — mark a work with an open-access copy; `--fulltext <id>` reads it.
        let oa = if super::fulltext::oa_copy(p).is_some() { "  · open access" } else { "" };
        // READ-F — what the read pass did with it.
        let mark = match marks.get(&p.id) {
            Some(ReadMark::Read { chunks, pages: Some((a, b)) }) => format!(" · **read** ({chunks} chunks, pp. {a}–{b})"),
            Some(ReadMark::Read { chunks, pages: None }) => format!(" · **read** ({chunks} chunks)"),
            Some(ReadMark::Failed(why)) => format!(" · not read: {}", why.lines().next().unwrap_or(why)),
            Some(ReadMark::Deferred) => " · not read (past --max)".to_string(),
            Some(ReadMark::Already) => " · already a source".to_string(),
            None => String::new(),
        };
        format!("- {}{who}{yr}  `openalex:{}`{oa}{mark}\n", p.title, p.id)
    };

    let mut s = String::from("# Snowball — citation neighborhood\n\n");
    s.push_str(&format!("**Seed:** {} `openalex:{}`\n\n", seed.title, seed.id));

    s.push_str(&format!("## References (backward) — {} works the seed cites\n\n", backward.len()));
    if backward.is_empty() {
        s.push_str("_none found (OpenAlex lists no references for this work)._\n\n");
    } else {
        for p in backward {
            s.push_str(&line(p));
        }
        s.push('\n');
    }

    s.push_str(&format!("## Citations (forward) — {} works that cite the seed\n\n", forward.len()));
    if forward.is_empty() {
        s.push_str("_none found (the seed has no indexed citers yet)._\n\n");
    } else {
        for p in forward {
            s.push_str(&line(p));
        }
        s.push('\n');
    }

    if !marks.is_empty() {
        s.push_str(&format!(
            "{}. A work marked **read** is now a research source (cited by page when it is a PDF).\n\n",
            read_summary(marks).trim_start_matches("· ")
        ));
    }
    s.push_str("_Bring any of these into your Sources with `/openalex <title or DOI>` in the research TUI. \
                A work marked *open access* can be read whole: `/fulltext <W-id>` there, \
                `inkhaven research --fulltext <W-id>`, or all at once with \
                `--snowball <seed> --fulltext [--max N]`._\n");
    s
}

// ── SEMNET — snowball citation neighbourhood → graph `Cites` edges ────

fn registry_for_source(source: &str) -> Registry {
    match source {
        "openalex" => Registry::OpenAlex,
        "arxiv" => Registry::Arxiv,
        _ => Registry::Other,
    }
}

/// A paper as a `Work` graph endpoint.
fn work_ep(p: &Paper) -> EndpointRef {
    EndpointRef::Extern(ExternRef::Work {
        registry: registry_for_source(p.source),
        id: p.id.clone(),
    })
}

/// The citation edges of a snowball pass: the seed **cites** each backward
/// reference, and each forward citer **cites** the seed. `Work → Work`,
/// `origin = Imported` (external reference data — `graph rebuild` preserves it).
/// Papers with no id are skipped. Pure.
fn cites_edges(seed: &Paper, backward: &[Paper], forward: &[Paper]) -> Vec<Edge> {
    let seed_ep = work_ep(seed);
    let mut edges = Vec::new();
    if seed.id.is_empty() {
        return edges;
    }
    for b in backward.iter().filter(|p| !p.id.is_empty()) {
        edges.push(
            Edge::new(seed_ep.clone(), EdgeKind::Cites, work_ep(b), EdgeOrigin::Imported)
                .with_attrs(serde_json::json!({ "title": b.title })),
        );
    }
    for f in forward.iter().filter(|p| !p.id.is_empty()) {
        edges.push(
            Edge::new(work_ep(f), EdgeKind::Cites, seed_ep.clone(), EdgeOrigin::Imported)
                .with_attrs(serde_json::json!({ "title": f.title })),
        );
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(source: &'static str, id: &str, title: &str) -> Paper {
        Paper {
            source,
            id: id.into(),
            doi: String::new(),
            title: title.into(),
            authors: Vec::new(),
            year: String::new(),
            abstract_: String::new(),
            url: String::new(),
            referenced_works: Vec::new(),
            oa: None,
        }
    }

    #[test]
    fn cites_edges_link_seed_to_references_and_citers() {
        let seed = paper("openalex", "W1", "Seed");
        let backward = vec![paper("openalex", "W2", "Ref"), paper("openalex", "", "no-id")];
        let forward = vec![paper("arxiv", "2401.1", "Citer")];
        let edges = cites_edges(&seed, &backward, &forward);
        assert_eq!(edges.len(), 2, "the id-less reference is skipped");

        // Seed cites its backward reference (Work→Work, Imported, directed).
        let to_ref = edges.iter().find(|e| e.dst == work_ep(&backward[0])).unwrap();
        assert_eq!(to_ref.kind, EdgeKind::Cites);
        assert_eq!(to_ref.src, work_ep(&seed));
        assert!(to_ref.directed);
        assert_eq!(to_ref.origin, EdgeOrigin::Imported);

        // The forward citer (arXiv) cites the seed.
        let from_citer = edges.iter().find(|e| e.dst == work_ep(&seed)).unwrap();
        assert_eq!(
            from_citer.src,
            EndpointRef::Extern(ExternRef::Work { registry: Registry::Arxiv, id: "2401.1".into() })
        );
    }

    /// READ-A — a row with an open-access copy is marked and the footer names
    /// `--fulltext`.
    #[test]
    fn render_marks_open_access_rows() {
        let seed = paper("openalex", "W0", "Seed");
        let mut open = paper("openalex", "W1", "Open");
        open.oa = Some(crate::research::scholarly::OaLocation {
            pdf_url: "https://r.org/a.pdf".into(),
            ..Default::default()
        });
        let closed = paper("openalex", "W2", "Closed");
        let r = render(&seed, &[open], &[closed], &BTreeMap::new());
        assert!(r.contains("- Open  `openalex:W1`  · open access\n"), "{r}");
        assert!(r.contains("- Closed  `openalex:W2`\n"), "{r}");
        assert!(r.contains("--fulltext <W-id>"));
        assert!(!r.contains("open-access neighbour"), "no read summary without --fulltext:\n{r}");
    }

    fn open(id: &str) -> Paper {
        let mut p = paper("openalex", id, &format!("Open {id}"));
        p.oa = Some(crate::research::scholarly::OaLocation {
            pdf_url: format!("https://r.org/{id}.pdf"),
            ..Default::default()
        });
        p
    }

    /// READ-F — only open-access neighbours queue, each id once (a work both
    /// cited and citing), references first, split at `--max`.
    #[test]
    fn read_queue_takes_open_neighbours_up_to_max() {
        let backward = vec![open("W1"), paper("openalex", "W2", "Closed"), open("W3")];
        let forward = vec![open("W3"), open("W4"), open("")];
        let none = |_: &Paper| false;
        let (q, d, _) = read_queue(&backward, &forward, 2, none);
        let ids = |v: &[&Paper]| v.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&q), vec!["W1", "W3"]);
        assert_eq!(ids(&d), vec!["W4"]);
        let (q, d, _) = read_queue(&backward, &forward, DEFAULT_READ_MAX, none);
        assert_eq!((q.len(), d.len()), (3, 0));
        let (q, d, _) = read_queue(&backward, &forward, 0, none);
        assert_eq!((q.len(), d.len()), (0, 3));
        // Stability pass — a re-run skips what an earlier run read and moves on.
        let (q, d, done) = read_queue(&backward, &forward, 2, |p| p.id == "W1");
        assert_eq!((ids(&q), ids(&d), ids(&done)), (vec!["W3".to_string(), "W4".to_string()], vec![], vec!["W1".to_string()]));
    }

    /// READ-F — the report marks read, failed and deferred rows and sums them up.
    #[test]
    fn render_marks_what_was_read() {
        let seed = paper("openalex", "W0", "Seed");
        let marks: BTreeMap<String, ReadMark> = [
            ("W1".to_string(), ReadMark::Read { chunks: 14, pages: Some((3, 17)) }),
            ("W3".to_string(), ReadMark::Failed("https://r.org/W3.pdf is not a PDF\nmore".into())),
            ("W4".to_string(), ReadMark::Deferred),
            ("W5".to_string(), ReadMark::Read { chunks: 2, pages: None }),
        ]
        .into_iter()
        .collect();
        let r = render(&seed, &[open("W1"), open("W3")], &[open("W4"), open("W5")], &marks);
        assert!(r.contains("`openalex:W1`  · open access · **read** (14 chunks, pp. 3–17)\n"), "{r}");
        assert!(r.contains("· not read: https://r.org/W3.pdf is not a PDF\n"), "{r}");
        assert!(r.contains("`openalex:W4`  · open access · not read (past --max)\n"), "{r}");
        assert!(r.contains("· **read** (2 chunks)\n"), "{r}");
        assert!(r.contains("fulltext: read 2 of 4 open-access neighbour(s) (1 failed, 1 past --max)."), "{r}");
    }
}
