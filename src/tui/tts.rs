//! TTS engine dispatcher.
//!
//! The 1.2.9 TTS surface was wired directly to a single
//! `Say` struct that wrapped macOS `/usr/bin/say`.  In
//! 1.2.17 we shift to an enum dispatcher so the same
//! call sites (the `Ctrl+B S` read-aloud chord,
//! `Ctrl+B Shift+R` save-as-audio, the `tts.greeting` /
//! `tts.goodbye` paths, and the `ink.tts.speak` Bund
//! word) can route to either the legacy `System` backend
//! or the new `Piper` neural backend.
//!
//! T.1 ships the abstraction + dispatch + resolver only.
//! The `Piper` variant's constructor is a stub that
//! always errors so `engine: "auto"` falls through to
//! `system` on every host — no behavioural change vs.
//! 1.2.16 on macOS, and the same "TTS unavailable on this
//! platform" copy on Linux / Windows.  The real Piper
//! pipeline lands across T.2–T.5.
//!
//! ## Design
//!
//! The enum carries variant-specific state (`Say` for
//! `System`, `PiperEngine` for `Piper`), but the public
//! API surface is uniform: every variant implements
//! `speak`, `speak_to_file_blocking`, `is_speaking`,
//! `stop`, `is_ready`, `resolve_voice`, `label`, and
//! `kind`.  Callers don't pattern-match on the variant —
//! they call through the wrapper methods.
//!
//! ## Resolution
//!
//! `TtsEngine::resolve(cfg, project_root)` honours
//! `tts.engine` ∈ {"auto", "local", "piper", "system"}:
//!
//!   * `"local"` (3.28 VL-A) — Supertonic 3 in process
//!     (`super::local_tts`); Disabled with the install hint
//!     when the model is missing.
//!
//!   * `"system"` — always System(Say), even on non-macOS
//!     (the resulting engine errors at `is_ready` time).
//!   * `"piper"` — always Piper(PiperEngine); the
//!     constructor's error propagates through `is_ready`.
//!     Deprecated in 3.28 (VL-I), removed in 3.29.
//!   * `"auto"` (default) — local when the model is
//!     installed, else System (3.28 VL-I, D5: Piper is no
//!     longer part of the chain).
//!
//! A disabled config (`tts.enabled = false`) collapses
//! every variant to `Disabled` so all the speak paths
//! short-circuit uniformly.

use std::path::Path;

use crate::config::TtsConfig;

use super::local_tts::LocalEngine;
use super::piper::PiperEngine;
use super::say::Say;

/// 3.28 VL-I — the Piper notice, shown wherever Piper is still reached.
pub(crate) const PIPER_DEPRECATED: &str = "Piper is deprecated in 3.28 and will be removed in 3.29; \
install the built-in voice (`inkhaven tts model install`) and set editor.tts.engine to \"auto\" or \"local\"";

/// True for a Piper voice id (`en_US-lessac-medium`): a locale with an
/// underscore, then a name and a quality joined by hyphens.
pub(crate) fn looks_like_piper_voice(voice: &str) -> bool {
    let mut parts = voice.trim().split('-');
    let locale = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    rest.len() >= 2
        && rest.iter().all(|p| !p.is_empty())
        && locale.len() == 5
        && locale.as_bytes()[2] == b'_'
        && locale[..2].chars().all(|c| c.is_ascii_lowercase())
        && locale[3..].chars().all(|c| c.is_ascii_uppercase())
}

/// 3.28 VL-I — what to tell the author about Piper for this config, if
/// anything: an explicit `engine: "piper"`, or a Piper voice id left in
/// `editor.tts.voice` that `auto` no longer reaches.
pub(crate) fn deprecation_notice(cfg: &TtsConfig) -> Option<String> {
    if !cfg.enabled {
        return None;
    }
    let engine = cfg.engine.trim().to_ascii_lowercase();
    match engine.as_str() {
        "piper" => Some(PIPER_DEPRECATED.to_string()),
        "system" | "local" => None,
        _ if looks_like_piper_voice(&cfg.voice) => Some(format!(
            "editor.tts.voice = {:?} is a Piper voice, and `auto` no longer uses Piper (3.28); \
             install the built-in voice (`inkhaven tts model install`) or pick a system voice",
            cfg.voice.trim()
        )),
        _ => None,
    }
}

