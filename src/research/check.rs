//! 3.24 RESRCH-ANSWER-F — `inkhaven research --check`: the health gate.
//!
//! One headless run, no LLM, no network unless `--probe` asks for the
//! dead-source sweep. Six counts — unsupported paragraphs, stale links, aging
//! facts, dead sources, open contradictions, anachronism hits — printed as a
//! six-line summary or `--json`, and exit **1** when a `--max-*` threshold is
//! exceeded (unset = never fail). Built for a git pre-push hook.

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
                    "unsupported": t.unsupported, "stale": t.stale, "dead": t.dead, "contradictions": t.contradictions
                }),
            );
        }
        v
    }
}

/// Gather the six counts. `probe` runs the dead-source sweep (network);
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
        elapsed_ms: started.elapsed().as_millis(),
    })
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
            elapsed_ms: 12,
        }
    }

    #[test]
    fn threshold_table() {
        let r = report();
        assert!(r.exceeded(&Thresholds::default()).is_empty(), "unset never fails");
        let t = Thresholds { unsupported: Some(3), stale: Some(2), dead: Some(1), contradictions: Some(0) };
        assert!(r.exceeded(&t).is_empty(), "equal is within the limit");
        let t = Thresholds { unsupported: Some(2), stale: Some(1), dead: Some(0), contradictions: Some(0) };
        assert_eq!(r.exceeded(&t), vec!["unsupported 3 > 2", "stale 2 > 1", "dead 1 > 0"]);
        let text = r.render(&t);
        assert!(text.contains("research check: FAIL — unsupported 3 > 2, stale 2 > 1, dead 1 > 0"), "{text}");
        assert!(text.contains("[cached 2026-12-01]"), "{text}");
        assert!(text.contains("(+2 term(s) not yet looked up)"), "{text}");
        assert_eq!(text.lines().count(), 7, "six counts and a verdict:\n{text}");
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
        assert!(r.elapsed_ms < 1000, "{} ms", r.elapsed_ms);
        assert!(r.exceeded(&Thresholds { unsupported: Some(0), stale: Some(0), dead: Some(0), contradictions: Some(0) }).is_empty());
    }
}
