//! RESRCH-ANSWER (3.24, ANSWER-C) — `/drift`: a stale citation is **judged**,
//! not just flagged.
//!
//! LOOP-D (3.23) sets `stale_since` on a paragraph → fact `Cites` edge when the
//! paragraph's text no longer hashes to the fingerprint it was cited with. That
//! flag only says "something changed". `/drift` reads the paragraph as it is
//! now, hands it to the Confront judge with its cited facts as the evidence
//! (one provider call per changed paragraph), and turns each stance into an
//! outcome:
//!
//! | stance        | outcome                                                     |
//! |---------------|-------------------------------------------------------------|
//! | AGREES        | still supported → the fingerprint is refreshed and the flag  |
//! |               | cleared, on confirm (TUI) or with `--auto-clear` (shell)     |
//! | QUALIFIES     | kept flagged, the judge's caveat is reported                |
//! | TENSION       | kept flagged, an `InTension` stance edge is recorded        |
//! | CONTRADICTS   | kept flagged, a `Contradicts` edge and a `research_drift`   |
//! |               | Output row anchored to the paragraph                        |
//! | SILENT        | the paragraph no longer makes the claim → **uncite** is     |
//! |               | proposed, never done                                        |
//!
//! Decision D4 (confirmed 2026-12-18): a flag is cleared only on an explicit
//! confirm in the research TUI or with `--auto-clear` headless. Findings
//! (edges, Output rows) are recorded as soon as the judge speaks — they are
//! observations, not changes to the author's links.
//!
//! Everything here is pure except `record_findings` / `clear_supported`
//! (store writes) and the provider call in `drift_cli`.

use std::collections::BTreeMap;

use anyhow::{anyhow, Result};
use uuid::Uuid;

use super::contradiction::{self, Evidence, Relation, Stance};
use super::manuscript as ms;
use crate::config::Config;
use crate::pane::output::{kinds, ActionId, Lifetime, Message, OutputStore, Severity};
use crate::project::ProjectLayout;
use crate::storage::edge_store::{EdgeKind, EndpointRef};
use crate::store::hierarchy::Hierarchy;
use crate::store::Store;

/// One flagged citation of a candidate paragraph.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct DriftLink {
    pub fact: Uuid,
    pub fact_path: String,
    pub fact_text: String,
    pub edge: Uuid,
    pub via: String,
    pub stale_since: String,
}

/// A paragraph with at least one flagged citation, as the judge will see it.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct DriftCandidate {
    pub paragraph: Uuid,
    pub path: String,
    pub text: String,
    /// Fingerprint of `text` — what a cleared link is refreshed to.
    pub fingerprint: u64,
    pub links: Vec<DriftLink>,
}

impl DriftCandidate {
    /// The judge's evidence list: one entry per flagged fact, labelled by its path
    /// (unique within a project, so the reply's `<n>.` lines map back).
    pub(crate) fn evidence(&self) -> Vec<Evidence> {
        self.links
            .iter()
            .map(|l| Evidence { label: l.fact_path.clone(), body: l.fact_text.clone() })
            .collect()
    }

    /// `(system, user)` prompts — the Confront pair, the paragraph as the claim.
    pub(crate) fn prompts(&self, language: &str) -> (String, String) {
        (contradiction::relate_system(language), contradiction::relate_user(&self.text, &self.evidence()))
    }
}

/// What `/drift` concluded about one link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    /// AGREES — the prose still asserts the fact.
    StillSupported,
    /// QUALIFIES — supported with a caveat; kept flagged.
    Qualified,
    /// TENSION — kept flagged, stance edge recorded.
    Tension,
    /// CONTRADICTS — kept flagged, stance edge + Output row.
    Contradicted,
    /// SILENT — the paragraph no longer makes the claim; uncite proposed.
    Unrelated,
    /// The judge said nothing usable about this link; kept flagged.
    Unjudged,
}