/// Identifies which backend the engine is using.  Used by
/// the diagnostic status-bar chip + the engine-status CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EngineKind {
    Local,
    System,
    Piper,
    Disabled,
}

impl EngineKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::System => "system",
            Self::Piper => "piper",
            Self::Disabled => "disabled",
        }
    }
}

/// TTS engine dispatcher.  See module docs for shape +
/// resolution semantics.
#[derive(Debug)]
pub(crate) enum TtsEngine {
    /// 3.28 VL-A — Supertonic 3 in process.
    Local(LocalEngine),
    System(Say),
    /// Deprecated in 3.28 (VL-I): only an explicit `engine: "piper"`.
    Piper(PiperEngine),
    /// Either `tts.enabled = false` or no backend
    /// resolved.  Carries a diagnostic string for the
    /// "why" so the UI can surface it.
    Disabled(String),
}

impl Default for TtsEngine {
    fn default() -> Self {
        // Construction without a config: a sane no-op
        // default that errors on first speak.  Used by
        // `App`'s field-default; replaced by the real
        // resolved engine before the first frame renders.
        Self::Disabled("TTS not yet initialised".into())
    }
}

impl TtsEngine {
    /// Resolve a `TtsEngine` from configuration.  See
    /// module docs for the precedence rules.
    pub(crate) fn resolve(cfg: &TtsConfig, project_root: &Path) -> Self {
        if !cfg.enabled {
            return Self::Disabled(
                "TTS is disabled (set editor.tts.enabled = true)".into(),
            );
        }
        let engine = cfg.engine.trim().to_ascii_lowercase();
        match engine.as_str() {
            "system" => Self::System(Say::default()),
            "local" => match LocalEngine::new(cfg) {
                Ok(local) => Self::Local(local),
                Err(reason) => Self::Disabled(reason),
            },
            "piper" => match PiperEngine::new(cfg, project_root) {
                Ok(piper) => Self::Piper(piper),
                Err(reason) => Self::Disabled(reason.to_user_message()),
            },
            // "auto" + anything unknown (with a warning logged elsewhere).
            // 3.28 VL-I (D5): the local voice, then the macOS voice. On
            // other hosts that `Say` reports unready at `is_ready()`.
            _ => match LocalEngine::new(cfg) {
                Ok(local) => Self::Local(local),
                Err(_) => Self::System(Say::default()),
            },
        }
    }

    /// Identifier of the active backend for diagnostics.
    pub(crate) fn kind(&self) -> EngineKind {
        match self {
            Self::Local(_) => EngineKind::Local,
            Self::System(_) => EngineKind::System,
            Self::Piper(_) => EngineKind::Piper,
            Self::Disabled(_) => EngineKind::Disabled,
        }
    }

