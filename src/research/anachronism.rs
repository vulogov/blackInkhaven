//! 3.24 RESRCH-ANSWER-D — `/anachronism`: the Timeline meets the world.
//!
//! Deterministic, no LLM. Every scope paragraph is **dated** from the Timeline
//! (the events whose `linked_paragraphs` carry it, else the dated span of its
//! chapter), its **nouns** are gathered from the Glossary, the Characters and
//! Places rosters, the World's declared places, bare capitalised multi-word
//! phrases, and a curated technology list shipped with the binary; each noun
//! is **dated** — curated terms by their list year, the rest by Wikidata's
//! inception / invention / earliest-record claims, cached in
//! `.inkhaven/anachronism-cache.json` (misses too, 90-day TTL) — and a term
//! younger than its scene is a **hit**; a thing dissolved before the scene is a
//! softer second row. `anachronism.hjson` (`allow`, `terms`) and the
//! `anachronism-ok` paragraph tag suppress. Only a `gregorian` Timeline
//! calendar takes part: a fictional calendar has no real-world dates to meet.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::manuscript as ms;
use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};
use crate::store::Store;
use crate::timeline::calendar::{Calendar, TimelinePoint};
use crate::timeline::Precision;

/// The paragraph tag that exempts a paragraph (`#anachronism-ok`).
pub(crate) const OK_TAG: &str = "anachronism-ok";
/// Cache time-to-live for a looked-up term, hits and misses alike.
pub(crate) const CACHE_TTL_DAYS: i64 = 90;
/// Wikidata lookups per run; the rest are reported as pending.
pub(crate) const MAX_LOOKUPS: usize = 60;
/// Network failures in a row that end a lookup run (offline, throttled).
const MAX_CONSECUTIVE_ERRORS: usize = 3;
const CURATED: &str = include_str!("anachronism_terms.txt");

// ───────────────────────── terms ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TermSource {
    Curated,
    Project,
    Glossary,
    Roster,
    World,
    Phrase,
    /// 3.25 READ-E — proposed by the `--deep` pass (one provider call per chapter).
    Deep,
}

impl TermSource {
    pub(crate) fn label(self) -> &'static str {
        match self {
            TermSource::Curated => "curated",
            TermSource::Project => "anachronism.hjson",
            TermSource::Glossary => "glossary",
            TermSource::Roster => "places",
            TermSource::World => "world",
            TermSource::Phrase => "phrase",
            TermSource::Deep => "deep",
        }
    }

    /// A Places-roster or World term names a place: its Wikidata hit must be
    /// a located entity (K1).
    pub(crate) fn is_place(self) -> bool {
        matches!(self, TermSource::Roster | TermSource::World)
    }
}

/// The cache-key prefix of a place term: `Victoria` the place and `Victoria`
/// the glossary entry are different lookups under the namesake filter.
pub(crate) const PLACE_PREFIX: &str = "place:";

/// A noun worth dating: `key` is the lowercase lookup form, `year` the
/// curated earliest year when the list supplies one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Term {
    pub text: String,
    pub key: String,
    pub source: TermSource,
    pub year: Option<i64>,
}

impl Term {
    /// The anachronism-cache key: the lookup form, prefixed for a place term.
    pub(crate) fn cache_key(&self) -> String {
        if self.source.is_place() {
            format!("{PLACE_PREFIX}{}", self.key)
        } else {
            self.key.clone()
        }
    }
}

/// The curated list as `(term, year)`; a project's extra terms append.
pub(crate) fn curated_list() -> Vec<(String, i64)> {
    parse_term_list(CURATED)
}

fn parse_term_list(src: &str) -> Vec<(String, i64)> {
    src.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (term, year) = l.split_once('|')?;
            Some((term.trim().to_lowercase(), year.trim().parse::<i64>().ok()?))
        })
        .filter(|(t, _)| !t.is_empty())
        .collect()
}

/// `anachronism.hjson` in the project root: deliberate anachronisms and extra
/// curated terms. Quote the strings and put one per line — a quoteless HJSON
/// string runs to the end of its line, so `[railway]` on one line is one
/// string `railway]`.
///
/// ```hjson
/// {
///   allow: [
///     "railway"
///     "Royal Navy"
///   ]
///   terms: [
///     { term: "steam tram", year: 1873 }
///   ]
/// }
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AllowList {
    /// Terms never reported (invented things, deliberate anachronisms).
    pub allow: Vec<String>,
    /// Extra curated terms with their earliest year.
    pub terms: Vec<ExtraTerm>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ExtraTerm {
    pub term: String,
    pub year: i64,
}

impl AllowList {
    pub(crate) fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join("anachronism.hjson")
    }

    /// Absent → empty; a malformed file is an error the caller shows (a
    /// silently ignored allowlist would re-report what the author suppressed).
    pub(crate) fn load(layout: &ProjectLayout) -> std::result::Result<AllowList, String> {
        let path = Self::path(layout);
        let Ok(raw) = std::fs::read_to_string(&path) else { return Ok(AllowList::default()) };
        crate::hjson_guard::from_str::<AllowList>(&raw).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub(crate) fn allows(&self, key: &str) -> bool {
        // Keys are Unicode-lowercased; `Łódź` in the allowlist must match.
        let key = key.to_lowercase();
        self.allow.iter().any(|a| a.trim().to_lowercase() == key)
    }
}

/// The noun vocabulary of a project: curated + project terms (dated), then the
/// Glossary, rosters and World places (to be dated by Wikidata).
pub(crate) struct Vocabulary {
    /// Lowercase key → term, longest first so multi-word terms win.
    terms: Vec<Term>,
}

impl Vocabulary {
    pub(crate) fn build(store: &Store, layout: &ProjectLayout, h: &Hierarchy, extra: &AllowList) -> Vocabulary {
        let mut by_key: BTreeMap<String, Term> = BTreeMap::new();
        let mut put = |text: &str, source: TermSource, year: Option<i64>| {
            let key = text.trim().to_lowercase();
            if key.chars().count() < 3 {
                return;
            }
            // A dated source wins over an undated one; the first dated entry wins.
            match by_key.get(&key) {
                Some(t) if t.year.is_some() => {}
                Some(_) if year.is_none() => {}
                _ => {
                    by_key.insert(key.clone(), Term { text: text.trim().to_string(), key, source, year });
                }
            }
        };
        for (t, y) in curated_list() {
            put(&t, TermSource::Curated, Some(y));
        }
        for e in &extra.terms {
            put(&e.term, TermSource::Project, Some(e.year));
        }
        for e in crate::glossary::glossary_entries_from_store(store, h, None) {
            put(&e.term, TermSource::Glossary, None);
            for s in &e.synonyms {
                put(s, TermSource::Glossary, None);
            }
        }
        // The Places roster only: a character's name can only be dated by a
        // namesake (a town, a ship, a company called `Victoria`), never by the
        // character, so cast names are not looked up at all.
        for (_, name) in crate::continuity_intel::introduce::roster(h, crate::store::SYSTEM_TAG_PLACES) {
            put(&name, TermSource::Roster, None);
        }
        if let Ok(raw) = std::fs::read_to_string(layout.root.join("world.hjson")) {
            if let Ok(def) = crate::world::types::WorldDefinition::from_hjson(&raw) {
                for p in crate::world::fact_check::declared_places(&def) {
                    put(&p.name, TermSource::World, None);
                }
            }
        }
        let mut terms: Vec<Term> = by_key.into_values().collect();
        terms.sort_by(|a, b| b.key.len().cmp(&a.key.len()).then(a.key.cmp(&b.key)));
        Vocabulary { terms }
    }

    #[cfg(test)]
    pub(crate) fn with_terms(terms: Vec<Term>) -> Vocabulary {
        let mut terms = terms;
        terms.sort_by(|a, b| b.key.len().cmp(&a.key.len()).then(a.key.cmp(&b.key)));
        Vocabulary { terms }
    }

    /// The terms that occur in `text` (whole words, case-insensitive, an `s` /
    /// `es` plural tolerated), plus bare capitalised multi-word phrases.
    pub(crate) fn terms_in(&self, text: &str) -> Vec<Term> {
        let lower = text.to_lowercase();
        let mut out: Vec<Term> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for t in &self.terms {
            if contains_word(&lower, &t.key) && seen.insert(t.key.clone()) {
                out.push(t.clone());
            }
        }
        for phrase in capitalised_phrases(text) {
            let key = phrase.to_lowercase();
            if seen.insert(key.clone()) {
                out.push(Term { text: phrase, key, source: TermSource::Phrase, year: None });
            }
        }
        out
    }
}

/// Whole-word containment of `needle` (already lowercase) in `hay` (lowercase);
/// a trailing `s` / `es` on the occurrence is accepted.
pub(crate) fn contains_word(hay: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(pos) = hay[from..].find(needle) {
        let start = from + pos;
        let end = start + needle.len();
        let before_ok = start == 0 || !hay[..start].chars().next_back().is_some_and(char::is_alphanumeric);
        let rest = &hay[end..];
        let rest_ok = rest.is_empty()
            || !rest.chars().next().is_some_and(char::is_alphanumeric)
            || rest.strip_prefix("es").or_else(|| rest.strip_prefix('s')).is_some_and(|r| {
                r.is_empty() || !r.chars().next().is_some_and(char::is_alphanumeric)
            });
        if before_ok && rest_ok {
            return true;
        }
        from = start + needle.len().max(1);
        if from >= hay.len() {
            break;
        }
    }
    false
}

const LEADING_STOPWORDS: &[&str] = &[
    "the", "a", "an", "in", "on", "at", "by", "when", "then", "and", "but", "she", "he", "they", "it",
    "that", "this", "with", "from", "after", "before", "as", "so", "of", "we", "you", "i", "my", "his",
    "her", "their", "our", "its", "no", "not", "yes", "if", "for", "to", "or", "nor", "yet",
];

/// Runs of two or more capitalised words (`Royal Navy`, `Great Western
/// Railway`); a sentence-initial function word is dropped first, so `The
/// Royal Navy sailed` yields `Royal Navy`. Words with no letter, and all-caps
/// runs of one letter, do not start a phrase.
pub(crate) fn capitalised_phrases(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("= ") || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let mut run: Vec<String> = Vec::new();
        let mut sentence_start = true;
        for tok in tokens {
            let word = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '\'');
            let ends_sentence = tok.trim_end_matches(['"', '\u{201d}', ')', '\'']).ends_with(['.', '!', '?', ':', ';']);
            let cap = word.chars().next().is_some_and(|c| c.is_uppercase()) && word.chars().count() > 1;
            if cap {
                let stop = sentence_start && run.is_empty() && LEADING_STOPWORDS.contains(&word.to_lowercase().as_str());
                if !stop {
                    run.push(word.to_string());
                }
            }
            let closes = !cap || ends_sentence || tok.ends_with(',');
            if closes {
                if run.len() >= 2 {
                    out.push(run.join(" "));
                }
                run.clear();
            }
            sentence_start = ends_sentence;
        }
        if run.len() >= 2 {
            out.push(run.join(" "));
        }
    }
    out
}

