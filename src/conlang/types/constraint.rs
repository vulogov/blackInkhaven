//! Phonotactic constraints (LANG-1 P1.1).
//!
//! These are the *deterministic* legality rules a generated word must
//! satisfy. P1.1 covers the constraints that need no syllabification — a
//! single linear pass over the phoneme sequence decides them. Onset / coda
//! restrictions and sonority sequencing (which need syllable boundaries)
//! arrive alongside the syllabifier in a later P1 increment.

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhonotacticConstraint {
    /// No run of more than `n` consecutive consonants anywhere in the word.
    MaxClusterSize(usize),
    /// No two identical adjacent phonemes (e.g. forbids `tt`, `aa`).
    NoGeminate,
    /// Forbid phoneme `a` immediately followed by phoneme `b` (by IPA).
    ForbidBigram(String, String),
    /// No syllable onset may contain a phoneme from any listed class. (P1.2)
    ForbidInOnset(Vec<String>),
    /// No syllable coda may contain a phoneme from any listed class. (P1.2)
    ForbidInCoda(Vec<String>),
    /// A `kind` the parser does not recognise (LB-1). Kept so the rest of the
    /// block still loads; never fires; reported by `Phonology::validate`.
    Unknown(String),
    /// Enforce the Sonority Sequencing Principle: within each syllable,
    /// onset sonority strictly rises to the nucleus and coda sonority
    /// strictly falls away from it. (P1.2)
    SonoritySequencing,
}

impl PhonotacticConstraint {
    /// True when evaluating this constraint requires syllable structure (so
    /// the validator only syllabifies when something actually needs it).
    pub fn needs_syllables(&self) -> bool {
        matches!(
            self,
            Self::ForbidInOnset(_) | Self::ForbidInCoda(_) | Self::SonoritySequencing
        )
    }
}

/// Wire form: `{ kind: "max_cluster_size", value: 2 }`,
/// `{ kind: "no_geminate" }`, `{ kind: "forbid_bigram", a: "s", b: "r" }`.
#[derive(Deserialize)]
struct RawConstraint {
    kind: String,
    #[serde(default)]
    value: Option<usize>,
    #[serde(default)]
    a: Option<String>,
    #[serde(default)]
    b: Option<String>,
    #[serde(default)]
    classes: Option<Vec<String>>,
}

impl TryFrom<RawConstraint> for PhonotacticConstraint {
    type Error = String;

    fn try_from(r: RawConstraint) -> Result<Self, Self::Error> {
        match r.kind.trim().to_ascii_lowercase().as_str() {
            "max_cluster_size" | "max_cluster" => {
                let n = r.value.ok_or("max_cluster_size needs `value`")?;
                Ok(Self::MaxClusterSize(n))
            }
            "no_geminate" | "no_geminates" => Ok(Self::NoGeminate),
            "forbid_bigram" => {
                let a = r.a.ok_or("forbid_bigram needs `a`")?;
                let b = r.b.ok_or("forbid_bigram needs `b`")?;
                Ok(Self::ForbidBigram(a, b))
            }
            "forbid_in_onset" => {
                Ok(Self::ForbidInOnset(r.classes.ok_or("forbid_in_onset needs `classes`")?))
            }
            "forbid_in_coda" => {
                Ok(Self::ForbidInCoda(r.classes.ok_or("forbid_in_coda needs `classes`")?))
            }
            "sonority_sequencing" | "sonority" => Ok(Self::SonoritySequencing),
            // LB-1: an unknown kind used to fail the whole phonology parse — and
            // with it every language command. It is now carried as `Unknown`
            // and surfaced by `Phonology::validate` / `language doctor`.
            other => Ok(Self::Unknown(other.to_string())),
        }
    }
}

impl<'de> Deserialize<'de> for PhonotacticConstraint {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawConstraint::deserialize(d)?;
        PhonotacticConstraint::try_from(raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(body: &str) -> Result<PhonotacticConstraint, String> {
        crate::hjson_guard::from_str(body).map_err(|e| e.to_string())
    }

    #[test]
    fn every_kind_deserializes() {
        assert_eq!(c(r#"{ kind: "max_cluster_size", value: 2 }"#).unwrap(), PhonotacticConstraint::MaxClusterSize(2));
        assert_eq!(c(r#"{ kind: "max_cluster", value: 3 }"#).unwrap(), PhonotacticConstraint::MaxClusterSize(3));
        assert_eq!(c(r#"{ kind: "No_Geminates" }"#).unwrap(), PhonotacticConstraint::NoGeminate);
        assert_eq!(
            c(r#"{ kind: "forbid_bigram", a: "s", b: "r" }"#).unwrap(),
            PhonotacticConstraint::ForbidBigram("s".into(), "r".into())
        );
        assert_eq!(
            c(r#"{ kind: "forbid_in_onset", classes: ["N"] }"#).unwrap(),
            PhonotacticConstraint::ForbidInOnset(vec!["N".into()])
        );
        assert_eq!(
            c(r#"{ kind: "forbid_in_coda", classes: ["S", "F"] }"#).unwrap(),
            PhonotacticConstraint::ForbidInCoda(vec!["S".into(), "F".into()])
        );
        assert_eq!(c(r#"{ kind: "sonority" }"#).unwrap(), PhonotacticConstraint::SonoritySequencing);
    }

    #[test]
    fn a_missing_field_fails_and_an_unknown_kind_is_kept() {
        assert!(c(r#"{ kind: "max_cluster_size" }"#).unwrap_err().contains("needs `value`"));
        assert!(c(r#"{ kind: "forbid_bigram", a: "s" }"#).unwrap_err().contains("needs `b`"));
        assert!(c(r#"{ kind: "forbid_in_coda" }"#).unwrap_err().contains("needs `classes`"));
        assert_eq!(c(r#"{ kind: "vowel_harmony" }"#).unwrap(), PhonotacticConstraint::Unknown("vowel_harmony".into()));
    }

    #[test]
    fn only_the_syllable_constraints_need_syllables() {
        assert!(PhonotacticConstraint::SonoritySequencing.needs_syllables());
        assert!(PhonotacticConstraint::ForbidInOnset(vec![]).needs_syllables());
        assert!(PhonotacticConstraint::ForbidInCoda(vec![]).needs_syllables());
        assert!(!PhonotacticConstraint::NoGeminate.needs_syllables());
        assert!(!PhonotacticConstraint::MaxClusterSize(2).needs_syllables());
        assert!(!PhonotacticConstraint::ForbidBigram("a".into(), "b".into()).needs_syllables());
    }
}
