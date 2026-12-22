//! RESRCH-2.1 (T-P1) — fact provenance. A `.inkhaven/fact-sources.json` sidecar
//! mapping each inserted Facts node to where it came from: the model, a manual
//! entry, or a promoted note (web / document origins are reserved for the
//! external-retrieval cuts, R2-B/C). The keystone of the "trust" release — once
//! facts can come from outside, "where did this come from?" must already exist.
//!
//! Plain serde JSON over the established `.inkhaven/` sidecar pattern (like
//! `research/thread.rs`); no DuckDB. Timestamps are RFC3339 strings.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::project::ProjectLayout;

/// One fact's source record.
/// `pub(crate)` so the read-only `ink.research.provenance` Bund word can surface
/// where a fact came from (the write path — `new`/`record`/`save` — stays private).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SourceRecord {
    /// `model` | `manual` | `promoted` (open string; R2-B/C add `web` / `document`).
    pub origin: String,
    /// Origin-specific detail: the notes path for `promoted`; a URL / file later.
    #[serde(default)]
    pub detail: String,
    /// The research query the fact was extracted from (empty for manual).
    #[serde(default)]
    pub query: String,
    /// The thread the fact was inserted from.
    #[serde(default)]
    pub thread: String,
    pub created_at: String,
    /// READ-B — where in the source: `p. 12` / `pp. 12–13` (a full-text fact
    /// grounded on one paper). Absent in older sidecars.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub locus: String,
    /// READ-B — the section of the source (`3.2`, `Methods`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub section: String,
}

impl SourceRecord {
    pub(super) fn new(origin: &str, detail: &str, query: &str, thread: &str, now: String) -> SourceRecord {
        SourceRecord {
            origin: origin.to_string(),
            detail: detail.to_string(),
            query: query.to_string(),
            thread: thread.to_string(),
            created_at: now,
            locus: String::new(),
            section: String::new(),
        }
    }

    /// READ-B — set the locus and section (empty strings leave them unset).
    pub(super) fn with_locus(mut self, locus: &str, section: &str) -> SourceRecord {
        self.locus = locus.trim().to_string();
        self.section = section.trim().to_string();
        self
    }

    /// READ-B — `p. 12 · § 3.2`, `p. 12`, `§ 3.2`, or empty.
    pub(crate) fn where_label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.locus.is_empty() {
            parts.push(self.locus.clone());
        }
        if !self.section.is_empty() {
            parts.push(format!("§ {}", self.section));
        }
        parts.join(" · ")
    }

    /// A one-line human summary for the overlay / `/sources` report.
    pub(crate) fn summary(&self) -> String {
        match self.origin.as_str() {
            "computed" if !self.detail.is_empty() => format!("computed · {}", self.detail),
            "computed" => "computed (deterministic)".to_string(),
            "simulation" if !self.detail.is_empty() => format!("simulation · {}", self.detail),
            "simulation" => "simulation (World)".to_string(),
            "wikidata" if !self.detail.is_empty() => format!("wikidata: {}", self.detail),
            "wikidata" => "wikidata (structured)".to_string(),
            "geonames" if !self.detail.is_empty() => format!("geonames #{}", self.detail),
            "geonames" => "geonames (place)".to_string(),
            "openalex" if !self.detail.is_empty() => format!("openalex · {}", self.detail),
            "arxiv" if !self.detail.is_empty() => format!("arxiv · {}", self.detail),
            "openalex" | "arxiv" => format!("{} (scholarly)", self.origin),
            "web" if !self.detail.is_empty() => format!("web: {}", self.detail),
            "document" if !self.detail.is_empty() => format!("document: {}", self.detail),
            "fulltext" | "library" => {
                let label = if self.origin == "library" { "library copy" } else { "full text" };
                let w = self.where_label();
                match (self.detail.is_empty(), w.is_empty()) {
                    (false, false) => format!("{label} · {} · {w}", self.detail),
                    (false, true) => format!("{label} · {}", self.detail),
                    (true, false) => format!("{label} · {w}"),
                    (true, true) => label.to_string(),
                }
            }
            "archive" if !self.detail.is_empty() => format!("archive: {}", self.detail),
            "archive" => "archive (Internet Archive)".to_string(),
            "wikisource" if !self.detail.is_empty() => format!("wikisource: {}", self.detail),
            "wikisource" => "wikisource".to_string(),
            "model" if !self.query.is_empty() => format!("model · from query: {}", self.query),
            "promoted" if !self.detail.is_empty() => format!("promoted from note: {}", self.detail),
            "manual" => "manual entry".to_string(),
            other => other.to_string(),
        }
    }
}

/// The provenance sidecar: fact-node-id → source record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Provenance {
    #[serde(default)]
    pub facts: BTreeMap<String, SourceRecord>,
}