    /// Short human-readable label for the status bar /
    /// diagnostic chip.
    pub(crate) fn label(&self) -> &'static str {
        self.kind().label()
    }

    /// Preferred output-file extension for
    /// `speak_to_file_blocking` on this backend.  macOS
    /// `say -o` derives the container format from the
    /// extension + rejects `.wav` (it wants `aiff` /
    /// `m4a` / `caf`); Piper always writes WAV.  ffmpeg
    /// reads either by sniffing content, but the
    /// extension must be one the backend's writer
    /// accepts.  Used by the R.2 audiobook export so the
    /// per-chapter temp files get a name the engine can
    /// actually write.
    pub(crate) fn audio_extension(&self) -> &'static str {
        match self {
            Self::Local(_) => "wav",
            Self::System(_) => "aiff",
            Self::Piper(_) => "wav",
            Self::Disabled(_) => "wav",
        }
    }

    /// Returns `Ok(())` when the engine is ready to
    /// synthesise.  Errors carry a user-facing reason
    /// suitable for surfacing in a modal or the status
    /// bar.
    pub(crate) fn is_ready(&self) -> Result<(), String> {
        match self {
            // Files were checked at construction; loading is lazy.
            Self::Local(_) => Ok(()),
            Self::System(_) => Say::available().map_err(|s| s.to_string()),
            Self::Piper(_) => {
                // T.5 will replace this with a real
                // readiness check (binary present + voice
                // downloadable / downloaded).  T.1 stub
                // never constructs Piper successfully, so
                // this branch is unreachable — but we
                // give it a reasonable answer for the
                // tests that construct PiperEngine
                // directly.
                Ok(())
            }
            Self::Disabled(reason) => Err(reason.clone()),
        }
    }

    /// Resolve a user-supplied voice needle to the actual
    /// voice identifier the engine wants.
    ///
    ///   * System — substring match against `say -v "?"`,
    ///     preferring Enhanced / Premium variants.
    ///     Returns `None` when nothing matches; caller
    ///     falls back to "system default".
    ///   * Piper — needle is the canonical voice id
    ///     (`en_US-lessac-medium`); returned verbatim.
    ///     T.3 catalog lookups + fuzzy matching land
    ///     later.
    ///   * Disabled — `None`.
    pub(crate) fn resolve_voice(&self, needle: &str) -> Option<String> {
        match self {
            // 3.28 VL-D — only a preset name is a choice; anything else
            // (`Milena`, empty) lets each language take its own voice.
            Self::Local(_) => crate::speech::preset(needle).map(str::to_string),
            Self::System(_) => Say::pick_voice(needle),
            Self::Piper(p) => Some(p.resolve_voice(needle)),
            Self::Disabled(_) => None,
        }
    }

    /// Speak `text`.  Non-blocking: returns once the
    /// playback subprocess (or future async task) is
    /// launched; audio continues in parallel.  Any prior
    /// in-flight playback this engine owns is stopped
    /// first.
    pub(crate) fn speak(
        &mut self,
        text: &str,
        voice: &str,
        rate_wpm: Option<u16>,
    ) -> Result<(), String> {
        match self {
            Self::Local(l) => l.speak(text, voice, rate_wpm),
            Self::System(say) => say
                .speak(&crate::speech::strip_lang_tags(text), voice, rate_wpm)
                .map_err(|e| format!("subprocess spawn failed: {e}")),
            Self::Piper(p) => p.speak(&crate::speech::strip_lang_tags(text), voice, rate_wpm),
            Self::Disabled(reason) => Err(reason.clone()),
        }
    }

    /// Speak `text` into a file at `dest`.  Blocks until
    /// the subprocess exits (or `timeout` fires).  Returns
    /// the number of bytes written on success.
    pub(crate) fn speak_to_file_blocking(
        &mut self,
        text: &str,
        voice: &str,
        rate_wpm: Option<u16>,
        dest: &Path,
        timeout: std::time::Duration,
    ) -> Result<u64, String> {
        match self {
            Self::Local(l) => l.speak_to_file_blocking(
                text, voice, rate_wpm, dest, timeout,
            ),
            Self::System(_) => Say::speak_to_file_blocking(
                &crate::speech::strip_lang_tags(text), voice, rate_wpm, dest, timeout,
            ),
            Self::Piper(p) => p.speak_to_file_blocking(
                &crate::speech::strip_lang_tags(text), voice, rate_wpm, dest, timeout,
            ),
            Self::Disabled(reason) => Err(reason.clone()),
        }
    }

    /// 3.28 audit P1 — for the local voice, the file synthesis as a job the
    /// caller runs off the UI thread. `None` for the subprocess engines,
    /// which keep their blocking call and their own timeout.
    pub(crate) fn file_job(
        &self,
        text: &str,
        voice: &str,
        rate_wpm: Option<u16>,
    ) -> Option<super::local_tts::FileJob> {
        match self {
            Self::Local(l) => Some(l.file_job(text, voice, rate_wpm)),
            _ => None,
        }
    }

    /// True while a `speak` subprocess is still running.
    /// Cheap; non-blocking.
    pub(crate) fn is_speaking(&mut self) -> bool {
        match self {
            Self::Local(l) => l.is_speaking(),
            Self::System(say) => say.is_speaking(),
            Self::Piper(p) => p.is_speaking(),
            Self::Disabled(_) => false,
        }
    }

    /// 3.28 VL-C — skip `delta` sentences in the current read-aloud.
    /// Only the local engine reads by sentence; others return false.
    pub(crate) fn skip_sentence(&mut self, delta: i64) -> bool {
        match self {
            Self::Local(l) => l.skip(delta),
            _ => false,
        }
    }

    /// 3.28 VL-C — `(sentence, total)` of the current read-aloud.
    pub(crate) fn reading_progress(&self) -> Option<(usize, usize)> {
        match self {
            Self::Local(l) => l.progress(),
            _ => None,
        }
    }

    /// 3.28 VL-A — the local engine synthesises on a worker thread, so a
    /// failure there surfaces here rather than from `speak`.
    pub(crate) fn take_last_error(&self) -> Option<String> {
        match self {
            Self::Local(l) => l.take_last_error(),
            _ => None,
        }
    }

    /// Stop any in-flight playback.  Idempotent.
    pub(crate) fn stop(&mut self) {
        match self {
            Self::Local(l) => l.stop(),
            Self::System(say) => say.stop(),
            Self::Piper(p) => p.stop(),
            Self::Disabled(_) => {}
        }
    }
}

