//! CLI probes (3.22) — four commands that had no end-to-end test, each run
//! in-process against a seeded temp project:
//!
//! * `doctor_probe` — the report names every fault in a deliberately broken
//!   project (a paragraph whose `.typ` is gone, a stray `.typ`, an orphaned
//!   node, hooks defined in an untrusted project) and is quiet on a clean one.
//! * `check_probe` — every `--no-*` flag really skips its track, and the
//!   summary says so.
//! * `backup_restore_probe` — backup, restore into a fresh directory, reopen,
//!   and the hierarchy, bodies, snapshots and config come back identical.
//! * `scrivener_probe` — a synthetic `.scriv` package (binder XML + RTF) imports
//!   into the expected tree; a dry run creates nothing.
//! * `mutations_probe` — `add`, `mv`, `paragraph copy/move`, `replace`,
//!   `delete`, `list` and `outline` against one project, pinning the tree,
//!   the bodies and the snapshots after each step; `delete` leaves nothing for
//!   `doctor --scan` to find.
//!
//! All open real stores (embedding model), so they are `#[ignore]`d:
//!
//! ```text
//! cargo test --bin inkhaven -- --ignored --nocapture cli::probe
//! ```
#![cfg(test)]

use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::config::Config;
use crate::probe_kit::run_probe;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::Node;
use crate::store::{InsertPosition, NodeKind, Store};

const QUAY: &str = "QUAYSTONE";
const LEDGER: &str = "LEDGERLINE";

struct Seeded {
    #[allow(dead_code)] // keeps the TempDir alive for the probe's duration
    tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
    quay: Uuid,
    ledger: Uuid,
}

fn body(title: &str, sentinel: &str) -> String {
    format!("= {title}\n\nThe {sentinel} sentence stands in for prose. A second sentence follows it.\n")
}

/// One book, one chapter, two paragraphs, one annotated snapshot on the first.
fn seed(tweak: impl FnOnce(&mut Config)) -> Seeded {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = Config::default();
    cfg.images.preview_enabled = false;
    cfg.sync_interval_seconds = 0;
    tweak(&mut cfg);
    let layout = ProjectLayout::new(tmp.path());
    layout.create_layout().unwrap();
    cfg.save(&layout.config_path()).unwrap();
    let store = Store::open(layout.clone(), &cfg).expect("open store");
    let mk = |kind: NodeKind, title: &str, parent: Option<&Node>| -> Node {
        let h = Hierarchy::load(&store).unwrap();
        store.create_node(&cfg, &h, kind, title, parent, None, InsertPosition::End).unwrap()
    };
    let book = mk(NodeKind::Book, "Harbor Lights", None);
    let arrival = mk(NodeKind::Chapter, "Arrival", Some(&book));
    let para = |title: &str, sentinel: &str| -> Node {
        let h = Hierarchy::load(&store).unwrap();
        let node = store
            .create_paragraph_with_body(
                &cfg,
                &h,
                title,
                Some(&arrival),
                InsertPosition::End,
                body(title, sentinel).as_bytes(),
                None,
            )
            .expect("create paragraph");
        if let Some(rel) = &node.file {
            std::fs::write(tmp.path().join(rel), body(title, sentinel)).unwrap();
        }
        node
    };
    let quay = para("Quay", QUAY);
    let ledger = para("Ledger", LEDGER);
    store
        .create_snapshot_annotated(&quay, body("Quay", QUAY).as_bytes(), "probe note")
        .expect("snapshot");
    drop(store);
    Seeded { root: tmp.path().to_path_buf(), tmp, cfg, quay: quay.id, ledger: ledger.id }
}

fn open(root: &Path) -> (Config, Store) {
    let layout = ProjectLayout::new(root);
    let cfg = Config::load_layered(&layout.config_path()).expect("config");
    let store = Store::open(layout, &cfg).expect("open store");
    (cfg, store)
}

fn titles(h: &Hierarchy) -> Vec<String> {
    h.flatten().into_iter().map(|(n, _)| format!("{:?}:{}", n.kind, n.title)).collect()
}

fn para_body(root: &Path, h: &Hierarchy, id: Uuid) -> String {
    h.get(id)
        .and_then(|n| n.file.as_ref())
        .and_then(|rel| std::fs::read_to_string(root.join(rel)).ok())
        .unwrap_or_default()
}

/// A report line's value, `kv`-style (`  key<pad> value`).
fn kv_value<'a>(report: &'a str, key: &str) -> Option<&'a str> {
    report
        .lines()
        .find(|l| l.trim_start().starts_with(key))
        .map(|l| l.trim_start()[key.len()..].trim())
}

