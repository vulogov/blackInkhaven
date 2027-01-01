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
pub mod mp3;
pub mod noise;
pub mod normalise;
pub mod numbers;
pub mod phonetic;
pub mod say;
pub mod convert;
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


/// 3.28 VL-D — the book language for speech: the project's `language` when
/// it is one of the five, else `None` (detect from the text).
pub fn book_language(project_language: &str) -> Option<&'static str> {
    if project_language.trim().is_empty() {
        return None;
    }
    let code = crate::prose::ProseLanguage::from_label(project_language);
    BOOK_LANGS.iter().copied().find(|l| *l == code.as_code())
}

/// 3.28 VL-D — the voice picker's sample sentence in a book language.
pub fn sample_sentence(lang: &str) -> &'static str {
    match lang {
        "ru" => "Река всё лето была низкой, и деревня уже забыла, как она звучит.",
        "de" => "Der Fluss war den ganzen Sommer niedrig, und das Dorf hatte seinen Klang vergessen.",
        "fr" => "La rivière était restée basse tout l'été, et le village avait oublié son bruit.",
        "es" => "El río había estado bajo todo el verano, y el pueblo había olvidado su sonido.",
        _ => "The river had been low all summer, and the village had forgotten its sound.",
    }
}

/// 3.28 VL-D — the preset named `needle` (case-insensitive), if it is one.
pub fn preset(needle: &str) -> Option<&'static str> {
    let n = needle.trim();
    PRESET_VOICES.iter().find(|v| v.eq_ignore_ascii_case(n)).copied()
}

/// 3.28 VL-D — the built-in voice for a language when neither
/// `editor.tts.voice` nor `editor.tts.local.voices` names one. M1 for
/// Russian: by ear (29 Dec 2026) it is the natural Russian voice and F1 is not.
pub fn builtin_voice_for(lang: &str) -> &'static str {
    match lang {
        "ru" => "M1",
        _ => DEFAULT_VOICE,
    }
}

/// 3.28 VL-D — the voice for `lang`: an explicit preset wins, then the
/// project's per-language choice, then [`builtin_voice_for`].
pub fn voice_for(explicit: &str, lang: &str, per_language: &std::collections::BTreeMap<String, String>) -> &'static str {
    preset(explicit)
        .or_else(|| per_language.get(lang).and_then(|v| preset(v)))
        .unwrap_or_else(|| builtin_voice_for(lang))
}

/// 3.28 VL-D — a language switch inside the read-aloud text:
/// `LANG_OPEN lang LANG_CLOSE`. Unicode noncharacters, never prose. Only the
/// local engine reads them; the others get [`strip_lang_tags`].
pub const LANG_OPEN: char = '\u{FDD2}';
pub const LANG_CLOSE: char = '\u{FDD3}';

/// The switch to `lang`.
pub fn lang_tag(lang: &str) -> String {
    format!("{LANG_OPEN}{lang}{LANG_CLOSE}")
}

/// `text` without its language switches.
pub fn strip_lang_tags(text: &str) -> String {
    if !text.contains(LANG_OPEN) {
        return text.to_string();
    }
    split_lang(text, "").into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("")
}

/// `text` cut at its language switches: `(lang, piece)` in order, the text
/// before the first switch in `default`. Empty pieces are dropped.
pub fn split_lang(text: &str, default: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lang = default.to_string();
    let mut rest = text;
    let mut pending = String::new();
    while let Some(i) = rest.find(LANG_OPEN) {
        let after = &rest[i + LANG_OPEN.len_utf8()..];
        // 3.28 audit S3 — only a short code is a switch; a stray marker is
        // dropped, not allowed to swallow the text up to the next one.
        let code = after.find(LANG_CLOSE).map(|j| &after[..j]).filter(|c| is_tag_code(c));
        let Some(code) = code else {
            pending.push_str(&rest[..i]);
            rest = after;
            continue;
        };
        pending.push_str(&rest[..i]);
        if !pending.is_empty() {
            out.push((lang.clone(), std::mem::take(&mut pending)));
        }
        lang = code.to_string();
        rest = &after[code.len() + LANG_CLOSE.len_utf8()..];
    }
    pending.push_str(rest);
    let rest = pending.as_str();
    if !rest.is_empty() {
        out.push((lang, rest.to_string()));
    }
    out.retain(|(_, t)| !t.trim().is_empty() || t.contains('\n'));
    out
}

/// A language switch's code: `ru`, `de-AT`, `na`, `=`.
fn is_tag_code(c: &str) -> bool {
    (1..=12).contains(&c.len()) && c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '=' | '_'))
}

/// 3.28 audit S3 — text with the Unicode noncharacters (U+FDD0–U+FDEF)
/// removed, so prose, an escape or a `say:` value cannot forge a switch.
pub fn strip_nonchars(s: &str) -> std::borrow::Cow<'_, str> {
    if s.chars().any(is_nonchar) {
        std::borrow::Cow::Owned(s.chars().filter(|c| !is_nonchar(*c)).collect())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

fn is_nonchar(c: char) -> bool {
    ('\u{FDD0}'..='\u{FDEF}').contains(&c)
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
        assert_eq!(preset("m3"), Some("M3"));
        assert_eq!(preset(" F5 "), Some("F5"));
        assert_eq!(preset("Milena"), None);
        assert_eq!(preset(""), None);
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
    fn voices_follow_explicit_then_per_language_then_builtin() {
        let mut map = std::collections::BTreeMap::new();
        assert_eq!(voice_for("", "ru", &map), "M1");
        assert_eq!(voice_for("Milena", "en", &map), "F1", "not a preset: the language decides");
        assert_eq!(voice_for("f3", "ru", &map), "F3");
        map.insert("ru".to_string(), "M4".to_string());
        map.insert("de".to_string(), "nonsense".to_string());
        assert_eq!(voice_for("", "ru", &map), "M4");
        assert_eq!(voice_for("", "de", &map), "F1");
    }

    #[test]
    fn language_switches_split_and_strip() {
        let t = format!("Он сказал {}Guten Tag{} и ушёл.", lang_tag("de"), lang_tag("ru"));
        assert_eq!(
            split_lang(&t, "ru"),
            vec![
                ("ru".to_string(), "Он сказал ".to_string()),
                ("de".to_string(), "Guten Tag".to_string()),
                ("ru".to_string(), " и ушёл.".to_string()),
            ]
        );
        assert_eq!(strip_lang_tags(&t), "Он сказал Guten Tag и ушёл.");
        assert_eq!(split_lang("plain", "en"), vec![("en".to_string(), "plain".to_string())]);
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

    /// 3.28 audit S3 — a stray marker neither switches language nor
    /// swallows text; a forged one in prose is removed first.
    #[test]
    fn a_stray_language_marker_swallows_nothing() {
        let t = format!("one {LANG_OPEN} two three {}four", lang_tag("de"));
        let parts = split_lang(&t, "en");
        assert_eq!(parts, vec![("en".to_string(), "one  two three ".to_string()), ("de".to_string(), "four".to_string())]);
        assert_eq!(strip_nonchars(&format!("a{LANG_OPEN}b")), "ab");
    }

}