// ───────────────────────── dates ─────────────────────────

/// What Wikidata says about when a thing existed, in years. `fuzz` widens the
/// comparison for coarse claims (a decade → 10, a century → 100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Dated {
    pub qid: String,
    pub label: String,
    /// The earliest of inception (P571), invention/discovery (P575), earliest
    /// written record (P1249) and start time (P580).
    pub earliest: Option<i64>,
    /// Which claim supplied `earliest` (`inception`, `invented`, `first recorded`, `start`).
    #[serde(default)]
    pub earliest_kind: String,
    /// Dissolved (P576) or end time (P582).
    pub dissolved: Option<i64>,
    #[serde(default)]
    pub fuzz: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CacheEntry {
    pub fetched_at: String,
    /// `None` is a cached miss: Wikidata has no matching entity.
    pub dated: Option<Dated>,
    /// The lookup rules the entry was made under; a hit from before the
    /// namesake filter ([`FILTER_VERSION`]) is looked up again.
    #[serde(default)]
    pub filter: u32,
}

/// 3.25 READ-E (K1) — the namesake filter's version. A cached **hit** made
/// before it may be a namesake (a person, a novel) and is stale; a cached miss
/// stays a miss, since the filter only ever removes hits.
pub(crate) const FILTER_VERSION: u32 = 1;

/// `.inkhaven/anachronism-cache.json` — label → dates, misses included.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Cache {
    #[serde(default)]
    pub entries: BTreeMap<String, CacheEntry>,
}

impl Cache {
    fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join(".inkhaven").join("anachronism-cache.json")
    }

    pub(crate) fn load(layout: &ProjectLayout) -> Cache {
        super::load_sidecar(&Cache::path(layout), "anachronism cache")
    }

    pub(crate) fn save(&self, layout: &ProjectLayout) -> Result<()> {
        let dir = layout.root.join(".inkhaven");
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self)?;
        crate::io_atomic::write(&Cache::path(layout), json.as_bytes())?;
        Ok(())
    }

    /// A live entry (younger than the TTL at `now`).
    pub(crate) fn get(&self, key: &str, now: chrono::DateTime<chrono::Utc>) -> Option<&CacheEntry> {
        let e = self.entries.get(key)?;
        if e.dated.is_some() && e.filter < FILTER_VERSION {
            return None;
        }
        let at = chrono::DateTime::parse_from_rfc3339(&e.fetched_at).ok()?.with_timezone(&chrono::Utc);
        (now - at < chrono::Duration::days(CACHE_TTL_DAYS)).then_some(e)
    }

    pub(crate) fn put(&mut self, key: &str, dated: Option<Dated>, now: chrono::DateTime<chrono::Utc>) {
        self.entries.insert(key.to_string(), CacheEntry { fetched_at: now.to_rfc3339(), dated, filter: FILTER_VERSION });
    }
}

// ───────────────────────── the plan ─────────────────────────

/// A paragraph's date range in years, with the precision fuzz of its events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: i64,
    pub end: i64,
    pub fuzz: i64,
    /// `true` when inherited from the chapter rather than linked directly.
    pub inherited: bool,
}

impl Span {
    pub(crate) fn merge(&mut self, other: Span) {
        self.start = self.start.min(other.start);
        self.end = self.end.max(other.end);
        self.fuzz = self.fuzz.max(other.fuzz);
    }

    pub(crate) fn describe(&self) -> String {
        let fuzz = if self.fuzz > 0 { format!(" (±{} year{})", self.fuzz, if self.fuzz == 1 { "" } else { "s" }) } else { String::new() };
        let by = if self.inherited { ", from the chapter" } else { "" };
        if self.start == self.end {
            format!("scene dated {}{fuzz}{by}", self.start)
        } else {
            format!("scene dated {}–{}{fuzz}{by}", self.start, self.end)
        }
    }
}