#[test]
#[ignore = "probe: opens a real Store; run with --ignored --nocapture"]
fn doctor_probe() {
    run_probe("doctor", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! note {
            ($msg:expr) => {{ let m: String = $msg; out.push(format!("  !! {m}")); problems.push(m); }};
        }
        let s = seed(|_| {});

        // ---- clean project ---------------------------------------------------
        let report = crate::cli::doctor::report(&s.root).expect("doctor report");
        for key in ["critical", "warning"] {
            match kv_value(&report, key) {
                Some("0") => {}
                other => note!(format!("[CLEAN] scan `{key}` should be 0, got {other:?}")),
            }
        }
        let clean_bdslib_only: usize = kv_value(&report, "bdslib-only").and_then(|v| v.parse().ok()).unwrap_or(0);
        if !report.contains("pending opt-in") {
            note!("[CLEAN] a fresh project (trust_decision `ask`, no trust file) must report pending opt-in".into());
        }
        if report.contains("silently does nothing") {
            note!("[CLEAN] no hooks defined — the untrusted-hooks warning must not fire".into());
        }
        if !report.contains("auto_fallback") || !report.contains("AI providers") {
            note!("[CLEAN] the provider table (`inkhaven ai --resolve`) is missing from the report".into());
        }
        if !report.contains("user books") {
            note!("[CLEAN] the project section is missing".into());
        }
        if !report.contains("─── Progress ───") || !report.contains("progress.db") {
            note!("[CLEAN] the Progress section (3.22) is missing".into());
        }
        if kv_value(&report, "orphan-snapshot").is_some() {
            note!("[CLEAN] a fresh project has no orphan snapshots".into());
        }
        out.push(format!(
            "  [CLEAN] {} lines, scan 0 critical / 0 warning ({clean_bdslib_only} bdslib-only info), trust pending, provider table present",
            report.lines().count()
        ));

        // ---- break it: a missing .typ, a broken parent ref, untrusted hooks ----
        {
            let (_cfg, store) = open(&s.root);
            let h = Hierarchy::load(&store).unwrap();
            let quay = h.get(s.quay).cloned().unwrap();
            std::fs::remove_file(s.root.join(quay.file.as_ref().unwrap())).unwrap();
            let mut ledger = h.get(s.ledger).cloned().unwrap();
            ledger.parent_id = Some(Uuid::new_v4());
            store.raw().update_metadata(ledger.id, ledger.to_json()).unwrap();
        }
        let mut cfg = s.cfg.clone();
        cfg.scripting.bootstrap = "\"hook.on_save\" { drop } register\n".to_string();
        cfg.save(&ProjectLayout::new(&s.root).config_path()).unwrap();

        let report = crate::cli::doctor::report(&s.root).expect("doctor report (broken)");
        // The deleted .typ still has its bdslib copy → `bdslib-only` (recoverable).
        let broken_bdslib_only: usize = kv_value(&report, "bdslib-only").and_then(|v| v.parse().ok()).unwrap_or(0);
        if broken_bdslib_only != clean_bdslib_only + 1 {
            note!(format!(
                "[BROKEN] deleting Quay's .typ should add one bdslib-only finding ({clean_bdslib_only} → {broken_bdslib_only})"
            ));
        }
        match kv_value(&report, "broken-parent-ref") {
            Some("1") => {}
            other => note!(format!("[BROKEN] expected 1 broken-parent-ref, got {other:?}")),
        }
        // A detached node is unreachable from the tree: the scanner rates it critical.
        match kv_value(&report, "critical") {
            Some("0") | None => note!("[BROKEN] the broken parent ref must count as critical".into()),
            _ => {}
        }
        if !report.contains("inkhaven doctor --scan") {
            note!("[BROKEN] the report must point at `inkhaven doctor --scan`".into());
        }
        if !report.contains("1 hook registration(s)") {
            note!("[BROKEN] the bootstrap's hook count is missing".into());
        }
        if !report.contains("silently does nothing") {
            note!("[BROKEN] hooks in an untrusted project must produce the warning".into());
        }
        if !report.contains("⚠") {
            note!("[BROKEN] the Notes section must carry warnings".into());
        }
        out.push("  [BROKEN] missing .typ (bdslib-only), broken parent ref and untrusted hooks all reported".into());

        // ---- 3.23 — the project file alone cannot grant itself trust ---------
        cfg.scripting.trust_decision = "trust".to_string();
        cfg.save(&ProjectLayout::new(&s.root).config_path()).unwrap();
        let report = crate::cli::doctor::report(&s.root).expect("doctor report (quarantined)");
        if !report.contains("scripting.trust_decision (") {
            note!("[BOUNDARY] the doctor must list the quarantined `scripting.trust_decision` key".into());
        }
        if !report.contains("silently does nothing") {
            note!("[BOUNDARY] hooks must still be reported as not running while the project is untrusted".into());
        }
        if !report.contains("inkhaven trust --grant") {
            note!("[BOUNDARY] the Notes must carry the `inkhaven trust --grant` remedy".into());
        }
        out.push("  [BOUNDARY] trust_decision = trust in inkhaven.hjson alone is quarantined and reported".into());

        // ---- trust the project: the hooks warning goes away ------------------
        crate::project_trust::grant(&s.root).unwrap();
        let report = crate::cli::doctor::report(&s.root).expect("doctor report (trusted)");
        if report.contains("scripting.trust_decision (") {
            note!("[TRUSTED] nothing may be quarantined once the project is trusted".into());
        }
        if report.contains("silently does nothing") {
            note!("[TRUSTED] the hooks warning must not fire once trust_decision = trust".into());
        }
        if !report.contains("trusted — bootstrap and Script nodes run") {
            note!("[TRUSTED] the Scripting section must say the project is trusted".into());
        }
        out.push("  [TRUSTED] trust_decision = trust clears the hooks warning".into());

        // ---- stale submissions (1.3.3+ scan class) ---------------------------
        // One submission `sent` 45 days ago with no response is stale; one sent
        // 5 days ago is not; one answered 45 days ago is not either.
        {
            use crate::submissions::{SubmissionLog, SubmissionRecord, SubmissionStatus};
            let day = |ago: i64| (chrono::Local::now().date_naive() - chrono::Duration::days(ago)).format("%Y-%m-%d").to_string();
            let rec = |id: &str, market: &str, sent: i64, response: Option<i64>| SubmissionRecord {
                id: id.into(),
                market: market.into(),
                agent: None,
                draft_ref: None,
                date_sent: Some(day(sent)),
                status: SubmissionStatus::Sent,
                response_date: response.map(day),
                next_action_date: None,
                notes: None,
                log: Vec::new(),
            };
            let log = SubmissionLog {
                records: vec![rec("S1", "Quay Review", 45, None), rec("S2", "Thaw Quarterly", 5, None), rec("S3", "Ledger Press", 45, Some(40))],
            };
            log.save(&s.root).expect("save submissions log");
        }
        let report = crate::cli::doctor::report(&s.root).expect("doctor report (submissions)");
        match kv_value(&report, "stale-submission") {
            Some("1") => {}
            other => note!(format!("[SUBMISSIONS] expected exactly 1 stale-submission finding, got {other:?}")),
        }
        {
            let (cfg, store) = open(&s.root);
            let h = Hierarchy::load(&store).unwrap();
            let scan = crate::cli::doctor_scan::scan_with_store(&store, &ProjectLayout::new(&s.root), &cfg, &h, None);
            let stale: Vec<&str> = scan
                .findings
                .iter()
                .filter(|f| f.class == crate::cli::doctor_scan::ScanClass::StaleSubmission)
                .map(|f| f.detail.as_str())
                .collect();
            if !(stale.len() == 1 && stale[0].contains("S1") && stale[0].contains("Quay Review") && stale[0].contains("45 days")) {
                note!(format!("[SUBMISSIONS] the stale finding must name S1 / Quay Review / 45 days, got {stale:?}"));
            }
            if stale.iter().any(|d| d.contains("S2") || d.contains("S3")) {
                note!("[SUBMISSIONS] a fresh or answered submission must not be flagged".into());
            }
            if scan.findings.iter().any(|f| f.class == crate::cli::doctor_scan::ScanClass::StaleSubmission && f.severity != crate::cli::doctor_scan::ScanSeverity::Info) {
                note!("[SUBMISSIONS] stale-submission is informational, not a warning".into());
            }
        }
        out.push("  [SUBMISSIONS] one 45-day unanswered submission flagged (info); fresh and answered ones are not".into());

        // ---- outside a project ----------------------------------------------
        let empty = tempfile::tempdir().unwrap();
        let report = crate::cli::doctor::report(empty.path()).expect("doctor outside a project");
        if !report.contains("not an inkhaven project") {
            note!("[OUTSIDE] a non-project directory must be reported as such".into());
        }
        out.push("  [OUTSIDE] a plain directory is reported as not a project".into());

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} doctor problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}

