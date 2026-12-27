//! 3.24 RESRCH-ANSWER-F — `inkhaven research --check`: the health gate.
//!
//! One headless run, no LLM, no network unless `--probe` asks for the
//! dead-source sweep. Six counts — unsupported paragraphs, stale links, aging
//! facts, dead sources, open contradictions, anachronism hits — printed as a
//! six-line summary or `--json`, and exit **1** when a `--max-*` threshold is
//! exceeded (unset = never fail). Built for a git pre-push hook.
//!
//! 3.25 READ-F — a seventh, informational count: facts whose source is a
//! `doi:` but which record no page. It has no threshold, so it never fails
//! the gate; it says how much of the corpus a `/fulltext` read could pin to a
//! page.

use anyhow::{anyhow, Result};
use serde::Serialize;

use super::manuscript as ms;
use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::Store;

/// Default age (days) past which a `model` / `web` fact counts as aging.
pub(crate) const DEFAULT_AGING_DAYS: i64 = 180;

/// The `--max-*` thresholds; `None` never fails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Thresholds {
    pub unsupported: Option<usize>,
    pub stale: Option<usize>,
    pub dead: Option<usize>,
    pub contradictions: Option<usize>,
    /// 3.27 RS-L — `--max-retracted`.
    pub retracted: Option<usize>,
}

/// How a count was obtained, for the summary.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Basis {
    /// Computed now from the store.
    Live,
    /// Read from a cache written earlier (`checked_at` says when).
    Cached { checked_at: String },
    /// No cache and no probe: web sources were not checked; the count is the
    /// `document` files found missing on disk (an immediate check, no network).
    Unknown,
    /// The scan does not apply (fictional calendar, no external sources).
    NotApplicable { why: String },
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Report {
    pub unsupported: usize,
    pub paragraphs_with_claims: usize,
    pub stale_links: usize,
    pub aging_facts: usize,
    pub aging_days: i64,
    pub dead_sources: usize,
    pub dead_basis: Basis,
    pub sources_checked: usize,
    pub open_contradictions: usize,
    pub anachronisms: usize,
    pub anachronism_pending: usize,
    pub anachronism_basis: Basis,
    /// READ-F — facts citing a `doi:` with no page (informational, never fails).
    pub doi_facts_without_page: usize,
    /// READ-F — every fact citing a `doi:`, for the "of N" in the summary.
    pub doi_facts: usize,
    /// 3.27 RS-L — sources `sources health` found retracted (its cache and
    /// the entries' `status`; never network).
    pub retracted: usize,
    pub elapsed_ms: u128,
}

impl Report {
    /// The thresholds this report exceeds, as `name count > max` lines.
    pub(crate) fn exceeded(&self, t: &Thresholds) -> Vec<String> {
        let mut out = Vec::new();
        let mut test = |name: &str, n: usize, max: Option<usize>| {
            if let Some(m) = max {
                if n > m {
                    out.push(format!("{name} {n} > {m}"));
                }
            }
        };
        test("unsupported", self.unsupported, t.unsupported);
        test("stale", self.stale_links, t.stale);
        test("dead", self.dead_sources, t.dead);
        test("contradictions", self.open_contradictions, t.contradictions);
        test("retracted", self.retracted, t.retracted);
        out
    }