/// Years of slack a Timeline precision allows.
pub(crate) fn precision_fuzz_years(p: Precision) -> i64 {
    match p {
        Precision::Year => 1,
        _ => 0,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub paragraph: Uuid,
    pub path: String,
    pub span: Span,
    pub terms: Vec<Term>,
    /// 3.25 READ-E — the chapter (else the parent) the paragraph is read with
    /// under `--deep`, its slug path, and the paragraph's text.
    pub chapter: Option<Uuid>,
    pub chapter_path: String,
    pub text: String,
    /// The paragraph's place in the manuscript walk.
    pub seq: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Plan {
    pub scope: String,
    pub candidates: Vec<Candidate>,
    /// Chapters (slug paths) with no dated event, reported once and skipped.
    pub undated: Vec<String>,
    /// Paragraphs skipped for `#anachronism-ok`.
    pub exempt: usize,
    /// Term occurrences the allowlist suppressed.
    pub allowed: usize,
    /// Paragraphs that were dated but mention no candidate term.
    pub quiet: usize,
    /// 3.25 READ-E — those quiet paragraphs, kept for `--deep` (a proposed
    /// term can give one a candidate).
    pub quiet_paras: Vec<Candidate>,
    /// The allowlist the plan was built under (`--deep` terms honour it too).
    pub allow: AllowList,
    /// `(paragraph, key)` pairs the noun pass already counted as allowed, so
    /// a `--deep` term that names the same word is not counted twice.
    pub allowed_seen: BTreeSet<(Uuid, String)>,
    /// 3.25 READ-E — what the `--deep` pass did, when it ran.
    pub deep: Option<super::anachronism_deep::Summary>,
    /// 3.27 RS-M — every paragraph under the scope (dated or not): a kept
    /// finding outside it survives a narrower run.
    pub in_scope: BTreeSet<Uuid>,
}

impl Plan {
    /// Lookup keys that need Wikidata: undated terms not live in the cache.
    pub(crate) fn pending(&self, cache: &Cache, now: chrono::DateTime<chrono::Utc>) -> Vec<String> {
        let mut keys: BTreeSet<String> = BTreeSet::new();
        for c in &self.candidates {
            for t in &c.terms {
                if t.year.is_none() && cache.get(&t.cache_key(), now).is_none() {
                    keys.insert(t.cache_key());
                }
            }
        }
        keys.into_iter().collect()
    }

    /// The keys of the undated terms in the plan (the ones Wikidata answers for).
    pub(crate) fn term_keys(&self) -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        for c in &self.candidates {
            for t in &c.terms {
                if t.year.is_none() {
                    keys.insert(t.cache_key());
                }
            }
        }
        keys
    }

    pub(crate) fn term_count(&self) -> usize {
        let mut keys: BTreeSet<&str> = BTreeSet::new();
        for c in &self.candidates {
            for t in &c.terms {
                keys.insert(&t.key);
            }
        }
        keys.len()
    }
}

/// Whether the project's Timeline calendar is a real-world one.
pub(crate) fn real_world_calendar(cfg: &Config) -> bool {
    cfg.timeline.calendar.preset.trim().eq_ignore_ascii_case("gregorian")
}

fn chapter_of(h: &Hierarchy, node: &Node) -> Option<Uuid> {
    h.ancestors(node).iter().find(|a| a.kind == NodeKind::Chapter).map(|c| c.id)
}

/// 3.26 LP-E — one scope paragraph and its scene dating.
#[derive(Debug, Clone)]
pub(crate) struct DatedPara {
    pub id: Uuid,
    pub path: String,
    pub span: Span,
}

/// 3.26 LP-E — the Timeline dating of a scope, on **any** calendar (years in
/// the project's own calendar): every paragraph with its span (linked events,
/// else its chapter's), the undated chapters, and the `#anachronism-ok` count.
#[derive(Debug, Clone, Default)]
pub(crate) struct DatedScope {
    pub paragraphs: Vec<DatedPara>,
    pub undated: Vec<String>,
    pub exempt: usize,
}

/// Date the scope's paragraphs from the Timeline.
pub(crate) fn date_scope(h: &Hierarchy, cfg: &Config, scope: &str) -> std::result::Result<DatedScope, String> {
    let roots = ms::resolve_scan_roots(h, scope)?;
    let calendar = Calendar::from_config(cfg.timeline.calendar.clone());

    // Spans from every event in every user book's Timeline chapter.
    let mut by_para: BTreeMap<Uuid, Span> = BTreeMap::new();
    let mut by_chapter: BTreeMap<Uuid, Span> = BTreeMap::new();
    for ev in h.iter() {
        let Some(data) = &ev.event else { continue };
        if ev.kind != NodeKind::Paragraph {
            continue;
        }
        let start = calendar.year_of(TimelinePoint::from_ticks(data.start_ticks));
        let end = data.end_ticks.map(|t| calendar.year_of(TimelinePoint::from_ticks(t))).unwrap_or(start).max(start);
        let span = Span { start, end, fuzz: precision_fuzz_years(data.precision), inherited: false };
        for pid in &ev.linked_paragraphs {
            by_para.entry(*pid).and_modify(|s| s.merge(span)).or_insert(span);
            if let Some(ch) = h.get(*pid).and_then(|p| chapter_of(h, p)) {
                let mut inherited = span;
                inherited.inherited = true;
                by_chapter.entry(ch).and_modify(|s| s.merge(inherited)).or_insert(inherited);
            }
        }
    }

    let mut out = DatedScope::default();
    let mut undated: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<Uuid> = BTreeSet::new();
    for root in roots {
        for id in h.collect_subtree(root) {
            let Some(node) = h.get(id) else { continue };
            if node.kind != NodeKind::Paragraph || node.event.is_some() || ms::under_timeline(h, node) || !seen.insert(id) {
                continue;
            }
            if node.tags.iter().any(|t| t.trim_start_matches('#').eq_ignore_ascii_case(OK_TAG)) {
                out.exempt += 1;
                continue;
            }
            let span = match by_para.get(&id).copied() {
                Some(s) => s,
                None => match chapter_of(h, node).and_then(|c| by_chapter.get(&c).copied()) {
                    Some(s) => s,
                    None => {
                        let label = chapter_of(h, node)
                            .and_then(|c| h.get(c))
                            .map(|c| h.slug_path(c))
                            .unwrap_or_else(|| h.slug_path(node));
                        undated.insert(label);
                        continue;
                    }
                },
            };
            out.paragraphs.push(DatedPara { id, path: h.slug_path(node), span });
        }
    }
    out.undated = undated.into_iter().collect();
    Ok(out)
}

/// Date the scope's paragraphs and gather their nouns.
pub(crate) fn plan(
    store: &Store,
    layout: &ProjectLayout,
    h: &Hierarchy,
    cfg: &Config,
    scope: &str,
) -> std::result::Result<Plan, String> {
    if !real_world_calendar(cfg) {
        return Err(format!(
            "the Timeline calendar is `{}`, {NOT_GREGORIAN} — a fictional calendar has no real-world dates to meet (timeline.calendar.preset)",
            cfg.timeline.calendar.preset.trim()
        ));
    }
    let dated = date_scope(h, cfg, scope)?;
    let in_scope: BTreeSet<Uuid> =
        ms::resolve_scan_roots(h, scope)?.into_iter().flat_map(|r| h.collect_subtree(r)).collect();
    let allow = AllowList::load(layout)?;
    let vocab = Vocabulary::build(store, layout, h, &allow);

    let mut out = Plan { scope: scope.to_string(), allow: allow.clone(), exempt: dated.exempt, in_scope, ..Plan::default() };
    for dp in dated.paragraphs {
        let (id, span) = (dp.id, dp.span);
        let Some(node) = h.get(id) else { continue };
        let text = ms::paragraph_text(store, layout, node).unwrap_or_default();
        let mut terms = vocab.terms_in(&text);
        let before = terms.len();
        for t in terms.iter().filter(|t| allow.allows(&t.key)) {
            out.allowed_seen.insert((id, t.key.clone()));
        }
        terms.retain(|t| !allow.allows(&t.key));
        out.allowed += before - terms.len();
        let chapter = chapter_of(h, node).or(node.parent_id);
        let chapter_path = chapter.and_then(|c| h.get(c)).map(|c| h.slug_path(c)).unwrap_or_default();
        let seq = out.candidates.len() + out.quiet_paras.len();
        let c = Candidate { paragraph: id, path: dp.path, span, terms, chapter, chapter_path, text, seq };
        if c.terms.is_empty() {
            out.quiet += 1;
            out.quiet_paras.push(c);
            continue;
        }
        out.candidates.push(c);
    }
    out.undated = dated.undated;
    Ok(out)
}

// ───────────────────────── comparison ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindingKind {
    /// The term is younger than the scene.
    Hit,
    /// The thing was gone before the scene.
    Dissolved,
}