#[test]
#[ignore = "probe: opens a real Store; run with --ignored --nocapture"]
fn check_probe() {
    run_probe("check", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! note {
            ($msg:expr) => {{ let m: String = $msg; out.push(format!("  !! {m}")); problems.push(m); }};
        }
        let s = seed(|cfg| {
            cfg.timeline.enabled = true;
            cfg.timeline.critique.enabled = true;
            cfg.continuity.enabled = true;
            cfg.lector.enabled = true;
        });
        let run = |flags: [bool; 5], paragraph: Option<&str>, book: Option<&str>| {
            crate::cli::check::run_report(&s.root, paragraph, book, flags[0], flags[1], flags[2], flags[3], flags[4])
        };
        let track_line = |report: &str, track: &str| -> String {
            report
                .lines()
                .find(|l| l.trim_start().starts_with(track))
                .map(|l| l.trim().to_string())
                .unwrap_or_else(|| format!("<no `{track}` line>"))
        };
        const TRACKS: [&str; 5] = ["fact-check", "socrates", "timeline", "continuity", "read-through"];

        // ---- everything on ----------------------------------------------------
        match run([false; 5], None, None) {
            Err(e) => note!(format!("[ALL] check failed: {e}")),
            Ok(report) => {
                if !report.contains("review pass · 2 paragraph(s)") {
                    note!(format!("[ALL] expected a 2-paragraph review pass, got:\n{report}"));
                }
                for t in TRACKS {
                    let line = track_line(&report, t);
                    if line.contains("skipped") {
                        note!(format!("[ALL] `{t}` ran with no skip flag but reads skipped: {line}"));
                    }
                }
                if !report.contains("TOTAL") {
                    note!("[ALL] no TOTAL line".into());
                }
                out.push(format!("  [ALL] five tracks ran: {}", TRACKS.iter().map(|t| track_line(&report, t)).collect::<Vec<_>>().join(" · ")));
            }
        }

        // ---- each flag skips exactly its track ---------------------------------
        for (i, t) in TRACKS.iter().enumerate() {
            let mut flags = [false; 5];
            flags[i] = true;
            match run(flags, None, None) {
                Err(e) => note!(format!("[SKIP {t}] check failed: {e}")),
                Ok(report) => {
                    let line = track_line(&report, t);
                    if !line.contains("skipped") {
                        note!(format!("[SKIP {t}] the flag did not skip the track: {line}"));
                    }
                    for other in TRACKS.iter().filter(|o| *o != t) {
                        if track_line(&report, other).contains("skipped") {
                            note!(format!("[SKIP {t}] `{other}` was skipped too"));
                        }
                    }
                }
            }
        }
        out.push("  [SKIP] each --no-* flag skips its own track only".into());

        // ---- all flags: nothing runs, the summary still prints -----------------
        match run([true; 5], None, None) {
            Err(e) => note!(format!("[NONE] check failed: {e}")),
            Ok(report) => {
                if TRACKS.iter().any(|t| !track_line(&report, t).contains("skipped")) {
                    note!(format!("[NONE] some track still ran:\n{report}"));
                }
                if !report.contains("TOTAL      : 0") {
                    note!(format!("[NONE] total must be 0 with nothing running:\n{report}"));
                }
                out.push("  [NONE] all five flags: every track skipped, TOTAL 0".into());
            }
        }

        // ---- scope: one paragraph, a book, an unknown book ---------------------
        match run([false; 5], Some(&s.quay.to_string()), None) {
            Err(e) => note!(format!("[PARAGRAPH] check failed: {e}")),
            Ok(report) => {
                if !report.contains("review pass · 1 paragraph(s)") {
                    note!(format!("[PARAGRAPH] --paragraph must scope to one paragraph:\n{report}"));
                }
                out.push("  [PARAGRAPH] --paragraph <id> scopes the pass to one paragraph".into());
            }
        }
        match run([false; 5], None, Some("Harbor Lights")) {
            Err(e) => note!(format!("[BOOK] check failed: {e}")),
            Ok(report) => {
                if !report.contains("review pass · 2 paragraph(s)") {
                    note!(format!("[BOOK] --book-name must keep both paragraphs:\n{report}"));
                }
                out.push("  [BOOK] --book-name scopes to the book".into());
            }
        }
        match run([false; 5], None, Some("No Such Book")) {
            Ok(report) => note!(format!("[BOOK] an unknown --book-name must be refused, got:\n{report}")),
            Err(e) => out.push(format!("  [BOOK] unknown book refused: {e}")),
        }

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} check problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}

#[test]
#[ignore = "probe: opens real Stores; run with --ignored --nocapture"]
fn backup_restore_probe() {
    run_probe("backup-restore", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! note {
            ($msg:expr) => {{ let m: String = $msg; out.push(format!("  !! {m}")); problems.push(m); }};
        }
        let s = seed(|_| {});
        let (before_titles, before_quay, before_ledger, before_snaps) = {
            let (_cfg, store) = open(&s.root);
            let h = Hierarchy::load(&store).unwrap();
            (
                titles(&h),
                para_body(&s.root, &h, s.quay),
                para_body(&s.root, &h, s.ledger),
                store.list_snapshots(s.quay).unwrap().into_iter().map(|sn| (sn.id, sn.annotation)).collect::<Vec<_>>(),
            )
        };
        let config_before = std::fs::read_to_string(ProjectLayout::new(&s.root).config_path()).unwrap();

        // ---- backup ---------------------------------------------------------
        let outdir = tempfile::tempdir().unwrap();
        if let Err(e) = crate::cli::backup::run(&s.root, Some(outdir.path())) {
            note!(format!("[BACKUP] failed: {e}"));
        }
        let zips: Vec<PathBuf> = std::fs::read_dir(outdir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("zip"))
            .collect();
        let Some(zip) = zips.first().cloned() else {
            note!("[BACKUP] no .zip written".into());
            out.push(format!("PROBLEMS ({})", problems.len()));
            panic!("{}", problems.join("\n"));
        };
        let size = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
        out.push(format!("  [BACKUP] {} ({size} bytes)", zip.file_name().unwrap().to_string_lossy()));
        if size == 0 {
            note!("[BACKUP] the archive is empty".into());
        }

        // ---- restore into a fresh directory ------------------------------------
        let dest_root = tempfile::tempdir().unwrap();
        let dest = dest_root.path().join("restored");
        if let Err(e) = crate::cli::restore::run(&zip, &dest) {
            note!(format!("[RESTORE] failed: {e}"));
        }
        if !ProjectLayout::new(&dest).is_initialized() {
            note!("[RESTORE] the restored directory is not an initialised project".into());
        } else {
            let config_after = std::fs::read_to_string(ProjectLayout::new(&dest).config_path()).unwrap_or_default();
            if config_after != config_before {
                note!("[RESTORE] inkhaven.hjson differs after restore".into());
            }
            let (_cfg, store) = open(&dest);
            let h = Hierarchy::load(&store).unwrap();
            let after_titles = titles(&h);
            if after_titles != before_titles {
                note!(format!("[RESTORE] hierarchy differs: before {before_titles:?}, after {after_titles:?}"));
            }
            if para_body(&dest, &h, s.quay) != before_quay || para_body(&dest, &h, s.ledger) != before_ledger {
                note!("[RESTORE] a paragraph body differs after restore".into());
            }
            let after_snaps: Vec<(Uuid, String)> =
                store.list_snapshots(s.quay).unwrap().into_iter().map(|sn| (sn.id, sn.annotation)).collect();
            if after_snaps != before_snaps {
                note!(format!("[RESTORE] snapshots differ: before {before_snaps:?}, after {after_snaps:?}"));
            }
            out.push(format!(
                "  [RESTORE] {} nodes, both bodies, {} snapshot(s) and the config came back identical",
                after_titles.len(),
                after_snaps.len()
            ));
        }

        // ---- a zip that is not a backup is refused -------------------------------
        let bogus = outdir.path().join("bogus.zip");
        {
            let f = std::fs::File::create(&bogus).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            use std::io::Write as _;
            zw.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
            zw.write_all(b"not a backup").unwrap();
            zw.finish().unwrap();
        }
        match crate::cli::restore::run(&bogus, &dest_root.path().join("bogus")) {
            Ok(()) => note!("[REFUSE] a zip without inkhaven.hjson must be refused".into()),
            Err(e) => out.push(format!("  [REFUSE] foreign zip refused: {e}")),
        }
        match crate::cli::restore::run(&outdir.path().join("missing.zip"), &dest_root.path().join("x")) {
            Ok(()) => note!("[REFUSE] a missing archive must be refused".into()),
            Err(_) => out.push("  [REFUSE] missing archive refused".into()),
        }

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} backup/restore problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}

