//! 1.3.6 EDITORIAL-1 P0 — `inkhaven edit`: run the editorial detectors,
//! read the already-computed sidecars, and fold in `plan check`'s
//! structural findings, then hand them to the pure aggregator
//! ([`crate::editorial`]) for one ranked worklist.
//!
//! Deterministic: no live AI here — the AI findings (Facts / tension) are
//! read from their sidecars where present (the `--deep` tier that *runs*
//! them arrives in P3).

use std::path::Path;

use crate::cli::doctor_scan::{self, ScanClass};
use crate::editorial::{self, EditorialFinding};
use crate::error::{Error, Result};
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::NodeKind;

/// B3 — a 1-based chapter ordinal → 0-based index into the chapter list, or
/// `None` for book-level (chapter 0), which must not resolve to a paragraph
/// anchor. (Was `saturating_sub(1)`, which mapped chapter 0 onto `chapters[0]`
/// so a book-wide finding pointed a misleading ⏎ jump at ch. 1's first paragraph.)
fn chapter_slot(chapter: u32) -> Option<usize> {
    Some(chapter.checked_sub(1)? as usize)
}

/// Run every editorial detector, read the sidecars, fold in `plan check`,
/// resolve locations against the hierarchy, and aggregate — the shared
/// entry point for the CLI and the TUI cockpit. `only` filters by category.
pub fn collect(
    project: &Path,
    book_name: Option<&str>,
    only: Option<&[String]>,
    include_deferred: bool,
) -> Result<editorial::EditorialReport> {
    collect_since(project, book_name, only, include_deferred, None)
}

