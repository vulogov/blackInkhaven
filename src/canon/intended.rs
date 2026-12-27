//! 3.27 REVISE-SHIP RS-F — intended findings become CANON decisions.
//!
//! Marking a finding intended (a deliberate contradiction, an unreliable
//! narrator's lie) *offers* a CANON decision pre-filled from the finding
//! (decision D4: offered, never recorded silently). Recording it links the
//! finding's stable key to the decision in `.inkhaven/canon-findings.json` —
//! a decision can only ground on other decisions, so the key travels in this
//! sidecar, the way the CANON deep pass keeps its own.
//!
//! The readers then honour the ledger through [`consult`], the shared
//! predicate beside `intent::consult_raw`:
//!
//! * a **Committed** or **Canonical** decision suppresses the finding — it is
//!   hidden like an intended one, durably (it does not come back when the
//!   paragraph is edited), and shows as `intended — canon: <gist>` when judged
//!   findings are listed;
//! * a **Floated** or **Drafted** (or unmarked) decision only annotates it;
//! * **Retconning** the decision reopens the finding: its triage judgement is
//!   forgotten and the link dropped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use smysl::Commitment;
use uuid::Uuid;

use super::{CanonLedger, NarrativeKind};
use crate::editorial::EditorialFinding;

/// One finding key linked to the decision recorded for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// The finding's stable key (RS-A).
    pub key: String,
    /// The decision's uid, as `Uid`'s display form (resolvable by prefix).
    pub uid: String,
    /// The decision's gist when recorded (shown in the pass).
    pub gist: String,
    /// When it was recorded (unix seconds).
    pub at: i64,
}

/// The sidecar file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Links {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub links: Vec<Link>,
}

impl Links {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".inkhaven").join("canon-findings.json")
    }

    /// The links on disk (none when the file is missing or unreadable).
    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(Self::path(root)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let p = Self::path(root);
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = serde_json::to_string_pretty(&Links { version: 1, links: self.links.clone() })?;
        crate::io_atomic::write(&p, body.as_bytes())?;
        Ok(())
    }

    /// Link `key` to a decision (replacing an earlier link of the same key).
    pub fn add(&mut self, link: Link) {
        self.links.retain(|l| l.key != link.key);
        self.links.push(link);
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.links.len();
        self.links.retain(|l| l.key != key);
        self.links.len() != before
    }

    pub fn get(&self, key: &str) -> Option<&Link> {
        self.links.iter().find(|l| l.key == key)
    }
}

/// What the ledger says about a linked finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Consult {
    /// Committed / Canonical — hide it.
    Suppress { gist: String },
    /// Floated / Drafted / unmarked — show it, with the decision beside it.
    Annotate { gist: String, level: Option<Commitment> },
    /// Retconned — the finding is open again.
    Reopen { gist: String },
}

impl Consult {
    /// The label the pass shows next to the finding.
    pub fn label(&self) -> String {
        match self {
            Consult::Suppress { gist } => format!("intended — canon: {gist}"),
            Consult::Annotate { gist, level: Some(l) } => format!("canon ({l}): {gist}"),
            Consult::Annotate { gist, level: None } => format!("canon: {gist}"),
            Consult::Reopen { gist } => format!("reopened — canon retconned: {gist}"),
        }
    }
}

/// The shared predicate: what a finding linked to a decision at `level`
/// becomes. Pure.
pub fn consult(level: Option<Commitment>, gist: &str) -> Consult {
    let gist = gist.to_string();
    match level {
        Some(Commitment::Committed | Commitment::Canonical) => Consult::Suppress { gist },
        Some(Commitment::Retconned) => Consult::Reopen { gist },
        level => Consult::Annotate { gist, level },
    }
}

/// The key a finding is judged and linked by.
pub fn key_of(f: &EditorialFinding) -> String {
    if f.id.key.is_empty() {
        f.key()
    } else {
        f.id.key.clone()
    }
}

/// The pre-filled gist: what the author meant, from the finding's message.
pub fn gist_for(f: &EditorialFinding) -> String {
    let msg = f.message.trim().trim_end_matches('.');
    let short: String = msg.chars().take(140).collect();
    let short = if short.len() < msg.len() { format!("{short}…") } else { short };
    format!("Intended: {short}")
}