/// A minimal Scrivener 3 package: `<stem>.scrivx` plus `Files/Docs/<uuid>.rtf`.
fn write_scriv(dir: &Path) -> PathBuf {
    let scriv = dir.join("Novel.scriv");
    let docs = scriv.join("Files").join("Docs");
    std::fs::create_dir_all(&docs).unwrap();
    const U: [&str; 6] = [
        "00000000-0000-0000-0000-000000000001",
        "00000000-0000-0000-0000-000000000002",
        "00000000-0000-0000-0000-000000000003",
        "00000000-0000-0000-0000-000000000004",
        "00000000-0000-0000-0000-000000000005",
        "00000000-0000-0000-0000-000000000006",
    ];
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<ScrivenerProject>
  <Binder>
    <BinderItem UUID="{}" Type="DraftFolder">
      <Title>Manuscript</Title>
      <Children>
        <BinderItem UUID="{}" Type="Folder">
          <Title>Chapter One</Title>
          <Children>
            <BinderItem UUID="{}" Type="Text"><Title>The Storm</Title></BinderItem>
            <BinderItem UUID="{}" Type="Text"><Title>The Calm</Title></BinderItem>
          </Children>
        </BinderItem>
        <BinderItem UUID="{}" Type="Folder">
          <Title>Chapter Two</Title>
          <Children>
            <BinderItem UUID="{}" Type="Text"><Title>Aftermath</Title></BinderItem>
          </Children>
        </BinderItem>
      </Children>
    </BinderItem>
  </Binder>
</ScrivenerProject>"#,
        U[0], U[1], U[2], U[3], U[4], U[5]
    );
    std::fs::write(scriv.join("Novel.scrivx"), xml).unwrap();
    std::fs::write(docs.join(format!("{}.rtf", U[2])), b"{\\rtf1\\ansi\\pard The STORMSENTINEL blew in from the west.\\par}").unwrap();
    std::fs::write(docs.join(format!("{}.rtf", U[3])), b"{\\rtf1\\ansi\\pard The CALMSENTINEL settled over the quay.\\par}").unwrap();
    std::fs::write(docs.join(format!("{}.rtf", U[5])), b"{\\rtf1\\ansi\\pard The AFTERSENTINEL counted the boats.\\par}").unwrap();
    scriv
}

#[test]
#[ignore = "probe: opens a real Store; run with --ignored --nocapture"]
fn scrivener_probe() {
    run_probe("scrivener", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! note {
            ($msg:expr) => {{ let m: String = $msg; out.push(format!("  !! {m}")); problems.push(m); }};
        }
        let tmp = tempfile::tempdir().unwrap();
        let scriv = write_scriv(tmp.path());
        let project = tmp.path().join("project");
        let layout = ProjectLayout::new(&project);
        layout.create_layout().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        cfg.save(&layout.config_path()).unwrap();

        // ---- dry run creates nothing -------------------------------------------
        if let Err(e) = crate::cli::import_scrivener::run(&project, &scriv, None, true, true) {
            note!(format!("[DRY] import failed: {e}"));
        }
        {
            let (_cfg, store) = open(&project);
            let h = Hierarchy::load(&store).unwrap();
            let books = h.iter().filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none()).count();
            if books != 0 {
                note!(format!("[DRY] a dry run created {books} book(s)"));
            } else {
                out.push("  [DRY] --dry-run created no book".into());
            }
        }

        // ---- the real import ---------------------------------------------------
        if let Err(e) = crate::cli::import_scrivener::run(&project, &scriv, None, true, false) {
            note!(format!("[IMPORT] failed: {e}"));
        }
        let (_cfg, store) = open(&project);
        let h = Hierarchy::load(&store).unwrap();
        let book = h.iter().find(|n| n.kind == NodeKind::Book && n.system_tag.is_none()).cloned();
        match book {
            None => note!("[IMPORT] no user book after import".into()),
            Some(book) => {
                if book.title != "Manuscript" {
                    note!(format!("[IMPORT] the Draft folder should become book `Manuscript`, got `{}`", book.title));
                }
                let chapters: Vec<String> = h
                    .children_of(Some(book.id))
                    .into_iter()
                    .filter(|n| n.kind == NodeKind::Chapter)
                    .map(|n| n.title.clone())
                    .collect();
                if chapters != ["Chapter One", "Chapter Two"] {
                    note!(format!("[IMPORT] chapters {chapters:?}"));
                }
                // Only the imported book's prose: the system books (Mythology,
                // Help, …) seed their own paragraphs on open.
                let paragraphs: Vec<(String, String)> = h
                    .flatten()
                    .into_iter()
                    .filter(|(n, _)| n.kind == NodeKind::Paragraph)
                    .filter(|(n, _)| h.ancestors(n).iter().any(|a| a.id == book.id))
                    .map(|(n, _)| (n.title.clone(), para_body(&project, &h, n.id)))
                    .collect();
                let expect = [("The Storm", "STORMSENTINEL"), ("The Calm", "CALMSENTINEL"), ("Aftermath", "AFTERSENTINEL")];
                if paragraphs.len() != expect.len() {
                    note!(format!("[IMPORT] expected {} paragraphs, got {:?}", expect.len(), paragraphs.iter().map(|p| &p.0).collect::<Vec<_>>()));
                }
                for ((title, sentinel), (got_title, got_body)) in expect.iter().zip(&paragraphs) {
                    if got_title != title {
                        note!(format!("[IMPORT] paragraph order: expected `{title}`, got `{got_title}`"));
                    }
                    if !got_body.contains(sentinel) {
                        note!(format!("[IMPORT] `{got_title}` body lacks {sentinel}: {got_body:?}"));
                    }
                    if got_body.contains("\\rtf") || got_body.contains("\\par") {
                        note!(format!("[IMPORT] `{got_title}` body still carries RTF control words: {got_body:?}"));
                    }
                }
                out.push(format!(
                    "  [IMPORT] book `{}`, chapters {chapters:?}, {} paragraph(s) with converted bodies",
                    book.title,
                    paragraphs.len()
                ));
            }
        }

        // ---- a directory that is not a package is refused ---------------------
        match crate::cli::import_scrivener::run(&project, tmp.path(), None, true, true) {
            Ok(()) => note!("[REFUSE] a directory without a .scrivx must be refused".into()),
            Err(e) => out.push(format!("  [REFUSE] non-package refused: {e}")),
        }

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} scrivener problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}