    pub(crate) fn render(&self, t: &Thresholds) -> String {
        let lim = |max: Option<usize>| max.map(|m| format!("  (max {m})")).unwrap_or_default();
        let basis = |b: &Basis| match b {
            Basis::Live => String::new(),
            Basis::Cached { checked_at } => format!("  [cached {}]", checked_at.get(..10).unwrap_or(checked_at)),
            Basis::Unknown => "  [no cache — run with --probe]".to_string(),
            Basis::NotApplicable { why } => format!("  [{why}]"),
        };
        let mut s = String::new();
        s.push_str(&format!(
            "unsupported paragraphs   {:>5}  of {} with claims{}\n",
            self.unsupported, self.paragraphs_with_claims, lim(t.unsupported)
        ));
        s.push_str(&format!("stale links              {:>5}{}\n", self.stale_links, lim(t.stale)));
        s.push_str(&format!("aging facts (> {}d)     {:>5}\n", self.aging_days, self.aging_facts));
        s.push_str(&format!(
            "dead sources             {:>5}  of {} checked{}{}\n",
            self.dead_sources, self.sources_checked, lim(t.dead), basis(&self.dead_basis)
        ));
        s.push_str(&format!("open contradictions      {:>5}{}\n", self.open_contradictions, lim(t.contradictions)));
        s.push_str(&format!(
            "anachronism hits         {:>5}{}{}\n",
            self.anachronisms,
            if self.anachronism_pending > 0 { format!("  (+{} term(s) not yet looked up)", self.anachronism_pending) } else { String::new() },
            basis(&self.anachronism_basis)
        ));
        s.push_str(&format!("retracted sources        {:>5}{}  [sources health]\n", self.retracted, lim(t.retracted)));
        s.push_str(&format!(
            "doi facts without a page {:>5}  of {} citing a doi  (informational)\n",
            self.doi_facts_without_page, self.doi_facts
        ));
        let over = self.exceeded(t);
        if over.is_empty() {
            s.push_str(&format!("research check: ok ({} ms)\n", self.elapsed_ms));
        } else {
            s.push_str(&format!("research check: FAIL — {} ({} ms)\n", over.join(", "), self.elapsed_ms));
        }
        s
    }

    pub(crate) fn json(&self, t: &Thresholds) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(obj) = v.as_object_mut() {
            obj.insert("exceeded".into(), serde_json::json!(self.exceeded(t)));
            obj.insert(
                "thresholds".into(),
                serde_json::json!({
                    "unsupported": t.unsupported, "stale": t.stale, "dead": t.dead, "contradictions": t.contradictions,
                    "retracted": t.retracted
                }),
            );
        }
        v
    }
}

/// READ-F — `(without a page, all)` among the facts whose provenance names a
/// `doi:` source. Only facts still in the tree count (the sidecar can outlive
/// a deleted fact); a section-only locus (`§ 3.2`) is still no page.
pub(crate) fn doi_page_counts(prov: &super::provenance::Provenance, h: &Hierarchy) -> (usize, usize) {
    let (mut without, mut all) = (0usize, 0usize);
    for (id, rec) in &prov.facts {
        if uuid::Uuid::parse_str(id).ok().and_then(|u| h.get(u)).is_none() {
            continue;
        }
        if !matches!(ms::source_matchers(&rec.detail), Some((Some(_), _))) {
            continue;
        }
        all += 1;
        if rec.locus.trim().is_empty() {
            without += 1;
        }
    }
    (without, all)
}

