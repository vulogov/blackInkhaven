//! 1.2.17+ T.7 — `inkhaven tts …` subcommand family.
//!
//! Headless management of the Piper TTS stack.  Every
//! subcommand mirrors a TUI surface so projects can be
//! managed from scripts, CI gates, and remote-shell
//! sessions:
//!
//!   * `tts engine` — engine resolution + readiness
//!     (mirrors the status-bar chip).
//!   * `tts binary status / download` — Piper binary
//!     management (mirrors the lazy resolution +
//!     auto-download flow from the engine).
//!   * `tts voice list / download / remove` —
//!     per-voice CRUD (mirrors `Ctrl+B Shift+V`).
//!   * `tts catalog refresh` — voice catalog cache
//!     reset.
//!   * `tts test "<phrase>"` — cross-platform synth +
//!     playback diagnostic.
//!
//! Each subcommand loads the project's HJSON config
//! (falling back to defaults when the project doesn't
//! have one), runs through the same building blocks
//! the engine uses at runtime, and prints a stable
//! line-oriented summary suitable for grep / awk
//! piping.
//!
//! ## Test factoring
//!
//! Output is built by pure `format_*` functions so the
//! test suite can assert exact rendering without
//! touching the filesystem or the network.  Filesystem
//! + subprocess side effects are exercised through
//! integration-flavoured tests that pre-populate
//! voices_dir + run the subcommand against fake-piper
//! binaries.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::config::{Config, TtsConfig};
use crate::tui::piper::binary::{
    self, Platform,
};
use crate::tui::piper::catalog::{
    Catalog, CatalogFile, VoiceMeta, CATALOG_FILENAME,
};
use crate::tui::piper::download::{
    self, curl_get_json, curl_get_to_file,
};
use crate::tui::piper::lru::LruIndex;
use crate::tui::piper::voice::{
    self, ensure_voice_downloaded, voice_files_for, voice_files_present,
};
use crate::tui::piper::PiperUnavailable;

use super::{
    TtsBinarySubcommand, TtsCatalogSubcommand, TtsCommand, TtsModelSubcommand,
    TtsVoiceSubcommand,
};

pub fn run(project: &Path, cmd: TtsCommand) -> Result<()> {
    // 3.28 VL-I — the Piper binary, voice and catalog commands still work,
    // with a notice; they leave in 3.29.
    if matches!(cmd, TtsCommand::Binary(_) | TtsCommand::Voice(_) | TtsCommand::Catalog(_)) {
        eprintln!("note: {}", crate::tui::tts::PIPER_DEPRECATED);
    }
    match cmd {
        TtsCommand::Engine => engine_status(project),
        TtsCommand::Binary(TtsBinarySubcommand::Status) => {
            binary_status(project)
        }
        TtsCommand::Binary(TtsBinarySubcommand::Download) => {
            binary_download(project)
        }
        TtsCommand::Voice(TtsVoiceSubcommand::List { filter, downloaded }) => {
            voice_list(project, filter.as_deref(), downloaded)
        }
        TtsCommand::Voice(TtsVoiceSubcommand::Download { name }) => {
            voice_download(project, &name)
        }
        TtsCommand::Voice(TtsVoiceSubcommand::Remove { name }) => {
            voice_remove(project, &name)
        }
        TtsCommand::Catalog(TtsCatalogSubcommand::Refresh) => {
            catalog_refresh(project)
        }
        TtsCommand::Model(TtsModelSubcommand::Install { yes }) => model_install(project, yes),
        TtsCommand::Model(TtsModelSubcommand::Status { verify }) => model_status(project, verify),
        TtsCommand::Model(TtsModelSubcommand::Remove { yes }) => model_remove(project, yes),
        TtsCommand::Test { phrase, voice, output } => {
            test_phrase(project, &phrase, voice.as_deref(), output.as_deref())
        }
        TtsCommand::Encode { input, output, bitrate, vbr } => super::tts_convert::encode(&input, output.as_deref(), bitrate, vbr),
        TtsCommand::Convert { input, output, lang, voice, format, single, split, split_regex, resume, dry_run, rate, bitrate, vbr } => {
            super::tts_convert::run(
                project,
                &super::tts_convert::Args {
                    input,
                    output,
                    lang,
                    voice,
                    format,
                    single,
                    split,
                    split_regex,
                    resume,
                    dry_run,
                    rate,
                    bitrate,
                    vbr,
                },
            )
        }
        TtsCommand::Stress { target, text, json } => stress_report(project, target.as_deref(), text.as_deref(), json),
    }
}

// ── 3.28 VL-E — Russian stress report ────────────────

