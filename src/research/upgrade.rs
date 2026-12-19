//! RESRCH-ANSWER (3.24, ANSWER-E) — `/upgrade all`: the R5-E single-fact
//! re-grounding run over every `model` fact under a target.
//!
//! `/upgrade` (RESRCH-5) takes one `model`-origin fact, gathers what the
//! structured adapters (Wikidata, OpenAlex, arXiv) say about the claim, asks the
//! judge whether any source **corroborates** it, and on a clean corroboration
//! raises the fact's provenance tier — the text is never touched. This module
//! is the same pipeline as a loop: iterate the `model` facts under the Facts
//! book (or a chapter / fact path), stop at `--max` (default 25) or when the
//! session passes `research.session_budget_warn`, and print a table:
//!
//! | outcome            | meaning                                                  |
//! |--------------------|----------------------------------------------------------|
//! | upgraded           | a source SUPPORTS and none CONTRADICTS → tier raised     |
//! | no corroboration   | every source is SILENT, or none returned evidence        |
//! | contradicted       | a source CONTRADICTS → stays `model`, a `research_upgrade`|
//! |                    | Output row anchored to the fact                          |
//! | skipped            | not reached (`--max`, the budget) or evidence failed     |
//!
//! The loop here is synchronous and takes the network and the judge as
//! closures, so the shell path runs it directly and the tests stub both. The
//! research TUI drives the same per-fact state machine it already had for the
//! single `/upgrade` and shares the plan, the verdict parser, the writes and the
//! report from this module.

use std::collections::VecDeque;

use anyhow::{anyhow, Result};
use uuid::Uuid;

use super::app::{classify_support, SupportVerdict};
use super::manuscript as ms;
use super::provenance::{Provenance, SourceRecord};
use crate::config::{Config, ScholarlyConfig, WikidataConfig};
use crate::pane::output::{kinds, ActionId, Lifetime, Message, OutputStore, Severity};
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::{NodeKind, Store};

/// How many facts one `/upgrade all` run judges unless `--max` says otherwise.
pub(crate) const DEFAULT_MAX: usize = 25;

/// Provenance origins that already name a structured source — nothing to raise.
const STRUCTURED: &[&str] = &["computed", "simulation", "wikidata", "geonames", "openalex", "arxiv"];

/// The detail string a raised fact carries, as the single `/upgrade` wrote it.
pub(crate) const RAISED_DETAIL: &str = "corroborated (was model)";

pub(crate) fn is_structured(origin: &str) -> bool {
    STRUCTURED.contains(&origin)
}

/// One `model` fact the run will try to re-ground.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Candidate {
    pub node: Uuid,
    pub path: String,
    pub claim: String,
}

/// What became of one fact.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "outcome", content = "detail", rename_all = "snake_case")]
pub(crate) enum Outcome {
    /// Corroborated by this origin; the tier was raised.
    Upgraded(String),
    /// Nothing supported it (or nothing came back); stays `model`.
    NoCorroboration(String),
    /// A source contradicts it; stays `model`, Output row recorded.
    Contradicted(String),
    /// Not judged — why.
    Skipped(String),
}