/// 3.27 RS-C — [`collect`] limited to the findings that touch a change set.
/// Every reader still runs over the whole book; the scope filters what is kept,
/// before triage, so the deferred and returned counts are the scope's too.
pub fn collect_since(
    project: &Path,
    book_name: Option<&str>,
    only: Option<&[String]>,
    include_deferred: bool,
    delta: Option<&crate::revision::DeltaScope>,
) -> Result<editorial::EditorialReport> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;

    let mut raw: Vec<EditorialFinding> = Vec::new();
    // 3.27 RS-F — what the CANON ledger says about the findings linked to a
    // decision (filled once the keys are stamped, applied after triage).
    let mut canon_outcomes: std::collections::HashMap<String, crate::canon::intended::Consult> = Default::default();

    // 1) doctor's editorial classes — the default scan (deterministic) plus
    //    the opt-in unresolved-tension class (reads the tension ledger).
    let mut scan = doctor_scan::scan_project(project, None)?.findings;
    scan.extend(doctor_scan::scan_project(project, Some(ScanClass::UnresolvedTension))?.findings);
    raw.extend(scan.iter().filter_map(editorial::from_scan_finding));

    // 2) Facts-scan contradictions + internal-consistency conflicts
    //    (sidecars; empty if never run). Capture each sidecar's manuscript
    //    fingerprint to flag staleness once the hierarchy is loaded.
    let mut sidecar_fps: Vec<u64> = Vec::new();
    if let Ok(facts) = crate::facts_scan::FactScanReport::load(&layout.root) {
        sidecar_fps.push(facts.manuscript_fingerprint);
        raw.extend(facts.findings.iter().map(editorial::from_fact_finding));
    }
    if let Ok(check) = crate::facts_scan::FactCheckReport::load(&layout.root) {
        sidecar_fps.push(check.manuscript_fingerprint);
        raw.extend(check.conflicts.iter().map(editorial::from_fact_conflict));
    }
    // 2b) semantic-drift contradictions (1.3.10 sidecar; empty if never run).
    if let Ok(drift) = crate::drift::DriftReport::load(&layout.root) {
        sidecar_fps.push(drift.manuscript_fingerprint);
        raw.extend(drift.conflicts.iter().map(editorial::from_drift_conflict));
    }

    // 2c) 3.27 RS-M — `/anachronism` findings, as its last runs left them.
    raw.extend(crate::research::anachronism::load_kept(&layout).iter().map(|k| {
        EditorialFinding {
            category: "anachronism".into(),
            severity: editorial::Severity::Warn,
            location: editorial::Location { paragraph: Some(k.paragraph), ..Default::default() },
            message: k.message(),
            hint: Some("deliberate? add the term to `allow` in anachronism.hjson, or tag the paragraph #anachronism-ok".into()),
            source: "research",
            autofixable: false,
            id: Default::default(),
        }
        .about(k.term.to_lowercase())
    }));

    // 3) `plan check` structural findings (skipped when there's no plan).
    raw.extend(plan_warnings(project, book_name).into_iter().map(|w| editorial::from_plan_warning(&w)));

    // 4) deterministic prose-style detectors (show-don't-tell) over each
    //    paragraph + resolve every finding's location to a node id (so the
    //    cockpit can jump / rewrite). One store open.
    let mut stale = false;
    if let Ok(cfg) = crate::config::Config::load_layered(&layout.config_path()) {
        if let Ok(store) = crate::store::Store::open(layout.clone(), &cfg) {
            if let Ok(h) = Hierarchy::load(&store) {
                // 1.3.12 — a sidecar that predates the latest edits is stale.
                let current = crate::world_report::manuscript_fingerprint(&h);
                stale = sidecar_fps
                    .iter()
                    .any(|fp| crate::world_report::is_stale(*fp, current));
                raw.extend(prose_style_findings(&cfg, &store, &h));
                // 1.3.11 — undescribed entities (defined in the books, never
                // named in the prose): an Info coverage finding, jump to the
                // bible definition.
                for (name, kind, node) in super::world::undescribed_entities(&store, &h) {
                    raw.push(EditorialFinding {
                        category: "coverage".into(),
                        severity: editorial::Severity::Info,
                        location: editorial::Location {
                            paragraph: Some(node),
                            ..Default::default()
                        },
                        message: format!(
                            "coverage: {} “{}” is defined but never named in the prose",
                            kind.label(),
                            name
                        ),
                        hint: None,
                        source: "world",
                        autofixable: false,
                        id: Default::default(),
                    }
                    .about(format!("{}~{}", kind.label(), name.to_lowercase())));
                }
                resolve_locations(&mut raw, &h, &layout);

                // 5) REDLINE (RD-P1) — the deterministic book-wide judgment readers
                //    join the worklist, each tagged (by category) Rewrite/Decision/
                //    Brief. Anchors resolve to the finding's paragraph, else its
                //    chapter's first. (Interactive per-paragraph readers — Inner
                //    Editor / Socrates — stay in the editor flow, not this batch.)
                let chapters = h.user_book_chapters();
                let first_para = |chapter: u32| -> Option<uuid::Uuid> {
                    let (cid, _) = chapters.get(chapter_slot(chapter)?)?;
                    h.collect_subtree(*cid)
                        .into_iter()
                        .find(|id| h.get(*id).map(|n| n.kind == NodeKind::Paragraph).unwrap_or(false))
                };
                // SENTINEL continuity.
                let sel = crate::continuity_intel::engine::selector(&[], &[]);
                for f in crate::continuity_intel::engine::run(&store, &cfg, &layout, &h, &sel) {
                    let para = f.anchor.or_else(|| first_para(f.chapter));
                    raw.push(editorial::from_continuity_finding(&f, para));
                }
                // LECTOR read-through (deterministic; the synthetic first-read stays
                // explicit).
                let rt = crate::lector::walk::read_forward(&store, &cfg, &layout, &h);
                for f in crate::lector::deterministic_findings(&rt, &layout, &h, &cfg) {
                    let para = f.anchor.or_else(|| first_para(f.chapter));
                    raw.push(editorial::from_lector_finding(&f, para));
                }
                // Inner Stylist (CHORUS) voice findings, minus suppressions.
                if let Ok(book) = crate::cli::resolve_user_book(&h, book_name, "editorial") {
                    let book = book.clone();
                    let now = chrono::Utc::now().to_rfc3339();
                    if let Ok(mut sf) =
                        crate::inner_stylist::pipeline::gather(&store, &layout, &h, &cfg, &book, &now)
                    {
                        if let Ok(sstore) =
                            crate::inner_stylist::storage::InnerStylistStore::open_for_project(store.project_root())
                        {
                            if let Ok(silenced) = sstore.all_suppressions() {
                                sf.retain(|f| !silenced.contains(&f.key));
                            }
                        }
                        for f in &sf {
                            // B2 — Praise is dropped (nothing to fix).
                            raw.extend(editorial::from_stylist_finding(f));
                        }
                    }
                }
                // Inner Editor craft observations (per-paragraph judgment) → the
                // marquee finding-aware `editor` rewrites. Praise / suppressed /
                // anchorless are dropped by the mapper.
                if let Ok(estore) =
                    crate::inner_editor::InnerEditorStore::open_for_project(store.project_root())
                {
                    if let Ok(rows) = estore.list_findings() {
                        for row in &rows {
                            if let Some(ef) = editorial::from_editor_finding(row) {
                                raw.push(ef);
                            }
                        }
                    }
                }
                // KEN (2.6) — epistemic continuity (who knows what, when). Book-
                // scoped; self-gating (no secret:/know: tags + no events → nothing).
                if let Ok(book) = crate::cli::resolve_user_book(&h, book_name, "editorial") {
                    for f in crate::ken::check::run(&layout, &h, &cfg, book) {
                        raw.push(editorial::from_knowledge_finding(&f, &h, book));
                    }
                }
                // BONDS (3.1) — relationship continuity (declared `rel:` bonds vs.
                // the scenes that earn them). Book-scoped; self-gating (no `rel:`
                // tags → nothing). Config-gated so the review pass can be silenced
                // without touching the standalone `inkhaven bonds` command.
                if cfg.bonds.enabled {
                    if let Ok(book) = crate::cli::resolve_user_book(&h, book_name, "editorial") {
                        for f in crate::bonds::check::run(&layout, &h, &cfg, book) {
                            raw.push(editorial::from_bonds_finding(&f, &h, book));
                        }
                    }
                }
                // CANON (3.11) — commitment forks: decisions whose agents disagree
                // on canonicity (SMY-W058). Project-level, self-gating (forks only
                // exist after a `canon merge`, so a single-author ledger surfaces
                // none — the query is empty and free in the common case).
                for f in store.raw().canon().commitment_forks().unwrap_or_default() {
                    raw.push(editorial::from_canon_fork(&f));
                }
                // CANON-READER-1 (3.16) — the ledger read against the manuscript:
                // decisions whose source drifted or is gone, firm ones resting on
                // soft ones, unsettled foundations. Deterministic and free;
                // self-gating (an empty ledger reports nothing). Advisory — a
                // failure to read the ledger just contributes no findings.
                {
                    let (language, _) = crate::prose::resolve_prose_language(None, &cfg.language);
                    let view = crate::cli::canon::ManuscriptView { store: &store, hierarchy: &h };
                    // (`check_all` also includes the contradictions still standing
                    // from the last opt-in `--deep` pass — read from its sidecar,
                    // no model call here.)
                    for f in crate::canon::deep::check_all(store.raw().canon(), &view, &language, &layout)
                        .unwrap_or_default()
                    {
                        raw.push(editorial::from_canon_finding(&f));
                    }
                }
                // 3.27 RS-A — stamp each finding's stable key and the hash of
                // its anchor paragraph (what a dismissal is judged against).
                editorial::stamp_ids(&mut raw, |p| {
                    store.get_content(p).ok().flatten().map(|b| String::from_utf8_lossy(&b).into_owned())
                });
                if let Some(d) = delta {
                    raw.retain(|f| d.keeps_editorial(f, &h));
                }
                // 3.27 RS-F — consult the ledger before triage loads: a
                // retconned decision reopens its finding's judgement here.
                canon_outcomes = crate::canon::intended::consult_run(&layout.root, store.raw().canon(), &raw);
            }
        }
    }
    for f in raw.iter_mut().filter(|f| f.id.key.is_empty()) {
        f.id.key = f.key();
    }

    // --only category filter (after every source, incl. the prose scan).
    if let Some(cats) = only {
        raw.retain(|f| cats.iter().any(|c| c.trim().eq_ignore_ascii_case(&f.category)));
    }

    // Hide judged findings (1.3.6 P2; 3.27 RS-A triage) unless explicitly
    // included. A judgement holds while its anchor paragraph reads the same.
    let mut split = crate::triage::Split::default();
    match crate::triage::TriageStore::load(&layout.root) {
        Ok(t) => {
            // 3.27 RS-E — every finding carries its triage state, so a view that
            // shows judged findings can label them.
            t.annotate(&mut raw);
            if !include_deferred {
                split = t.partition(&mut raw);
            }
        }
        Err(e) => tracing::warn!("findings triage unreadable, showing everything: {e}"),
    }
    // 3.27 RS-F — a Committed / Canonical decision hides its finding (labelled
    // `intended — canon: …` when judged findings are shown); a softer one
    // only annotates it.
    split.hidden += crate::canon::intended::apply(&canon_outcomes, &mut raw, include_deferred);

    let mut report = editorial::aggregate(raw);
    report.deferred = split.hidden;
    report.returned = split.returned;
    report.stale = stale;
    report.since = delta.map(|d| d.since.clone());
    Ok(report)
}