/// Words with their counts, most frequent first, then alphabetical.
fn by_frequency(words: &[String]) -> Vec<(String, usize)> {
    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for w in words {
        *counts.entry(w.as_str()).or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = counts.into_iter().map(|(w, n)| (w.to_string(), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

fn stress_report(project: &Path, target: Option<&str>, text: Option<&str>, json: bool) -> Result<()> {
    use crate::speech::aloud::{build, Citations, Options};
    let cfg = load_config(project);
    let dir = model_dir_for(project)?;
    let stress = crate::speech::stress::Stress::load(&dir)
        .map_err(|e| anyhow::anyhow!(e))?
        .ok_or_else(|| anyhow::anyhow!("the Russian stress dictionary is not installed in {}; run `inkhaven tts model install`", dir.display()))?;
    let book_lang = crate::speech::book_language(&cfg.language);
    let fallback = book_lang.unwrap_or(&cfg.editor.tts.local.fallback_language).to_string();
    // (label, source text)
    let mut sources: Vec<(String, String)> = Vec::new();
    let say;
    if let Some(t) = text {
        sources.push(("--text".into(), t.to_string()));
        say = project_say(project, &cfg);
    } else {
        let target = target.ok_or_else(|| anyhow::anyhow!("give a slug path (`.` for every book) or --text"))?;
        let layout = crate::project::ProjectLayout::new(project);
        layout.require_initialized()?;
        let store = crate::store::Store::open(layout.clone(), &cfg)?;
        let h = crate::store::hierarchy::Hierarchy::load(&store)?;
        say = Some(crate::speech::say::Say::from_project(&store, &h)).filter(|s| !s.is_empty());
        let roots: Vec<uuid::Uuid> = if target.trim() == "." {
            h.children_of(None)
                .into_iter()
                .filter(|n| n.kind == crate::store::node::NodeKind::Book && n.system_tag.is_none())
                .map(|n| n.id)
                .collect()
        } else {
            vec![h.find_by_path(target).ok_or_else(|| anyhow::anyhow!("no node at path {target:?}"))?.id]
        };
        for root in roots {
            for id in h.collect_subtree(root) {
                let Some(node) = h.get(id) else { continue };
                if node.kind != crate::store::node::NodeKind::Paragraph {
                    continue;
                }
                let bytes = store.get_content(id)?.unwrap_or_default();
                sources.push((h.slug_path(node), String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    let opts = Options {
        // Project prose is in the book's language; free text is detected.
        lang: if text.is_some() { None } else { book_lang },
        fallback_lang: &fallback,
        citations: Citations::Silent,
        expand: true,
        segments: true,
        say: say.as_ref(),
    };
    let mut paragraphs = Vec::new();
    let (mut unknown, mut homographs) = (Vec::new(), Vec::new());
    for (label, body) in &sources {
        let aloud = build(body, &opts, None);
        // Only the Russian parts are marked (a German span inside is not).
        let mut marked = String::new();
        let mut any_ru = false;
        for (lang, part) in crate::speech::split_lang(&aloud.text, aloud.lang) {
            if lang == "ru" {
                any_ru = true;
                let m = stress.mark(&part);
                unknown.extend(m.unknown);
                homographs.extend(m.homographs);
                marked.push_str(&m.text);
            } else {
                marked.push_str(&part);
            }
        }
        if !any_ru || marked.trim().is_empty() {
            continue;
        }
        paragraphs.push((label.clone(), marked));
    }
    let (unknown, homographs) = (by_frequency(&unknown), by_frequency(&homographs));
    if json {
        let list = |v: &[(String, usize)]| {
            v.iter().map(|(w, n)| serde_json::json!({"word": w, "count": n})).collect::<Vec<_>>()
        };
        let out = serde_json::json!({
            "paragraphs": paragraphs.iter().map(|(p, t)| serde_json::json!({"path": p, "text": t})).collect::<Vec<_>>(),
            "unknown": list(&unknown),
            "homographs": list(&homographs),
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    if paragraphs.is_empty() {
        println!("no Russian prose there");
        return Ok(());
    }
    for (label, t) in &paragraphs {
        println!("── {label}\n{t}\n");
    }
    let show = |title: &str, v: &[(String, usize)], hint: &str| {
        if v.is_empty() {
            println!("{title}: none");
            return;
        }
        println!("{title} ({} distinct) — {hint}:", v.len());
        for (w, n) in v.iter().take(50) {
            println!("  {w:<24} ×{n}");
        }
        if v.len() > 50 {
            println!("  … and {} more (--json lists all)", v.len() - 50);
        }
    };
    show("unknown words", &unknown, "the voice guesses their stress; mark them with U+0301 in the prose");
    show("homographs", &homographs, "the dictionary's default reading was used; mark the ones it gets wrong");
    println!("\n{} word forms in the dictionary; the marks are used for speech only, never written to the manuscript.", stress.len());
    Ok(())
}

// ── engine status ────────────────────────────────────

fn engine_status(project: &Path) -> Result<()> {
    let cfg = load_config(project);
    let tts_cfg = &cfg.editor.tts;

    let status = format_engine_status(tts_cfg, project);
    print!("{status}");
    // 3.28 VL-H — what the local voice will do: the voice per language,
    // the model settings, the Russian passes and where the sound goes.
    if status.contains("effective backend: Local") {
        if let Some(dir) = crate::speech::model_dir(tts_cfg.local.model_dir.as_deref()) {
            print!("\n{}", format_local_details(&cfg, &dir, &playback_device()));
        }
    }
    Ok(())
}

/// The default output device, as the read-aloud player will open it.
fn playback_device() -> String {
    use rodio::cpal::traits::{DeviceTrait, HostTrait};
    let host = rodio::cpal::default_host();
    match host.default_output_device() {
        Some(d) => format!("{} ({})", d.name().unwrap_or_else(|_| "unnamed device".into()), host.id().name()),
        None => "none — read-aloud will report no audio device; save-as-audio and `tts convert` still work".into(),
    }
}

/// 3.28 VL-H — the local engine's settings, resolved.
pub(crate) fn format_local_details(cfg: &crate::config::Config, dir: &Path, device: &str) -> String {
    let t = &cfg.editor.tts;
    let l = &t.local;
    let mut out = String::new();
    let book = crate::speech::book_language(&cfg.language);
    let voice = match crate::speech::preset(&t.voice) {
        Some(v) => format!("{v} (editor.tts.voice, every language)"),
        None => {
            let per: Vec<String> = crate::speech::BOOK_LANGS
                .iter()
                .map(|lang| format!("{lang} {}", crate::speech::voice_for("", lang, &l.voices)))
                .collect();
            format!("by language — {}", per.join(" · "))
        }
    };
    out.push_str(&format!("voice:        {voice}\n"));
    for (slug, v) in &l.book_voices {
        out.push_str(&format!("book voice:   {slug} → {v}\n"));
    }
    out.push_str(&format!(
        "language:     {} (fallback {})\n",
        book.map(|b| format!("{b}, from the project")).unwrap_or_else(|| "detected per paragraph".into()),
        l.fallback_language
    ));
    out.push_str(&format!(
        "model:        {} threads · {} steps · {:.2}s between sentences · unload after {}\n",
        crate::speech::model::clamp_threads(l.threads),
        l.steps,
        l.pause_secs,
        if l.idle_unload_secs == 0 { "never".to_string() } else { format!("{}s idle", l.idle_unload_secs) }
    ));
    let dict = dir.join("stress").join("ru");
    let stress = if !l.russian_stress {
        "off (editor.tts.local.russian_stress)".to_string()
    } else if dict.is_dir() {
        format!("on — dictionary in {}{}", dict.display(), if l.russian_phonetic { " · numbers as said" } else { "" })
    } else {
        "on, but the dictionary is not installed (`inkhaven tts model install`)".to_string()
    };
    out.push_str(&format!("russian:      {stress}\n"));
    out.push_str(&format!("playback:     {device}\n"));
    out
}

/// Pure formatter so tests can assert the output
/// shape without resolving a real engine.
pub(crate) fn format_engine_status(
    cfg: &TtsConfig,
    project: &Path,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("inkhaven TTS engine — v{}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("project:      {}\n", project.display()));
    out.push_str(&format!("master switch: {}\n", if cfg.enabled { "enabled" } else { "disabled" }));
    out.push_str(&format!("requested:    tts.engine = {:?}\n", cfg.engine));
    out.push_str(&format!("voice:        {}\n", cfg.voice));
    out.push_str(&format!("speed:        {}\n", cfg.speed));

    if !cfg.enabled {
        out.push_str("\n→ effective backend: disabled (master switch off)\n");
        return out;
    }

    // 3.28 VL-A — the in-process voice.
    let engine = cfg.engine.trim().to_ascii_lowercase();
    match crate::speech::model_dir(cfg.local.model_dir.as_deref()) {
        Some(dir) => {
            let missing = crate::speech::missing_files(&dir);
            out.push_str(&format!(
                "local model:  {} ({}@{}) — {}\n",
                crate::speech::MODEL_NAME,
                crate::speech::MODEL_REPO,
                &crate::speech::MODEL_REVISION[..8],
                dir.display()
            ));
            if missing.is_empty() {
                let voices = crate::speech::installed_voices(&dir);
                out.push_str(&format!(
                    "local voices: {}\nlicence:      {}\n",
                    if voices.is_empty() { "none".to_string() } else { voices.join(" ") },
                    crate::speech::MODEL_LICENSE,
                ));
                if engine != "system" && engine != "piper" {
                    let how = if engine == "local" { "forced" } else { "auto" };
                    out.push_str(&format!("\n→ effective backend: Local ({how})\n"));
                    return out;
                }
            } else {
                out.push_str("local model:  not installed (`inkhaven tts model install`)\n");
                if engine == "local" {
                    out.push_str("\n→ effective backend: Disabled (forced local but the model is not installed)\n");
                    return out;
                }
            }
        }
        None => out.push_str("local model:  no per-user data directory\n"),
    }

    let notice = crate::tui::tts::deprecation_notice(cfg);
    if let Some(n) = &notice {
        out.push_str(&format!("note:         {n}\n"));
    }
    // 3.28 VL-I (D5) — `auto` is the local voice, then the system voice;
    // Piper is reached only when asked for by name.
    if engine != "piper" {
        let resolved = if engine == "system" {
            "System (forced)"
        } else {
            "System (auto; `inkhaven tts model install` adds the built-in voice)"
        };
        out.push_str(&format!("\n→ effective backend: {resolved}\n"));
        return out;
    }

    let platform = match Platform::detect() {
        Ok(p) => p,
        Err(e) => {
            out.push_str(&format!(
                "\n→ effective backend: Disabled (Piper not supported on this platform — {})\n",
                e.to_user_message(),
            ));
            return out;
        }
    };
    out.push_str(&format!("platform:     {}\n", platform.label()));

    let cache_root = binary::user_cache_root();
    out.push_str(&format!("piper cache:  {}\n", cache_root.display()));

    let binary_result = binary::resolve_piper_binary(
        cfg,
        &platform,
        &cache_root,
        |_p, _r| Err(PiperUnavailable::BinaryNotFound(PathBuf::new())),
    );
    match binary_result {
        Ok(bin) => {
            out.push_str(&format!("piper binary: {}\n", bin.display()));
            out.push_str("\n→ effective backend: Piper (deprecated)\n");
        }
        Err(_) => {
            out.push_str("piper binary: not found on PATH or in cache\n");
            out.push_str("\n→ effective backend: Disabled (forced Piper but binary not found)\n");
        }
    }
    out
}

// ── binary status / download ─────────────────────────

fn binary_status(project: &Path) -> Result<()> {
    let cfg = load_config(project);
    print!("{}", format_binary_status(&cfg.editor.tts));
    Ok(())
}

pub(crate) fn format_binary_status(cfg: &TtsConfig) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "inkhaven Piper binary — v{}\n",
        env!("CARGO_PKG_VERSION"),
    ));
    let platform = match Platform::detect() {
        Ok(p) => p,
        Err(e) => {
            out.push_str(&format!(
                "platform:    unsupported ({})\n",
                e.to_user_message(),
            ));
            return out;
        }
    };
    out.push_str(&format!("platform:    {}\n", platform.label()));
    let cache_root = binary::user_cache_root();
    let expected = cache_root
        .join(platform.cache_subdir())
        .join(platform.binary_filename());
    out.push_str(&format!("cache root:  {}\n", cache_root.display()));
    out.push_str(&format!("expected at: {}\n", expected.display()));
    out.push_str(&format!(
        "auto_download_binary: {}\n",
        cfg.auto_download_binary,
    ));
    if let Some(p) = cfg.binary_path.as_ref() {
        out.push_str(&format!("override:    tts.binary_path = {p}\n"));
    } else {
        out.push_str("override:    (none)\n");
    }
    let resolved = binary::resolve_piper_binary(
        cfg,
        &platform,
        &cache_root,
        |_p, _r| Err(PiperUnavailable::BinaryNotFound(PathBuf::new())),
    );
    match resolved {
        Ok(bin) => {
            let size = std::fs::metadata(&bin).map(|m| m.len()).unwrap_or(0);
            out.push_str(&format!(
                "resolved:    {} ({} bytes)\n",
                bin.display(),
                size,
            ));
        }
        Err(_) => {
            out.push_str(
                "resolved:    NOT FOUND — run `inkhaven tts binary download`\n",
            );
        }
    }
    out
}

fn binary_download(_project: &Path) -> Result<()> {
    println!("inkhaven Piper binary download — v{}", env!("CARGO_PKG_VERSION"));
    let platform = Platform::detect()
        .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    println!("platform:   {}", platform.label());
    let cache_root = binary::user_cache_root();
    println!("cache root: {}", cache_root.display());
    print!("fetching from GitHub Releases ... ");
    let bin = download::download_piper_binary(
        &platform,
        &cache_root,
        curl_get_json,
        curl_get_to_file,
    )
    .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    let size = std::fs::metadata(&bin).map(|m| m.len()).unwrap_or(0);
    println!("OK");
    println!("installed:  {} ({} bytes)", bin.display(), size);
    Ok(())
}

// ── voice list / download / remove ───────────────────

fn voice_list(
    project: &Path,
    filter: Option<&str>,
    downloaded_only: bool,
) -> Result<()> {
    let cfg = load_config(project);
    let voices_dir = match resolve_voices_dir(project, &cfg.editor.tts) {
        Ok(p) => p,
        Err(e) => {
            return Err(anyhow::anyhow!(
                "tts.voices_dir invalid: {}",
                e.to_user_message(),
            ));
        }
    };
    let _ = std::fs::create_dir_all(&voices_dir);
    let ttl = std::time::Duration::from_secs(
        cfg.editor.tts.catalog_ttl_hours as u64 * 3600,
    );
    let catalog_result = Catalog::load(
        &voices_dir,
        &cfg.editor.tts.catalog_url,
        ttl,
        curl_get_json,
    );
    print!(
        "{}",
        format_voice_list(catalog_result, &voices_dir, filter, downloaded_only),
    );
    Ok(())
}

pub(crate) fn format_voice_list(
    catalog: std::result::Result<Catalog, PiperUnavailable>,
    voices_dir: &Path,
    filter: Option<&str>,
    downloaded_only: bool,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("inkhaven voices — {}\n", voices_dir.display()));
    let needle = filter.map(|s| s.to_lowercase());

    let mut rows: Vec<VoiceRow> = Vec::new();
    let header_status: String;
    match catalog {
        Ok(cat) => {
            header_status = if cat.stale {
                "catalog: stale (cached)".into()
            } else {
                "catalog: fresh".into()
            };
            for v in cat.voices.values() {
                let downloaded =
                    voice_files_present(voices_dir, &v.key);
                rows.push(VoiceRow {
                    key: v.key.clone(),
                    language: v.language_code.clone(),
                    quality: v.quality.clone(),
                    size_mb: v.synthesis_size_bytes() / 1_048_576,
                    downloaded,
                });
            }
        }
        Err(e) => {
            header_status = format!(
                "catalog: offline ({})",
                e.to_user_message().chars().take(60).collect::<String>(),
            );
            // List dir-only voices.
            if let Ok(read) = std::fs::read_dir(voices_dir) {
                for entry in read.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if let Some(key) = name.strip_suffix(".onnx") {
                        if key.ends_with(".onnx") {
                            continue;
                        }
                        if key.starts_with('.') {
                            continue;
                        }
                        let downloaded =
                            voice_files_present(voices_dir, key);
                        if !downloaded {
                            continue;
                        }
                        let (lang, quality) =
                            split_canonical_key(key);
                        rows.push(VoiceRow {
                            key: key.to_string(),
                            language: lang,
                            quality,
                            size_mb: 0,
                            downloaded,
                        });
                    }
                }
            }
        }
    }
    out.push_str(&format!("{header_status}\n"));

    // Apply filter + downloaded_only.
    rows.retain(|r| {
        let lang_match = needle
            .as_ref()
            .map(|n| {
                r.key.to_lowercase().contains(n)
                    || r.language.to_lowercase().contains(n)
            })
            .unwrap_or(true);
        let dl_match = !downloaded_only || r.downloaded;
        lang_match && dl_match
    });

    // Sort.
    rows.sort_by(|a, b| {
        a.language.cmp(&b.language).then(a.key.cmp(&b.key))
    });
    out.push_str(&format!("count:       {}\n\n", rows.len()));
    if rows.is_empty() {
        out.push_str("(no voices to show)\n");
        return out;
    }
    out.push_str(&format!(
        "{:<32} {:<10} {:<8} {:<10} {}\n",
        "key", "language", "quality", "size", "status",
    ));
    for r in &rows {
        let chip = if r.downloaded { "[✓ downloaded]" } else { "[⬇ available]" };
        let size = if r.size_mb > 0 {
            format!("{}MB", r.size_mb)
        } else {
            "?".to_string()
        };
        out.push_str(&format!(
            "{:<32} {:<10} {:<8} {:<10} {}\n",
            r.key, r.language, r.quality, size, chip,
        ));
    }
    out
}

#[derive(Debug)]
struct VoiceRow {
    key: String,
    language: String,
    quality: String,
    size_mb: u64,
    downloaded: bool,
}

fn split_canonical_key(key: &str) -> (String, String) {
    let parts: Vec<&str> = key.splitn(3, '-').collect();
    if parts.len() == 3 {
        (parts[0].to_string(), parts[2].to_string())
    } else {
        ("?".into(), "?".into())
    }
}

fn voice_download(project: &Path, name: &str) -> Result<()> {
    let cfg = load_config(project);
    let voices_dir = resolve_voices_dir(project, &cfg.editor.tts)
        .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    let _ = std::fs::create_dir_all(&voices_dir);
    println!("inkhaven voice download — {name}");
    println!("voices_dir: {}", voices_dir.display());
    let ttl = std::time::Duration::from_secs(
        cfg.editor.tts.catalog_ttl_hours as u64 * 3600,
    );
    let catalog = Catalog::load(
        &voices_dir,
        &cfg.editor.tts.catalog_url,
        ttl,
        curl_get_json,
    )
    .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    let voice = catalog
        .voice(name)
        .ok_or_else(|| anyhow::anyhow!("voice `{name}` not found in catalog"))?;
    if voice_files_present(&voices_dir, &voice.key) {
        let files = voice_files_for(&voices_dir, &voice.key)
            .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
        println!("status:     already present");
        println!("onnx:       {}", files.onnx.display());
        println!("onnx.json:  {}", files.onnx_json.display());
        return Ok(());
    }
    print!("downloading ... ");
    let files = ensure_voice_downloaded(
        voice,
        &voices_dir,
        project,
        cfg.editor.tts.cache_max_voices,
        cfg.editor.tts.auto_gitignore,
        curl_get_to_file,
        |_progress| {},
    )
    .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    println!("OK");
    println!("onnx:       {}", files.onnx.display());
    println!("onnx.json:  {}", files.onnx_json.display());
    Ok(())
}

fn voice_remove(project: &Path, name: &str) -> Result<()> {
    let cfg = load_config(project);
    let voices_dir = resolve_voices_dir(project, &cfg.editor.tts)
        .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    let files = voice_files_for(&voices_dir, name)
        .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    let mut removed = 0;
    if files.onnx.exists() {
        std::fs::remove_file(&files.onnx)?;
        removed += 1;
    }
    if files.onnx_json.exists() {
        std::fs::remove_file(&files.onnx_json)?;
        removed += 1;
    }
    // LRU update.
    let mut idx = LruIndex::load(&voices_dir);
    let kept: Vec<(String, std::time::Duration)> = idx
        .entries()
        .iter()
        .filter(|e| e.voice_key != name)
        .map(|e| (e.voice_key.clone(), e.last_touched))
        .collect();
    idx = LruIndex::default();
    for (key, when) in kept {
        idx.touch(&key, std::time::SystemTime::UNIX_EPOCH + when);
    }
    let _ = idx.save(&voices_dir);
    if removed == 0 {
        println!("voice `{name}` was not on disk; nothing removed");
    } else {
        println!("removed {removed} file(s) for voice `{name}`");
    }
    Ok(())
}

// ── catalog refresh ──────────────────────────────────

fn catalog_refresh(project: &Path) -> Result<()> {
    let cfg = load_config(project);
    let voices_dir = resolve_voices_dir(project, &cfg.editor.tts)
        .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    let _ = std::fs::create_dir_all(&voices_dir);
    let cache = voices_dir.join(CATALOG_FILENAME);
    if cache.exists() {
        std::fs::remove_file(&cache)?;
        println!("removed cached catalog: {}", cache.display());
    }
    // Force a refetch.
    let ttl = std::time::Duration::from_secs(
        cfg.editor.tts.catalog_ttl_hours as u64 * 3600,
    );
    let catalog = Catalog::load(
        &voices_dir,
        &cfg.editor.tts.catalog_url,
        ttl,
        curl_get_json,
    )
    .map_err(|e| anyhow::anyhow!(e.to_user_message()))?;
    println!(
        "fetched: {} voice(s) across {} language(s)",
        catalog.voices.len(),
        catalog.languages().len(),
    );
    Ok(())
}

// ── test phrase ──────────────────────────────────────

pub(crate) fn test_phrase(
    project: &Path,
    phrase: &str,
    voice_override: Option<&str>,
    output: Option<&Path>,
) -> Result<()> {
    let mut cfg = load_config(project);
    if let Some(v) = voice_override {
        cfg.editor.tts.voice = v.to_string();
    }
    println!("inkhaven TTS test (engine-routed) — v{}", env!("CARGO_PKG_VERSION"));
    println!("project:  {}", project.display());
    println!("phrase:   {phrase:?}");
    println!("voice:    {}", cfg.editor.tts.voice);
    println!("engine:   {}", cfg.editor.tts.engine);
    if let Some(n) = crate::tui::tts::deprecation_notice(&cfg.editor.tts) {
        println!("note:     {n}");
    }

    if !cfg.editor.tts.enabled {
        println!("→ disabled (set editor.tts.enabled = true)");
        return Err(anyhow::anyhow!("TTS disabled"));
    }

    let engine = crate::tui::tts::TtsEngine::resolve(&cfg.editor.tts, project);
    println!("resolved: {}", engine.label());
    engine
        .is_ready()
        .map_err(|e| anyhow::anyhow!(e))?;
    let mut engine = engine;

    // 3.28 VL-F — the same read-aloud text the editor speaks (no Sources
    // lookup here, so citations are left out).
    let local = engine.kind() == crate::tui::tts::EngineKind::Local;
    // 3.28 VL-G — the project's `say:` overrides, when run in a project.
    let say = project_say(project, &cfg);
    if let Some(s) = &say {
        println!("say:      {} pronunciation override(s)", s.len());
    }
    let fallback = crate::speech::book_language(&cfg.language).unwrap_or(&cfg.editor.tts.local.fallback_language).to_string();
    let opts = crate::speech::aloud::Options {
        lang: None,
        fallback_lang: &fallback,
        citations: crate::speech::aloud::Citations::Silent,
        expand: local,
        segments: local,
        say: say.as_ref(),
    };
    let spoken = crate::speech::aloud::build(phrase, &opts, None).text;
    let shown = crate::speech::strip_lang_tags(&spoken);
    if shown != phrase {
        println!("spoken:   {shown:?}");
    }
    // 3.28 VL-D/E — the language and voice of each part, and the stress
    // marks the local voice will read.
    if local {
        let explicit = engine.resolve_voice(&cfg.editor.tts.voice).unwrap_or_default();
        let dict = crate::speech::model_dir(cfg.editor.tts.local.model_dir.as_deref())
            .filter(|_| cfg.editor.tts.local.russian_stress)
            .and_then(|d| crate::speech::stress::shared(&d));
        let parts = crate::speech::split_lang(&spoken, "en");
        // One narrator: the base language's voice reads every part.
        let base = parts.first().map(|(l, _)| l.clone()).unwrap_or_default();
        let voice = crate::speech::voice_for(&explicit, &base, &cfg.editor.tts.local.voices);
        for (lang, part) in parts {
            let part = match (&dict, lang.as_str()) {
                (Some(d), "ru") => {
                    crate::speech::phonetic::prepare_ru(d, &part, cfg.editor.tts.local.russian_phonetic)
                }
                _ => part,
            };
            println!("  [{lang} · {voice}] {:?}", part.trim());
        }
    }
    let phrase = spoken.as_str();

    if let Some(out) = output {
        print!("synthesising to {} ... ", out.display());
        let resolved_voice =
            engine.resolve_voice(&cfg.editor.tts.voice).unwrap_or_default();
        let bytes = engine
            .speak_to_file_blocking(
                phrase,
                &resolved_voice,
                Some(180),
                out,
                std::time::Duration::from_secs(60),
            )
            .map_err(|e| anyhow::anyhow!(e))?;
        println!("OK ({} bytes)", bytes);
        return Ok(());
    }
    print!("synthesising + playing ... ");
    let resolved_voice =
        engine.resolve_voice(&cfg.editor.tts.voice).unwrap_or_default();
    engine
        .speak(phrase, &resolved_voice, Some(180))
        .map_err(|e| anyhow::anyhow!(e))?;
    // Wait for playback to finish — this CLI is
    // intended to be synchronous from the caller's
    // perspective.
    while engine.is_speaking() {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if let Some(err) = engine.take_last_error() {
        println!("FAILED");
        return Err(anyhow::anyhow!(err));
    }
    println!("OK");
    Ok(())
}

// ── 3.28 VL-B — model install / status / remove ──────

fn model_dir_for(project: &Path) -> Result<PathBuf> {
    let cfg = load_config(project);
    crate::speech::model_dir(cfg.editor.tts.local.model_dir.as_deref())
        .ok_or_else(|| anyhow::anyhow!("no per-user data directory for the speech model"))
}

fn mb(bytes: u64) -> String {
    if bytes < 1_000_000 {
        format!("{} kB", bytes.div_ceil(1_000))
    } else {
        format!("{:.0} MB", bytes as f64 / 1_000_000.0)
    }
}

fn ask(question: &str) -> bool {
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush().ok();
    let mut buf = String::new();
    std::io::stdin().read_line(&mut buf).is_ok() && matches!(buf.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn model_install(project: &Path, yes: bool) -> Result<()> {
    use crate::speech::install::{self, FileState, Progress};
    let dir = model_dir_for(project)?;
    let pending: u64 = install::MANIFEST
        .iter()
        .filter(|m| install::check(&dir, m, false) != FileState::SizeOk)
        .map(|m| m.size)
        .sum();
    println!(
        "{} ({}@{})\ninto:     {}\ndownload: {} of {} total\n\n{}\n",
        crate::speech::MODEL_NAME,
        crate::speech::MODEL_REPO,
        &crate::speech::MODEL_REVISION[..8],
        dir.display(),
        mb(pending),
        mb(install::total_bytes()),
        install::LICENSE_NOTICE,
    );
    if !yes && !ask("Accept the licence and download?") {
        return Err(anyhow::anyhow!("not installed (pass --yes to accept the licence non-interactively)"));
    }
    let rt = tokio::runtime::Runtime::new().map_err(|e| anyhow::anyhow!("async runtime: {e}"))?;
    let mut fetcher = install::HttpFetch::new().map_err(|e| anyhow::anyhow!(e))?;
    let started = std::time::Instant::now();
    rt.block_on(install::install(&dir, &mut fetcher, |p| match p {
        Progress::Skipped(m) => println!("  ok      {}", m.path),
        Progress::Started(m) => eprint!("  fetch   {} ({}) ", m.path, mb(m.size)),
        Progress::Bytes { file, done } => {
            if file.size >= 10_000_000 {
                eprint!("\r  fetch   {} {:>3}% ", file.path, done * 100 / file.size.max(1));
            }
        }
        Progress::Finished(m) => eprintln!("\r  done    {}{}", m.path, " ".repeat(8)),
    }))
    .map_err(|e| anyhow::anyhow!(e))?;
    // 3.28 VL-E — compile the Russian stress dictionary once, here, rather
    // than on the first Russian sentence.
    eprint!("  compile Russian stress dictionary … ");
    match crate::speech::stress::Stress::load(&dir) {
        Ok(Some(s)) => eprintln!("{} word forms", s.len()),
        Ok(None) => eprintln!("not present"),
        Err(e) => eprintln!("failed: {e}"),
    }
    println!(
        "\nInstalled and verified in {:.0}s.  Speech now works offline; `tts.engine: \"auto\"` uses it.",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn model_status(project: &Path, verify: bool) -> Result<()> {
    use crate::speech::install::{self, FileState};
    let dir = model_dir_for(project)?;
    println!(
        "{} ({}@{})\ndirectory: {}\nlicence:   {} — full text in LICENSE there",
        crate::speech::MODEL_NAME,
        crate::speech::MODEL_REPO,
        &crate::speech::MODEL_REVISION[..8],
        dir.display(),
        crate::speech::MODEL_LICENSE,
    );
    let mut bad = 0;
    for m in install::MANIFEST {
        let state = install::check(&dir, m, verify);
        let label = match state {
            FileState::Verified => "verified",
            FileState::SizeOk => "present",
            FileState::Missing => "missing",
            FileState::WrongSize => "wrong size",
            FileState::Corrupt => "CORRUPT",
        };
        if !matches!(state, FileState::Verified | FileState::SizeOk) {
            bad += 1;
        }
        println!("  {label:<10} {}", m.path);
    }
    let compiled = dir.join(crate::speech::stress::COMPILED);
    println!(
        "  {:<10} {} (built from the RUAccent files on first use)",
        if compiled.is_file() { "compiled" } else { "pending" },
        crate::speech::stress::COMPILED
    );
    if bad == 0 {
        println!("\ninstalled{}", if verify { " — every file matches its pinned SHA-256" } else { " (sizes checked; --verify hashes)" });
        Ok(())
    } else {
        println!("\n{bad} file(s) need `inkhaven tts model install`");
        Err(anyhow::anyhow!("speech model incomplete"))
    }
}

fn model_remove(project: &Path, yes: bool) -> Result<()> {
    let dir = model_dir_for(project)?;
    if !yes && !ask(&format!("Delete the {} files in {}?", crate::speech::MODEL_NAME, dir.display())) {
        return Err(anyhow::anyhow!("nothing removed (pass --yes to skip the question)"));
    }
    let freed = crate::speech::install::remove(&dir).map_err(|e| anyhow::anyhow!(e))?;
    println!("removed {} from {}", mb(freed), dir.display());
    Ok(())
}

// ── helpers ──────────────────────────────────────────

/// 3.28 VL-G — the `say:` overrides of the project at `project`, when it is
/// one and its store opens (`None` otherwise, or when there are none).
fn project_say(project: &Path, cfg: &Config) -> Option<crate::speech::say::Say> {
    let layout = crate::project::ProjectLayout::new(project);
    layout.require_initialized().ok()?;
    let store = crate::store::Store::open(layout, cfg).ok()?;
    let h = crate::store::hierarchy::Hierarchy::load(&store).ok()?;
    Some(crate::speech::say::Say::from_project(&store, &h)).filter(|s| !s.is_empty())
}

pub(super) fn load_config(project: &Path) -> Config {
    let cfg_path = project.join("inkhaven.hjson");
    // 3.26 (audit S2) — layered load, so an untrusted project's TTS binary /
    // play command is quarantined like everywhere else.
    Config::load_layered(&cfg_path).unwrap_or_else(|_| Config::default())
}

fn resolve_voices_dir(
    project: &Path,
    cfg: &TtsConfig,
) -> std::result::Result<PathBuf, PiperUnavailable> {
    crate::path_safety::resolve_within_str(project, cfg.voices_dir.trim())
        .map_err(|e| PiperUnavailable::VoicesDirInvalid(format!("{e}")))
}

// Surface a few unused-by-cli imports for the
// re-export-style `tts.rs::voice` access pattern.
#[allow(dead_code)]
fn _keep_imports_alive(
    _: &VoiceMeta,
    _: &CatalogFile,
    _: &voice::VoiceFiles,
) {
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TtsConfig;

    fn cfg_default() -> TtsConfig {
        TtsConfig::default()
    }

    // ── format_engine_status ──────────────────────────

    #[test]
    fn local_details_name_the_voice_per_language_the_model_and_the_device() {
        let mut cfg = crate::config::Config::default();
        cfg.language = "russian".into();
        cfg.editor.tts.voice = "Milena".into();
        cfg.editor.tts.local.voices.insert("de".into(), "F2".into());
        cfg.editor.tts.local.book_voices.insert("salt-road".into(), "M2".into());
        let d = tempfile::tempdir().unwrap();
        let out = format_local_details(&cfg, d.path(), "Speakers (CoreAudio)");
        assert!(out.contains("by language — en F1 · ru M1 · de F2 · fr F1 · es F1"), "{out}");
        assert!(out.contains("salt-road → M2"));
        assert!(out.contains("ru, from the project"));
        assert!(out.contains("steps"));
        assert!(out.contains("dictionary is not installed"));
        assert!(out.contains("playback:     Speakers (CoreAudio)"));
        cfg.editor.tts.voice = "m3".into();
        assert!(format_local_details(&cfg, d.path(), "x").contains("M3 (editor.tts.voice"));
    }

    #[test]
    fn engine_status_reports_disabled_when_master_off() {
        let mut cfg = cfg_default();
        cfg.enabled = false;
        let out = format_engine_status(&cfg, Path::new("/tmp/proj"));
        assert!(out.contains("master switch: disabled"));
        assert!(out.contains("effective backend: disabled"));
    }

    #[test]
    fn engine_status_shows_engine_field_verbatim() {
        let mut cfg = cfg_default();
        cfg.enabled = true;
        cfg.engine = "system".into();
        let out = format_engine_status(&cfg, Path::new("/tmp/proj"));
        assert!(out.contains("tts.engine = \"system\""));
    }

    #[test]
    fn engine_status_auto_without_the_model_is_the_system_voice_and_forced_piper_is_deprecated() {
        let mut cfg = cfg_default();
        cfg.enabled = true;
        cfg.engine = "auto".into();
        cfg.binary_path =
            Some("/__inkhaven_test_no_such_piper__".into());
        cfg.auto_download_binary = false;
        cfg.local.model_dir = Some("/__inkhaven_test_no_such_model__".into());
        let out = format_engine_status(&cfg, Path::new("/tmp/proj"));
        assert!(out.contains("effective backend: System (auto"), "got: {out}");
        assert!(!out.contains("piper binary"), "auto no longer looks for Piper: {out}");
        cfg.engine = "piper".into();
        let out = format_engine_status(&cfg, Path::new("/tmp/proj"));
        assert!(out.contains("deprecated in 3.28"), "got: {out}");
        assert!(
            out.contains("piper binary: not found") || out.contains("Piper not supported"),
            "got: {out}",
        );
    }

    // ── format_binary_status ──────────────────────────

    #[test]
    fn binary_status_emits_platform_line() {
        let cfg = cfg_default();
        let out = format_binary_status(&cfg);
        assert!(out.contains("platform:"));
    }

    #[test]
    fn binary_status_shows_explicit_override() {
        let mut cfg = cfg_default();
        cfg.binary_path = Some("/usr/local/bin/piper".into());
        let out = format_binary_status(&cfg);
        assert!(
            out.contains("/usr/local/bin/piper"),
            "expected override path in output, got: {out}",
        );
    }

    #[test]
    fn binary_status_no_override_label() {
        let cfg = cfg_default();
        let out = format_binary_status(&cfg);
        assert!(out.contains("override:    (none)"));
    }

    // ── format_voice_list ─────────────────────────────

    const FIXTURE: &str = r#"
    {
      "en_US-lessac-medium": {
        "key": "en_US-lessac-medium",
        "name": "lessac",
        "language": {
          "code": "en_US", "family": "en",
          "name_native": "English", "name_english": "English"
        },
        "quality": "medium",
        "num_speakers": 1,
        "files": {
          "p/en_US-lessac-medium.onnx": {
            "size_bytes": 63206289, "md5_digest": "x"
          },
          "p/en_US-lessac-medium.onnx.json": {
            "size_bytes": 5000, "md5_digest": "y"
          }
        },
        "aliases": []
      },
      "ru_RU-irina-medium": {
        "key": "ru_RU-irina-medium",
        "name": "irina",
        "language": {
          "code": "ru_RU", "family": "ru",
          "name_native": "Russian", "name_english": "Russian"
        },
        "quality": "medium",
        "num_speakers": 1,
        "files": {
          "p/ru_RU-irina-medium.onnx": {
            "size_bytes": 63100000, "md5_digest": "a"
          },
          "p/ru_RU-irina-medium.onnx.json": {
            "size_bytes": 4800, "md5_digest": "b"
          }
        },
        "aliases": []
      }
    }
    "#;

    fn parsed_catalog() -> Catalog {
        crate::tui::piper::catalog::parse_voice_catalog(FIXTURE.as_bytes())
            .unwrap()
    }

    #[test]
    fn voice_list_renders_each_row() {
        let tmp = tempfile::tempdir().unwrap();
        let out = format_voice_list(
            Ok(parsed_catalog()),
            tmp.path(),
            None,
            false,
        );
        assert!(out.contains("en_US-lessac-medium"));
        assert!(out.contains("ru_RU-irina-medium"));
        assert!(out.contains("count:       2"));
        assert!(out.contains("[⬇ available]"));
        // Neither voice is downloaded → no
        // [✓ downloaded] chip.
        assert!(!out.contains("[✓ downloaded]"));
    }

    #[test]
    fn voice_list_marks_downloaded_with_chip() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("en_US-lessac-medium.onnx"),
            b"x",
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("en_US-lessac-medium.onnx.json"),
            b"y",
        )
        .unwrap();
        let out = format_voice_list(
            Ok(parsed_catalog()),
            tmp.path(),
            None,
            false,
        );
        // One downloaded row plus one available row.
        let dl_count = out.matches("[✓ downloaded]").count();
        let av_count = out.matches("[⬇ available]").count();
        assert_eq!(dl_count, 1);
        assert_eq!(av_count, 1);
    }

    #[test]
    fn voice_list_filter_narrows_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let out = format_voice_list(
            Ok(parsed_catalog()),
            tmp.path(),
            Some("ru"),
            false,
        );
        assert!(out.contains("ru_RU-irina-medium"));
        assert!(!out.contains("en_US-lessac-medium"));
        assert!(out.contains("count:       1"));
    }

    #[test]
    fn voice_list_downloaded_only_hides_undownloaded() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("ru_RU-irina-medium.onnx"),
            b"x",
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("ru_RU-irina-medium.onnx.json"),
            b"y",
        )
        .unwrap();
        let out = format_voice_list(
            Ok(parsed_catalog()),
            tmp.path(),
            None,
            true,
        );
        assert!(out.contains("ru_RU-irina-medium"));
        assert!(!out.contains("en_US-lessac-medium"));
    }

    #[test]
    fn voice_list_offline_fallback_shows_disk_only() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("es_ES-juan-low.onnx"),
            b"x",
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("es_ES-juan-low.onnx.json"),
            b"y",
        )
        .unwrap();
        let out = format_voice_list(
            Err(PiperUnavailable::DownloadFailed("network".into())),
            tmp.path(),
            None,
            false,
        );
        assert!(out.contains("catalog: offline"));
        assert!(out.contains("es_ES-juan-low"));
        assert!(out.contains("[✓ downloaded]"));
    }

    #[test]
    fn voice_list_empty_when_nothing_matches_filter() {
        let tmp = tempfile::tempdir().unwrap();
        let out = format_voice_list(
            Ok(parsed_catalog()),
            tmp.path(),
            Some("japanese"),
            false,
        );
        assert!(out.contains("count:       0"));
        assert!(out.contains("(no voices to show)"));
    }

    #[test]
    fn voice_list_stale_catalog_chip() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cat = parsed_catalog();
        cat.stale = true;
        let out = format_voice_list(Ok(cat), tmp.path(), None, false);
        assert!(out.contains("catalog: stale"));
    }

    #[test]
    fn voice_list_sorts_by_language_then_key() {
        let tmp = tempfile::tempdir().unwrap();
        let out = format_voice_list(
            Ok(parsed_catalog()),
            tmp.path(),
            None,
            false,
        );
        // en_US before ru_RU.
        let en_pos = out.find("en_US-lessac-medium").unwrap();
        let ru_pos = out.find("ru_RU-irina-medium").unwrap();
        assert!(en_pos < ru_pos);
    }

    #[test]
    fn split_canonical_key_parses_three_parts() {
        let (lang, q) = split_canonical_key("en_US-lessac-medium");
        assert_eq!(lang, "en_US");
        assert_eq!(q, "medium");
    }

    #[test]
    fn split_canonical_key_unknown_shape_falls_back() {
        let (lang, q) = split_canonical_key("strange");
        assert_eq!(lang, "?");
        assert_eq!(q, "?");
    }
}
