//! 3.28 VL-A — speech inside Inkhaven.  Supertonic 3 (code MIT, weights
//! OpenRAIL-M) runs in the ONNX Runtime that `fastembed` already links, so no
//! external program is needed to turn text into audio.
//!
//! The model lives once per user (D1) under
//! `<data_dir>/inkhaven/speech/supertonic-3/`, or wherever
//! `editor.tts.local.model_dir` points.  Installing it is VL-B; this module
//! only reads it.

pub mod aloud;
pub mod install;
pub mod model;
pub mod noise;
pub mod normalise;
pub mod numbers;
pub mod stress;
pub mod text;
pub mod wav;

use std::path::{Path, PathBuf};

/// Model identity, pinned (VL-B downloads exactly this revision).
pub const MODEL_NAME: &str = "Supertonic 3";
pub const MODEL_REPO: &str = "supertone-oss-archive/supertonic-3";
pub const MODEL_REVISION: &str = "aafc6e32416a594460b32413efc49d7fe4ce6d46";
pub const MODEL_LICENSE: &str = "OpenRAIL-M (weights), MIT (code)";

/// The ten preset voices.
pub const PRESET_VOICES: &[&str] = &["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];
pub const DEFAULT_VOICE: &str = "F1";

/// Files a usable model directory must hold (relative paths).
pub const REQUIRED_FILES: &[&str] = &[
    "onnx/duration_predictor.onnx",
    "onnx/text_encoder.onnx",
    "onnx/vector_estimator.onnx",
    "onnx/vocoder.onnx",
    "onnx/tts.json",
    "onnx/unicode_indexer.json",
];

/// Book languages Inkhaven speaks (all in Supertonic's 31).
pub const BOOK_LANGS: &[&str] = &["en", "ru", "de", "fr", "es"];

pub fn is_preset_voice(v: &str) -> bool {
    PRESET_VOICES.contains(&v)
}

/// Map a configured voice needle to a preset: an exact (case-insensitive)
/// preset name wins; anything else (a macOS or Piper voice name left in the
/// config) falls back to the default preset.
pub fn resolve_voice(needle: &str) -> &'static str {
    let n = needle.trim();
    PRESET_VOICES
        .iter()
        .find(|v| v.eq_ignore_ascii_case(n))
        .copied()
        .unwrap_or(DEFAULT_VOICE)
}

/// The per-user default model directory.
pub fn default_model_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "inkhaven", "inkhaven")
        .map(|d| d.data_dir().join("speech").join("supertonic-3"))
}

/// The configured model directory: `override_dir` (absolute, `~/` expanded)
/// or the per-user default.
pub fn model_dir(override_dir: Option<&str>) -> Option<PathBuf> {
    match override_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            if let Some(rest) = s.strip_prefix("~/") {
                directories::BaseDirs::new().map(|b| b.home_dir().join(rest))
            } else {
                Some(PathBuf::from(s))
            }
        }
        None => default_model_dir(),
    }
}

/// Files missing from `dir` (empty = installed; voices are checked on use).
pub fn missing_files(dir: &Path) -> Vec<&'static str> {
    REQUIRED_FILES.iter().copied().filter(|f| !dir.join(f).is_file()).collect()
}

/// Voices present in `dir`.
pub fn installed_voices(dir: &Path) -> Vec<&'static str> {
    PRESET_VOICES
        .iter()
        .copied()
        .filter(|v| dir.join("voice_styles").join(format!("{v}.json")).is_file())
        .collect()
}

/// Pick the model language for `text` (VL-D will take the book's language).
///
/// Mostly-Cyrillic text is Russian (the only Cyrillic book language).
/// Otherwise `whatlang` chooses among English, German, French and Spanish
/// only, which settles short sentences its open guess calls unreliable
/// (3.28 VL-F: "Am 5. März kam Dr. Weber" read as English). A guess it is
/// unsure of (confidence ≤ 0.5; sure guesses score about 1.0) gives
/// `fallback`.
pub fn detect_lang(text: &str, fallback: &str) -> &'static str {
    use whatlang::Lang;
    let fallback = BOOK_LANGS.iter().copied().find(|l| *l == fallback).unwrap_or("en");
    let (mut letters, mut cyrillic) = (0usize, 0usize);
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        letters += 1;
        if ('\u{0400}'..='\u{04FF}').contains(&c) {
            cyrillic += 1;
        }
    }
    if letters == 0 {
        return fallback;
    }
    if cyrillic * 2 > letters {
        return "ru";
    }
    let detector = whatlang::Detector::with_allowlist(vec![Lang::Eng, Lang::Deu, Lang::Fra, Lang::Spa]);
    match detector.detect(text).filter(|i| i.is_reliable() || i.confidence() > 0.5).map(|i| i.lang()) {
        Some(Lang::Eng) => "en",
        Some(Lang::Deu) => "de",
        Some(Lang::Fra) => "fr",
        Some(Lang::Spa) => "es",
        _ => fallback,
    }
}