impl Verdict {
    pub(crate) fn from_stance(s: Stance) -> Verdict {
        match s {
            Stance::Agrees => Verdict::StillSupported,
            Stance::Qualifies => Verdict::Qualified,
            Stance::Tension => Verdict::Tension,
            Stance::Contradicts => Verdict::Contradicted,
            Stance::Silent => Verdict::Unrelated,
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Verdict::StillSupported => "still supported",
            Verdict::Qualified => "qualified",
            Verdict::Tension => "tension",
            Verdict::Contradicted => "contradicts",
            Verdict::Unrelated => "no longer claimed",
            Verdict::Unjudged => "unjudged",
        }
    }
    /// Recorded as a stance edge (and, for `Contradicted`, an Output row).
    pub(crate) fn is_against(self) -> bool {
        matches!(self, Verdict::Contradicted | Verdict::Tension)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct LinkVerdict {
    /// Index into `DriftCandidate::links`.
    pub link: usize,
    pub verdict: Verdict,
    pub reason: String,
}

/// One judged paragraph, as reported.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Judged {
    pub candidate: DriftCandidate,
    pub verdicts: Vec<LinkVerdict>,
    /// Links cleared (fingerprint refreshed) — set by `clear_supported`.
    pub cleared: Vec<usize>,
}

/// Every flagged citation under `scope` (`book`, `book/chapter`, `all`),
/// grouped by paragraph, paragraphs in path order. Errors on a bad scope the
/// way `/unsupported` does.
pub(crate) fn candidates(
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    scope: &str,
) -> std::result::Result<Vec<DriftCandidate>, String> {
    let roots = ms::resolve_scan_roots(h, scope)?;
    let edges = store.edges_of_kind(EdgeKind::Cites).map_err(|e| e.to_string())?;
    let mut by_para: BTreeMap<(String, Uuid), Vec<DriftLink>> = BTreeMap::new();
    for e in edges {
        let (EndpointRef::Node(para), EndpointRef::Node(fact)) = (&e.src, &e.dst) else { continue };
        if !ms::is_fact(h, *fact) {
            continue;
        }
        let Some(since) = e.attrs.get(ms::STALE_SINCE).and_then(|v| v.as_str()) else { continue };
        if !roots.iter().any(|r| ms::under_root(h, *r, *para)) {
            continue;
        }
        let (Some(pn), Some(fnode)) = (h.get(*para), h.get(*fact)) else { continue };
        by_para.entry((h.slug_path(pn), *para)).or_default().push(DriftLink {
            fact: *fact,
            fact_path: h.slug_path(fnode),
            fact_text: ms::paragraph_text(store, layout, fnode).unwrap_or_default(),
            edge: e.id,
            via: e.attrs.get("via").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            stale_since: since.to_string(),
        });
    }
    let mut out = Vec::new();
    for ((path, para), mut links) in by_para {
        links.sort_by(|a, b| a.fact_path.cmp(&b.fact_path));
        let Some(node) = h.get(para) else { continue };
        let text = ms::paragraph_text(store, layout, node).unwrap_or_default();
        let fingerprint = ms::fingerprint_body(&text);
        out.push(DriftCandidate { paragraph: para, path, text, fingerprint, links });
    }
    Ok(out)
}

/// Map the judge's reply onto the candidate's links. A link the reply never
/// mentions is `Unjudged`; the relations are matched by label (the fact path).
pub(crate) fn verdicts(reply: &str, c: &DriftCandidate) -> Vec<LinkVerdict> {
    let evidence = c.evidence();
    let relations: Vec<Relation> = contradiction::parse_relations(reply, &evidence);
    c.links
        .iter()
        .enumerate()
        .map(|(i, l)| match relations.iter().find(|r| r.label == l.fact_path) {
            Some(r) => LinkVerdict { link: i, verdict: Verdict::from_stance(r.stance), reason: r.reason.clone() },
            None => LinkVerdict { link: i, verdict: Verdict::Unjudged, reason: String::new() },
        })
        .collect()
}

/// Persist what the judge found: `Contradicts` / `InTension` stance edges
/// (origin `Judged`, like Confront's) for the against-links, and one
/// `research_drift` Output row per contradicted link, anchored to the paragraph.
/// Earlier drift rows for the same link are dismissed first. Returns the number
/// of contradicted links. Changes no citation.
pub(crate) fn record_findings(store: &Store, layout: &ProjectLayout, c: &DriftCandidate, v: &[LinkVerdict]) -> Result<usize> {
    let against: Vec<Relation> = v
        .iter()
        .filter(|lv| lv.verdict.is_against())
        .filter_map(|lv| {
            let l = c.links.get(lv.link)?;
            let stance = if lv.verdict == Verdict::Contradicted { Stance::Contradicts } else { Stance::Tension };
            Some(Relation { label: l.fact_path.clone(), stance, reason: lv.reason.clone() })
        })
        .collect();
    // Every link that got a verdict is re-judged: its earlier Judged stance
    // edges go, the against-edges come back. Append-only writes made
    // `open contradictions` grow by one per run (3.24 stability).
    let judged_labels: Vec<String> = v
        .iter()
        .filter(|lv| lv.verdict != Verdict::Unjudged)
        .filter_map(|lv| c.links.get(lv.link).map(|l| l.fact_path.clone()))
        .collect();
    let edges = contradiction::confront_stance_edges(c.paragraph, &against);
    if !judged_labels.is_empty() || !edges.is_empty() {
        store.replace_judged_edges_for(c.paragraph, &judged_labels, &edges)?;
    }
    let contradicted: Vec<&LinkVerdict> = v.iter().filter(|lv| lv.verdict == Verdict::Contradicted).collect();
    if contradicted.is_empty() {
        return Ok(0);
    }
    let out = OutputStore::open_for_project(&layout.root)?;
    let para_s = c.paragraph.to_string();
    if let Ok(msgs) = out.by_kind(kinds::RESEARCH_DRIFT) {
        for m in msgs.iter().filter(|m| m.metadata.get("cited_paragraph").and_then(|x| x.as_str()) == Some(para_s.as_str())) {
            let _ = out.dismiss(m.id);
        }
    }
    for lv in &contradicted {
        let Some(l) = c.links.get(lv.link) else { continue };
        let short = ms::first_line(&l.fact_text);
        let reason = if lv.reason.is_empty() { String::new() } else { format!(" — {}", lv.reason) };
        let meta = serde_json::json!({
            "text": format!("✗ {} now contradicts ◆ {short}{reason}", c.path),
            "target_paragraph": l.fact.to_string(),
            "cited_paragraph": para_s,
            "edge_id": l.edge.to_string(),
            "fact_path": l.fact_path,
            "reason": lv.reason,
        });
        let msg = Message::new(kinds::RESEARCH_DRIFT, Severity::Warning, Lifetime::UntilActedOn, meta)
            .with_source_paragraph(c.paragraph)
            .with_actions(vec![ActionId::Primary, ActionId::Dismiss, ActionId::Pin]);
        let _ = out.emit(&msg);
    }
    Ok(contradicted.len())
}

/// Re-cite every `StillSupported` link with the paragraph's current fingerprint
/// (clears `stale_since`; the `via` is kept). Returns the link indices cleared.
pub(crate) fn clear_supported(store: &Store, c: &DriftCandidate, v: &[LinkVerdict]) -> Result<Vec<usize>> {
    let mut cleared = Vec::new();
    for lv in v.iter().filter(|lv| lv.verdict == Verdict::StillSupported) {
        let Some(l) = c.links.get(lv.link) else { continue };
        let via = if l.via.is_empty() { ms::VIA_PICKER } else { l.via.as_str() };
        ms::cite(store, c.paragraph, l.fact, c.fingerprint, via)?;
        cleared.push(lv.link);
    }
    Ok(cleared)
}

/// Totals over a run.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Tally {
    pub paragraphs: usize,
    pub links: usize,
    pub still_supported: usize,
    pub qualified: usize,
    pub tension: usize,
    pub contradicted: usize,
    pub unrelated: usize,
    pub unjudged: usize,
    pub cleared: usize,
}