/// The slug path `find_by_path` resolves (`book/chapter/paragraph`).
fn slug_path(n: &Node) -> String {
    if n.path.is_empty() {
        n.slug.clone()
    } else {
        format!("{}/{}", n.path.join("/"), n.slug)
    }
}

/// Titles of `parent`'s children, in order.
fn child_titles(h: &Hierarchy, parent: Uuid) -> Vec<String> {
    h.children_of(Some(parent)).into_iter().map(|n| n.title.clone()).collect()
}

/// Critical-or-warning scanner findings, as `class` slugs.
fn scan_classes(root: &Path) -> Vec<&'static str> {
    use crate::cli::doctor_scan::{scan_with_store, ScanSeverity};
    let (cfg, store) = open(root);
    let layout = ProjectLayout::new(root);
    let h = Hierarchy::load(&store).unwrap();
    let report = scan_with_store(&store, &layout, &cfg, &h, None);
    let mut out: Vec<&'static str> = report
        .findings
        .iter()
        .filter(|f| matches!(f.severity, ScanSeverity::Critical | ScanSeverity::Warning))
        .map(|f| f.class.slug())
        .collect();
    out.sort();
    out
}

#[test]
#[ignore = "probe: opens real stores; run with --ignored --nocapture"]
fn mutations_probe() {
    run_probe("mutations", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! note {
            ($msg:expr) => {{ let m: String = $msg; out.push(format!("  !! {m}")); problems.push(m); }};
        }
        let s = seed(|_| {});
        let root = s.root.clone();
        let (book_path, arrival_path, quay_path, ledger_path, book_id, arrival_id) = {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let book = h.iter().find(|n| n.kind == NodeKind::Book && n.system_tag.is_none()).unwrap();
            let arrival = h.children_of(Some(book.id))[0];
            (
                slug_path(book),
                slug_path(arrival),
                slug_path(h.get(s.quay).unwrap()),
                slug_path(h.get(s.ledger).unwrap()),
                book.id,
                arrival.id,
            )
        };
        let clean_scan = scan_classes(&root);
        out.push(format!("  [SEED] `{book_path}` / `{arrival_path}` / `{quay_path}`, `{ledger_path}`; scan {clean_scan:?}"));

        // ---- stats: the read-only table over the seeded project ---------------
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            match crate::cli::stats::render(&h, None, chrono::Utc::now()) {
                Err(e) => note!(format!("[STATS] render failed: {e}")),
                Ok(text) => {
                    let rows: Vec<&str> = text.lines().filter(|l| l.starts_with("Quay") || l.starts_with("Ledger")).collect();
                    if rows.len() != 2 {
                        note!(format!("[STATS] expected a Quay and a Ledger row, got {rows:?}"));
                    }
                    if !text.contains("paragraphs:    2") {
                        note!(format!("[STATS] summary should count 2 paragraphs:\n{text}"));
                    }
                    // Both bodies were written through the store: the counts are live.
                    let words: i64 = h
                        .iter()
                        .filter(|n| n.kind == NodeKind::Paragraph && h.ancestors(n).iter().any(|a| a.id == book_id))
                        .map(|n| n.word_count as i64)
                        .sum();
                    if words == 0 || !text.contains(&format!("total words:   {words}")) {
                        note!(format!("[STATS] total words should be {words}:\n{text}"));
                    }
                    if text.contains("Help") || text.contains("Scripts") {
                        note!("[STATS] a system book leaked into the table".into());
                    }
                    out.push(format!("  [STATS] 2 rows, {words} words, system books excluded"));
                }
            }
        }

        // ---- add: chapter, paragraph, --after, book ---------------------------
        macro_rules! step {
            ($label:expr, $r:expr $(,)?) => {{
                let r: crate::error::Result<()> = $r;
                if let Err(e) = r {
                    note!(format!("[{}] failed: {e}", $label));
                }
            }};
        }
        step!("ADD chapter", crate::cli::add::run(&root, NodeKind::Chapter, "Departure", Some(&book_path), None, None));
        let departure_path = format!("{book_path}/departure");
        step!("ADD paragraph", crate::cli::add::run(&root, NodeKind::Paragraph, "Dock", Some(&departure_path), None, None));
        step!(
            "ADD --after",
            crate::cli::add::run(&root, NodeKind::Chapter, "Interlude", None, None, Some(&arrival_path)),
        );
        step!("ADD book", crate::cli::add::run(&root, NodeKind::Book, "Second Book", None, Some("second"), None));
        match crate::cli::add::run(&root, NodeKind::Chapter, "Nowhere", None, None, None) {
            Ok(()) => note!("[ADD] a chapter without --parent must be refused".into()),
            Err(e) => out.push(format!("  [ADD] chapter without --parent refused: {e}")),
        }
        match crate::cli::add::run(&root, NodeKind::Book, "Nested", Some(&book_path), None, None) {
            Ok(()) => note!("[ADD] a book with --parent must be refused".into()),
            Err(e) => out.push(format!("  [ADD] book with --parent refused: {e}")),
        }
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let chapters = child_titles(&h, book_id);
            if chapters != ["Arrival", "Interlude", "Departure"] {
                note!(format!("[ADD] chapter order after add/--after: {chapters:?}"));
            }
            let roots: Vec<String> = h
                .children_of(None)
                .into_iter()
                .filter(|n| n.system_tag.is_none())
                .map(|n| n.title.clone())
                .collect();
            // (The seeded book was appended at the end, below the system
            // block; `add book` slots above it, so the order is not pinned.)
            if roots.len() != 2 || !roots.contains(&"Harbor Lights".to_string()) || !roots.contains(&"Second Book".to_string()) {
                note!(format!("[ADD] user books at root: {roots:?}"));
            }
            let second = h.iter().find(|n| n.title == "Second Book").unwrap();
            if second.slug != "second" {
                note!(format!("[ADD] --slug override ignored (got `{}`)", second.slug));
            }
            // The new book sits above the system block, like the TUI's `B`.
            let all_roots: Vec<&Node> = h.children_of(None);
            let second_pos = all_roots.iter().position(|n| n.id == second.id).unwrap();
            let first_system = all_roots.iter().position(|n| n.system_tag.is_some()).unwrap_or(usize::MAX);
            if second_pos > first_system {
                note!("[ADD] the new book landed below the system books".into());
            }
            // `add book` provisions the Typst chapter for assembly.
            let typst_chapter = h.iter().any(|n| {
                n.kind == NodeKind::Chapter
                    && n.title == "Second Book"
                    && n.parent_id.and_then(|p| h.get(p)).and_then(|b| b.system_tag.as_deref()) == Some(crate::store::SYSTEM_TAG_TYPST)
            });
            if !typst_chapter {
                note!("[ADD] the new book has no Typst skeleton chapter".into());
            }
            let dock = h.iter().find(|n| n.title == "Dock").unwrap();
            if dock.parent_id.and_then(|p| h.get(p)).map(|p| p.title.as_str()) != Some("Departure") {
                note!("[ADD] `Dock` is not under `Departure`".into());
            }
            if !dock.file.as_ref().map(|rel| root.join(rel).is_file()).unwrap_or(false) {
                note!("[ADD] the new paragraph has no .typ on disk".into());
            }
            out.push(format!("  [ADD] chapters {chapters:?}, books {roots:?}, Typst skeleton present"));
        }

        // ---- mv: up / down / already-first --------------------------------------
        step!("MV up", crate::cli::mv::run(&root, &departure_path, crate::cli::mv::Direction::Up));
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let chapters = child_titles(&h, book_id);
            if chapters != ["Arrival", "Departure", "Interlude"] {
                note!(format!("[MV] after `mv up`: {chapters:?}"));
            }
        }
        step!("MV down", crate::cli::mv::run(&root, &arrival_path, crate::cli::mv::Direction::Down));
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let chapters = child_titles(&h, book_id);
            if chapters != ["Departure", "Arrival", "Interlude"] {
                note!(format!("[MV] after `mv down`: {chapters:?}"));
            }
            // Paragraph paths follow their chapter — the body is where the node says.
            let quay = h.get(s.quay).unwrap();
            if !para_body(&root, &h, quay.id).contains(QUAY) {
                note!("[MV] Quay's body is unreadable after its chapter moved".into());
            }
        }
        match crate::cli::mv::run(&root, &departure_path, crate::cli::mv::Direction::Up) {
            Ok(()) => note!("[MV] moving the first chapter up must be refused".into()),
            Err(e) => out.push(format!("  [MV] first-up refused: {e}")),
        }
        match crate::cli::mv::run(&root, &format!("{book_path}/no-such"), crate::cli::mv::Direction::Up) {
            Ok(()) => note!("[MV] an unknown path must be refused".into()),
            Err(e) => out.push(format!("  [MV] unknown path refused: {e}")),
        }
        out.push("  [MV] up / down / refusals".into());

        // ---- paragraph copy / move ---------------------------------------------
        step!("PARA copy", crate::cli::paragraph::copy(&root, &quay_path, &departure_path));
        step!("PARA move", crate::cli::paragraph::move_(&root, &ledger_path, &departure_path));
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let departure = h.iter().find(|n| n.title == "Departure").unwrap();
            let in_departure = child_titles(&h, departure.id);
            if in_departure != ["Dock", "Quay", "Ledger"] {
                note!(format!("[PARA] Departure's paragraphs after copy+move: {in_departure:?}"));
            }
            let in_arrival = child_titles(&h, arrival_id);
            if in_arrival != ["Quay"] {
                note!(format!("[PARA] Arrival's paragraphs after the move: {in_arrival:?}"));
            }
            let copies: Vec<&Node> = h.iter().filter(|n| n.title == "Quay").collect();
            if copies.len() != 2 || copies.iter().any(|n| !para_body(&root, &h, n.id).contains(QUAY)) {
                note!(format!("[PARA] expected two `Quay` bodies with {QUAY}, got {}", copies.len()));
            }
            if copies[0].file == copies[1].file {
                note!("[PARA] the copy shares the original's .typ".into());
            }
            let ledger = h.get(s.ledger).unwrap();
            if !para_body(&root, &h, ledger.id).contains(LEDGER) {
                note!("[PARA] Ledger's body did not follow the move".into());
            }
            out.push(format!("  [PARA] Departure {in_departure:?}, Arrival {in_arrival:?}"));
        }
        match crate::cli::paragraph::copy(&root, &arrival_path, &departure_path) {
            Ok(()) => note!("[PARA] copying a chapter must be refused".into()),
            Err(e) => out.push(format!("  [PARA] chapter copy refused: {e}")),
        }

        // ---- replace: dry run, then for real with snapshots --------------------
        let ledger_snaps_before = {
            let (_cfg, store) = open(&root);
            store.list_snapshots(s.ledger).unwrap().len()
        };
        step!(
            "REPLACE dry",
            crate::cli::replace::run(&root, LEDGER, "LEDGERSWAP", false, false, false, None, false, true, false),
        );
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            if !para_body(&root, &h, s.ledger).contains(LEDGER) {
                note!("[REPLACE] --dry-run changed a body".into());
            }
        }
        step!(
            "REPLACE",
            crate::cli::replace::run(&root, LEDGER, "LEDGERSWAP", false, false, false, None, false, false, true),
        );
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let body = para_body(&root, &h, s.ledger);
            if !body.contains("LEDGERSWAP") || body.contains(LEDGER) {
                note!(format!("[REPLACE] Ledger body after replace: {body:?}"));
            }
            let snaps = store.list_snapshots(s.ledger).unwrap().len();
            if snaps != ledger_snaps_before + 1 {
                note!(format!("[REPLACE] expected one new snapshot on Ledger ({ledger_snaps_before} → {snaps})"));
            }
            // Untouched paragraphs keep their bodies.
            for n in h.iter().filter(|n| n.title == "Quay") {
                if !para_body(&root, &h, n.id).contains(QUAY) {
                    note!("[REPLACE] a `Quay` body changed".into());
                }
            }
            out.push(format!("  [REPLACE] dry run left the body alone; real run swapped it and snapshotted ({snaps} snapshot(s))"));
        }
        match crate::cli::replace::run(&root, "NOSUCHTOKEN", "x", false, false, false, Some("No Such Book"), false, true, false) {
            Ok(()) => note!("[REPLACE] an unknown --book must be refused".into()),
            Err(e) => out.push(format!("  [REPLACE] unknown book refused: {e}")),
        }

        // ---- list / outline -----------------------------------------------------
        step!("LIST", crate::cli::list::run(&root));
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let outline = crate::cli::outline::render(&h, None);
            for t in ["Harbor Lights", "Departure", "Arrival", "Interlude", "Second Book", "Dock", "Ledger"] {
                if !outline.contains(t) {
                    note!(format!("[OUTLINE] `{t}` is missing from the outline"));
                }
            }
            let filtered = crate::cli::outline::render(&h, Some("Second Book"));
            if !filtered.contains("Second Book") || filtered.contains("Harbor Lights") {
                note!("[OUTLINE] the book filter did not narrow the outline".into());
            }
            out.push("  [OUTLINE] full and filtered outlines list the tree".into());
        }

        // ---- delete: confirmation, subtree, protected ----------------------------
        match crate::cli::delete::run(&root, &departure_path, false) {
            Ok(()) => note!("[DELETE] deleting without --yes must be refused".into()),
            Err(e) => {
                if !e.to_string().contains("--yes") {
                    note!(format!("[DELETE] the refusal must mention --yes: {e}"));
                }
                out.push(format!("  [DELETE] without --yes: {e}"));
            }
        }
        let departure_files: Vec<PathBuf> = {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let departure = h.iter().find(|n| n.title == "Departure").unwrap();
            h.children_of(Some(departure.id)).iter().filter_map(|n| n.file.as_ref()).map(|rel| root.join(rel)).collect()
        };
        step!("DELETE chapter", crate::cli::delete::run(&root, &departure_path, true));
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let chapters = child_titles(&h, book_id);
            if chapters != ["Arrival", "Interlude"] {
                note!(format!("[DELETE] chapters after deleting Departure: {chapters:?}"));
            }
            for t in ["Dock", "Ledger"] {
                if h.iter().any(|n| n.title == t) {
                    note!(format!("[DELETE] `{t}` survived its chapter's deletion"));
                }
            }
            if h.iter().filter(|n| n.title == "Quay").count() != 1 {
                note!("[DELETE] the original `Quay` in Arrival must survive".into());
            }
            for f in &departure_files {
                if f.exists() {
                    note!(format!("[DELETE] body still on disk: {}", f.display()));
                }
            }
            // Snapshots deliberately outlive their paragraph: the project-wide
            // browser (Ctrl+F6) still lists them under the stored title, which
            // is the last place a deleted paragraph's text can be read back.
            let orphaned: Vec<String> = store
                .list_all_snapshots()
                .unwrap()
                .into_iter()
                .filter(|(_, snap)| snap.parent_id == s.ledger)
                .map(|(title, _)| title)
                .collect();
            if orphaned != ["Ledger"] {
                note!(format!("[DELETE] the deleted paragraph's snapshot should stay listed under its title, got {orphaned:?}"));
            }
            if store.snapshot_content(store.list_snapshots(s.ledger).unwrap()[0].id).unwrap().is_none() {
                note!("[DELETE] the surviving snapshot has no content".into());
            }
        }
        // ---- orphan snapshots: the scan names them, `snapshots prune` removes them ----
        let orphan_findings = |root: &Path| -> usize {
            let (cfg, store) = open(root);
            let h = Hierarchy::load(&store).unwrap();
            let layout = ProjectLayout::new(root);
            crate::cli::doctor_scan::scan_with_store(&store, &layout, &cfg, &h, None)
                .findings
                .iter()
                .filter(|f| f.class == crate::cli::doctor_scan::ScanClass::OrphanSnapshot)
                .count()
        };
        let before = orphan_findings(&root);
        if before == 0 {
            note!("[SNAPSHOTS] the scan must name Ledger's surviving snapshot as orphan-snapshot".into());
        }
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let listing = crate::cli::snapshots::render_list(&store, &h, true).unwrap();
            if !listing.contains("Ledger") || !listing.contains("[orphan]") || !listing.contains("prune --yes") {
                note!(format!("[SNAPSHOTS] `snapshots list --orphans` should show Ledger as an orphan:\n{listing}"));
            }
        }
        match crate::cli::snapshots::run(&root, crate::cli::SnapshotsCommand::Prune { yes: false }) {
            Ok(()) => note!("[SNAPSHOTS] prune without --yes must be refused".into()),
            Err(e) => {
                if !e.to_string().contains("--yes") {
                    note!(format!("[SNAPSHOTS] the refusal must mention --yes: {e}"));
                }
            }
        }
        if orphan_findings(&root) != before {
            note!("[SNAPSHOTS] a refused prune must delete nothing".into());
        }
        step!("SNAPSHOTS prune", crate::cli::snapshots::run(&root, crate::cli::SnapshotsCommand::Prune { yes: true }));
        {
            let (_cfg, store) = open(&root);
            if store.list_all_snapshots().unwrap().iter().any(|(_, snap)| snap.parent_id == s.ledger) {
                note!("[SNAPSHOTS] Ledger's snapshot must be gone after prune --yes".into());
            }
            if store.list_snapshots(s.quay).unwrap().is_empty() {
                note!("[SNAPSHOTS] prune must keep the snapshots of living paragraphs (Quay)".into());
            }
        }
        if orphan_findings(&root) != 0 {
            note!("[SNAPSHOTS] no orphan-snapshot finding may remain after prune".into());
        }
        out.push(format!("  [SNAPSHOTS] {before} orphan(s) scanned and listed; prune refused without --yes, pruned with it; Quay's snapshot kept"));

        let protected = {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            h.iter().find(|n| n.kind == NodeKind::Book && n.protected).map(slug_path)
        };
        match protected {
            Some(p) => match crate::cli::delete::run(&root, &p, true) {
                Ok(()) => note!(format!("[DELETE] system book `{p}` must not be deletable")),
                Err(e) => out.push(format!("  [DELETE] system book refused: {e}")),
            },
            None => note!("[DELETE] no protected book to test against".into()),
        }
        let after_scan = scan_classes(&root);
        if after_scan != clean_scan {
            note!(format!("[DELETE] doctor --scan changed after the mutations: {clean_scan:?} → {after_scan:?}"));
        }
        out.push(format!("  [DELETE] subtree and files gone, snapshots kept for the browser; scan {after_scan:?}"));

        // 3.22 — an Image node is a file (it used to be created as a directory
        // and the bytes went to the project root); an empty on-disk path is
        // refused by delete_subtree (it used to remove the project root);
        // the Help book accepts no CLI additions.
        {
            let (cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let chapter = h.get(s.quay).and_then(|q| q.parent_id).and_then(|id| h.get(id)).cloned().unwrap();
            let png: &[u8] = b"\x89PNG\r\n\x1a\n fake";
            match store.create_image_node(&cfg, &h, "Map", "png", png, Some(&chapter), crate::store::InsertPosition::End) {
                Ok(node) => {
                    match node.file.as_deref() {
                        Some(rel) => {
                            let abs = root.join(rel);
                            if !abs.is_file() {
                                note!(format!("[IMAGE] `{rel}` must be a file, found {}", if abs.is_dir() { "a directory" } else { "nothing" }));
                            } else if std::fs::read(&abs).unwrap_or_default() != png {
                                note!(format!("[IMAGE] `{rel}` must hold the image bytes"));
                            }
                            if !rel.ends_with(".png") {
                                note!(format!("[IMAGE] the on-disk name must carry the extension: `{rel}`"));
                            }
                        }
                        None => note!("[IMAGE] create_image_node must record the on-disk path".into()),
                    }
                    let stray = root.parent().map(|p| {
                        std::fs::read_dir(p).map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".tmp"))).unwrap_or(false)
                    }).unwrap_or(false);
                    if stray {
                        note!("[IMAGE] no `.tmp` may be left beside the project root".into());
                    }
                }
                Err(e) => note!(format!("[IMAGE] create_image_node failed: {e}")),
            }
            for bad in [Path::new(""), Path::new("books"), Path::new("../elsewhere"), Path::new("/tmp")] {
                if store.delete_subtree(bad, &[]).is_ok() {
                    note!(format!("[GUARD] delete_subtree must refuse `{}`", bad.display()));
                }
            }
            if !root.join("inkhaven.hjson").is_file() {
                note!("[GUARD] the project root must survive the refused deletes".into());
            }
            let help = h.iter().find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_HELP)).map(slug_path);
            match help {
                Some(hp) => {
                    if crate::cli::add::run(&root, NodeKind::Chapter, "Smuggled", Some(&hp), None, None).is_ok() {
                        note!("[HELP] `add --parent help` must be refused".into());
                    }
                    let quay_path = slug_path(h.get(s.quay).unwrap());
                    if crate::cli::paragraph::move_(&root, &quay_path, &hp).is_ok() {
                        note!("[HELP] `paragraph move … help` must be refused".into());
                    }
                    if crate::cli::paragraph::copy(&root, &quay_path, &hp).is_ok() {
                        note!("[HELP] `paragraph copy … help` must be refused".into());
                    }
                }
                None => note!("[HELP] no Help book in the seeded project".into()),
            }
            out.push("  [IMAGE/GUARD/HELP] image node is a file with the bytes; bad delete paths refused; Help book closed to add/move/copy".into());
        }

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} mutation problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}