/// Gather the six counts (and READ-F's informational seventh). `probe` runs the dead-source sweep (network);
/// otherwise the last sweep's cache is read.
pub(crate) fn run(layout: &ProjectLayout, cfg: &Config, store: &Store, probe: bool, aging_days: i64) -> Result<Report> {
    let started = std::time::Instant::now();
    let h = Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?;
    let prov = super::provenance::Provenance::load(layout);

    // 1. Unsupported paragraphs (claims, no citation).
    let ctx = ms::ClaimContext::build(store, layout, &h, cfg);
    let mut with_claims = 0usize;
    let mut unsupported = 0usize;
    for book in ms::user_books(&h) {
        let rows = ms::claim_rows(store, layout, &h, &ctx, book)?;
        with_claims += rows.len();
        unsupported += rows.iter().filter(|r| r.cited == 0).count();
    }
    // 2. Stale links and 3. aging facts.
    let stale_links = ms::stale_links(store, layout, &h)?.len();
    let aging_facts = ms::aging_facts(&prov, &h, aging_days).len();
    // 4. Dead sources.
    let (dead_sources, sources_checked, dead_basis) = {
        let loc_of = |id: &str| {
            uuid::Uuid::parse_str(id).ok().and_then(|u| h.get(u)).map(|n| h.slug_path(n)).unwrap_or_else(|| id.to_string())
        };
        let s = super::deadlinks::collect(&prov, &layout.root, loc_of);
        if s.checked == 0 {
            (0, 0, Basis::NotApplicable { why: "no external sources".into() })
        } else if probe {
            let c = super::deadlinks::probe_and_cache(layout, s)?;
            (c.dead.len(), c.checked, Basis::Live)
        } else {
            match super::deadlinks::DeadCache::load(layout) {
                Some(c) => (c.dead.len(), c.checked, Basis::Cached { checked_at: c.checked_at }),
                None => (s.immediate.len(), s.checked, Basis::Unknown),
            }
        }
    };
    // 5. Open contradictions (stance edges).
    let open_contradictions = store.grounding_signals(&[]).map(|s| s.open_contradictions).unwrap_or(0);
    // 6. Anachronism hits from the curated list and the cache — never network.
    let (anachronisms, anachronism_pending, anachronism_basis) = match super::anachronism::plan(store, layout, &h, cfg, "all") {
        Err(why) => (0, 0, Basis::NotApplicable { why: short_reason(&why) }),
        Ok(plan) => {
            let cache = super::anachronism::Cache::load(layout);
            let o = super::anachronism::compare(&plan, &cache, chrono::Utc::now(), 0);
            let hits = o.findings.iter().filter(|f| f.kind == super::anachronism::FindingKind::Hit).count();
            (hits, o.pending.len(), Basis::Live)
        }
    };
    // 7. READ-F — doi facts with no page (informational).
    let (doi_facts_without_page, doi_facts) = doi_page_counts(&prov, &h);
    // 8. 3.27 RS-L — retracted sources, as the last health check left them.
    let retracted = super::health::retracted_count(layout, store);
    Ok(Report {
        unsupported,
        paragraphs_with_claims: with_claims,
        stale_links,
        aging_facts,
        aging_days,
        dead_sources,
        dead_basis,
        sources_checked,
        open_contradictions,
        anachronisms,
        anachronism_pending,
        anachronism_basis,
        doi_facts_without_page,
        doi_facts,
        retracted,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

/// Where the last `--check` result is kept.
pub(crate) fn last_path(layout: &ProjectLayout) -> std::path::PathBuf {
    layout.root.join(".inkhaven").join("research-check.json")
}

/// 3.27 RS-M — keep the report (with its thresholds, what it exceeded and
/// when it ran) for the editor's status bar.
pub(crate) fn save_last(layout: &ProjectLayout, report: &Report, t: &Thresholds) -> Result<()> {
    let mut v = report.json(t);
    if let Some(obj) = v.as_object_mut() {
        obj.insert("checked_at".into(), serde_json::json!(chrono::Utc::now().to_rfc3339()));
    }
    std::fs::create_dir_all(layout.root.join(".inkhaven"))?;
    crate::io_atomic::write(&last_path(layout), serde_json::to_string_pretty(&v)?.as_bytes())?;
    Ok(())
}

/// The status-bar text for a kept result: `(label, failed)`. Only the
/// non-zero gate counts are named; a clean run reads `research ✓`.
pub(crate) fn chip_label(v: &serde_json::Value, now: chrono::DateTime<chrono::Utc>) -> (String, bool) {
    let n = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
    let mut parts: Vec<String> = Vec::new();
    for (key, label) in [
        ("unsupported", "unsupported"),
        ("stale_links", "stale"),
        ("dead_sources", "dead"),
        ("open_contradictions", "contradicted"),
        ("anachronisms", "anachronism"),
        ("retracted", "retracted"),
    ] {
        if n(key) > 0 {
            parts.push(format!("{} {label}", n(key)));
        }
    }
    let failed = v.get("exceeded").and_then(|x| x.as_array()).is_some_and(|a| !a.is_empty());
    let age = v
        .get("checked_at")
        .and_then(|x| x.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| (now - t.with_timezone(&chrono::Utc)).num_days())
        .filter(|d| *d >= 1)
        .map(|d| format!(" · {d}d ago"))
        .unwrap_or_default();
    let body = if parts.is_empty() { "research ✓".to_string() } else { format!("research {}", parts.join(" · ")) };
    (format!("{body}{}{age}", if failed { " ✗" } else { "" }), failed)
}

fn short_reason(why: &str) -> String {
    if super::anachronism::is_not_applicable(why) {
        "fictional calendar".to_string()
    } else {
        why.split(" — ").next().unwrap_or(why).to_string()
    }
}

/// `inkhaven research --check [--probe] [--max-*] [--aging-days N] [--json]`.
pub(crate) fn check_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    probe: bool,
    aging_days: i64,
    thresholds: Thresholds,
    json: bool,
) -> Result<()> {
    let report = run(layout, cfg, store, probe, aging_days)?;
    // 3.27 RS-M — remembered: the editor's status bar shows the counts until
    // the next run.
    if let Err(e) = save_last(layout, &report, &thresholds) {
        eprintln!("research check: result not kept: {e}");
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&report.json(&thresholds))?);
    } else {
        print!("{}", report.render(&thresholds));
    }
    if !report.exceeded(&thresholds).is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            unsupported: 3,
            paragraphs_with_claims: 10,
            stale_links: 2,
            aging_facts: 1,
            aging_days: 180,
            dead_sources: 1,
            dead_basis: Basis::Cached { checked_at: "2026-12-01T10:00:00Z".into() },
            sources_checked: 4,
            open_contradictions: 0,
            anachronisms: 1,
            anachronism_pending: 2,
            anachronism_basis: Basis::Live,
            doi_facts_without_page: 4,
            doi_facts: 9,
            retracted: 0,
            elapsed_ms: 12,
        }
    }

    #[test]
    fn the_kept_result_reads_as_a_status_chip() {
        let r = report();
        let t = Thresholds { stale: Some(0), ..Thresholds::default() };
        let mut v = r.json(&t);
        v["checked_at"] = serde_json::json!("2026-12-20T10:00:00Z");
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-26T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let (label, failed) = chip_label(&v, now);
        assert!(failed, "{label}");
        assert!(label.starts_with("research "), "{label}");
        assert!(label.ends_with("✗ · 6d ago"), "{label}");
        let clean = serde_json::json!({"unsupported": 0, "exceeded": []});
        assert_eq!(chip_label(&clean, now), ("research ✓".to_string(), false));
    }

    #[test]
    fn threshold_table() {
        let r = report();
        assert!(r.exceeded(&Thresholds::default()).is_empty(), "unset never fails");
        let t = Thresholds { unsupported: Some(3), stale: Some(2), dead: Some(1), contradictions: Some(0), retracted: None };
        assert!(r.exceeded(&t).is_empty(), "equal is within the limit");
        let t = Thresholds { unsupported: Some(2), stale: Some(1), dead: Some(0), contradictions: Some(0), retracted: None };
        assert_eq!(r.exceeded(&t), vec!["unsupported 3 > 2", "stale 2 > 1", "dead 1 > 0"]);
        let text = r.render(&t);
        assert!(text.contains("research check: FAIL — unsupported 3 > 2, stale 2 > 1, dead 1 > 0"), "{text}");
        assert!(text.contains("[cached 2026-12-01]"), "{text}");
        assert!(text.contains("(+2 term(s) not yet looked up)"), "{text}");
        assert!(text.contains("doi facts without a page     4  of 9 citing a doi  (informational)\n"), "{text}");
        assert_eq!(text.lines().count(), 9, "eight counts and a verdict:\n{text}");
        assert!(text.contains("retracted sources            0  [sources health]\n"), "{text}");
        let ok = r.render(&Thresholds::default());
        assert!(ok.ends_with("research check: ok (12 ms)\n"), "{ok}");
    }

    #[test]
    fn json_shape() {
        let r = report();
        let t = Thresholds { dead: Some(0), ..Thresholds::default() };
        let j = r.json(&t);
        assert_eq!(j["unsupported"], 3);
        assert_eq!(j["dead_basis"]["cached"]["checked_at"], "2026-12-01T10:00:00Z");
        assert_eq!(j["anachronism_basis"], "live");
        assert_eq!((j["doi_facts_without_page"].as_u64(), j["doi_facts"].as_u64()), (Some(4), Some(9)));
        assert_eq!(j["exceeded"], serde_json::json!(["dead 1 > 0"]));
        assert_eq!(j["thresholds"]["dead"], 0);
        assert!(j["thresholds"]["stale"].is_null());
    }

    /// The gate over a fresh project: every count zero, nothing exceeded, and
    /// well under a second.
    #[test]
    fn runs_fast_over_an_empty_project() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let r = run(&layout, &cfg, &store, false, DEFAULT_AGING_DAYS).unwrap();
        assert_eq!((r.unsupported, r.stale_links, r.aging_facts, r.dead_sources, r.open_contradictions, r.anachronisms), (0, 0, 0, 0, 0, 0));
        assert_eq!(r.dead_basis, Basis::NotApplicable { why: "no external sources".into() });
        assert_eq!(r.anachronism_basis, Basis::NotApplicable { why: "fictional calendar".into() });
        assert_eq!((r.doi_facts_without_page, r.doi_facts), (0, 0));
        assert!(r.elapsed_ms < 1000, "{} ms", r.elapsed_ms);
        assert!(r.exceeded(&Thresholds { unsupported: Some(0), stale: Some(0), dead: Some(0), contradictions: Some(0), retracted: None }).is_empty());
    }

    /// READ-F — the seventh count: a `doi:` fact with no page counts, one with
    /// a page does not, a section-only locus is still no page, a non-DOI
    /// source is not counted at all, and a deleted fact's record is ignored.
    #[test]
    fn counts_doi_facts_without_a_page() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let mut h = Hierarchy::load(&store).unwrap();
        let facts_book = ms::facts_book(&h).expect("Facts book");
        let chapter = ms::ensure_facts_target(&store, &cfg, &mut h, "facts/aqueducts").unwrap();
        let mut ids = Vec::new();
        for title in ["Paged", "Unpaged", "Section only", "Scholarly id", "Gated"] {
            let h = Hierarchy::load(&store).unwrap();
            ids.push(
                crate::research::insert::insert_paragraph(&store, &cfg, &h, facts_book, Some(chapter), title, "A checkable statement.")
                    .unwrap(),
            );
        }
        let rec = |detail: &str, locus: &str, section: &str| {
            serde_json::json!({ "origin": "fulltext", "detail": detail, "created_at": "2026-12-20T00:00:00Z",
                                "locus": locus, "section": section })
        };
        let prov = serde_json::json!({ "facts": {
            ids[0].to_string(): rec("doi:10.1/a", "p. 12", ""),
            ids[1].to_string(): rec("doi:10.1/a", "", ""),
            ids[2].to_string(): rec("doi:10.1/a", "", "3.2"),
            ids[3].to_string(): rec("arxiv:1706.03762", "", ""),
            ids[4].to_string(): rec("doi:10.1/b · fact-check: SUPPORTED", "", ""),
            uuid::Uuid::new_v4().to_string(): rec("doi:10.1/gone", "", ""),
        } });
        std::fs::create_dir_all(tmp.path().join(".inkhaven")).unwrap();
        std::fs::write(tmp.path().join(".inkhaven/fact-sources.json"), prov.to_string()).unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let p = super::super::provenance::Provenance::load(&layout);
        assert_eq!(doi_page_counts(&p, &h), (3, 4));
        let r = run(&layout, &cfg, &store, false, DEFAULT_AGING_DAYS).unwrap();
        assert_eq!((r.doi_facts_without_page, r.doi_facts), (3, 4));
        let strict = Thresholds { unsupported: Some(0), stale: Some(0), dead: Some(0), contradictions: Some(0), retracted: None };
        assert!(!r.exceeded(&strict).iter().any(|e| e.starts_with("doi")), "informational, never a threshold");
    }
}