impl Outcome {
    pub(crate) fn glyph(&self) -> &'static str {
        match self {
            Outcome::Upgraded(_) => "✓",
            Outcome::NoCorroboration(_) => "—",
            Outcome::Contradicted(_) => "✗",
            Outcome::Skipped(_) => "·",
        }
    }

    pub(crate) fn describe(&self) -> String {
        match self {
            Outcome::Upgraded(o) => format!("→ {o}"),
            Outcome::NoCorroboration(why) => why.clone(),
            Outcome::Contradicted(why) if why.is_empty() => "contradicted".to_string(),
            Outcome::Contradicted(why) => format!("contradicted — {why}"),
            Outcome::Skipped(why) => format!("skipped — {why}"),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Row {
    pub node: Uuid,
    pub path: String,
    pub outcome: Outcome,
}

/// What a run would do: the facts in order, the cap, the sources enabled.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Plan {
    pub scope: String,
    pub candidates: Vec<Candidate>,
    pub max: usize,
    pub sources: Vec<&'static str>,
}

impl Plan {
    /// Provider calls at most (gather is keyless; one judge call per fact).
    pub(crate) fn calls(&self) -> usize {
        self.candidates.len().min(self.max)
    }

    pub(crate) fn beyond_max(&self) -> usize {
        self.candidates.len().saturating_sub(self.max)
    }
}

/// The structured sources the config enables, in judge priority order.
pub(crate) fn enabled_sources(cfg: &Config) -> Vec<&'static str> {
    let mut v = Vec::new();
    if super::wikidata::available(&cfg.research.wikidata) {
        v.push("Wikidata");
    }
    if super::scholarly::available(&cfg.research.scholarly) {
        v.push("OpenAlex");
        v.push("arXiv");
    }
    v
}

/// Build the plan. `target` is `None` / `all` for the whole Facts book, else a
/// Facts path (a chapter or a single fact). Candidates are the paragraphs whose
/// provenance is `model` (or unrecorded, which the single `/upgrade` treats as
/// `model`) with text, in tree order.
pub(crate) fn plan(
    store: &Store,
    h: &Hierarchy,
    prov: &Provenance,
    cfg: &Config,
    target: Option<&str>,
    max: usize,
) -> std::result::Result<Plan, String> {
    let sources = enabled_sources(cfg);
    if sources.is_empty() {
        return Err("no structured sources enabled — set `research.wikidata.enabled` or `research.scholarly.enabled`".to_string());
    }
    let target = target.map(str::trim).filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("all"));
    let root = match target {
        Some(p) => ms::resolve_facts_target(h, p)?,
        None => ms::facts_book(h).ok_or_else(|| "no Facts book".to_string())?,
    };
    let scope = match target {
        Some(p) => p.trim_start_matches('/').to_string(),
        None => "facts".to_string(),
    };
    let mut candidates = Vec::new();
    for id in h.collect_subtree(root) {
        let Some(node) = h.get(id) else { continue };
        if node.kind != NodeKind::Paragraph {
            continue;
        }
        let origin = prov.for_node(&id.to_string()).map(|r| r.origin.as_str()).unwrap_or("model");
        if origin != "model" {
            continue;
        }
        let claim = match store.get_content(id) {
            Ok(Some(b)) => String::from_utf8_lossy(&b).trim().to_string(),
            _ => String::new(),
        };
        if claim.is_empty() {
            continue;
        }
        candidates.push(Candidate { node: id, path: h.slug_path(node), claim });
    }
    Ok(Plan { scope, candidates, max: max.max(1), sources })
}

/// Totals over a run. `skipped` includes the facts never reached.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Tally {
    pub judged: usize,
    pub upgraded: usize,
    pub no_corroboration: usize,
    pub contradicted: usize,
    pub skipped: usize,
}

pub(crate) fn tally(rows: &[Row], not_reached: usize) -> Tally {
    let mut t = Tally { skipped: not_reached, ..Tally::default() };
    for r in rows {
        match &r.outcome {
            Outcome::Upgraded(_) => {
                t.judged += 1;
                t.upgraded += 1;
            }
            Outcome::NoCorroboration(_) => {
                t.judged += 1;
                t.no_corroboration += 1;
            }
            Outcome::Contradicted(_) => {
                t.judged += 1;
                t.contradicted += 1;
            }
            Outcome::Skipped(_) => t.skipped += 1,
        }
    }
    t
}

/// The judge's reply, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Judgement {
    /// The highest-tier source that SUPPORTS, with none CONTRADICTING.
    Corroborated(String),
    /// Some source CONTRADICTS — the reason from its line.
    Contradicted(String),
    /// Nothing supports or contradicts.
    Silent,
}

