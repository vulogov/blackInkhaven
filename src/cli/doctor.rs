//! `inkhaven doctor` — print a one-shot health report of the
//! inkhaven install and (when run inside a project) the current
//! project. Modelled on `brew doctor`: terse, structured, no
//! questions asked.
//!
//! Three sections, every section optional based on what's
//! discoverable:
//!
//! * **Binary** — version + Rust toolchain it was built with,
//!   typst engine summary, font count (bundled / system), package
//!   cache path + size.
//! * **Project** — when the working directory (or `--project`)
//!   resolves to an initialised inkhaven project: hierarchy
//!   shape, total word count, today's progress, last assembled
//!   PDF + its mtime.
//! * **Notes** — warnings the user might want to act on (no
//!   typst on PATH when engine=external, package cache empty,
//!   font count = 0, etc.).
//!
//! Designed to print plain text — pipe-friendly. No colour, no
//! TTY tricks.

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::error::Result;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::NodeKind;
use crate::store::Store;

/// `println!` into a report buffer.
macro_rules! pl {
    ($o:expr) => { $o.push('\n') };
    ($o:expr, $($a:tt)*) => {{ $o.push_str(&format!($($a)*)); $o.push('\n'); }};
}

/// 1.2.9+ — `inkhaven doctor --voices` — pipe-friendly
/// list of every TTS voice visible through `tts-rs`.  No
/// project context needed (this is a host-OS query),
/// hence no `project: &Path` argument.  Output format
/// for each voice (one per line):
///
///   <name>  ·  <language>  ·  <gender>
///
/// On engine-init failure (Linux without speech-dispatcher,
/// etc.) prints the error to stderr and exits with a
/// non-zero code so a wrapping shell pipeline can branch
/// on the result.
pub fn run_voices(project: &Path) -> Result<()> {
    println!("inkhaven TTS voices — v{}", env!("CARGO_PKG_VERSION"));
    println!("================================================================");
    // 3.28 VL-H — the built-in voice first: it is the default engine.
    let model_dir = Config::load_layered(&project.join("inkhaven.hjson"))
        .ok()
        .and_then(|c| c.editor.tts.local.model_dir.clone());
    let local = local_voices_report(model_dir.as_deref());
    print!("{local}");
    if !cfg!(target_os = "macos") || !std::path::Path::new("/usr/bin/say").exists() {
        if local.contains("presets:") {
            return Ok(());
        }
        eprintln!(
            "TTS unavailable: 1.2.9 ships TTS via macOS `/usr/bin/say`.  \
             Cross-platform TTS is on the roadmap."
        );
        return Err(crate::error::Error::Config(
            "TTS unavailable on this host".into(),
        ));
    }
    let voices = list_say_voices();
    if voices.is_empty() {
        eprintln!(
            "No voices reported by `say -v \"?\"`.  Open System Settings → \
             Accessibility → Spoken Content → System Voice → Manage Voices \
             and install at least one."
        );
        return Ok(());
    }
    // Stable ordering for diff-friendly output: by locale
    // then by name.
    let mut rows = voices.clone();
    rows.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    let max_name = rows.iter().map(|(n, _, _)| n.chars().count()).max().unwrap_or(0);
    let max_lang = rows.iter().map(|(_, l, _)| l.chars().count()).max().unwrap_or(0);
    println!(
        "{:name_w$}  {:lang_w$}  sample",
        "name",
        "locale",
        name_w = max_name,
        lang_w = max_lang,
    );
    println!(
        "{}  {}  ------",
        "-".repeat(max_name),
        "-".repeat(max_lang),
    );
    for (name, lang, sample) in &rows {
        println!(
            "{:name_w$}  {:lang_w$}  {}",
            name,
            lang,
            sample,
            name_w = max_name,
            lang_w = max_lang,
        );
    }
    println!();
    println!("{} voice(s) total.", rows.len());
    println!();
    println!("Set in inkhaven.hjson:");
    println!("  editor: {{ tts: {{ enabled: true, voice: \"<name fragment>\" }} }}");
    println!("The name field accepts a case-insensitive substring; entries");
    println!("with `Enhanced` or `Premium` in the name are preferred when");
    println!("multiple voices match.");
    Ok(())
}