#[derive(Debug, Clone)]
pub(crate) struct Finding {
    pub kind: FindingKind,
    /// 3.27 RS-M — the paragraph that names the term.
    pub paragraph: Uuid,
    pub path: String,
    pub term: String,
    pub source: TermSource,
    pub year: i64,
    pub year_kind: String,
    pub qid: Option<String>,
    pub span: Span,
}

/// The date test: a hit when the term's earliest year, minus its own fuzz, is
/// later than the scene's end plus the scene's fuzz; dissolved when its end
/// year plus fuzz is earlier than the scene's start minus fuzz.
pub(crate) fn judge(span: Span, earliest: Option<i64>, dissolved: Option<i64>, term_fuzz: i64) -> Option<FindingKind> {
    if let Some(e) = earliest {
        if e - term_fuzz > span.end + span.fuzz {
            return Some(FindingKind::Hit);
        }
    }
    if let Some(d) = dissolved {
        if d + term_fuzz < span.start - span.fuzz {
            return Some(FindingKind::Dissolved);
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Outcome {
    pub findings: Vec<Finding>,
    /// Terms still waiting for a lookup (cap reached or Wikidata disabled).
    pub pending: Vec<String>,
    /// Terms Wikidata could not date (misses or entities without dates).
    pub undated_terms: usize,
    pub from_cache: usize,
    pub looked_up: usize,
}

/// Compare every candidate term against its scene, reading dates from the
/// curated year or the cache.
pub(crate) fn compare(plan: &Plan, cache: &Cache, now: chrono::DateTime<chrono::Utc>, looked_up: usize) -> Outcome {
    let mut out = Outcome { looked_up, ..Outcome::default() };
    let mut pending: BTreeSet<String> = BTreeSet::new();
    let mut undated: BTreeSet<String> = BTreeSet::new();
    let mut cached: BTreeSet<String> = BTreeSet::new();
    for c in &plan.candidates {
        for t in &c.terms {
            let (earliest, dissolved, fuzz, kind, qid) = match t.year {
                Some(y) => (Some(y), None, 0, "first in".to_string(), None),
                None => match cache.get(&t.cache_key(), now) {
                    None => {
                        pending.insert(t.key.clone());
                        continue;
                    }
                    Some(CacheEntry { dated: None, .. }) => {
                        undated.insert(t.key.clone());
                        continue;
                    }
                    Some(CacheEntry { dated: Some(d), .. }) => {
                        cached.insert(t.key.clone());
                        if d.earliest.is_none() && d.dissolved.is_none() {
                            undated.insert(t.key.clone());
                            continue;
                        }
                        (d.earliest, d.dissolved, d.fuzz, d.earliest_kind.clone(), Some(d.qid.clone()))
                    }
                },
            };
            if let Some(k) = judge(c.span, earliest, dissolved, fuzz) {
                let (year, year_kind) = match k {
                    FindingKind::Hit => (earliest.unwrap_or_default(), kind),
                    FindingKind::Dissolved => (dissolved.unwrap_or_default(), "dissolved".to_string()),
                };
                out.findings.push(Finding {
                    kind: k,
                    paragraph: c.paragraph,
                    path: c.path.clone(),
                    term: t.text.clone(),
                    source: t.source,
                    year,
                    year_kind,
                    qid,
                    span: c.span,
                });
            }
        }
    }
    out.pending = pending.into_iter().collect();
    out.undated_terms = undated.len();
    // Dated entries that were already in the cache before this run looked
    // anything up (a miss is a cache entry too, so count hits and misses).
    out.from_cache = plan.term_keys().iter().filter(|k| cache.get(k, now).is_some()).count().saturating_sub(looked_up);
    out.findings.sort_by(|a, b| (a.kind != FindingKind::Hit).cmp(&(b.kind != FindingKind::Hit)).then(a.path.cmp(&b.path)).then(a.term.cmp(&b.term)));
    out
}

/// Look the pending keys up on Wikidata (at most [`MAX_LOOKUPS`]), writing
/// hits and misses into the cache. Returns how many were looked up; a network
/// error on one term is a cached miss for the run only (not persisted).
pub(crate) async fn resolve(
    wd: crate::config::WikidataConfig,
    language: String,
    pending: Vec<String>,
    cache: &mut Cache,
) -> (usize, Vec<String>) {
    let mut errors = Vec::new();
    let mut n = 0;
    let mut consecutive = 0usize;
    let total = pending.len().min(MAX_LOOKUPS);
    for (i, key) in pending.into_iter().take(MAX_LOOKUPS).enumerate() {
        let (query, place) = match key.strip_prefix(PLACE_PREFIX) {
            Some(q) => (q.to_string(), true),
            None => (key.clone(), false),
        };
        match super::wikidata::fetch_dates(wd.clone(), query, language.clone(), place).await {
            Ok(dated) => {
                cache.put(&key, dated, chrono::Utc::now());
                n += 1;
                consecutive = 0;
            }
            Err(e) => {
                errors.push(format!("{}: {e}", key.trim_start_matches(PLACE_PREFIX)));
                consecutive += 1;
                // Offline or throttled: three failures in a row end the run
                // rather than waiting out a timeout per remaining term.
                if consecutive >= MAX_CONSECUTIVE_ERRORS {
                    let left = total - i - 1;
                    if left > 0 {
                        errors.push(format!("stopped after {consecutive} consecutive failures — {left} term(s) not looked up; run again when Wikidata is reachable"));
                    }
                    break;
                }
            }
        }
    }
    (n, errors)
}

/// Wikidata's language code for the project language.
pub(crate) fn language_code(cfg: &Config) -> String {
    let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
    match lang.as_code() {
        "other" => "en".to_string(),
        c => c.to_string(),
    }
}

// ───────────────────────── kept: the inbox and the gutter ─────────────────────────

/// 3.27 RS-M — one finding as the last run left it, read back by the
/// Editorial Pass (`.inkhaven/anachronism-findings.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub paragraph: Uuid,
    pub path: String,
    pub term: String,
    pub dissolved: bool,
    pub year: i64,
    pub year_kind: String,
    #[serde(default)]
    pub qid: Option<String>,
    pub scene: String,
}

impl Kept {
    fn from_finding(f: &Finding) -> Kept {
        Kept {
            paragraph: f.paragraph,
            path: f.path.clone(),
            term: f.term.clone(),
            dissolved: f.kind == FindingKind::Dissolved,
            year: f.year,
            year_kind: f.year_kind.clone(),
            qid: f.qid.clone(),
            scene: f.span.describe(),
        }
    }

    /// The finding's key: the paragraph and the term (lower-cased).
    pub(crate) fn key(&self) -> String {
        format!("research_anachronism:{}:{}", self.paragraph, self.term.to_lowercase())
    }

    pub(crate) fn message(&self) -> String {
        if self.dissolved {
            format!("anachronism: “{}” was gone by {} — {}", self.term, self.year, self.scene)
        } else {
            format!("anachronism: “{}” — {} {}, {}", self.term, self.year_kind, self.year, self.scene)
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct KeptFile {
    #[serde(default)]
    findings: Vec<Kept>,
}

fn kept_path(layout: &ProjectLayout) -> std::path::PathBuf {
    layout.root.join(".inkhaven").join("anachronism-findings.json")
}

/// The findings the last runs left (empty when none ran).
pub(crate) fn load_kept(layout: &ProjectLayout) -> Vec<Kept> {
    std::fs::read_to_string(kept_path(layout))
        .ok()
        .and_then(|s| serde_json::from_str::<KeptFile>(&s).ok())
        .map(|f| f.findings)
        .unwrap_or_default()
}

/// Merge a run into the kept list: findings under the run's scope are
/// replaced, the rest kept. Pure.
pub(crate) fn merge_kept(old: Vec<Kept>, in_scope: &BTreeSet<Uuid>, all: bool, fresh: &[Finding]) -> Vec<Kept> {
    let mut out: Vec<Kept> = old.into_iter().filter(|k| !(all || in_scope.contains(&k.paragraph))).collect();
    out.extend(fresh.iter().map(Kept::from_finding));
    out
}

/// 3.27 RS-M — keep a run's findings for the Editorial Pass and post them as
/// `research_anachronism` rows anchored to their paragraphs, so they reach
/// the gutter. Rows keep their state by finding key. Returns the rows posted
/// or kept; an Output store that cannot be opened is skipped quietly.
pub(crate) fn remember(layout: &ProjectLayout, store: &Store, plan: &Plan, o: &Outcome) -> Result<usize> {
    use crate::pane::output::{kinds, reconcile, Severity};
    let all = plan.scope.trim().is_empty() || plan.scope.trim().eq_ignore_ascii_case("all");
    let mut kept = merge_kept(load_kept(layout), &plan.in_scope, all, &o.findings);
    // A paragraph deleted since an earlier, narrower run takes its findings.
    kept.retain(|k| store.get_content(k.paragraph).ok().flatten().is_some());
    let dir = layout.root.join(".inkhaven");
    std::fs::create_dir_all(&dir)?;
    let json = serde_json::to_string_pretty(&KeptFile { findings: kept })?;
    crate::io_atomic::write(&kept_path(layout), json.as_bytes())?;
    let rows: Vec<reconcile::Row> = o
        .findings
        .iter()
        .map(|f| {
            let k = Kept::from_finding(f);
            let fp = store
                .get_content(f.paragraph)
                .ok()
                .flatten()
                .map(|b| crate::editorial::text_fp(&String::from_utf8_lossy(&b)));
            reconcile::Row {
                key: k.key(),
                anchor: Some(f.paragraph),
                anchor_fp: fp,
                severity: Severity::Warning,
                metadata: serde_json::json!({
                    "text": format!("{} · {}", k.message(), f.path),
                    "term": f.term,
                    "path": f.path,
                    "qid": f.qid,
                    "category": "anachronism",
                }),
            }
        })
        .collect();
    let Some(out) = reconcile::store_for(&layout.root) else { return Ok(rows.len()) };
    let in_scope = plan.in_scope.clone();
    Ok(reconcile::reconcile_in(&out, kinds::RESEARCH_ANACHRONISM, rows, move |m| {
        all || m.source_paragraph_id.is_some_and(|p| in_scope.contains(&p))
    }))
}

// ───────────────────────── report ─────────────────────────

pub(crate) fn render_plan(plan: &Plan, pending: usize) -> String {
    let mut s = format!(
        "[/anachronism {} — dating {} paragraph(s), {} term(s)]\n",
        plan.scope,
        plan.candidates.len(),
        plan.term_count()
    );
    if pending > 0 {
        s.push_str(&format!("Looking {pending} term(s) up on Wikidata (cached 90 days, misses too)…\n"));
    }
    s
}

pub(crate) fn render_report(plan: &Plan, o: &Outcome, errors: &[String], wikidata_enabled: bool) -> String {
    let hits = o.findings.iter().filter(|f| f.kind == FindingKind::Hit).count();
    let gone = o.findings.len() - hits;
    let mut s = format!(
        "[/anachronism {} — {} hit(s), {} dissolved · {} term(s) in {} dated paragraph(s)]\n",
        plan.scope,
        hits,
        gone,
        plan.term_count(),
        plan.candidates.len()
    );
    if plan.candidates.is_empty() && plan.undated.is_empty() {
        s.push_str("\nNo dated paragraph mentions a candidate term under this scope.\n");
    }
    if hits > 0 {
        s.push_str("\nHits — the term is younger than the scene:\n");
        for f in o.findings.iter().filter(|f| f.kind == FindingKind::Hit) {
            s.push_str(&format!(
                "  {}  \"{}\" — {} {} ({}{}), {}\n",
                f.path,
                f.term,
                f.year_kind,
                f.year,
                f.source.label(),
                f.qid.as_deref().map(|q| format!(" {q}")).unwrap_or_default(),
                f.span.describe()
            ));
        }
    }
    if gone > 0 {
        s.push_str("\nDissolved before the scene:\n");
        for f in o.findings.iter().filter(|f| f.kind == FindingKind::Dissolved) {
            s.push_str(&format!(
                "  {}  \"{}\" — dissolved {} ({}{}), {}\n",
                f.path,
                f.term,
                f.year,
                f.source.label(),
                f.qid.as_deref().map(|q| format!(" {q}")).unwrap_or_default(),
                f.span.describe()
            ));
        }
    }
    if !plan.undated.is_empty() {
        s.push_str(&format!("\nUndated (skipped): {} — no Timeline event links a paragraph there\n", plan.undated.join(", ")));
    }
    if let Some(d) = &plan.deep {
        s.push('\n');
        s.push_str(&super::anachronism_deep::render_summary(d));
    }
    let mut tail: Vec<String> = Vec::new();
    if o.looked_up > 0 {
        tail.push(format!("{} term(s) looked up on Wikidata", o.looked_up));
    }
    if o.from_cache > 0 {
        tail.push(format!("{} from the cache", o.from_cache));
    }
    if o.undated_terms > 0 {
        tail.push(format!("{} term(s) Wikidata cannot date", o.undated_terms));
    }
    if !o.pending.is_empty() {
        tail.push(if wikidata_enabled {
            format!("{} term(s) not looked up yet (cap {MAX_LOOKUPS} per run — run again)", o.pending.len())
        } else {
            format!("{} term(s) not looked up (research.wikidata.enabled is off; curated terms only)", o.pending.len())
        });
    }
    if plan.allowed > 0 {
        tail.push(format!("{} mention(s) allowed by anachronism.hjson", plan.allowed));
    }
    if plan.exempt > 0 {
        tail.push(format!("{} paragraph(s) tagged #{OK_TAG}", plan.exempt));
    }
    if !tail.is_empty() {
        s.push_str(&format!("\n{}\n", tail.join(" · ")));
    }
    for e in errors {
        s.push_str(&format!("wikidata: {e}\n"));
    }
    if hits > 0 || gone > 0 {
        s.push_str("\nDeliberate? add the term to `allow` in anachronism.hjson, or tag the paragraph #anachronism-ok.\n");
    }
    s
}

pub(crate) fn json_report(plan: &Plan, o: &Outcome, errors: &[String]) -> serde_json::Value {
    serde_json::json!({
        "scope": plan.scope,
        "paragraphs": plan.candidates.len(),
        "terms": plan.term_count(),
        "hits": o.findings.iter().filter(|f| f.kind == FindingKind::Hit).map(finding_json).collect::<Vec<_>>(),
        "dissolved": o.findings.iter().filter(|f| f.kind == FindingKind::Dissolved).map(finding_json).collect::<Vec<_>>(),
        "undated_chapters": plan.undated,
        "pending": o.pending,
        "looked_up": o.looked_up,
        "allowed": plan.allowed,
        "exempt": plan.exempt,
        "deep": plan.deep,
        "errors": errors,
    })
}

fn finding_json(f: &Finding) -> serde_json::Value {
    serde_json::json!({
        "paragraph": f.path,
        "paragraph_id": f.paragraph.to_string(),
        "term": f.term,
        "source": f.source.label(),
        "year": f.year,
        "year_kind": f.year_kind,
        "qid": f.qid,
        "scene_start": f.span.start,
        "scene_end": f.span.end,
        "scene_fuzz": f.span.fuzz,
        "inherited": f.span.inherited,
    })
}

/// The fragment every "the calendar is not gregorian" plan error carries.
pub(crate) const NOT_GREGORIAN: &str = "not `gregorian`";

/// Does a `plan` error mean the check does not apply here (fictional
/// calendar), as opposed to a broken allowlist or an unknown scope?
pub(crate) fn is_not_applicable(err: &str) -> bool {
    err.contains(NOT_GREGORIAN)
}

/// The whole run, synchronous: plan, look up what the cache lacks, compare.
/// Used headless; the TUI splits it around a spawned lookup.
///
/// 3.25 READ-E — `deep` runs the provider pass first (one call per chapter not
/// in the deep cache, at most `max`); `dry_run` prints the plan — the paragraphs,
/// the terms, the lookups and the calls — and stops before any network.
/// Exit 1 on a hit, 2 when the deep pass stopped on a provider failure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn anachronism_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    scope: &str,
    deep: bool,
    max: Option<usize>,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    use super::anachronism_deep as deep_pass;
    let h = Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?;
    let mut plan = match plan(store, layout, &h, cfg, scope) {
        Ok(p) => p,
        // A fictional calendar is a clean skip (exit 0 — a hook on a fantasy
        // project must stay green); a bad allowlist or an unknown scope is an
        // error (exit 1), not a silently green gate.
        Err(e) if is_not_applicable(&e) => {
            if json {
                println!("{}", serde_json::json!({ "scope": scope, "skipped": e }));
            } else {
                println!("anachronism: {e}");
            }
            return Ok(());
        }
        Err(e) => return Err(anyhow!("anachronism: {e}")),
    };
    let mut cache = Cache::load(layout);
    let now = chrono::Utc::now();
    let enabled = super::wikidata::available(&cfg.research.wikidata);
    let mut run = deep.then(|| deep_pass::Run::new(layout, &plan, max.unwrap_or(deep_pass::DEFAULT_MAX)));
    if dry_run {
        let pending = plan.pending(&cache, now).len();
        if json {
            let calls = run.as_ref().map(|r| r.calls()).unwrap_or(0);
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "scope": plan.scope,
                    "paragraphs": plan.candidates.len(),
                    "quiet": plan.quiet,
                    "terms": plan.term_count(),
                    "lookups": if enabled { pending.min(MAX_LOOKUPS) } else { 0 },
                    "deep_calls": calls,
                    "deep_cached": run.as_ref().map(|r| r.summary.cached).unwrap_or(0),
                    "deep_deferred": run.as_ref().map(|r| r.summary.deferred).unwrap_or(0),
                }))?
            );
        } else {
            print!("{}", render_plan(&plan, if enabled { pending.min(MAX_LOOKUPS) } else { 0 }));
            if let Some(r) = &run {
                print!("{}", r.render_plan());
                println!("(the deep terms are looked up after the calls; not counted above)");
            }
            println!("dry run — no provider call, no lookup, nothing changed");
        }
        return Ok(());
    }
    if let Some(mut r) = run.take() {
        eprint!("{}", r.render_plan());
        // No provider is a stop like a failed call: the deterministic report
        // still runs and the exit code is 2, not an error with no report.
        let provider = if r.calls() > 0 {
            crate::ai::AiClient::from_config(&cfg.llm)
                .map_err(|e| format!("no LLM provider: {e}"))
                .and_then(|ai| {
                    let (model, _env) = ai.resolve_provider(&cfg.llm, None).map_err(|e| format!("provider: {e}"))?;
                    let model = model.to_string();
                    Ok((ai, model))
                })
                .map(Some)
        } else {
            Ok(None)
        };
        if let Err(why) = &provider {
            r.stop(why.clone());
        }
        if let Ok(Some((ai, model))) = provider {
            let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
            let language = super::extract::language_name(&lang);
            while let Some(i) = r.next() {
                let job = &r.jobs[i];
                eprintln!("reading {}…", job.path);
                let (system, user) = deep_pass::prompts(job, language);
                match crate::ai::stream::collect_blocking(ai.client.clone(), model.to_string(), Some(system), user) {
                    Ok(reply) => {
                        r.record(layout, i, &reply);
                    }
                    Err(e) => {
                        let path = r.jobs[i].path.clone();
                        r.stop(format!("provider failed on {path}: {e}"));
                    }
                }
            }
        }
        r.finish(&mut plan);
    }
    let pending = plan.pending(&cache, now);
    let (looked_up, errors) = if enabled && !pending.is_empty() {
        let wd = cfg.research.wikidata.clone();
        let lang = language_code(cfg);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut c = cache.clone();
        tokio::spawn(async move {
            let r = resolve(wd, lang, pending, &mut c).await;
            let _ = tx.send((c, r));
        });
        let (c, (n, errors)) = rx.blocking_recv().map_err(|_| anyhow!("the Wikidata lookup ended without a result"))?;
        cache = c;
        if n > 0 {
            cache.save(layout)?;
        }
        (n, errors)
    } else {
        (0, Vec::new())
    };
    let outcome = compare(&plan, &cache, now, looked_up);
    // 3.27 RS-M — the findings reach the Editorial Pass and the gutter.
    if let Err(e) = remember(layout, store, &plan, &outcome) {
        eprintln!("anachronism: findings not kept: {e}");
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&json_report(&plan, &outcome, &errors))?);
    } else {
        print!("{}", render_report(&plan, &outcome, &errors, enabled));
    }
    if plan.deep.as_ref().is_some_and(|d| d.stopped.is_some()) {
        std::process::exit(2);
    }
    if outcome.findings.iter().any(|f| f.kind == FindingKind::Hit) {
        std::process::exit(1);
    }
    Ok(())
}