/// Parse the corroboration judge's `<source>: SUPPORTS | CONTRADICTS | SILENT —
/// <reason>` lines. A single CONTRADICTS outweighs every SUPPORTS (BUG-2: the
/// classifier is negation-aware). Priority wikidata > openalex > arxiv.
pub(crate) fn judgement(reply: &str) -> Judgement {
    let mut supports: Vec<&str> = Vec::new();
    for line in reply.lines() {
        let u = line.to_ascii_uppercase();
        let source_part = u.splitn(2, ':').next().unwrap_or(&u);
        match classify_support(line) {
            SupportVerdict::Contradict => {
                let reason = line.split_once('—').map(|(_, r)| r.trim()).unwrap_or("").to_string();
                return Judgement::Contradicted(reason);
            }
            SupportVerdict::Support => {
                if source_part.contains("WIKIDATA") {
                    supports.push("wikidata");
                } else if source_part.contains("OPENALEX") {
                    supports.push("openalex");
                } else if source_part.contains("ARXIV") {
                    supports.push("arxiv");
                }
            }
            SupportVerdict::Silent => {}
        }
    }
    ["wikidata", "openalex", "arxiv"]
        .into_iter()
        .find(|tier| supports.contains(tier))
        .map(|t| Judgement::Corroborated(t.to_string()))
        .unwrap_or(Judgement::Silent)
}

/// The corroboration judge's prompts — one call per fact, shared by the single
/// `/upgrade`, the bulk run and the shell.
pub(crate) fn judge_prompts(claim: &str, evidence: &[(String, String)], language: &str) -> (String, String) {
    let mut ev = String::new();
    for (label, text) in evidence {
        let body: String = text.chars().take(1200).collect();
        ev.push_str(&format!("[{label}]\n{}\n\n", body.trim()));
    }
    let system = format!(
        "You are checking whether INDEPENDENT structured sources CORROBORATE a claim from a writer's \
         database. For EACH source below, judge from the source text alone: does it SUPPORT, \
         CONTRADICT, or is it SILENT on the claim? Output one line per source:\n\
         <source>: SUPPORTS | CONTRADICTS | SILENT — <short reason>\n\
         Do not use outside knowledge. Write in {language}."
    );
    let user = format!("Claim:\n{claim}\n\nSources:\n{ev}");
    (system, user)
}

/// Gather what the enabled structured adapters say about a claim. Keyless;
/// a failing adapter contributes nothing rather than failing the gather.
pub(crate) async fn gather(wd_cfg: WikidataConfig, sc_cfg: ScholarlyConfig, claim: String, language: String) -> Vec<(String, String)> {
    let mut evidence: Vec<(String, String)> = Vec::new();
    if super::wikidata::available(&wd_cfg) {
        if let Ok(e) = super::wikidata::fetch(wd_cfg, claim.clone(), language).await {
            evidence.push(("Wikidata".to_string(), super::wikidata::render(&e)));
        }
    }
    if super::scholarly::available(&sc_cfg) {
        if let Ok(p) = super::scholarly::openalex(sc_cfg.clone(), claim.clone()).await {
            evidence.push(("OpenAlex".to_string(), super::scholarly::render(&p)));
        }
        if let Ok(p) = super::scholarly::arxiv(claim).await {
            evidence.push(("arXiv".to_string(), super::scholarly::render(&p)));
        }
    }
    evidence
}

/// Raise a fact's provenance to `origin`. The text is never touched; the
/// previous record is replaced by one that names the corroborator.
pub(crate) fn raise(layout: &ProjectLayout, node: Uuid, origin: &str, query: &str, thread: &str) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    Provenance::record(layout, &node.to_string(), SourceRecord::new(origin, RAISED_DETAIL, query, thread, now))
}