/// 1.2.9+ — list voices via `say -v "?"`.  Returns
/// `(name, locale, sample)` tuples in the order `say`
/// produced them.
fn list_say_voices() -> Vec<(String, String, String)> {
    let output = match std::process::Command::new("/usr/bin/say")
        .arg("-v")
        .arg("?")
        .output()
    {
        Ok(o) => o,
        Err(_) => return Vec::new(),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut out = Vec::new();
    for line in stdout.lines() {
        let (head, sample) = match line.split_once("# ") {
            Some((a, b)) => (a.trim_end(), b.to_string()),
            None => (line.trim_end(), String::new()),
        };
        let mut parts: Vec<&str> = head.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let locale = parts.pop().unwrap_or("").to_string();
        let name = parts.join(" ");
        if name.is_empty() {
            continue;
        }
        out.push((name, locale, sample));
    }
    out
}

/// 1.2.9+ — emit a copy-paste-ready HJSON snippet of
/// every built-in filter-word list so users can dump
/// them into their `inkhaven.hjson` for visibility +
/// editing.  Output goes under
/// `editor.style_warnings.filter_words`.
pub fn run_filter_words_snippet() -> Result<()> {
    println!("// Paste under editor.style_warnings.filter_words:");
    println!("// (existing values stay; empty arrays already use these built-ins).");
    println!();
    println!("filter_words: {{");
    println!("  enabled: true");
    println!("  use_stemming: true");
    println!("  extra_words: []");
    println!();
    for lang in &["english", "russian", "french", "german", "spanish"] {
        let words = crate::config::built_in_filter_words(lang);
        println!("  // Lemmas — Snowball stemming catches inflections.");
        println!("  {lang}: [");
        // Two-per-line so the dump fits comfortably in a
        // terminal column.  Each entry on its own line
        // would balloon to 30+ rows per language.
        let mut buf = String::from("    ");
        for (i, w) in words.iter().enumerate() {
            if i > 0 {
                buf.push(' ');
            }
            buf.push('"');
            buf.push_str(w);
            buf.push('"');
            if buf.chars().count() > 64 {
                println!("{buf}");
                buf = String::from("    ");
            }
        }
        if buf.trim() != "" {
            println!("{buf}");
        }
        println!("  ]");
        println!();
    }
    println!("}}");
    Ok(())
}

/// 1.2.9+ — `inkhaven doctor --tts-test "<text>"`.
/// Diagnostic for the TTS pipeline.  Initialises the
/// engine, applies the project's configured voice +
/// speed, speaks the given text synchronously, and
/// reports each step on stdout so a user-reported
/// "modal flickers but no audio" can be triaged
/// without instrumenting the TUI.  Exits 0 on success.
/// Loads HJSON config if the path looks like a project;
/// falls back to defaults (Milena, speed 1.0) when no
/// inkhaven.hjson is present at `project`.
/// 3.28 VL-H — the built-in voice's presets, when its model is installed.
fn local_voices_report(model_dir: Option<&str>) -> String {
    let Some(dir) = crate::speech::model_dir(model_dir) else { return String::new() };
    if !crate::speech::missing_files(&dir).is_empty() {
        return format!(
            "built-in voice ({}): not installed — `inkhaven tts model install`\n\n",
            crate::speech::MODEL_NAME
        );
    }
    let installed = crate::speech::installed_voices(&dir);
    let defaults: Vec<String> = crate::speech::BOOK_LANGS
        .iter()
        .map(|l| format!("{l} {}", crate::speech::builtin_voice_for(l)))
        .collect();
    format!(
        "built-in voice ({}, en ru de fr es) — {}\npresets: {}\ndefaults by language: {}\n\
         Set editor.tts.voice to a preset, or editor.tts.local.voices {{ ru: \"M2\" }}.\n\n",
        crate::speech::MODEL_NAME,
        dir.display(),
        installed.join(" "),
        defaults.join(" · "),
    )
}

pub fn run_tts_test(project: &Path, text: &str) -> Result<()> {
    // 3.28 VL-H — with the built-in voice in use, test what the editor
    // actually speaks through (`inkhaven tts test`), not `say`.
    {
        let cfg = Config::load_layered(&project.join("inkhaven.hjson")).unwrap_or_default();
        let engine = crate::tui::tts::TtsEngine::resolve(&cfg.editor.tts, project);
        if cfg.editor.tts.enabled && engine.kind() == crate::tui::tts::EngineKind::Local {
            return crate::cli::tts::test_phrase(project, text, None, None)
                .map_err(|e| crate::error::Error::Config(e.to_string()));
        }
    }
    println!("inkhaven TTS test — v{}", env!("CARGO_PKG_VERSION"));
    println!("project: {}", project.display());
    println!("text:    {text:?}");

    let cfg_path = project.join("inkhaven.hjson");
    let cfg = match Config::load_layered(&cfg_path) {
        Ok(c) => {
            println!("config:  loaded from {}", cfg_path.display());
            c
        }
        Err(e) => {
            println!(
                "config:  {} (using defaults: {})",
                e,
                cfg_path.display()
            );
            Config::default()
        }
    };
    let tts_cfg = &cfg.editor.tts;
    println!(
        "config:  enabled={} voice={:?} speed={}",
        tts_cfg.enabled, tts_cfg.voice, tts_cfg.speed,
    );

    // Platform gate.
    print!("[1/3] platform ... ");
    if !cfg!(target_os = "macos") {
        println!("FAIL — not macOS");
        return Err(crate::error::Error::Config(
            "TTS is macOS-only in 1.2.9".into(),
        ));
    }
    if !std::path::Path::new("/usr/bin/say").exists() {
        println!("FAIL — /usr/bin/say not found");
        return Err(crate::error::Error::Config(
            "/usr/bin/say not found".into(),
        ));
    }
    println!("macOS + /usr/bin/say OK");

    // Voice pick.
    print!("[2/3] pick voice ... ");
    let voices = list_say_voices();
    let needle = tts_cfg.voice.to_lowercase();
    let pick = voices
        .iter()
        .filter(|(n, _, _)| n.to_lowercase().contains(&needle))
        .max_by_key(|(n, _, _)| {
            let lc = n.to_lowercase();
            let enhanced = lc.contains("enhanced") || lc.contains("premium");
            (enhanced as u8, isize::MAX - n.chars().count() as isize)
        })
        .map(|(n, _, _)| n.clone());
    let voice = pick.clone().unwrap_or_else(|| "(system default)".to_string());
    println!("{voice}");

    // Speak via subprocess.  Each round is a fresh
    // `say` process, so engine-reuse bugs don't apply.
    // Run two rounds back-to-back to confirm.
    let wpm = ((180.0 * tts_cfg.speed.max(0.1)).round() as i32).clamp(80, 400);
    println!("[3/3] spawn say (twice, back-to-back at {wpm} wpm):");

    let speak = |label: &str| -> std::io::Result<()> {
        let start = std::time::Instant::now();
        print!("         {label}: spawn ... ");
        let mut cmd = std::process::Command::new("/usr/bin/say");
        if let Some(v) = &pick {
            cmd.arg("-v").arg(v);
        }
        cmd.arg("-r").arg(wpm.to_string());
        cmd.stdin(std::process::Stdio::piped());
        cmd.stdout(std::process::Stdio::null());
        cmd.stderr(std::process::Stdio::null());
        let mut child = cmd.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            stdin.write_all(text.as_bytes())?;
        }
        let status = child.wait()?;
        println!(
            "exit={} elapsed={:.2}s",
            status.code().unwrap_or(-1),
            start.elapsed().as_secs_f32(),
        );
        Ok(())
    };
    if let Err(e) = speak("round 1") {
        eprintln!("         round 1 spawn FAIL: {e}");
        return Err(crate::error::Error::Config(
            "TTS subprocess failed".into(),
        ));
    }
    if let Err(e) = speak("round 2") {
        eprintln!("         round 2 spawn FAIL: {e}");
        return Err(crate::error::Error::Config(
            "TTS subprocess failed".into(),
        ));
    }

    println!();
    println!("Both rounds should have produced audible audio.");
    println!("If round 1 played but round 2 didn't, the issue is");
    println!("audio device state — try System Settings → Sound →");
    println!("Output and verify the active device.");
    Ok(())
}