/// Surface the deterministic **show-don't-tell** regex (the editor overlay's
/// detector) into the worklist: walk every user-book paragraph, run the
/// detector per line, and emit a finding per telling phrase with a
/// paragraph-and-char-range location (jumpable, `f`-rewritable). The overlay's
/// *enabled* flag governs the live underline, not this deliberate pass; only
/// an empty word-list (nothing to match) skips it.
fn prose_style_findings(
    cfg: &crate::config::Config,
    store: &crate::store::Store,
    h: &Hierarchy,
) -> Vec<EditorialFinding> {
    let sdt = crate::tui::style_warnings::ShowDontTellDetector::new(
        &cfg.editor.style_warnings.show_dont_tell,
        &cfg.language,
    );
    let anach = crate::tui::style_warnings::AnachronismDetector::new(
        &cfg.editor.style_warnings.anachronism,
    );
    let filter = crate::tui::style_warnings::FilterWordsDetector::new(
        &cfg.editor.style_warnings.filter_words,
        &cfg.language,
    );
    if sdt.is_empty() && anach.is_empty() && filter.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for book in h.iter().filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none()) {
        for chapter in h.children_of(Some(book.id)) {
            if chapter.kind != NodeKind::Chapter {
                continue;
            }
            let chap = if chapter.title.trim().is_empty() {
                chapter.slug.clone()
            } else {
                chapter.title.clone()
            };
            for pid in h.collect_subtree(chapter.id) {
                if h.get(pid).map(|n| n.kind) != Some(NodeKind::Paragraph) {
                    continue;
                }
                let Some(body) = store.get_content(pid).ok().flatten() else {
                    continue;
                };
                let text = String::from_utf8_lossy(&body);
                if !sdt.is_empty() {
                    out.extend(paragraph_show_tell_findings(&text, pid, &chap, &sdt));
                }
                if !anach.is_empty() {
                    out.extend(paragraph_anachronism_findings(&text, pid, &chap, &anach));
                }
                if !filter.is_empty() {
                    out.extend(paragraph_filter_word_findings(&text, pid, &chap, &filter));
                }
            }
        }
    }
    out
}