/// A `research_upgrade` Output row anchored to a contradicted fact (earlier
/// rows for the same fact are dismissed first). Enter jumps to the fact.
pub(crate) fn record_contradiction(layout: &ProjectLayout, cand: &Candidate, reason: &str) -> Result<()> {
    let out = OutputStore::open_for_project(&layout.root)?;
    let node_s = cand.node.to_string();
    if let Ok(msgs) = out.by_kind(kinds::RESEARCH_UPGRADE) {
        for m in msgs.iter().filter(|m| m.metadata.get("target_paragraph").and_then(|x| x.as_str()) == Some(node_s.as_str())) {
            let _ = out.dismiss(m.id);
        }
    }
    let short = ms::first_line(&cand.claim);
    let tail = if reason.is_empty() { String::new() } else { format!(" — {reason}") };
    let meta = serde_json::json!({
        "text": format!("✗ {} contradicted by a structured source: {short}{tail}", cand.path),
        "target_paragraph": node_s,
        "fact_path": cand.path,
        "reason": reason,
    });
    let msg = Message::new(kinds::RESEARCH_UPGRADE, Severity::Warning, Lifetime::UntilActedOn, meta)
        .with_source_paragraph(cand.node)
        .with_actions(vec![ActionId::Primary, ActionId::Dismiss, ActionId::Pin]);
    out.emit(&msg)?;
    Ok(())
}

/// Turn a judgement into the outcome, performing the write it implies.
pub(crate) fn settle(layout: &ProjectLayout, cand: &Candidate, j: Judgement, thread: &str) -> Outcome {
    match j {
        Judgement::Corroborated(origin) => match raise(layout, cand.node, &origin, &cand.path, thread) {
            Ok(()) => Outcome::Upgraded(origin),
            Err(e) => Outcome::Skipped(format!("corroborated by {origin} but provenance not saved: {e}")),
        },
        Judgement::Contradicted(reason) => {
            if let Err(e) = record_contradiction(layout, cand, &reason) {
                tracing::warn!(target: "inkhaven::research", "upgrade: Output row not written: {e}");
            }
            Outcome::Contradicted(reason)
        }
        Judgement::Silent => Outcome::NoCorroboration("no structured source corroborated the claim".to_string()),
    }
}

/// The outcome when the gather came back empty.
pub(crate) fn no_evidence() -> Outcome {
    Outcome::NoCorroboration("no structured source returned evidence".to_string())
}

/// The synchronous loop: gather → judge → settle per fact, up to the plan's
/// `max`. `gather` failing skips that fact; `judge` failing (a provider error)
/// stops the run, since the next call would fail the same way. Returns the rows
/// and, when the run stopped early, why.
pub(crate) fn run_all<G, J>(layout: &ProjectLayout, plan: &Plan, thread: &str, mut gather: G, mut judge: J) -> (Vec<Row>, Option<String>)
where
    G: FnMut(&Candidate) -> std::result::Result<Vec<(String, String)>, String>,
    J: FnMut(&Candidate, &[(String, String)]) -> std::result::Result<String, String>,
{
    let mut rows = Vec::new();
    let mut queue: VecDeque<&Candidate> = plan.candidates.iter().collect();
    let mut stopped = None;
    while let Some(c) = queue.pop_front() {
        if rows.len() >= plan.max {
            break;
        }
        let outcome = match gather(c) {
            Err(e) => Outcome::Skipped(format!("evidence gathering failed: {e}")),
            Ok(ev) if ev.is_empty() => no_evidence(),
            Ok(ev) => match judge(c, &ev) {
                Ok(reply) => settle(layout, c, judgement(&reply), thread),
                Err(e) => {
                    stopped = Some(format!("judge failed on {}: {e}", c.path));
                    break;
                }
            },
        };
        rows.push(Row { node: c.node, path: c.path.clone(), outcome });
    }
    (rows, stopped)
}