impl Provenance {
    fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join(".inkhaven").join("fact-sources.json")
    }

    /// Load the sidecar, or an empty map when absent. A present-but-unparsable
    /// file is backed up (as `fact-sources.json.corrupt-<ts>`) rather than
    /// silently reset — the next `record` would otherwise overwrite every fact's
    /// provenance with a single entry.
    pub(crate) fn load(layout: &ProjectLayout) -> Provenance {
        super::load_sidecar(&Provenance::path(layout), "provenance sidecar")
    }

    fn save(&self, layout: &ProjectLayout) -> Result<()> {
        let dir = layout.root.join(".inkhaven");
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        let json = serde_json::to_string_pretty(self).context("serialise provenance")?;
        crate::io_atomic::write(&Provenance::path(layout), json.as_bytes())
            .context("write fact-sources.json")?;
        Ok(())
    }

    /// Record (or overwrite) a fact's source and persist. Returns the write
    /// error so the caller can tell the user the fact committed *without* its
    /// provenance row — this sidecar is the keystone of the trust release and a
    /// silent failure must not read as "✓ Inserted".
    pub(super) fn record(layout: &ProjectLayout, node_id: &str, rec: SourceRecord) -> Result<()> {
        let mut prov = Provenance::load(layout);
        prov.facts.insert(node_id.to_string(), rec);
        prov.save(layout)
    }

    /// The source record for a node, if any.
    pub(crate) fn for_node(&self, node_id: &str) -> Option<&SourceRecord> {
        self.facts.get(node_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_layout(tag: &str) -> ProjectLayout {
        let dir = std::env::temp_dir().join(format!("resrch-prov-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        ProjectLayout::new(dir)
    }

    #[test]
    fn record_and_load_roundtrip() {
        let layout = tmp_layout("roundtrip");
        Provenance::record(
            &layout,
            "node-1",
            SourceRecord::new("model", "", "why is the sky green?", "rome", "2026-07-01T10:00:00Z".into()),
        )
        .unwrap();
        let prov = Provenance::load(&layout);
        let rec = prov.for_node("node-1").unwrap();
        assert_eq!(rec.origin, "model");
        assert_eq!(rec.query, "why is the sky green?");
        assert!(rec.summary().contains("from query"));
        assert!(prov.for_node("missing").is_none());
    }

    #[test]
    fn corrupt_sidecar_is_backed_up_not_overwritten() {
        let layout = tmp_layout("corrupt");
        let dir = layout.root.join(".inkhaven");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Provenance::path(&layout), b"{ not json").unwrap();
        assert!(Provenance::load(&layout).facts.is_empty());
        Provenance::record(&layout, "node-1", SourceRecord::new("manual", "", "", "t", "now".into())).unwrap();
        let backups: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("fact-sources.json.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "{backups:?}");
        assert_eq!(std::fs::read(dir.join(&backups[0])).unwrap(), b"{ not json");
        assert_eq!(Provenance::load(&layout).facts.len(), 1);
    }

    #[test]
    fn summaries_by_origin() {
        let m = SourceRecord::new("manual", "", "", "t", "now".into());
        assert_eq!(m.summary(), "manual entry");
        let p = SourceRecord::new("promoted", "notes/rome/idea", "", "t", "now".into());
        assert!(p.summary().contains("notes/rome/idea"));
        let d = SourceRecord::new("document", "rome-aqueducts", "", "t", "now".into());
        assert!(d.summary().contains("document: rome-aqueducts"));
    }

    /// READ-B — locus and section survive a round trip, are absent from older
    /// sidecars, and show in the summary.
    #[test]
    fn fulltext_locus_round_trips_and_summarises() {
        let r = SourceRecord::new("fulltext", "doi:10.1/x", "q", "t", "now".into()).with_locus("p. 12", "3.2");
        assert_eq!(r.summary(), "full text · doi:10.1/x · p. 12 · § 3.2");
        let json = serde_json::to_string(&r).unwrap();
        let back: SourceRecord = serde_json::from_str(&json).unwrap();
        assert_eq!((back.locus.as_str(), back.section.as_str()), ("p. 12", "3.2"));
        // An older record has neither key, and an empty locus is not written.
        let old: SourceRecord = serde_json::from_str(r#"{"origin":"model","created_at":"x"}"#).unwrap();
        assert!(old.locus.is_empty() && old.section.is_empty());
        let plain = SourceRecord::new("model", "", "", "", "now".into());
        assert!(!serde_json::to_string(&plain).unwrap().contains("locus"));
        assert_eq!(
            SourceRecord::new("fulltext", "doi:10.1/x", "", "", "n".into()).summary(),
            "full text · doi:10.1/x"
        );
        // READ-D — the author's own copy.
        assert_eq!(
            SourceRecord::new("library", "zotero:BBBB2222", "", "", "n".into()).with_locus("p. 3", "").summary(),
            "library copy · zotero:BBBB2222 · p. 3"
        );
    }
}