/// Map a paragraph's anachronistic terms into `EditorialFinding`s (one per
/// flagged word, with its paragraph-relative char range). Pure.
fn paragraph_anachronism_findings(
    text: &str,
    pid: uuid::Uuid,
    chapter: &str,
    det: &crate::tui::style_warnings::AnachronismDetector,
) -> Vec<EditorialFinding> {
    let mut out = Vec::new();
    let mut row_off = 0usize;
    for line in text.lines() {
        for hit in det.detect(line) {
            let term: String = line
                .chars()
                .skip(hit.col_start)
                .take(hit.col_end.saturating_sub(hit.col_start))
                .collect();
            let earliest = det.earliest(&term);
            let yr = earliest.map(|y| format!(" (not before {y})")).unwrap_or_default();
            out.push(EditorialFinding {
                category: "anachronism".into(),
                severity: editorial::Severity::Warn,
                location: editorial::Location {
                    chapter: Some(chapter.to_string()),
                    paragraph: Some(pid),
                    char_range: Some((row_off + hit.col_start, row_off + hit.col_end)),
                    path: None,
                },
                message: format!("anachronism: “{}” postdates the setting{yr}", term.trim()),
                hint: None,
                source: "style",
                autofixable: false,
                id: Default::default(),
            });
        }
        row_off += line.chars().count() + 1;
    }
    out
}

