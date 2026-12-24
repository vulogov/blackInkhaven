//! Tone systems (LANG-1 P1.6).
//!
//! A tone language marks each syllable with a tone (a register level like
//! H/L, a contour like rising/falling, or a pitch accent). Lexicon entries
//! carry per-syllable tones; **tone sandhi** rewrites the tone string in
//! context (Mandarin's classic third-tone sandhi: a low-dipping tone before
//! another becomes rising — `3 > 2 / _ 3`). Sandhi reuses the same ordered
//! context-rewrite engine as allophony, applied to tone labels instead of
//! phonemes — so a `ToneSandhiRule` *is* an [`AllophonyRule`].
//!
//! The evaluator's input — per-syllable lexical tone — comes from the
//! lexicon (P2). The sandhi rules and the engine ship here so the system is
//! complete and testable with an explicit tone sequence.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::AllophonyRule;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToneKind {
    Register,
    Contour,
    PitchAccent,
}

impl ToneKind {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "register" | "level" => Some(Self::Register),
            "contour" => Some(Self::Contour),
            "pitch_accent" | "pitch-accent" | "accent" => Some(Self::PitchAccent),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for ToneKind {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(d)?;
        ToneKind::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown tone kind `{s}` (register | contour | pitch_accent)"
            ))
        })
    }
}

/// A tone system: its kind, the inventory of tone labels, optional tone
/// classes (for sandhi contexts like `T` = any tone), and the ordered
/// sandhi rules.
#[derive(Debug, Clone, Deserialize)]
pub struct ToneSystem {
    /// Classification. LP-G — validated: a contour system must name its
    /// contours, a pitch-accent word carries at most one accent (the first
    /// label), and every kind needs tone-bearing units (vowels).
    pub kind: ToneKind,
    /// Tone labels, e.g. `["H", "L"]` or Mandarin `["1", "2", "3", "4"]`.
    /// LP-G — an entry's lexical `tone` is checked against them.
    #[serde(default)]
    pub tones: Vec<String>,
    /// Named tone classes for sandhi contexts (default empty → literal
    /// tone matching).
    #[serde(default)]
    pub classes: BTreeMap<String, Vec<String>>,
    /// Ordered tone-sandhi rules (same notation as allophony, over tones).
    #[serde(default)]
    pub sandhi: Vec<AllophonyRule>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(body: &str) -> Result<ToneSystem, String> {
        crate::hjson_guard::from_str(body).map_err(|e| e.to_string())
    }

    #[test]
    fn kinds_parse_with_their_aliases() {
        for (s, k) in [
            ("register", ToneKind::Register),
            ("Level", ToneKind::Register),
            ("contour", ToneKind::Contour),
            ("pitch_accent", ToneKind::PitchAccent),
            ("pitch-accent", ToneKind::PitchAccent),
            ("accent", ToneKind::PitchAccent),
        ] {
            assert_eq!(ToneKind::parse(s), Some(k), "{s}");
        }
        assert_eq!(ToneKind::parse("melodic"), None);
    }

    #[test]
    fn a_system_deserializes_with_defaults_and_rejects_an_unknown_kind() {
        let t = system(r#"{ kind: "contour", tones: ["1", "2", "3"], classes: { Low: ["3"] }, sandhi: [ { rule: "3 > 2 / _ 3" } ] }"#).unwrap();
        assert_eq!(t.kind, ToneKind::Contour);
        assert_eq!(t.tones, vec!["1", "2", "3"]);
        assert_eq!(t.classes["Low"], vec!["3"]);
        assert_eq!(t.sandhi.len(), 1);
        // tones / classes / sandhi default to empty.
        let t = system(r#"{ kind: "register" }"#).unwrap();
        assert!(t.tones.is_empty() && t.classes.is_empty() && t.sandhi.is_empty());
        let e = system(r#"{ kind: "melodic" }"#).unwrap_err();
        assert!(e.contains("unknown tone kind `melodic`"), "{e}");
    }
}