pub(crate) fn render_plan(plan: &Plan) -> String {
    let n = plan.candidates.len();
    let mut s = format!(
        "[/upgrade all {} — {n} model fact{} · {} to judge (--max {}) · sources: {}]\n",
        plan.scope,
        if n == 1 { "" } else { "s" },
        plan.calls(),
        plan.max,
        plan.sources.join(", ")
    );
    for (i, c) in plan.candidates.iter().enumerate() {
        if i >= plan.max {
            s.push_str(&format!("  … and {} more beyond --max\n", plan.beyond_max()));
            break;
        }
        s.push_str(&format!("  ◆ {}  {}\n", c.path, ms::first_line(&c.claim)));
    }
    if n == 0 {
        s.push_str("  nothing to upgrade — every fact here is already structured, or has no text.\n");
    } else {
        s.push_str("One judge call per fact; the fact text is never changed, only its provenance.\n");
    }
    s
}

/// The table.
pub(crate) fn render_report(scope: &str, rows: &[Row], t: &Tally, stopped: Option<&str>) -> String {
    let mut s = format!("[/upgrade all {scope} — {} judged]\n", t.judged);
    s.push_str(&format!("  upgraded          {}\n", t.upgraded));
    s.push_str(&format!("  no corroboration  {}\n", t.no_corroboration));
    s.push_str(&format!("  contradicted      {}\n", t.contradicted));
    s.push_str(&format!("  skipped           {}\n", t.skipped));
    for r in rows {
        s.push_str(&format!("  {} {}  {}\n", r.outcome.glyph(), r.path, r.outcome.describe()));
    }
    if let Some(why) = stopped {
        s.push_str(&format!("Stopped early: {why}. Run again to continue.\n"));
    } else if t.skipped > 0 && rows.len() < t.judged + t.skipped {
        s.push_str("Facts beyond --max were not judged — run again, or raise --max.\n");
    }
    if t.contradicted > 0 {
        s.push_str("Contradicted facts keep `model` and have a research_upgrade Output row — Enter jumps to the fact; /confront or /triangulate it.\n");
    }
    s
}

pub(crate) fn json_report(scope: &str, rows: &[Row], t: &Tally, stopped: Option<&str>) -> serde_json::Value {
    serde_json::json!({ "scope": scope, "facts": rows, "tally": t, "stopped": stopped })
}