pub(crate) fn tally(judged: &[Judged]) -> Tally {
    let mut t = Tally { paragraphs: judged.len(), ..Tally::default() };
    for j in judged {
        t.links += j.candidate.links.len();
        t.cleared += j.cleared.len();
        for v in &j.verdicts {
            match v.verdict {
                Verdict::StillSupported => t.still_supported += 1,
                Verdict::Qualified => t.qualified += 1,
                Verdict::Tension => t.tension += 1,
                Verdict::Contradicted => t.contradicted += 1,
                Verdict::Unrelated => t.unrelated += 1,
                Verdict::Unjudged => t.unjudged += 1,
            }
        }
    }
    t
}

/// The plan `--dry-run` prints and the TUI shows before the calls.
pub(crate) fn render_plan(scope: &str, cands: &[DriftCandidate]) -> String {
    let links: usize = cands.iter().map(|c| c.links.len()).sum();
    let mut s = format!(
        "[/drift {scope} — {} changed paragraph{} · {links} flagged citation{} · {} provider call{}]\n",
        cands.len(),
        if cands.len() == 1 { "" } else { "s" },
        if links == 1 { "" } else { "s" },
        cands.len(),
        if cands.len() == 1 { "" } else { "s" },
    );
    for c in cands {
        s.push_str(&format!("· {}  — {}\n", c.path, ms::first_line(&c.text)));
        for l in &c.links {
            let day: String = l.stale_since.chars().take(10).collect();
            s.push_str(&format!("    ◆ {}  (flagged {day})\n", l.fact_path));
        }
    }
    s
}