/// Words-per-minute (180 = natural) to the model's speed factor.
pub fn speed_from_wpm(rate_wpm: Option<u16>) -> f32 {
    match rate_wpm {
        Some(w) if w > 0 => (f32::from(w) / 180.0).clamp(0.5, 2.0),
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_resolution_prefers_presets_and_falls_back() {
        assert_eq!(resolve_voice("m3"), "M3");
        assert_eq!(resolve_voice(" F5 "), "F5");
        assert_eq!(resolve_voice("Milena"), DEFAULT_VOICE);
        assert_eq!(resolve_voice(""), DEFAULT_VOICE);
    }

    #[test]
    fn missing_files_lists_everything_for_an_empty_dir() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(missing_files(d.path()).len(), REQUIRED_FILES.len());
        for f in REQUIRED_FILES {
            let p = d.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
        }
        assert!(missing_files(d.path()).is_empty());
        assert!(installed_voices(d.path()).is_empty());
    }

    #[test]
    fn model_dir_honours_override() {
        assert_eq!(model_dir(Some("/opt/st3")), Some(PathBuf::from("/opt/st3")));
        assert_eq!(model_dir(Some("  ")), default_model_dir());
    }

    #[test]
    fn language_detection_covers_the_book_languages() {
        assert_eq!(detect_lang("Река течёт медленно, и вода звучит тихо под мостом.", "en"), "ru");
        assert_eq!(detect_lang("The river runs slowly and the water sounds quiet under the bridge.", "ru"), "en");
        assert_eq!(detect_lang("Der Fluss fließt langsam, und das Wasser klingt leise unter der Brücke.", "en"), "de");
        assert_eq!(detect_lang("La rivière coule lentement et l'eau chante doucement sous le pont.", "en"), "fr");
        assert_eq!(detect_lang("El río corre despacio y el agua suena tranquila bajo el puente.", "en"), "es");
        // Short sentences heavy with numbers and abbreviations (VL-F).
        assert_eq!(detect_lang("В 1984 году, т. е. 5 марта, профессор купил 3 книги.", "en"), "ru");
        assert_eq!(detect_lang("Am 5. März 1984 kam Dr. Weber um 9:30 an, z. B. mit Zug Nr. 7.", "en"), "de");
        assert_eq!(detect_lang("El Sr. Gómez llegó el 1º de mayo de 1984 y pagó 21 €, p. ej. en efectivo.", "en"), "es");
        assert_eq!(detect_lang("M. Dupont est arrivé le 1er mars 1984, à 9:00, avec 80 livres.", "en"), "fr");
        // Too short to be sure (whatlang leans French at 0.12): the fallback.
        assert_eq!(detect_lang("On March 5, 2021 Dr. Hale paid $3.50, i.e. half.", "en"), "en");
        assert_eq!(detect_lang("On March 5, 2021 Dr. Hale paid $3.50, i.e. half.", "es"), "es");
        assert_eq!(detect_lang("ok", "ru"), "ru");
        assert_eq!(detect_lang("ok", "tlh"), "en");
    }

    #[test]
    fn wpm_maps_to_speed() {
        assert_eq!(speed_from_wpm(Some(180)), 1.0);
        assert_eq!(speed_from_wpm(None), 1.0);
        assert_eq!(speed_from_wpm(Some(0)), 1.0);
        assert_eq!(speed_from_wpm(Some(900)), 2.0);
    }

    /// End-to-end against a real model: `INKHAVEN_SPEECH_MODEL_DIR=… cargo test
    /// --bin inkhaven speech::tests::real_model -- --ignored`.
    #[test]
    #[ignore]
    fn real_model_synthesises_reproducibly() {
        let dir = PathBuf::from(std::env::var("INKHAVEN_SPEECH_MODEL_DIR").expect("set INKHAVEN_SPEECH_MODEL_DIR"));
        let mut m = model::Model::load(&dir, 2).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let req = model::Request { text: "The river runs slowly.", lang: "en", voice: "F1", speed: 1.0, steps: 8, pause_secs: 0.3 };
        let a = m.synthesize(&req, &cancel).unwrap();
        let b = m.synthesize(&req, &cancel).unwrap();
        assert!(a.len() > m.sample_rate() as usize / 2, "too short: {}", a.len());
        assert_eq!(a, b, "same text + voice must give the same audio (D6)");
        let peak = a.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!(peak > 0.05 && peak <= 1.5, "peak {peak}");
    }
}