// Cross-thread invariant: the engine sits on `App`, which
// the 1.2.16 P.4-pre pass made Send + Sync so the health
// monitor's tokio task can hold a clone of `Store`.  If a
// future refactor adds non-Send state into any TTS
// backend, this assertion fails the build, not the
// runtime.
const _ASSERT_SEND_SYNC: fn() = || {
    fn assert<T: Send + Sync>() {}
    assert::<TtsEngine>();
    assert::<EngineKind>();
};

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(engine: &str, enabled: bool) -> TtsConfig {
        let mut c = TtsConfig::default();
        c.enabled = enabled;
        c.engine = engine.into();
        // Force Piper to fail resolution so the
        // auto/piper resolver paths reach their
        // fallback behaviour deterministically — even
        // on dev machines where `piper` is on PATH.
        c.binary_path = Some("/__inkhaven_test_no_such_piper__".into());
        c.auto_download_binary = false;
        // …and keep `auto` off the local model too.
        c.local.model_dir = Some("/__inkhaven_test_no_such_model__".into());
        c
    }

    #[test]
    fn disabled_when_master_switch_off() {
        let cfg = cfg_with("auto", false);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert_eq!(eng.kind(), EngineKind::Disabled);
        assert!(eng.is_ready().is_err());
        let msg = eng.is_ready().unwrap_err();
        assert!(
            msg.contains("editor.tts.enabled"),
            "expected disabled reason to reference the master switch, got: {msg}",
        );
    }

    #[test]
    fn auto_falls_through_to_system_when_piper_unresolvable() {
        // 3.28 VL-I: "auto" without the local model is the
        // macOS voice; Piper is not tried.
        let cfg = cfg_with("auto", true);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert_eq!(eng.kind(), EngineKind::System);
    }

    #[test]
    fn forced_system_resolves_to_system() {
        let cfg = cfg_with("system", true);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert_eq!(eng.kind(), EngineKind::System);
    }

    #[test]
    fn forced_piper_collapses_to_disabled_when_binary_missing() {
        // Explicit `engine: "piper"` with a missing
        // binary surfaces as Disabled, carrying the
        // BinaryNotFound diagnostic so the user can
        // see the expected install path.
        let cfg = cfg_with("piper", true);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert_eq!(eng.kind(), EngineKind::Disabled);
        let msg = eng.is_ready().unwrap_err();
        assert!(
            msg.contains("tts.binary_path") || msg.contains("Piper binary"),
            "expected diagnostic to reference binary path, got: {msg}",
        );
    }

    /// 3.28 VL-I — a working Piper binary no longer pulls `auto` to Piper;
    /// only an explicit `engine: "piper"` reaches it. Unix only (chmod +x).
    #[cfg(unix)]
    #[test]
    fn auto_skips_piper_even_when_the_binary_is_present() {
        let bin_dir = tempfile::tempdir().unwrap();
        let bin = bin_dir.path().join("piper");
        std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin, perms).unwrap();
        let project = tempfile::tempdir().unwrap();
        let mut cfg = TtsConfig::default();
        cfg.enabled = true;
        cfg.engine = "auto".into();
        cfg.binary_path = Some(bin.to_string_lossy().to_string());
        cfg.auto_download_binary = false;
        cfg.local.model_dir = Some("/__inkhaven_test_no_such_model__".into());
        let eng = TtsEngine::resolve(&cfg, project.path());
        assert_eq!(eng.kind(), EngineKind::System);
        assert!(deprecation_notice(&cfg).is_none(), "the default voice is not a Piper id");
        cfg.engine = "piper".into();
        let eng = TtsEngine::resolve(&cfg, project.path());
        assert_eq!(eng.kind(), EngineKind::Piper);
        assert!(deprecation_notice(&cfg).unwrap().contains("removed in 3.29"));
    }

    #[test]
    fn a_piper_voice_under_auto_gets_a_notice() {
        assert!(looks_like_piper_voice("en_US-lessac-medium"));
        assert!(looks_like_piper_voice("ru_RU-irina-medium"));
        assert!(!looks_like_piper_voice("Milena"));
        assert!(!looks_like_piper_voice("M1"));
        assert!(!looks_like_piper_voice("en_US"));
        assert!(!looks_like_piper_voice("Jacques-Grand-Ecran"));
        let mut cfg = cfg_with("auto", true);
        cfg.voice = "en_US-lessac-medium".into();
        assert!(deprecation_notice(&cfg).unwrap().contains("Piper voice"));
        cfg.engine = "system".into();
        assert!(deprecation_notice(&cfg).is_none());
        cfg.engine = "auto".into();
        cfg.enabled = false;
        assert!(deprecation_notice(&cfg).is_none());
    }

    /// 3.28 VL-A — a model directory with every required file makes
    /// `auto` pick the local engine (no loading happens at resolve time).
    #[test]
    fn auto_prefers_local_when_the_model_is_installed() {
        let model = tempfile::tempdir().unwrap();
        for f in crate::speech::REQUIRED_FILES {
            let p = model.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
        }
        let mut cfg = cfg_with("auto", true);
        cfg.local.model_dir = Some(model.path().to_string_lossy().into_owned());
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert_eq!(eng.kind(), EngineKind::Local);
        assert!(eng.is_ready().is_ok());
        assert_eq!(eng.resolve_voice("m2").as_deref(), Some("M2"));
        assert_eq!(eng.audio_extension(), "wav");
    }

    #[test]
    fn forced_local_without_the_model_is_disabled_with_the_install_hint() {
        let cfg = cfg_with("local", true);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert_eq!(eng.kind(), EngineKind::Disabled);
        assert!(eng.is_ready().unwrap_err().contains("tts model install"));
    }

    #[test]
    fn unknown_engine_string_treated_as_auto() {
        let cfg = cfg_with("nonsense-value", true);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        // Unknown values are tolerated to auto — same
        // safety net the rest of the config has for
        // string-typed enums.  Documented in
        // TtsConfig::engine doc.
        assert_eq!(eng.kind(), EngineKind::System);
    }

    #[test]
    fn engine_kind_label_round_trip() {
        assert_eq!(EngineKind::Local.label(), "local");
        assert_eq!(EngineKind::System.label(), "system");
        assert_eq!(EngineKind::Piper.label(), "piper");
        assert_eq!(EngineKind::Disabled.label(), "disabled");
    }

    #[test]
    fn label_on_engine_matches_kind() {
        let cfg = cfg_with("auto", true);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert_eq!(eng.label(), eng.kind().label());
    }

    #[test]
    fn disabled_engine_short_circuits_speak() {
        let cfg = cfg_with("auto", false);
        let mut eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        let err = eng
            .speak("hello", "", None)
            .expect_err("disabled engine must not speak");
        assert!(err.contains("editor.tts.enabled"), "got: {err}");
        assert!(!eng.is_speaking());
        // stop() must be idempotent on a disabled engine.
        eng.stop();
    }

    #[test]
    fn disabled_engine_short_circuits_save() {
        let cfg = cfg_with("auto", false);
        let mut eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        let dest = std::env::temp_dir().join("inkhaven-tts-t1-disabled.wav");
        let err = eng
            .speak_to_file_blocking(
                "hello",
                "",
                None,
                &dest,
                std::time::Duration::from_secs(1),
            )
            .expect_err("disabled engine must not save");
        assert!(err.contains("editor.tts.enabled"), "got: {err}");
    }

    #[test]
    fn default_engine_is_disabled() {
        let eng = TtsEngine::default();
        assert_eq!(eng.kind(), EngineKind::Disabled);
    }

    #[test]
    fn voice_resolution_for_disabled_returns_none() {
        let cfg = cfg_with("auto", false);
        let eng = TtsEngine::resolve(&cfg, std::env::temp_dir().as_path());
        assert!(eng.resolve_voice("anything").is_none());
    }
}