/// `inkhaven doctor` — print [`report`].
pub fn run(project: &Path) -> Result<()> {
    print!("{}", report(project)?);
    Ok(())
}

/// The doctor's report as one string (pure apart from reading the project), so
/// the probe can pin what it says.
pub fn report(project: &Path) -> Result<String> {
    let mut out = String::new();
    let out = &mut out;
    pl!(out, "inkhaven doctor — v{}", env!("CARGO_PKG_VERSION"));
    pl!(out, "================================================================");
    pl!(out);

    // ── Binary ────────────────────────────────────────────────
    section(out, "Binary");
    kv(out, "version", env!("CARGO_PKG_VERSION"));
    kv(out, "description", env!("CARGO_PKG_DESCRIPTION"));
    kv(out, "rust-version (min)", env!("CARGO_PKG_RUST_VERSION"));
    kv(out, "repository", env!("CARGO_PKG_REPOSITORY"));
    pl!(out);

    // The engine summary needs a config. Outside-of-project
    // contexts get the compiled defaults; inside-project gets
    // the user's HJSON. Either way the report is meaningful.
    let layout = ProjectLayout::new(project);
    let cfg_opt = if layout.is_initialized() {
        match Config::load_layered(&layout.config_path()) {
            Ok(c) => Some(c),
            Err(e) => {
                pl!(out, "  config-load: ERROR {e}");
                None
            }
        }
    } else {
        None
    };
    let cfg_for_engine = cfg_opt.clone().unwrap_or_default();

    section(out, "Typst engine");
    kv(out, "engine", &crate::typst_compile::engine_summary(&cfg_for_engine));
    kv(
                out,
        "external typst path",
        &crate::typst_compile::typst_external_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "NOT FOUND on PATH".to_owned()),
    );
    kv(
                out,
        "bundle_fonts (HJSON)",
        &cfg_for_engine.typst_compile.bundle_fonts.to_string(),
    );
    kv(
                out,
        "use_system_fonts (HJSON)",
        &cfg_for_engine.typst_compile.use_system_fonts.to_string(),
    );
    kv(
                out,
        "packages_enabled (HJSON)",
        &cfg_for_engine.typst_compile.packages_enabled.to_string(),
    );
    kv(
                out,
        "semantic_diagnostics (HJSON)",
        &cfg_for_engine.typst_compile.semantic_diagnostics.to_string(),
    );
    pl!(out);

    section(out, "Package cache");
    if let Some(cache) = default_package_cache_path() {
        kv(out, "path", &cache.display().to_string());
        let (count, bytes) = dir_count_size(&cache);
        kv(out, "entries", &count.to_string());
        kv(out, "size", &humanise_bytes(bytes));
    } else {
        pl!(out, "  (platform default unknown — no `cache_dir`)");
    }
    pl!(out);

    // ── Project ───────────────────────────────────────────────
    section(out, "Project");
    kv(out, "root", &project.display().to_string());
    if !layout.is_initialized() {
        pl!(out, "  status: not an inkhaven project (no inkhaven.hjson)");
        pl!(out);
    } else {
        kv(out, "status", "initialised");
        kv(out, "config", &layout.config_path().display().to_string());
        kv(out, "metadata.db", &layout.metadata_db_path().display().to_string());
        kv(out, "vectors/", &layout.vecstore_path().display().to_string());
        kv(out, "books/", &layout.books_path().display().to_string());

        // Walk the hierarchy — paragraph + word counts. Word
        // counts come from each node's persisted `word_count`
        // field (kept fresh by save / reindex), so this is a
        // pure metadata read; no need to slurp file bodies.
        if let Some(cfg) = cfg_opt.as_ref() {
            match Store::open(layout.clone(), cfg) {
                Ok(store) => match Hierarchy::load(&store) {
                    Ok(hierarchy) => {
                        let mut paragraphs = 0usize;
                        let mut user_paragraphs = 0usize;
                        let mut user_books = 0usize;
                        let mut system_books = 0usize;
                        let mut total_words: u64 = 0;
                        for (n, _) in hierarchy.flatten() {
                            match n.kind {
                                NodeKind::Book => {
                                    if n.system_tag.is_some() {
                                        system_books += 1;
                                    } else {
                                        user_books += 1;
                                    }
                                }
                                NodeKind::Paragraph => {
                                    paragraphs += 1;
                                    let in_system = hierarchy
                                        .ancestors(n)
                                        .into_iter()
                                        .any(|a| {
                                            a.kind == NodeKind::Book
                                                && a.system_tag.is_some()
                                        });
                                    if !in_system {
                                        user_paragraphs += 1;
                                        total_words += n.word_count;
                                    }
                                }
                                _ => {}
                            }
                        }
                        kv(out, "user books", &user_books.to_string());
                        kv(out, "system books", &system_books.to_string());
                        kv(out, "paragraphs (total)", &paragraphs.to_string());
                        kv(out, "paragraphs (user)", &user_paragraphs.to_string());
                        kv(
                out,
                            "words (user paragraphs)",
                            &total_words.to_string(),
                        );
                    }
                    Err(e) => {
                        pl!(out, "  hierarchy: ERROR {e}");
                    }
                },
                Err(e) => {
                    pl!(out, "  store: ERROR {e}");
                }
            }
        } else {
            pl!(out, "  (no config loaded — skipping hierarchy walk)");
        }
        pl!(out);
    }

    // ── Project scan (3.22) ──────────────────────────────────
    // The same scanner as `inkhaven doctor --scan`, summarised: counts per
    // severity and per class, so the plain report shows store ↔ disk
    // problems without a second invocation. `--scan` lists each finding;
    // `--autofix` repairs the repairable ones.
    let mut scan_notes: Vec<String> = Vec::new();
    if layout.is_initialized() {
        if let Some(cfg) = cfg_opt.as_ref() {
            section(out, "Project scan");
            match Store::open(layout.clone(), cfg) {
                Ok(store) => match Hierarchy::load(&store) {
                    Ok(hierarchy) => {
                        use crate::cli::doctor_scan::{scan_with_store, ScanSeverity};
                        let scan = scan_with_store(&store, &layout, cfg, &hierarchy, None);
                        let critical = scan.count_at_or_above(ScanSeverity::Critical);
                        let warnings = scan.count_at_or_above(ScanSeverity::Warning) - critical;
                        let infos = scan.findings.len() - critical - warnings;
                        kv(out, "findings", &scan.findings.len().to_string());
                        kv(out, "critical", &critical.to_string());
                        kv(out, "warning", &warnings.to_string());
                        kv(out, "info", &infos.to_string());
                        let mut per_class: std::collections::BTreeMap<&str, usize> = Default::default();
                        for f in &scan.findings {
                            *per_class.entry(f.class.slug()).or_default() += 1;
                        }
                        for (class, n) in &per_class {
                            kv(out, &format!("  {class}"), &n.to_string());
                        }
                        if critical + warnings > 0 {
                            scan_notes.push(format!(
                                "the project scan found {critical} critical and {warnings} warning finding(s) — \
                                 run `inkhaven doctor --scan` to list them and `inkhaven doctor --autofix` \
                                 to repair the repairable classes."
                            ));
                        }
                    }
                    Err(e) => pl!(out, "  scan: ERROR {e}"),
                },
                Err(e) => pl!(out, "  scan: ERROR {e}"),
            }
            pl!(out);
        }
    }

    // ── Scripting (3.22) ──────────────────────────────────────
    // Hooks and Script nodes run only in a trusted project; an untrusted
    // one silently defines nothing, which looks exactly like a broken hook.
    let mut scripting_notes: Vec<String> = Vec::new();
    if let Some(cfg) = cfg_opt.as_ref() {
        section(out, "Scripting");
        let outcome = crate::scripting::trust_decision(&cfg.scripting, &layout.root);
        let outcome_label = match outcome {
            crate::scripting::TrustOutcome::Trusted => "trusted — bootstrap and Script nodes run",
            crate::scripting::TrustOutcome::PendingOptIn => "pending opt-in — bootstrap and Script nodes do NOT run",
            crate::scripting::TrustOutcome::Deny => "deny — bootstrap and Script nodes do NOT run",
        };
        kv(out, "trust", outcome_label);
        kv(out, "trust_decision (HJSON)", &cfg.scripting.trust_decision);
        // 3.23 — privileged keys the (untrusted) project set and the loader
        // dropped. Empty is the normal case; a list means inkhaven.hjson is
        // asking for more than an unaudited project gets.
        if cfg.quarantined.is_empty() {
            kv(out, "quarantined keys", "none");
        } else {
            kv(out, "quarantined keys", &cfg.quarantined.len().to_string());
            for q in &cfg.quarantined {
                pl!(out, "      · {q}");
            }
            scripting_notes.push(format!(
                "inkhaven.hjson sets {} privileged key(s) this project is not trusted to set; they are                  ignored. {}",
                cfg.quarantined.len(),
                crate::project_trust::REMEDY
            ));
        }
        let bootstrap = cfg.scripting.bootstrap.trim();
        let hooks_in_bootstrap = bootstrap.matches("\"hook.").count();
        kv(
            out,
            "bootstrap",
            &if bootstrap.is_empty() {
                "none".to_string()
            } else {
                format!("{} line(s), {hooks_in_bootstrap} hook registration(s)", bootstrap.lines().count())
            },
        );
        let scripts = if layout.is_initialized() {
            Store::open(layout.clone(), cfg)
                .ok()
                .and_then(|s| s.count_nodes_of_kind(NodeKind::Script).ok())
                .unwrap_or(0)
        } else {
            0
        };
        kv(out, "Script nodes", &scripts.to_string());
        if (hooks_in_bootstrap > 0 || scripts > 0)
            && !matches!(outcome, crate::scripting::TrustOutcome::Trusted)
        {
            scripting_notes.push(format!(
                "the project defines {hooks_in_bootstrap} hook(s) in the bootstrap and has {scripts} Script \
                 node(s), but trust is {} — none of it runs, so every hook silently does nothing. \
                 Run `inkhaven trust --grant` once you have audited the code.",
                match outcome {
                    crate::scripting::TrustOutcome::Deny => "deny",
                    _ => "pending opt-in",
                }
            ));
        }
        pl!(out);
    }

    // ── AI providers (3.22) ───────────────────────────────────
    // The same table as `inkhaven ai --resolve`: which provider a request
    // would use, its target and whether its key is set — no token spent.
    if let Some(cfg) = cfg_opt.as_ref() {
        section(out, "AI providers");
        match crate::ai::AiClient::from_config(&cfg.llm) {
            Ok(ai) => {
                for line in crate::cli::ai::resolve_report(&ai, &cfg.llm, None).lines() {
                    pl!(out, "  {line}");
                }
            }
            Err(e) => pl!(out, "  ai client: ERROR {e}"),
        }
        pl!(out);
    }

    // ── Progress (3.22) ───────────────────────────────────────
    // Streak and goals health from progress.db. The writing streak read 0 for
    // months before 3.22 and nothing surfaced it; this section is where the
    // next silent progress bug becomes visible. Read-only, same day boundary
    // as the editor.
    let mut progress_notes: Vec<String> = Vec::new();
    if layout.is_initialized() {
        if let Some(cfg) = cfg_opt.as_ref() {
            section(out, "Progress");
            let db = layout.root.join("progress.db");
            if !db.is_file() {
                pl!(out, "  progress.db: none yet (the editor creates it on its first save)");
            } else {
                crate::dayclock::set_boundary(cfg.goals.day_boundary);
                let opened = crate::progress::store::ProgressStore::open(&db)
                    .map_err(|e| e.to_string())
                    .and_then(|p| Store::open(layout.clone(), cfg).map(|s| (p, s)).map_err(|e| e.to_string()))
                    .and_then(|(p, s)| Hierarchy::load(&s).map(|h| (p, h)).map_err(|e| e.to_string()));
                match opened {
                    Err(e) => pl!(out, "  progress: ERROR {e}"),
                    Ok((progress, hierarchy)) => {
                        let live = crate::cli::goals::live_totals(&layout, &hierarchy);
                        match crate::progress::aggregates::build_snapshot(&progress, &cfg.goals, &live) {
                            Err(e) => pl!(out, "  snapshot: ERROR {e}"),
                            Ok(snap) => {
                                kv(out, "today", &crate::dayclock::today_key());
                                let goal = match snap.project.daily_goal {
                                    Some(g) => format!("{} / {g} words", snap.project.today_words),
                                    None => format!("{} words (no goals.daily_words)", snap.project.today_words),
                                };
                                kv(out, "today's words", &goal);
                                let today = crate::dayclock::today_days();
                                let baseline = progress
                                    .baseline_for(today, crate::progress::store::PROJECT_SCOPE_BOOK_ID)
                                    .ok()
                                    .flatten();
                                kv(
                                    out,
                                    "today's baseline",
                                    &match baseline {
                                        Some(b) => format!("captured ({b} words at day start)"),
                                        None => "missing — today's words read 0 until the editor opens today".to_string(),
                                    },
                                );
                                kv(
                                    out,
                                    "streak",
                                    &format!(
                                        "{} day(s) · best {} · grace {}/{} per week",
                                        snap.streak.days, snap.streak.best, snap.streak.grace_used, snap.streak.grace_per_week
                                    ),
                                );
                                let writing_days = progress.writing_days_recent(30).map(|d| d.len()).unwrap_or(0);
                                kv(out, "writing days (30d)", &writing_days.to_string());
                                let (events, newest) = progress.event_summary().unwrap_or((0, None));
                                let age = newest
                                    .map(|ts| {
                                        let secs = (crate::dayclock::now_secs() - ts).max(0);
                                        if secs < 3600 {
                                            format!("{}m ago", secs / 60)
                                        } else if secs < 86_400 {
                                            format!("{}h ago", secs / 3600)
                                        } else {
                                            format!("{}d ago", secs / 86_400)
                                        }
                                    })
                                    .unwrap_or_else(|| "never".to_string());
                                kv(out, "events", &format!("{events} · last {age}"));
                                let saves_today = progress.saves_since(crate::dayclock::today_start_secs()).unwrap_or(0);
                                if saves_today > 0 && baseline.is_none() {
                                    progress_notes.push(format!(
                                        "{saves_today} save(s) were recorded today but no baseline exists for today, so today's                                          words and the heatmap read 0 for the day. Reopening the editor captures it;                                          before 3.22 an editor left open past midnight never did."
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            pl!(out);
        }
    }

    // ── Research (3.23 RESRCH-LOOP) ───────────────────────────
    // The corpus and its link to the prose: how many facts, how many paragraphs
    // cite one, and how many make a checkable claim and cite none. Deterministic.
    if layout.is_initialized() {
        if let Some(cfg) = cfg_opt.as_ref() {
            section(out, "Research");
            let opened = Store::open(layout.clone(), cfg)
                .map_err(|e| e.to_string())
                .and_then(|s| Hierarchy::load(&s).map(|h| (s, h)).map_err(|e| e.to_string()));
            match opened {
                Err(e) => pl!(out, "  research: ERROR {e}"),
                Ok((store, h)) => {
                    use crate::research::manuscript as ms;
                    use crate::storage::edge_store::{EdgeKind, EndpointRef};
                    match ms::facts_book(&h) {
                        None => pl!(out, "  Facts book: none yet (`inkhaven research` starts the corpus)"),
                        Some(book) => {
                            let facts = h
                                .collect_subtree(book)
                                .into_iter()
                                .filter(|id| h.get(*id).is_some_and(|n| n.kind == NodeKind::Paragraph))
                                .count();
                            kv(out, "facts", &facts.to_string());
                            let links = store
                                .edges_of_kind(EdgeKind::Cites)
                                .map(|v| {
                                    v.iter()
                                        .filter(|e| {
                                            matches!(e.src, EndpointRef::Node(_))
                                                && matches!(e.dst, EndpointRef::Node(d) if ms::is_fact(&h, d))
                                        })
                                        .count()
                                })
                                .unwrap_or(0);
                            kv(out, "paragraph → fact links", &links.to_string());
                            let changed = ms::stale_links(&store, &layout, &h).map(|v| v.len()).unwrap_or(0);
                            kv(
                                out,
                                "  … whose paragraph changed",
                                &format!("{changed}{}", if changed > 0 { "  (inkhaven research --stale)" } else { "" }),
                            );
                            let ctx = ms::ClaimContext::build(&store, &layout, &h, cfg);
                            let mut with_claims = 0usize;
                            let mut unsupported = 0usize;
                            for book in ms::user_books(&h) {
                                if let Ok(rows) = ms::claim_rows(&store, &layout, &h, &ctx, book) {
                                    with_claims += rows.len();
                                    unsupported += rows.iter().filter(|r| r.cited == 0).count();
                                }
                            }
                            kv(out, "paragraphs with claims", &with_claims.to_string());
                            kv(
                                out,
                                "  … citing no fact",
                                &format!(
                                    "{unsupported}{}",
                                    if unsupported > 0 { "  (inkhaven research --unsupported all)" } else { "" }
                                ),
                            );
                            // 3.24 ANSWER-F — the gate that turns these into exit codes.
                            kv(out, "health gate", "inkhaven research --check [--max-unsupported N --max-stale N --max-dead N --max-contradictions N]");
                        }
                    }
                }
            }
            pl!(out);
        }
    }

    // ── Notes ─────────────────────────────────────────────────
    section(out, "Notes");
    let mut notes: Vec<String> = Vec::new();
    if !cfg_for_engine.typst_compile.use_inprocess_engine()
        && crate::typst_compile::typst_external_path().is_none()
    {
        notes.push(
            "engine = external but `typst` is NOT on PATH — Ctrl+B B / O will fail. \
             Install Typst from typst.app/docs/install, or set \
             typst_compile.engine = \"inprocess\" in inkhaven.hjson."
                .into(),
        );
    }
    if !cfg_for_engine.typst_compile.bundle_fonts
        && !cfg_for_engine.typst_compile.use_system_fonts
    {
        notes.push(
            "engine has BOTH bundle_fonts AND use_system_fonts disabled — the in-process \
             compiler will report `font not found` for every manuscript. Enable one of them."
                .into(),
        );
    }
    notes.extend(scan_notes);
    notes.extend(scripting_notes);
    notes.extend(progress_notes);
    if notes.is_empty() {
        pl!(out, "  no warnings");
    } else {
        for n in notes {
            // Soft-wrap at 76 cols so paragraph hints stay readable on
            // an 80-col terminal.
            print_wrapped(out, "  ⚠ ", "    ", &n, 76);
        }
    }
    pl!(out);

    Ok(std::mem::take(out))
}

fn section(out: &mut String, title: &str) {
    pl!(out, "─── {title} ───");
}

fn kv(out: &mut String, key: &str, value: &str) {
    pl!(out, "  {key:32} {value}");
}

fn print_wrapped(out: &mut String, first_prefix: &str, cont_prefix: &str, text: &str, width: usize) {
    let mut current = String::new();
    let mut first_line = true;
    for word in text.split_whitespace() {
        let prefix_len = if first_line {
            first_prefix.len()
        } else {
            cont_prefix.len()
        };
        if current.is_empty() {
            current.push_str(word);
        } else if current.len() + 1 + word.len() + prefix_len <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            if first_line {
                pl!(out, "{first_prefix}{current}");
                first_line = false;
            } else {
                pl!(out, "{cont_prefix}{current}");
            }
            current = word.to_owned();
        }
    }
    if !current.is_empty() {
        if first_line {
            pl!(out, "{first_prefix}{current}");
        } else {
            pl!(out, "{cont_prefix}{current}");
        }
    }
}

fn default_package_cache_path() -> Option<PathBuf> {
    typst_kit::package::default_package_cache_path()
}

fn dir_count_size(root: &Path) -> (u64, u64) {
    if !root.is_dir() {
        return (0, 0);
    }
    let mut count = 0u64;
    let mut bytes = 0u64;
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let it = match std::fs::read_dir(&d) {
            Ok(it) => it,
            Err(_) => continue,
        };
        for entry in it.flatten() {
            let path = entry.path();
            match entry.metadata() {
                Ok(m) if m.is_file() => {
                    count += 1;
                    bytes += m.len();
                }
                Ok(m) if m.is_dir() => {
                    stack.push(path);
                }
                _ => {}
            }
        }
    }
    (count, bytes)
}

fn humanise_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut idx = 0;
    while value >= 1024.0 && idx + 1 < UNITS.len() {
        value /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[idx])
    }
}