/// `inkhaven event add / set / list / show` over a seeded project with the
/// timeline enabled: the timing edits land, the refusals hold, and the
/// paragraph's links and tags are untouched.
#[test]
#[ignore = "probe: opens a real Store; run with --ignored --nocapture"]
fn event_probe() {
    run_probe("event", |out| {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! note {
            ($msg:expr) => {{ let m: String = $msg; out.push(format!("  !! {m}")); problems.push(m); }};
        }
        use crate::cli::EventCommand;
        let s = seed(|cfg| {
            cfg.timeline.enabled = true;
            cfg.timeline.calendar.preset = "gregorian".into();
        });
        let root = s.root.clone();
        let calendar = crate::timeline::Calendar::from_config(s.cfg.timeline.calendar.clone());
        let ticks = |text: &str| calendar.parse(text).unwrap().0.ticks();
        let set = |path: &str, start: Option<&str>, end: Option<&str>, clear_end: bool, precision: Option<&str>, track: Option<&str>, clear_track: bool| {
            crate::cli::event::run(
                &root,
                EventCommand::Set {
                    path: path.to_string(),
                    start: start.map(String::from),
                    end: end.map(String::from),
                    clear_end,
                    precision: precision.map(String::from),
                    track: track.map(String::from),
                    clear_track,
                },
            )
            .map_err(|e| e.to_string())
        };

        // ---- add ---------------------------------------------------------------
        let added = crate::cli::event::run(
            &root,
            EventCommand::Add {
                title: "Storm".into(),
                start: "2026.3.10".into(),
                end: Some("2026.3.12".into()),
                precision: None,
                track: Some("main".into()),
                book_name: None,
            },
        );
        if let Err(e) = added {
            note!(format!("[ADD] {e}"));
        }
        let (storm_path, quay_path) = {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let storm = h.iter().find(|n| n.title == "Storm").expect("Storm event");
            (slug_path(storm), slug_path(h.get(s.quay).unwrap()))
        };
        let event = |root: &Path| -> crate::store::node::EventData {
            let (_cfg, store) = open(root);
            let h = Hierarchy::load(&store).unwrap();
            h.iter().find(|n| n.title == "Storm").and_then(|n| n.event.clone()).expect("Storm event metadata")
        };
        let ev = event(&root);
        if ev.start_ticks != ticks("2026.3.10") || ev.end_ticks != Some(ticks("2026.3.12")) || ev.track.as_deref() != Some("main") {
            note!(format!("[ADD] stored event {ev:?}"));
        }
        out.push(format!("  [ADD] `{storm_path}` 2026.3.10 → 2026.3.12 on track main"));

        // ---- set: end + track; start re-infers precision; clears -----------------
        if let Err(e) = set(&storm_path, None, Some("2026.3.15"), false, None, Some("side"), false) {
            note!(format!("[SET] end+track: {e}"));
        }
        let ev = event(&root);
        if ev.end_ticks != Some(ticks("2026.3.15")) || ev.track.as_deref() != Some("side") || ev.start_ticks != ticks("2026.3.10") {
            note!(format!("[SET] after --end --track: {ev:?}"));
        }
        if let Err(e) = set(&storm_path, Some("2026.3"), None, false, None, None, false) {
            note!(format!("[SET] start: {e}"));
        }
        let ev = event(&root);
        if ev.precision != crate::timeline::Precision::Month || ev.start_ticks != ticks("2026.3") {
            note!(format!("[SET] a month-shaped --start should re-infer month precision: {ev:?}"));
        }
        if let Err(e) = set(&storm_path, Some("2026.3.11"), None, false, Some("hour"), None, false) {
            note!(format!("[SET] start+precision: {e}"));
        }
        if event(&root).precision != crate::timeline::Precision::Hour {
            note!("[SET] an explicit --precision must win over inference".into());
        }
        if let Err(e) = set(&storm_path, None, None, true, None, None, true) {
            note!(format!("[SET] clears: {e}"));
        }
        let ev = event(&root);
        if ev.end_ticks.is_some() || ev.track.is_some() {
            note!(format!("[SET] --clear-end --clear-track left {ev:?}"));
        }
        out.push("  [SET] end, track, start (precision re-inferred, then explicit), clear-end, clear-track".into());

        // ---- refusals ------------------------------------------------------------
        let refusals: [(&str, Result<(), String>, &str); 5] = [
            ("nothing to change", set(&storm_path, None, None, false, None, None, false), "nothing to change"),
            ("end before start", set(&storm_path, None, Some("2026.3.1"), false, None, None, false), "before start"),
            ("unknown precision", set(&storm_path, None, None, false, Some("fortnight"), None, false), "unknown precision"),
            ("not an event", set(&quay_path, None, None, false, None, Some("x"), false), "not an event"),
            ("unknown path", set("harbor-lights/nowhere", None, None, false, None, Some("x"), false), "no node at"),
        ];
        for (label, r, needle) in refusals {
            match r {
                Ok(()) => note!(format!("[REFUSE] `{label}` must be refused")),
                Err(e) if !e.contains(needle) => note!(format!("[REFUSE] `{label}` error should mention `{needle}`: {e}")),
                Err(e) => out.push(format!("  [REFUSE] {label}: {e}")),
            }
        }
        let ev = event(&root);
        if ev.start_ticks != ticks("2026.3.11") || ev.end_ticks.is_some() {
            note!(format!("[REFUSE] a refused set must change nothing: {ev:?}"));
        }

        // ---- list / show still run; the paragraph is untouched -------------------
        for (label, cmd) in [
            ("list", EventCommand::List { book_name: None, track: None }),
            ("show", EventCommand::Show { path: storm_path.clone() }),
        ] {
            if let Err(e) = crate::cli::event::run(&root, cmd) {
                note!(format!("[{label}] {e}"));
            }
        }
        {
            let (_cfg, store) = open(&root);
            let h = Hierarchy::load(&store).unwrap();
            let storm = h.iter().find(|n| n.title == "Storm").unwrap();
            if storm.kind != NodeKind::Paragraph || !storm.linked_paragraphs.is_empty() {
                note!(format!("[SET] the event paragraph changed shape: {:?} links {:?}", storm.kind, storm.linked_paragraphs));
            }
        }
        out.push("  [LIST/SHOW] both run; the event paragraph keeps its kind and links".into());

        out.push(String::new());
        out.push(format!("PROBLEMS ({})", problems.len()));
        for p in &problems {
            out.push(format!("  - {p}"));
        }
        assert!(problems.is_empty(), "{} event problem(s):\n{}", problems.len(), problems.join("\n"));
    });
}