/// The decision kind a finding most likely records.
pub fn kind_for(f: &EditorialFinding) -> NarrativeKind {
    let c = f.category.to_ascii_lowercase();
    if c.contains("character") || c.contains("voice") || c.contains("knowledge") || c.contains("bond") {
        NarrativeKind::CharacterTrait
    } else if c.contains("fact") || c.contains("world") || c.contains("anachron") || c.contains("timeline") {
        NarrativeKind::WorldFact
    } else if c.contains("setup") || c.contains("thread") || c.contains("payoff") {
        NarrativeKind::Setup
    } else {
        NarrativeKind::PlotPoint
    }
}

/// The next kind, for `Tab` in the offer.
pub fn next_kind(k: NarrativeKind) -> NarrativeKind {
    let all = NarrativeKind::ALL;
    let i = all.iter().position(|x| *x == k).unwrap_or(0);
    all[(i + 1) % all.len()]
}

/// Record the offered decision: a unit anchored at the finding's paragraph,
/// committed at `level` by the author, and the link from the finding's key.
/// The caller flushes nothing: this syncs the ledger itself.
pub fn record(
    root: &Path,
    ledger: &CanonLedger,
    f: &EditorialFinding,
    gist: &str,
    kind: NarrativeKind,
    level: Commitment,
) -> Result<smysl::Uid> {
    let node = f.location.paragraph.unwrap_or_else(Uuid::nil);
    let uid = ledger.record_decision(kind, gist.trim(), node, &f.location.label(), &[])?;
    ledger.commit(uid, level, "author")?;
    ledger.sync()?;
    let mut links = Links::load(root);
    links.add(Link { key: key_of(f), uid: uid.to_string(), gist: gist.trim().to_string(), at: chrono::Utc::now().timestamp() });
    links.save(root)?;
    Ok(uid)
}

/// Consult the ledger for every linked finding of a run: key → outcome.
/// A retconned decision reopens its finding here (the triage judgement is
/// forgotten and the link dropped); a decision no longer in the ledger drops
/// its link. Advisory: a ledger that cannot be read changes nothing.
pub fn consult_run(root: &Path, ledger: &CanonLedger, findings: &[EditorialFinding]) -> HashMap<String, Consult> {
    let mut links = Links::load(root);
    let mut out = HashMap::new();
    if links.links.is_empty() {
        return out;
    }
    let mut changed = false;
    for f in findings {
        let key = key_of(f);
        let Some(link) = links.get(&key).cloned() else { continue };
        let Ok(uid) = ledger.resolve(&link.uid) else {
            changed |= links.remove(&key);
            continue;
        };
        let level = ledger.commitment(uid).ok().flatten();
        let c = consult(level, &link.gist);
        if matches!(c, Consult::Reopen { .. }) {
            if let Ok(t) = crate::triage::TriageStore::open(root) {
                let _ = t.reopen(&key);
            }
            changed |= links.remove(&key);
        }
        out.insert(key, c);
    }
    if changed {
        if let Err(e) = links.save(root) {
            tracing::warn!("canon-findings: could not save the links: {e}");
        }
    }
    out
}