/// Map a paragraph's text through the show-don't-tell detector into
/// `EditorialFinding`s — one per telling phrase, with its paragraph-relative
/// char range. Pure (the detector + text in, findings out).
fn paragraph_show_tell_findings(
    text: &str,
    pid: uuid::Uuid,
    chapter: &str,
    det: &crate::tui::style_warnings::ShowDontTellDetector,
) -> Vec<EditorialFinding> {
    let mut out = Vec::new();
    let mut row_off = 0usize; // char offset of the line's start in the paragraph
    for line in text.lines() {
        for hit in det.detect(line) {
            let phrase: String = line
                .chars()
                .skip(hit.col_start)
                .take(hit.col_end.saturating_sub(hit.col_start))
                .collect();
            out.push(EditorialFinding {
                category: "show-tell".into(),
                severity: editorial::Severity::Info,
                location: editorial::Location {
                    chapter: Some(chapter.to_string()),
                    paragraph: Some(pid),
                    char_range: Some((row_off + hit.col_start, row_off + hit.col_end)),
                    path: None,
                },
                message: format!("telling: “{}” — show it instead", phrase.trim()),
                hint: None,
                source: "style",
                autofixable: false,
                id: Default::default(),
            });
        }
        row_off += line.chars().count() + 1; // + the newline
    }
    out
}