/// The report, one block per paragraph. `pending_clears` names how many
/// still-supported links await the TUI confirm (shell: `None`).
pub(crate) fn render_report(scope: &str, judged: &[Judged], pending_clears: Option<usize>) -> String {
    let t = tally(judged);
    let mut s = format!(
        "[/drift {scope} — {} paragraph{} judged · {} still supported · {} qualified · {} in tension · {} contradict{} · {} no longer claimed{}]\n",
        t.paragraphs,
        if t.paragraphs == 1 { "" } else { "s" },
        t.still_supported,
        t.qualified,
        t.tension,
        t.contradicted,
        if t.contradicted == 1 { "s" } else { "" },
        t.unrelated,
        if t.unjudged > 0 { format!(" · {} unjudged", t.unjudged) } else { String::new() },
    );
    for j in judged {
        s.push_str(&format!("\n{}  — {}\n", j.candidate.path, ms::first_line(&j.candidate.text)));
        for v in &j.verdicts {
            let Some(l) = j.candidate.links.get(v.link) else { continue };
            let mark = match v.verdict {
                Verdict::StillSupported => "✓",
                Verdict::Qualified => "~",
                Verdict::Tension => "!",
                Verdict::Contradicted => "✗",
                Verdict::Unrelated => "∅",
                Verdict::Unjudged => "?",
            };
            let cleared = if j.cleared.contains(&v.link) { " · flag cleared" } else { "" };
            let reason = if v.reason.is_empty() { String::new() } else { format!(" — {}", v.reason) };
            s.push_str(&format!("  {mark} {}  {}{reason}{cleared}\n", l.fact_path, v.verdict.label()));
            if v.verdict == Verdict::Unrelated {
                s.push_str(&format!(
                    "      the paragraph no longer makes this claim — uncite it: Ctrl+V = in the editor, or inkhaven research --uncite {} {}\n",
                    j.candidate.path, l.fact_path
                ));
            }
        }
    }
    if t.cleared > 0 {
        s.push_str(&format!("\n{} flag{} cleared — fingerprint refreshed.\n", t.cleared, if t.cleared == 1 { "" } else { "s" }));
    }
    match pending_clears {
        Some(n) if n > 0 => s.push_str(&format!(
            "\n{n} still-supported link{} keep{} the flag until you confirm: y clears (refreshes the fingerprint), n keeps.\n",
            if n == 1 { "" } else { "s" },
            if n == 1 { "s" } else { "" },
        )),
        Some(_) if t.cleared == 0 => s.push_str("\nNothing to clear — every flag stays for a reason above.\n"),
        Some(_) => {}
        None if t.still_supported > t.cleared => s.push_str(&format!(
            "\n{} still-supported link{} kept the flag — re-run with --auto-clear to refresh them.\n",
            t.still_supported - t.cleared,
            if t.still_supported - t.cleared == 1 { "" } else { "s" },
        )),
        None => {}
    }
    if t.contradicted > 0 {
        s.push_str("\nContradictions are recorded as stance edges and research_drift Output rows — Enter on a row opens the fact card.\n");
    }
    s
}