/// Apply the outcomes to a run after triage: label every linked finding and,
/// unless judged findings are shown, drop the suppressed ones. Returns how
/// many were hidden.
pub fn apply(outcomes: &HashMap<String, Consult>, findings: &mut Vec<EditorialFinding>, include_judged: bool) -> usize {
    if outcomes.is_empty() {
        return 0;
    }
    for f in findings.iter_mut() {
        if let Some(c) = outcomes.get(&key_of(f)) {
            f.id.canon = Some(c.label());
            match c {
                Consult::Suppress { .. } => f.id.triage = Some("intended"),
                Consult::Reopen { .. } => f.id.triage = None,
                Consult::Annotate { .. } => {}
            }
        }
    }
    if include_judged {
        return 0;
    }
    let before = findings.len();
    findings.retain(|f| !matches!(outcomes.get(&key_of(f)), Some(Consult::Suppress { .. })));
    before - findings.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editorial::{Location, Severity};

    fn finding(key: &str, msg: &str) -> EditorialFinding {
        let mut f = EditorialFinding {
            category: "continuity".into(),
            severity: Severity::Warn,
            location: Location::default(),
            message: msg.into(),
            hint: None,
            source: "sentinel",
            autofixable: false,
            id: Default::default(),
        };
        f.id.key = key.into();
        f
    }

    #[test]
    fn committed_and_canonical_suppress_drafts_annotate_retcons_reopen() {
        assert_eq!(consult(Some(Commitment::Committed), "g"), Consult::Suppress { gist: "g".into() });
        assert_eq!(consult(Some(Commitment::Canonical), "g"), Consult::Suppress { gist: "g".into() });
        assert_eq!(consult(Some(Commitment::Drafted), "g"), Consult::Annotate { gist: "g".into(), level: Some(Commitment::Drafted) });
        assert_eq!(consult(None, "g"), Consult::Annotate { gist: "g".into(), level: None });
        assert_eq!(consult(Some(Commitment::Retconned), "g"), Consult::Reopen { gist: "g".into() });
        assert_eq!(consult(Some(Commitment::Committed), "the lie").label(), "intended — canon: the lie");
    }

    #[test]
    fn apply_hides_the_suppressed_unless_judged_are_shown() {
        let mut out = HashMap::new();
        out.insert("a".to_string(), Consult::Suppress { gist: "the narrator lies".into() });
        out.insert("b".to_string(), Consult::Annotate { gist: "maybe".into(), level: Some(Commitment::Floated) });
        let run = vec![finding("a", "Mara is 30 and 40"), finding("b", "x"), finding("c", "y")];
        let mut shown = run.clone();
        assert_eq!(apply(&out, &mut shown, false), 1);
        assert_eq!(shown.iter().map(|f| f.id.key.as_str()).collect::<Vec<_>>(), vec!["b", "c"]);
        assert_eq!(shown[0].id.canon.as_deref(), Some("canon (floated): maybe"));
        let mut judged = run;
        assert_eq!(apply(&out, &mut judged, true), 0);
        assert_eq!(judged[0].id.triage, Some("intended"));
        assert_eq!(judged[0].id.canon.as_deref(), Some("intended — canon: the narrator lies"));
    }

    #[test]
    fn the_offer_is_prefilled_from_the_finding() {
        let f = finding("k", "Mara is thirty in ch. 2 and forty in ch. 9.");
        assert_eq!(gist_for(&f), "Intended: Mara is thirty in ch. 2 and forty in ch. 9");
        assert_eq!(kind_for(&f), NarrativeKind::PlotPoint);
        let mut c = f.clone();
        c.category = "character".into();
        assert_eq!(kind_for(&c), NarrativeKind::CharacterTrait);
        assert_eq!(next_kind(NarrativeKind::Setup), NarrativeKind::WorldFact);
    }

    #[test]
    fn recording_links_the_key_and_a_retcon_reopens_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let led = CanonLedger::new(root.join("canon.cbor").to_str().unwrap());
        let mut f = finding("continuity:mara-age", "Mara is thirty and forty");
        f.location.paragraph = Some(Uuid::now_v7());
        crate::triage::TriageStore::open(root).unwrap().judge(&f, crate::triage::State::Intended, None).unwrap();

        let uid = record(root, &led, &f, "Mara lies about her age", NarrativeKind::CharacterTrait, Commitment::Committed).unwrap();
        assert_eq!(Links::load(root).get("continuity:mara-age").map(|l| l.uid.clone()), Some(uid.to_string()));
        let out = consult_run(root, &led, std::slice::from_ref(&f));
        assert_eq!(out.get("continuity:mara-age"), Some(&Consult::Suppress { gist: "Mara lies about her age".into() }));

        led.commit(uid, Commitment::Retconned, "author").unwrap();
        let out = consult_run(root, &led, std::slice::from_ref(&f));
        assert!(matches!(out.get("continuity:mara-age"), Some(Consult::Reopen { .. })));
        assert!(Links::load(root).links.is_empty(), "the link is dropped");
        let triage = crate::triage::TriageStore::load(root).unwrap();
        assert!(triage.entry_for(&f).is_none(), "the intended judgement is forgotten");
    }
}