/// `inkhaven anachronism-list` — print the curated list (and a project's extra
/// terms when run inside one).
pub(crate) fn print_list(project: Option<&std::path::Path>) {
    println!("# term\tearliest year\tsource");
    for (t, y) in curated_list() {
        println!("{t}\t{y}\tcurated");
    }
    if let Some(root) = project {
        let layout = ProjectLayout::new(root);
        match AllowList::load(&layout) {
            Ok(a) => {
                for e in a.terms {
                    println!("{}\t{}\tanachronism.hjson", e.term.to_lowercase(), e.year);
                }
                for a in a.allow {
                    println!("{}\t—\tallowed", a.to_lowercase());
                }
            }
            Err(e) => eprintln!("anachronism-list: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(text: &str, year: Option<i64>, source: TermSource) -> Term {
        Term { text: text.into(), key: text.to_lowercase(), source, year }
    }

    #[test]
    fn curated_list_parses_and_is_sane() {
        let list = curated_list();
        assert!(list.len() >= 80, "{}", list.len());
        assert!(list.iter().any(|(t, y)| t == "telephone" && *y == 1876));
        assert!(list.iter().all(|(t, y)| !t.is_empty() && *y > 1000 && *y < 2030));
        // No duplicates.
        let keys: BTreeSet<&str> = list.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(keys.len(), list.len());
    }

    #[test]
    fn whole_word_matching_tolerates_plurals_only() {
        assert!(contains_word("the telephone rang", "telephone"));
        assert!(contains_word("two telephones rang", "telephone"));
        assert!(contains_word("he boxed matches.", "match"));
        assert!(!contains_word("telephonic", "telephone"));
        assert!(!contains_word("a steam engineer", "steam engine"));
        assert!(contains_word("the steam engine's hiss", "steam engine"));
    }

    #[test]
    fn capitalised_phrases_skip_sentence_openers() {
        let got = capitalised_phrases("The Royal Navy sailed. Mara Quill met the Great Western Railway at dawn.\nAfter Lunch they left.");
        assert_eq!(got, vec!["Royal Navy", "Mara Quill", "Great Western Railway"]);
        assert!(capitalised_phrases("= Chapter One\n\nShe walked.").is_empty());
    }

    #[test]
    fn date_table_with_precision_fuzz() {
        let exact = Span { start: 1851, end: 1851, fuzz: 0, inherited: false };
        let yearish = Span { start: 1851, end: 1851, fuzz: 1, inherited: false };
        assert_eq!(judge(exact, Some(1876), None, 0), Some(FindingKind::Hit));
        assert_eq!(judge(exact, Some(1851), None, 0), None);
        assert_eq!(judge(exact, Some(1852), None, 0), Some(FindingKind::Hit));
        assert_eq!(judge(yearish, Some(1852), None, 0), None, "±1 year absorbs it");
        assert_eq!(judge(exact, Some(1860), None, 10), None, "a decade-precision claim is not a hit");
        assert_eq!(judge(exact, None, Some(1669), 0), Some(FindingKind::Dissolved));
        assert_eq!(judge(exact, None, Some(1851), 0), None);
        assert_eq!(judge(exact, Some(1700), Some(1900), 0), None);
        let range = Span { start: 1840, end: 1860, fuzz: 0, inherited: true };
        assert_eq!(judge(range, Some(1855), None, 0), None, "inside the range");
        assert_eq!(judge(range, Some(1861), None, 0), Some(FindingKind::Hit));
        assert_eq!(range.describe(), "scene dated 1840–1860, from the chapter");
        assert_eq!(yearish.describe(), "scene dated 1851 (±1 year)");
    }

    #[test]
    fn cache_honours_the_ttl_and_keeps_misses() {
        let now = chrono::Utc::now();
        let mut c = Cache::default();
        c.put("telephone", Some(Dated { qid: "Q11035".into(), label: "telephone".into(), earliest: Some(1876), earliest_kind: "invented".into(), dissolved: None, fuzz: 0 }), now);
        c.put("zorblat", None, now - chrono::Duration::days(10));
        c.put("old", None, now - chrono::Duration::days(91));
        assert!(c.get("telephone", now).is_some());
        assert!(matches!(c.get("zorblat", now), Some(CacheEntry { dated: None, .. })), "a miss is cached");
        assert!(c.get("old", now).is_none(), "expired");
        let json = serde_json::to_string(&c).unwrap();
        let back: Cache = serde_json::from_str(&json).unwrap();
        assert_eq!(back.entries.len(), 3);
        // READ-E: a hit cached before the namesake filter is looked up again;
        // a miss from then is still a miss.
        let old: Cache = serde_json::from_value(serde_json::json!({ "entries": {
            "victoria": { "fetched_at": now.to_rfc3339(), "dated": { "qid": "Q9439", "label": "Victoria", "earliest": 1819, "dissolved": 1901 } },
            "zorblat": { "fetched_at": now.to_rfc3339(), "dated": null },
        }}))
        .unwrap();
        assert!(old.get("victoria", now).is_none(), "a pre-filter hit is stale");
        assert!(old.get("zorblat", now).is_some(), "a pre-filter miss stands");
        let t = |s: TermSource| Term { text: "Victoria".into(), key: "victoria".into(), source: s, year: None };
        assert_eq!(t(TermSource::Roster).cache_key(), "place:victoria");
        assert_eq!(t(TermSource::World).cache_key(), "place:victoria");
        assert_eq!(t(TermSource::Glossary).cache_key(), "victoria");
        assert_eq!(t(TermSource::Deep).cache_key(), "victoria");
    }

    #[test]
    fn vocabulary_prefers_dated_entries_and_longest_terms() {
        let v = Vocabulary::with_terms(vec![
            term("telephone", Some(1876), TermSource::Curated),
            term("Royal Navy", None, TermSource::Glossary),
            term("steam engine", Some(1712), TermSource::Curated),
        ]);
        let got = v.terms_in("= Quay\n\nThe telephone rang beside the steam engine; the Royal Navy watched. Lord Harrow Fen frowned.");
        let keys: Vec<&str> = got.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, vec!["steam engine", "royal navy", "telephone", "lord harrow fen"]);
        assert_eq!(got[3].source, TermSource::Phrase);
    }

    #[test]
    fn a_narrower_run_keeps_the_findings_outside_its_scope() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let span = Span { start: 1851, end: 1851, fuzz: 0, inherited: false };
        let f = |p: Uuid, term: &str| Finding {
            kind: FindingKind::Hit,
            paragraph: p,
            path: "x".into(),
            term: term.into(),
            source: TermSource::Curated,
            year: 1876,
            year_kind: "first in".into(),
            qid: None,
            span,
        };
        let old = merge_kept(Vec::new(), &BTreeSet::new(), true, &[f(a, "telephone"), f(b, "radio")]);
        assert_eq!(old.len(), 2);
        // A run over `a` alone that finds nothing there clears `a`, keeps `b`.
        let scope: BTreeSet<Uuid> = [a].into_iter().collect();
        let kept = merge_kept(old.clone(), &scope, false, &[]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].paragraph, b);
        assert_eq!(kept[0].key(), format!("research_anachronism:{b}:radio"));
        // An `all` run replaces everything.
        assert!(merge_kept(old, &BTreeSet::new(), true, &[]).is_empty());
    }

    #[test]
    fn compare_reads_curated_years_cache_and_reports_pending() {
        let now = chrono::Utc::now();
        let span = Span { start: 1851, end: 1851, fuzz: 1, inherited: false };
        let plan = Plan {
            scope: "all".into(),
            candidates: vec![Candidate {
                paragraph: Uuid::new_v4(),
                path: "harbor/arrival/quay".into(),
                span,
                terms: vec![
                    term("telephone", Some(1876), TermSource::Curated),
                    term("Hanseatic League", None, TermSource::Phrase),
                    term("Mara", None, TermSource::Roster),
                    term("Zorblat", None, TermSource::Glossary),
                ],
                chapter: None,
                chapter_path: String::new(),
                text: String::new(),
                seq: 0,
            }],
            ..Plan::default()
        };
        let mut cache = Cache::default();
        cache.put("hanseatic league", Some(Dated { qid: "Q159887".into(), label: "Hanseatic League".into(), earliest: Some(1358), earliest_kind: "inception".into(), dissolved: Some(1669), fuzz: 0 }), now);
        cache.put("zorblat", None, now);
        assert_eq!(plan.pending(&cache, now), vec!["place:mara".to_string()], "a place term is its own lookup");
        let o = compare(&plan, &cache, now, 0);
        assert_eq!(o.findings.len(), 2);
        assert_eq!((o.findings[0].kind, o.findings[0].term.as_str(), o.findings[0].year), (FindingKind::Hit, "telephone", 1876));
        assert_eq!((o.findings[1].kind, o.findings[1].year), (FindingKind::Dissolved, 1669));
        assert_eq!(o.pending, vec!["mara".to_string()]);
        assert_eq!(o.undated_terms, 1);
        let text = render_report(&plan, &o, &[], true);
        assert!(text.contains("1 hit(s), 1 dissolved"), "{text}");
        assert!(text.contains("\"telephone\" — first in 1876 (curated), scene dated 1851 (±1 year)"), "{text}");
        assert!(text.contains("\"Hanseatic League\" — dissolved 1669 (phrase Q159887)"), "{text}");
        assert!(text.contains("1 term(s) not looked up yet"), "{text}");
        let j = json_report(&plan, &o, &[]);
        assert_eq!(j["hits"].as_array().unwrap().len(), 1);
        assert_eq!(j["pending"][0], "mara");
    }

    #[test]
    fn allowlist_parses_hjson() {
        let a: AllowList = crate::hjson_guard::from_str("{\n  allow: [\n    \"telephone\"\n    \"Royal Navy\"\n  ]\n  terms: [\n    { term: \"steam tram\", year: 1873 }\n  ]\n}").unwrap();
        assert!(a.allows("Telephone"));
        assert!(!a.allows("railway"));
        let u: AllowList = crate::hjson_guard::from_str("{ allow: [ \"Łódź\" ] }").unwrap();
        assert!(u.allows("łódź"), "allowlist case folding must be Unicode, not ASCII");
        assert_eq!(a.terms[0].year, 1873);
    }

    /// A Gregorian Timeline on a temp project: a dated paragraph with a curated
    /// hit and an allowed term, an undated chapter, an exempt paragraph. No
    /// network: Wikidata terms stay pending.
    #[test]
    fn plan_over_a_dated_project() {
        use crate::store::{InsertPosition, Store};
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        cfg.timeline.enabled = true;
        cfg.timeline.calendar.preset = "gregorian".into();
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        std::fs::write(tmp.path().join("anachronism.hjson"), "{\n  allow: [\n    \"railway\"\n  ]\n}\n").unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let mk = |kind: NodeKind, title: &str, parent: Option<&Node>| -> Node {
            let h = Hierarchy::load(&store).unwrap();
            store.create_node(&cfg, &h, kind, title, parent, None, InsertPosition::End).unwrap()
        };
        let para = |title: &str, parent: &Node, body: &str| -> Node {
            let h = Hierarchy::load(&store).unwrap();
            let n = store.create_paragraph_with_body(&cfg, &h, title, Some(parent), InsertPosition::End, body.as_bytes(), None).unwrap();
            if let Some(rel) = &n.file {
                std::fs::write(tmp.path().join(rel), body).unwrap();
            }
            n
        };
        let book = mk(NodeKind::Book, "Harbor Lights", None);
        let arrival = mk(NodeKind::Chapter, "Arrival", Some(&book));
        let quay = para("Quay", &arrival, "= Quay\n\nThe telephone rang as the railway whistle blew. Mara Quill listened.\n");
        let _ledger = para("Ledger", &arrival, "= Ledger\n\nA typewriter clacked in the counting house.\n");
        let mut ok = para("Lantern", &arrival, "= Lantern\n\nA laser cut the fog.\n");
        ok.tags = vec!["anachronism-ok".into()];
        store.raw().update_metadata(ok.id, ok.to_json()).unwrap();
        let night = mk(NodeKind::Chapter, "Night", Some(&book));
        para("Fog", &night, "= Fog\n\nA television glowed.\n");
        // One event, year precision, linked to Quay only; Ledger inherits.
        let tl_id = store.ensure_timeline_chapter(&cfg, book.id).unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let tl = h.get(tl_id).cloned().unwrap();
        let cal = Calendar::from_config(cfg.timeline.calendar.clone());
        let (start, _) = cal.parse("1851.3.1").unwrap();
        let mut ev = store.create_paragraph_with_body(&cfg, &h, "Storm", Some(&tl), InsertPosition::End, b"= Storm\n\nThe storm.\n", None).unwrap();
        ev.event = Some(crate::store::node::EventData {
            start_ticks: start.ticks(),
            end_ticks: None,
            precision: Precision::Year,
            characters: vec![],
            places: vec![],
            track: None,
        });
        ev.linked_paragraphs = vec![quay.id];
        store.raw().update_metadata(ev.id, ev.to_json()).unwrap();
        let h = Hierarchy::load(&store).unwrap();
        assert_eq!(cal.year_of(start), 1851);

        let p = plan(&store, &layout, &h, &cfg, "all").unwrap();
        assert_eq!(p.candidates.len(), 2, "{:?}", p.candidates.iter().map(|c| &c.path).collect::<Vec<_>>());
        let q = &p.candidates[0];
        assert!(q.path.ends_with("/quay"));
        assert_eq!(q.span, Span { start: 1851, end: 1851, fuzz: 1, inherited: false });
        let keys: Vec<&str> = q.terms.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, vec!["telephone", "mara quill"], "railway is allowed");
        let l = &p.candidates[1];
        assert!(l.path.ends_with("/ledger") && l.span.inherited, "{l:?}");
        assert_eq!(l.terms[0].key, "typewriter");
        assert_eq!(p.allowed, 1);
        assert_eq!(p.exempt, 1);
        assert_eq!(p.undated.len(), 1);
        assert!(p.undated[0].ends_with("/night"));
        assert_eq!(p.pending(&Cache::default(), chrono::Utc::now()), vec!["mara quill".to_string()]);

        let o = compare(&p, &Cache::default(), chrono::Utc::now(), 0);
        let hits: Vec<(&str, i64)> = o.findings.iter().map(|f| (f.term.as_str(), f.year)).collect();
        assert_eq!(hits, vec![("typewriter", 1868), ("telephone", 1876)]);
        assert_eq!(o.pending, vec!["mara quill".to_string()]);
        let text = render_report(&p, &o, &[], false);
        assert!(text.contains("2 hit(s), 0 dissolved"), "{text}");
        assert!(text.contains("from the chapter"), "{text}");
        assert!(text.contains("Undated (skipped)"), "{text}");
        assert!(text.contains("curated terms only"), "{text}");
        assert!(text.contains("1 paragraph(s) tagged #anachronism-ok"), "{text}");

        // READ-E --deep over the same plan: one chapter (Night is undated), a
        // stub reply; only the verbatim, new term joins, and it is pending.
        let mut p = p;
        let mut run = super::super::anachronism_deep::Run::new(&layout, &p, 5);
        assert_eq!((run.jobs.len(), run.calls()), (1, 1));
        assert!(run.jobs[0].path.ends_with("/arrival") && run.jobs[0].text.contains("counting house"));
        let i = run.next().unwrap();
        assert_eq!(run.record(&layout, i, "- counting house\n- telephone\n- jetpack"), 2);
        run.finish(&mut p);
        let ledger = p.candidates.iter().find(|c| c.path.ends_with("/ledger")).unwrap();
        assert!(ledger.terms.iter().any(|t| t.key == "counting house" && t.source == TermSource::Deep), "{ledger:?}");
        assert_eq!(p.pending(&Cache::default(), chrono::Utc::now()), vec!["counting house".to_string(), "mara quill".to_string()]);
        let o = compare(&p, &Cache::default(), chrono::Utc::now(), 0);
        let text = render_report(&p, &o, &[], true);
        assert!(text.contains("--deep: 1 chapter(s) read · 2 term(s) proposed, 1 mention(s) added"), "{text}");
        assert!(tmp.path().join(".inkhaven/anachronism-deep.json").exists());
        assert_eq!(super::super::anachronism_deep::Run::new(&layout, &p, 5).calls(), 0, "cached by fingerprint");

        // A fictional calendar is refused with one line.
        let mut custom = cfg.clone();
        custom.timeline.calendar.preset = "custom".into();
        let err = plan(&store, &layout, &h, &custom, "all").unwrap_err();
        assert!(err.contains("not `gregorian`"), "{err}");
    }

    /// Network: `telephone` on Wikidata carries an inception / invention date.
    #[test]
    #[ignore = "network: queries wikidata.org"]
    fn fetch_dates_telephone_is_1876() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let d = rt
            .block_on(super::super::wikidata::fetch_dates(crate::config::WikidataConfig::default(), "telephone".into(), "en".into(), false))
            .expect("fetch")
            .expect("an entity");
        assert_eq!(d.earliest, Some(1876), "{d:?}");
        let miss = rt
            .block_on(super::super::wikidata::fetch_dates(crate::config::WikidataConfig::default(), "zorblatqux".into(), "en".into(), false))
            .expect("fetch");
        assert!(miss.is_none());
    }

    /// Network (READ-E K1): `Victoria` as a place term never dates by the queen.
    #[test]
    #[ignore = "network: queries wikidata.org"]
    fn fetch_dates_place_skips_the_queen() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let d = rt
            .block_on(super::super::wikidata::fetch_dates(crate::config::WikidataConfig::default(), "Victoria".into(), "en".into(), true))
            .expect("fetch");
        eprintln!("Victoria as a place → {d:?}");
        assert!(d.as_ref().is_none_or(|d| d.qid != "Q9439"), "{d:?}");
    }
}