/// `inkhaven research --drift [scope] [--auto-clear] [--dry-run] [--json]`.
/// Exits 1 when a link contradicts (the `--deadsources` convention) and 2
/// when a provider failure stopped the run before every paragraph was judged.
pub(crate) fn drift_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    scope: &str,
    auto_clear: bool,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    let h = Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?;
    let cands = candidates(store, layout, &h, scope).map_err(|e| anyhow!("{e}"))?;
    if cands.is_empty() {
        if json {
            println!("{}", serde_json::json!({ "scope": scope, "paragraphs": [], "tally": Tally::default() }));
        } else {
            println!("No flagged citation under `{scope}` — nothing to judge.");
        }
        return Ok(());
    }
    if dry_run {
        if json {
            println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "scope": scope, "plan": cands }))?);
        } else {
            print!("{}", render_plan(scope, &cands));
        }
        return Ok(());
    }
    let ai = crate::ai::AiClient::from_config(&cfg.llm).map_err(|e| anyhow!("no LLM provider: {e}"))?;
    let (model, _env) = ai.resolve_provider(&cfg.llm, None).map_err(|e| anyhow!("provider: {e}"))?;
    let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
    let language = super::extract::language_name(&lang);
    let mut judged = Vec::with_capacity(cands.len());
    let total = cands.len();
    let mut stopped: Option<String> = None;
    for c in cands {
        let (system, user) = c.prompts(language);
        eprintln!("judging {} ({} link{})…", c.path, c.links.len(), if c.links.len() == 1 { "" } else { "s" });
        // A provider failure ends the run but keeps the report: edges, Output
        // rows and (with --auto-clear) cleared flags of the paragraphs already
        // judged are on disk, and a script must see which ones.
        let reply = match crate::ai::stream::collect_blocking(ai.client.clone(), model.to_string(), Some(system), user) {
            Ok(r) => r,
            Err(e) => {
                stopped = Some(format!("judge {}: {e} — {} of {total} paragraph(s) judged", c.path, judged.len()));
                break;
            }
        };
        let v = verdicts(&reply, &c);
        record_findings(store, layout, &c, &v)?;
        let cleared = if auto_clear { clear_supported(store, &c, &v)? } else { Vec::new() };
        judged.push(Judged { candidate: c, verdicts: v, cleared });
    }
    let t = tally(&judged);
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "scope": scope, "paragraphs": judged, "tally": t, "stopped": stopped }))?);
    } else {
        print!("{}", render_report(scope, &judged, None));
        if let Some(why) = &stopped {
            println!("Stopped early: {why}. Run again to judge the rest.");
        }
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

    fn cand(n: usize) -> DriftCandidate {
        DriftCandidate {
            paragraph: Uuid::new_v4(),
            path: "harbor/arrival/freeze".into(),
            text: "In 1847 the harbour froze for six weeks.".into(),
            fingerprint: 7,
            links: (0..n)
                .map(|i| DriftLink {
                    fact: Uuid::new_v4(),
                    fact_path: format!("facts/harbor/f{i}"),
                    fact_text: format!("fact {i}"),
                    edge: Uuid::new_v4(),
                    via: "picker".into(),
                    stale_since: "2026-12-18T10:00:00Z".into(),
                })
                .collect(),
        }
    }

    #[test]
    fn every_stance_maps_to_its_verdict_and_missing_lines_are_unjudged() {
        let c = cand(6);
        let reply = "1. AGREES — still there\n2. QUALIFIES — mostly\n3. TENSION — uneasy\n4. CONTRADICTS — now says 1848\n5. SILENT — gone\n";
        let v = verdicts(reply, &c);
        let got: Vec<Verdict> = v.iter().map(|x| x.verdict).collect();
        assert_eq!(
            got,
            vec![
                Verdict::StillSupported,
                Verdict::Qualified,
                Verdict::Tension,
                Verdict::Contradicted,
                Verdict::Unrelated,
                Verdict::Unjudged
            ]
        );
        assert_eq!(v[3].reason, "now says 1848");
        assert!(v[5].reason.is_empty());
    }

    #[test]
    fn prompts_carry_the_paragraph_as_the_claim_and_each_fact_numbered() {
        let c = cand(2);
        let (system, user) = c.prompts("English");
        assert!(system.contains("AGREES"));
        assert!(user.contains("Claim:\nIn 1847 the harbour froze"));
        assert!(user.contains("1. [facts/harbor/f0]"));
        assert!(user.contains("2. [facts/harbor/f1]"));
    }

    #[test]
    fn tally_and_report_count_what_was_judged_and_cleared() {
        let c = cand(3);
        let v = vec![
            LinkVerdict { link: 0, verdict: Verdict::StillSupported, reason: String::new() },
            LinkVerdict { link: 1, verdict: Verdict::Contradicted, reason: "no".into() },
            LinkVerdict { link: 2, verdict: Verdict::Unrelated, reason: String::new() },
        ];
        let judged = vec![Judged { candidate: c, verdicts: v, cleared: vec![0] }];
        let t = tally(&judged);
        assert_eq!((t.paragraphs, t.links, t.still_supported, t.contradicted, t.unrelated, t.cleared), (1, 3, 1, 1, 1, 1));
        let r = render_report("all", &judged, None);
        assert!(r.contains("1 paragraph judged · 1 still supported"));
        assert!(r.contains("✓ facts/harbor/f0  still supported · flag cleared"));
        assert!(r.contains("✗ facts/harbor/f1  contradicts — no"));
        assert!(r.contains("--uncite harbor/arrival/freeze facts/harbor/f2"));
        assert!(!r.contains("--auto-clear"), "nothing left to clear: {r}");
        let pending = render_report("all", &[Judged { candidate: cand(1), verdicts: vec![LinkVerdict { link: 0, verdict: Verdict::StillSupported, reason: String::new() }], cleared: vec![] }], Some(1));
        assert!(pending.contains("1 still-supported link keeps the flag until you confirm"));
        let shell = render_report("all", &[Judged { candidate: cand(1), verdicts: vec![LinkVerdict { link: 0, verdict: Verdict::StillSupported, reason: String::new() }], cleared: vec![] }], None);
        assert!(shell.contains("re-run with --auto-clear"));
    }

    #[test]
    fn plan_lists_paragraphs_links_and_the_call_count() {
        let p = render_plan("harbor", &[cand(2), cand(1)]);
        assert!(p.starts_with("[/drift harbor — 2 changed paragraphs · 3 flagged citations · 2 provider calls]"));
        assert_eq!(p.matches("    ◆ ").count(), 3);
    }
}