/// `inkhaven research --upgrade [all|PATH] [--max N] [--dry-run] [--json]`.
/// Exits 1 when a fact was contradicted (the `--drift` convention) and 2 when
/// the run stopped early on a provider failure — cron must not read a judge
/// outage as a clean pass.
pub(crate) fn upgrade_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, target: &str, max: usize, dry_run: bool, json: bool) -> Result<()> {
    let h = Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?;
    let prov = Provenance::load(layout);
    let p = plan(store, &h, &prov, cfg, Some(target), max).map_err(|e| anyhow!("{e}"))?;
    if p.candidates.is_empty() {
        if json {
            println!("{}", json_report(&p.scope, &[], &Tally::default(), None));
        } else {
            println!("No model fact under `{}` — nothing to upgrade.", p.scope);
        }
        return Ok(());
    }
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
    let code = super::anachronism::language_code(cfg);
    let wd_cfg = cfg.research.wikidata.clone();
    let sc_cfg = cfg.research.scholarly.clone();
    eprint!("{}", render_plan(&p));
    let gather_fn = |c: &Candidate| -> std::result::Result<Vec<(String, String)>, String> {
        eprintln!("gathering {}…", c.path);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (wd, sc, claim, code) = (wd_cfg.clone(), sc_cfg.clone(), c.claim.clone(), code.clone());
        tokio::spawn(async move {
            let _ = tx.send(gather(wd, sc, claim, code).await);
        });
        rx.blocking_recv().map_err(|_| "the gather task ended without a result".to_string())
    };
    let judge_fn = |c: &Candidate, ev: &[(String, String)]| -> std::result::Result<String, String> {
        eprintln!("judging {} ({} source{})…", c.path, ev.len(), if ev.len() == 1 { "" } else { "s" });
        let (system, user) = judge_prompts(&c.claim, ev, language);
        crate::ai::stream::collect_blocking(ai.client.clone(), model.to_string(), Some(system), user)
    };
    let (rows, stopped) = run_all(layout, &p, "upgrade all", gather_fn, judge_fn);
    let not_reached = p.candidates.len().saturating_sub(rows.len());
    let t = tally(&rows, not_reached);
    if json {
        println!("{}", serde_json::to_string_pretty(&json_report(&p.scope, &rows, &t, stopped.as_deref()))?);
    } else {
        print!("{}", render_report(&p.scope, &rows, &t, stopped.as_deref()));
    }
    if t.contradicted > 0 {
        std::process::exit(1);
    }
    if stopped.is_some() {
        std::process::exit(2);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{InsertPosition, NodeKind};

    fn tmp_project() -> (tempfile::TempDir, ProjectLayout, Config) {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        cfg.research.wikidata.enabled = true;
        cfg.research.scholarly.enabled = false;
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        (tmp, layout, cfg)
    }

    /// Three `model` facts, one `wikidata` fact, one empty paragraph.
    fn seed(layout: &ProjectLayout, cfg: &Config) -> (Store, Hierarchy) {
        let store = Store::open(layout.clone(), cfg).unwrap();
        let mut h = Hierarchy::load(&store).unwrap();
        let facts = ms::facts_book(&h).expect("facts book");
        let facts_node = h.get(facts).unwrap().clone();
        let ch = store.create_node(cfg, &h, NodeKind::Chapter, "Harbor", Some(&facts_node), None, InsertPosition::End).unwrap();
        h = Hierarchy::load(&store).unwrap();
        let mut ids = Vec::new();
        for (title, body) in [
            ("Freeze", "In 1847 the harbour froze for six weeks."),
            ("Ships", "Forty ships wintered there."),
            ("Depth", "The channel is nine metres deep."),
        ] {
            let n = store.create_paragraph_with_body(cfg, &h, title, Some(&ch), InsertPosition::End, body.as_bytes(), None).unwrap();
            h = Hierarchy::load(&store).unwrap();
            ids.push(n.id);
        }
        let wd = store.create_paragraph_with_body(cfg, &h, "Area", Some(&ch), InsertPosition::End, b"The basin covers 2 km2.", None).unwrap();
        h = Hierarchy::load(&store).unwrap();
        let _empty = store.create_paragraph_with_body(cfg, &h, "Blank", Some(&ch), InsertPosition::End, b"", None).unwrap();
        h = Hierarchy::load(&store).unwrap();
        for id in &ids {
            Provenance::record(layout, &id.to_string(), SourceRecord::new("model", "", "harbour", "t", "2026-01-01T00:00:00Z".into())).unwrap();
        }
        Provenance::record(layout, &wd.id.to_string(), SourceRecord::new("wikidata", "Q1", "harbour", "t", "2026-01-01T00:00:00Z".into())).unwrap();
        (store, h)
    }

    #[test]
    fn judgement_reads_support_contradiction_and_silence() {
        assert_eq!(judgement("Wikidata: SUPPORTS — matches\narXiv: SILENT — n/a"), Judgement::Corroborated("wikidata".into()));
        assert_eq!(judgement("OpenAlex: SUPPORTS — consistent\narXiv: SUPPORTS — too"), Judgement::Corroborated("openalex".into()));
        assert_eq!(judgement("Wikidata: SUPPORTS — x\narXiv: CONTRADICTS — says 1848"), Judgement::Contradicted("says 1848".into()));
        assert_eq!(judgement("Wikidata: SILENT — nothing"), Judgement::Silent);
        assert_eq!(judgement("Wikidata: NOT SUPPORTED — no such statement"), Judgement::Silent);
    }

    #[test]
    fn tally_and_report_count_every_outcome() {
        let rows = vec![
            Row { node: Uuid::new_v4(), path: "facts/h/a".into(), outcome: Outcome::Upgraded("wikidata".into()) },
            Row { node: Uuid::new_v4(), path: "facts/h/b".into(), outcome: Outcome::NoCorroboration("no structured source corroborated the claim".into()) },
            Row { node: Uuid::new_v4(), path: "facts/h/c".into(), outcome: Outcome::Contradicted("says 12 m".into()) },
            Row { node: Uuid::new_v4(), path: "facts/h/d".into(), outcome: Outcome::Skipped("evidence gathering failed: timeout".into()) },
        ];
        let t = tally(&rows, 2);
        assert_eq!((t.judged, t.upgraded, t.no_corroboration, t.contradicted, t.skipped), (3, 1, 1, 1, 3));
        let r = render_report("facts", &rows, &t, None);
        assert!(r.starts_with("[/upgrade all facts — 3 judged]\n  upgraded          1\n  no corroboration  1\n  contradicted      1\n  skipped           3\n"), "{r}");
        assert!(r.contains("✓ facts/h/a  → wikidata"));
        assert!(r.contains("✗ facts/h/c  contradicted — says 12 m"));
        assert!(r.contains("· facts/h/d  skipped — evidence gathering failed: timeout"));
        assert!(r.contains("beyond --max"));
        assert!(r.contains("research_upgrade Output row"));
        let stopped = render_report("facts", &rows, &t, Some("judge failed on facts/h/e: 503"));
        assert!(stopped.contains("Stopped early: judge failed on facts/h/e: 503"));
        let j = json_report("facts", &rows, &t, None);
        assert_eq!(j["tally"]["upgraded"], 1);
        assert_eq!(j["facts"][2]["outcome"]["outcome"], "contradicted");
        assert_eq!(j["facts"][2]["outcome"]["detail"], "says 12 m");
    }

    #[test]
    fn plan_lists_model_facts_only_and_the_loop_honours_max_and_dry_run() {
        let (_tmp, layout, cfg) = tmp_project();
        let (store, h) = seed(&layout, &cfg);
        let prov = Provenance::load(&layout);

        // Plan: three model facts; the wikidata fact and the empty one are not candidates.
        let p = plan(&store, &h, &prov, &cfg, Some("all"), DEFAULT_MAX).unwrap();
        assert_eq!(p.scope, "facts");
        let paths: Vec<&str> = p.candidates.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, vec!["facts/harbor/freeze", "facts/harbor/ships", "facts/harbor/depth"]);
        assert_eq!(p.sources, vec!["Wikidata"]);
        let plan_text = render_plan(&p);
        assert!(plan_text.starts_with("[/upgrade all facts — 3 model facts · 3 to judge (--max 25) · sources: Wikidata]"), "{plan_text}");
        assert!(plan_text.contains("◆ facts/harbor/ships  Forty ships wintered there."));

        // A chapter path scopes the plan; a non-Facts path is refused.
        let scoped = plan(&store, &h, &prov, &cfg, Some("facts/harbor"), DEFAULT_MAX).unwrap();
        assert_eq!(scoped.candidates.len(), 3);
        assert_eq!(scoped.scope, "facts/harbor");
        assert!(plan(&store, &h, &prov, &cfg, Some("nowhere/at/all"), DEFAULT_MAX).is_err());
        let mut off = Config::default();
        off.research.wikidata.enabled = false;
        off.research.scholarly.enabled = false;
        assert!(plan(&store, &h, &prov, &off, None, DEFAULT_MAX).unwrap_err().contains("no structured sources"));

        // Dry run is the caller not calling run_all: the sidecar is untouched.
        let before = std::fs::read_to_string(layout.root.join(".inkhaven/fact-sources.json")).unwrap();

        // Stubbed gather + judge: freeze supported, ships silent, depth contradicted.
        let mut gathers = 0usize;
        let mut judges = 0usize;
        let (rows, stopped) = run_all(
            &layout,
            &p,
            "test",
            |c| {
                gathers += 1;
                Ok(vec![("Wikidata".to_string(), format!("about {}", c.path))])
            },
            |c, ev| {
                judges += 1;
                assert_eq!(ev.len(), 1);
                Ok(match c.path.as_str() {
                    "facts/harbor/freeze" => "Wikidata: SUPPORTS — six weeks recorded".to_string(),
                    "facts/harbor/ships" => "Wikidata: SILENT — no statement".to_string(),
                    _ => "Wikidata: CONTRADICTS — depth is 12 m".to_string(),
                })
            },
        );
        assert!(stopped.is_none());
        assert_eq!((gathers, judges), (3, 3));
        let outcomes: Vec<&Outcome> = rows.iter().map(|r| &r.outcome).collect();
        assert_eq!(outcomes[0], &Outcome::Upgraded("wikidata".into()));
        assert!(matches!(outcomes[1], Outcome::NoCorroboration(_)));
        assert_eq!(outcomes[2], &Outcome::Contradicted("depth is 12 m".into()));
        let t = tally(&rows, 0);
        assert_eq!((t.upgraded, t.no_corroboration, t.contradicted, t.skipped), (1, 1, 1, 0));

        // Only the corroborated fact's provenance moved; the text is untouched.
        let after = Provenance::load(&layout);
        let freeze = after.for_node(&p.candidates[0].node.to_string()).unwrap();
        assert_eq!((freeze.origin.as_str(), freeze.detail.as_str()), ("wikidata", RAISED_DETAIL));
        assert_eq!(after.for_node(&p.candidates[1].node.to_string()).unwrap().origin, "model");
        assert_eq!(after.for_node(&p.candidates[2].node.to_string()).unwrap().origin, "model");
        assert_eq!(store.get_content(p.candidates[0].node).unwrap().unwrap(), b"In 1847 the harbour froze for six weeks.");
        assert_ne!(before, std::fs::read_to_string(layout.root.join(".inkhaven/fact-sources.json")).unwrap());

        // The contradicted fact has its Output row.
        let out = OutputStore::open_for_project(&layout.root).unwrap();
        let rows_out = out.by_kind(kinds::RESEARCH_UPGRADE).unwrap();
        assert_eq!(rows_out.len(), 1);
        assert_eq!(rows_out[0].metadata["target_paragraph"], p.candidates[2].node.to_string());
        assert!(rows_out[0].metadata["text"].as_str().unwrap().contains("facts/harbor/depth"));

        // A second pass has two model facts left; --max 1 judges one and skips one.
        let prov2 = Provenance::load(&layout);
        let p2 = plan(&store, &h, &prov2, &cfg, None, 1).unwrap();
        assert_eq!(p2.candidates.len(), 2);
        assert_eq!((p2.calls(), p2.beyond_max()), (1, 1));
        assert!(render_plan(&p2).contains("… and 1 more beyond --max"));
        let mut calls = 0usize;
        let (rows2, _) = run_all(&layout, &p2, "test", |_| Ok(vec![("Wikidata".into(), "x".into())]), |_, _| {
            calls += 1;
            Ok("Wikidata: SILENT — nothing".to_string())
        });
        assert_eq!((calls, rows2.len()), (1, 1));
        let t2 = tally(&rows2, p2.candidates.len() - rows2.len());
        assert_eq!((t2.judged, t2.skipped), (1, 1));

        // A judge failure stops the run; an empty gather is "no evidence", not a skip.
        let (rows3, stopped3) = run_all(&layout, &p2, "test", |_| Ok(Vec::new()), |_, _| Err("503".to_string()));
        assert_eq!(rows3.len(), 1);
        assert_eq!(rows3[0].outcome, no_evidence());
        assert!(stopped3.is_none());
        let p_all = plan(&store, &h, &prov2, &cfg, None, DEFAULT_MAX).unwrap();
        let (rows4, stopped4) = run_all(&layout, &p_all, "test", |_| Ok(vec![("Wikidata".into(), "x".into())]), |_, _| Err("503".to_string()));
        assert!(rows4.is_empty());
        assert!(stopped4.unwrap().contains("503"));
    }
}