/// Map a paragraph's filter words into `EditorialFinding`s — one per flagged
/// word, with its paragraph-relative char range. Pure. Findings land at
/// `Info` severity (they sort last, after errors/warnings) so surfacing the
/// noisiest detector doesn't bury sharper findings. Span-rewritable via `f`.
fn paragraph_filter_word_findings(
    text: &str,
    pid: uuid::Uuid,
    chapter: &str,
    det: &crate::tui::style_warnings::FilterWordsDetector,
) -> Vec<EditorialFinding> {
    let mut out = Vec::new();
    let mut row_off = 0usize; // char offset of the line's start in the paragraph
    for line in text.lines() {
        for hit in det.detect(line) {
            let word: String = line
                .chars()
                .skip(hit.col_start)
                .take(hit.col_end.saturating_sub(hit.col_start))
                .collect();
            out.push(EditorialFinding {
                category: "filter".into(),
                severity: editorial::Severity::Info,
                location: editorial::Location {
                    chapter: Some(chapter.to_string()),
                    paragraph: Some(pid),
                    char_range: Some((row_off + hit.col_start, row_off + hit.col_end)),
                    path: None,
                },
                message: format!("filter word: “{}” — consider cutting", word.trim()),
                hint: None,
                source: "style",
                autofixable: false,
                id: Default::default(),
            });
        }
        row_off += line.chars().count() + 1; // + the newline
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_slot_yields_none_for_book_level() {
        // B3 — chapter 0 (book-level) must not anchor; 1-based chapters map down.
        assert_eq!(chapter_slot(0), None);
        assert_eq!(chapter_slot(1), Some(0));
        assert_eq!(chapter_slot(3), Some(2));
    }

    #[test]
    fn anachronism_mapping_names_the_term_and_earliest_year() {
        let det = crate::tui::style_warnings::AnachronismDetector::new(
            &crate::config::AnachronismConfig { year: Some(1840), terms: Vec::new() },
        );
        let id = uuid::Uuid::now_v7();
        let f = paragraph_anachronism_findings("She glanced at her wristwatch.", id, "ch-1", &det);
        assert_eq!(f.len(), 1);
        let e = &f[0];
        assert_eq!(e.category, "anachronism");
        assert_eq!(e.severity, crate::editorial::Severity::Warn);
        assert_eq!(e.location.paragraph, Some(id));
        assert!(e.location.char_range.is_some());
        assert!(e.message.contains("wristwatch") && e.message.contains("1900"));
        // REDLINE RD-P2 — anachronism is now a Span rewrite (was jump-only): it has
        // a paragraph + char_range and a fix_spec, so the cockpit's `f` can fix it.
        assert!(e.rewritable(), "anachronism + a paragraph → rewritable");
    }

    #[test]
    fn show_tell_mapping_locates_the_phrase_and_is_rewritable() {
        let det = crate::tui::style_warnings::ShowDontTellDetector::new(
            &crate::config::ShowDontTellConfig::default(),
            "english",
        );
        // "was angry" is a copula + emotion adjective → a telling hit.
        let id = uuid::Uuid::now_v7();
        let f = paragraph_show_tell_findings("She was angry at the news.", id, "ch-1", &det);
        assert_eq!(f.len(), 1, "one telling phrase flagged");
        let e = &f[0];
        assert_eq!(e.category, "show-tell");
        assert_eq!(e.location.paragraph, Some(id));
        assert!(e.location.char_range.is_some(), "carries a char range");
        assert!(e.rewritable(), "show-tell + a paragraph → f-rewritable");
        assert!(e.message.contains("show it instead"));
    }

    #[test]
    fn filter_word_mapping_is_info_and_span_rewritable() {
        // default config → built-in english filter words (just/really/very/…)
        let det = crate::tui::style_warnings::FilterWordsDetector::new(
            &crate::config::FilterWordsConfig::default(),
            "english",
        );
        assert!(!det.is_empty(), "built-in english list populates the detector");
        let id = uuid::Uuid::now_v7();
        let f = paragraph_filter_word_findings("It was very cold.", id, "ch-1", &det);
        assert_eq!(f.len(), 1, "one filter word flagged");
        let e = &f[0];
        assert_eq!(e.category, "filter");
        assert_eq!(e.severity, crate::editorial::Severity::Info, "filter words sort last");
        assert_eq!(e.location.paragraph, Some(id));
        assert!(e.location.char_range.is_some(), "carries a char range");
        assert!(e.rewritable(), "filter + a paragraph → f-rewritable (span)");
        assert!(e.message.contains("very") && e.message.contains("cutting"));
    }
}

/// Fill `location.paragraph` (the jump target) from a `path` (file match) or
/// a `chapter` title (→ chapter node → its first paragraph). Best-effort.
fn resolve_locations(findings: &mut [EditorialFinding], h: &Hierarchy, layout: &ProjectLayout) {
    for f in findings.iter_mut() {
        if f.location.paragraph.is_some() {
            continue;
        }
        // by file path → the owning paragraph
        if let Some(p) = &f.location.path {
            let rel = Path::new(p)
                .strip_prefix(&layout.root)
                .map(|r| r.to_string_lossy().into_owned())
                .unwrap_or_else(|_| p.clone());
            if let Some(node) = h.iter().find(|n| n.file.as_deref() == Some(rel.as_str())) {
                f.location.paragraph = Some(node.id);
                continue;
            }
        }
        // by chapter title/slug → the chapter's first paragraph
        if let Some(ch) = &f.location.chapter {
            if let Some(chapter) = h.iter().find(|n| {
                n.kind == NodeKind::Chapter
                    && (n.title.eq_ignore_ascii_case(ch) || n.slug.eq_ignore_ascii_case(ch))
            }) {
                if let Some(first) = h.collect_subtree(chapter.id).into_iter().find(|id| {
                    h.get(*id).map(|n| n.kind == NodeKind::Paragraph).unwrap_or(false)
                }) {
                    f.location.paragraph = Some(first);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    project: &Path,
    json: bool,
    only: Option<Vec<String>>,
    book_name: Option<&str>,
    show_deferred: bool,
    deep: bool,
    provider: Option<&str>,
    since: Option<&str>,
) -> Result<()> {
    // 3.27 RS-C — a delta run: resolved before this run becomes the next
    // `last-run` baseline.
    let delta = super::changes::delta_scope(project, since, book_name, "edit")?;
    if deep {
        if json {
            return Err(Error::Store(
                "edit: --deep can't combine with --json (the AI scans print progress) — run the scans separately, then `edit --json`".into(),
            ));
        }
        deep_refresh(project, provider);
    }
    // Collected with judged findings kept, so the last-run record has them
    // all (audit 3.27 C38); the plain view drops them as before.
    let full = collect_since(project, book_name, only.as_deref(), true, delta.as_ref())?;
    let mut report = if show_deferred { full.clone() } else { editorial::open_view(&full) };
    let book_slug = crate::revision::book_slug(project, book_name)?;
    let last_book = crate::revision::load_last_run_book(project);
    // 3.27 RS-E — a finding is new when the baseline's record (the `--since`
    // point, else the previous run) did not have it. Read before this run
    // replaces the last-run record.
    let seen = match since {
        Some(_) => {
            let baseline = super::changes::resolve_baseline(project, since, book_name)?;
            crate::revision::report::recorded_keys(project, &baseline, book_name)?
        }
        // Only a last run that covered this book says what is new here
        // (audit 3.27 C5: after `edit --book A`, a plain run badged every
        // other book's finding as new).
        None => last_book
            .as_ref()
            .filter(|b| crate::revision::last_run_covers(b.as_deref(), book_slug.as_deref()))
            .and_then(|_| crate::revision::load_last_run_findings(project))
            .map(|fs| fs.into_iter().filter_map(|f| f.key).collect()),
    };
    if let Some(seen) = &seen {
        editorial::mark_new(&mut report.findings, seen);
    }
    // 3.27 RS-B — this run is the next `--since last-run` baseline, over the
    // book it covered. Audit 3.27 C6: an `--only` run checked some categories
    // only and leaves the baseline alone; a `--since` run moves the paragraph
    // stamps (it read every change) but keeps the previous findings record.
    if only.is_none() {
        if let Ok(now) = crate::revision::current_for_project(project, book_name) {
            let findings = if delta.is_none() {
                Some(crate::chronicle::summarise(&full).1)
            } else if last_book.as_ref().is_some_and(|b| b.as_deref() == book_slug.as_deref()) {
                crate::revision::load_last_run_findings(project)
            } else {
                None
            };
            if let Err(e) = crate::revision::save_last_run_full(project, &now, findings, book_slug.as_deref()) {
                tracing::warn!("edit: could not record the last run: {e}");
            }
        }
    }

    if json {
        let out = serde_json::to_string_pretty(&report)
            .map_err(|e| Error::Store(format!("edit: {e}")))?;
        println!("{out}");
    } else {
        render(&report);
    }
    Ok(())
}

/// `--deep` — run the AI scans that populate the editorial sidecars (Facts
/// contradictions, the tension ledger, the continuity bible, semantic drift),
/// each printing its own progress, so the next `collect` sees the fresh
/// semantic findings. A scan that can't run (no provider) is skipped with a
/// note — the pass degrades to deterministic-only rather than aborting.
fn deep_refresh(project: &Path, provider: Option<&str>) {
    eprintln!("edit --deep: refreshing AI sidecars (facts · tension · continuity · drift)…");
    let p = || provider.map(String::from);
    if let Err(e) = super::facts_scan::run(project, super::FactsCommand::Scan { provider: p(), json: false }) {
        eprintln!("  facts scan skipped: {e}");
    }
    if let Err(e) = super::tension::run(project, super::TensionCommand::Scan { provider: p() }) {
        eprintln!("  tension scan skipped: {e}");
    }
    if let Err(e) = super::continuity::run(project, super::ContinuityCommand::Extract { provider: p() }) {
        eprintln!("  continuity extract skipped: {e}");
    }
    if let Err(e) = super::drift::run(project, super::DriftCommand::Scan { provider: p(), json: false }) {
        eprintln!("  drift scan skipped: {e}");
    }
    eprintln!();
}

/// The `plan check` warnings for the book, or empty when there's no plan
/// (no beats / no chapters) — the editorial pass never errors on a project
/// that hasn't adopted the Planning Board.
fn plan_warnings(project: &Path, book_name: Option<&str>) -> Vec<String> {
    let layout = ProjectLayout::new(project);
    let Ok(cfg) = crate::config::Config::load_layered(&layout.config_path()) else {
        return Vec::new();
    };
    let Ok(store) = crate::store::Store::open(layout.clone(), &cfg) else {
        return Vec::new();
    };
    let Ok(h) = crate::store::hierarchy::Hierarchy::load(&store) else {
        return Vec::new();
    };
    let Ok(book) = super::resolve_user_book(&h, book_name, "edit") else {
        return Vec::new();
    };
    let book = book.clone();
    match super::plan::build_report(&store, &layout, &h, &book, 0.10) {
        Ok((report, _, _)) => report.warnings,
        Err(_) => Vec::new(),
    }
}

fn render(report: &editorial::EditorialReport) {
    if report.findings.is_empty() {
        println!("editorial pass: ✓ no findings — the manuscript reads clean");
        return;
    }
    println!(
        "EDITORIAL PASS · {} finding(s)  ({} error · {} warn · {} info)\n",
        report.findings.len(),
        report.errors,
        report.warnings,
        report.infos,
    );
    if report.stale {
        println!("⚠ some AI findings (facts / drift) predate the latest edits — re-run `inkhaven edit --deep`\n");
    }
    for f in &report.findings {
        // 3.27 RS-E — the new badge and, with --show-deferred, the triage state.
        let mut badge = String::new();
        if f.id.new {
            badge.push_str("new · ");
        }
        match (&f.id.canon, f.id.triage) {
            // 3.27 RS-F — the CANON decision replaces the bare state.
            (Some(c), _) => badge.push_str(&format!("{c} · ")),
            (None, Some(t)) => badge.push_str(&format!("{t} · ")),
            (None, None) => {}
        }
        println!(
            "  {} {:<10} {:<14} {badge}{}",
            f.severity.icon(),
            f.category,
            truncate(&f.location.label(), 14),
            f.message,
        );
        if let Some(hint) = &f.hint {
            println!("                                    ↳ {hint}");
        }
    }
    if report.deferred > 0 {
        println!(
            "\n  ({} deferred, hidden — `--show-deferred` to include, or clear in the cockpit)",
            report.deferred
        );
    }
    if report.returned > 0 {
        println!(
            "  ({} judged finding(s) back — their paragraph changed since; `inkhaven triage list`)",
            report.returned
        );
    }
    println!("\n  walk + jump + defer in the cockpit: `Ctrl+V Shift+R` (1.3.6)");
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    }
}
