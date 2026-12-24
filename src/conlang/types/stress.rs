//! Stress placement (LANG-1 P1.4).
//!
//! Most natural languages have one dominant stress rule (Finnish initial,
//! French final, Polish penultimate, Latin weight-sensitive) plus lexical
//! idiosyncrasies. P1.4 models the dominant rule deterministically from
//! syllable structure. 3.26 LP-H adds secondary (alternating) stress, a
//! syllable-weight criterion that draws stress, and per-root and per-affix
//! exceptions (stress-attracting, pre-stressing and stress-neutral affixes).

use serde::Deserialize;

/// Where the primary stress lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StressPlacement {
    /// First syllable.
    Initial,
    /// Last syllable.
    Final,
    /// Second-to-last.
    #[default]
    Penultimate,
    /// Third-to-last.
    Antepenultimate,
    /// The Latin Stress Rule: the penult when it is heavy (closed or with a
    /// branching nucleus), otherwise the antepenult.
    LatinRule,
}

impl StressPlacement {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "initial" | "first" => Some(Self::Initial),
            "final" | "last" | "ultimate" => Some(Self::Final),
            "penultimate" | "penult" => Some(Self::Penultimate),
            "antepenultimate" | "antepenult" => Some(Self::Antepenultimate),
            "latin" | "weight_sensitive" | "quantity_sensitive" => Some(Self::LatinRule),
            _ => None,
        }
    }
}

/// LP-H — which way alternating secondary stress runs from the primary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    /// Toward the start of the word only.
    Left,
    /// Toward the end of the word only.
    Right,
    /// Both ways (the default).
    #[default]
    Both,
}

/// LP-H — secondary stress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Secondary {
    /// Only the primary stress.
    #[default]
    None,
    /// Every second syllable from the primary, in `Direction`.
    Alternating(Direction),
}

/// LP-H — what counts as a heavy syllable, and whether weight draws stress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Weight {
    /// A closed syllable (`CVC`) is heavy.
    pub closed: bool,
    /// A long vowel or diphthong (`CVV`) is heavy.
    pub long: bool,
    /// A heavy syllable near the stressed edge takes the primary stress.
    pub attract: bool,
}

impl Default for Weight {
    fn default() -> Self {
        Self { closed: true, long: true, attract: false }
    }
}

/// LP-H — how an affix treats stress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AffixStress {
    /// The affix takes the primary stress itself.
    Attract,
    /// The syllable just before the affix takes it.
    PreStressing,
    /// The affix is outside the stress domain: the stem keeps its stress.
    Neutral,
}

impl AffixStress {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "attract" | "attracting" | "stressed" | "stress_attracting" => Some(Self::Attract),
            "pre" | "pre_stressing" | "prestressing" => Some(Self::PreStressing),
            "neutral" | "stress_neutral" | "unstressed" => Some(Self::Neutral),
            _ => None,
        }
    }
}

/// LP-H — one exception to the rule: an affix (by morpheme id) that attracts,
/// pre-stresses or is neutral, or a root (by its headword) whose primary stress
/// is on a fixed syllable (1-based).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StressException {
    Affix { id: String, kind: AffixStress },
    Root { word: String, syllable: usize },
}

/// The language's stress rule: the primary placement, plus (LP-H) secondary
/// stress, syllable weight and exceptions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StressRule {
    pub primary: StressPlacement,
    pub secondary: Secondary,
    /// `None` → the Latin rule's default (closed or long is heavy) and no
    /// attraction.
    pub weight: Option<Weight>,
    pub exceptions: Vec<StressException>,
}

impl StressRule {
    /// A rule with only a primary placement.
#[cfg(test)]
    pub fn of(primary: StressPlacement) -> Self {
        Self { primary, ..Default::default() }
    }

    /// How affix `id` treats stress, if it is an exception.
    pub fn affix(&self, id: &str) -> Option<AffixStress> {
        self.exceptions.iter().find_map(|e| match e {
            StressException::Affix { id: i, kind } if i == id => Some(*kind),
            _ => None,
        })
    }

    /// The fixed primary syllable (1-based) of root `word`, if it is an exception.
    pub fn root(&self, word: &str) -> Option<usize> {
        self.exceptions.iter().find_map(|e| match e {
            StressException::Root { word: w, syllable } if w.trim().eq_ignore_ascii_case(word.trim()) => Some(*syllable),
            _ => None,
        })
    }
}

/// Deserialize a placement name (`"final"`) — for paradigm cells (LP-H).
pub fn de_opt_placement<'de, D>(d: D) -> Result<Option<StressPlacement>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(s) = Option::<String>::deserialize(d)? else { return Ok(None) };
    StressPlacement::parse(&s).map(Some).ok_or_else(|| {
        serde::de::Error::custom(format!(
            "unknown stress placement `{s}` (initial | final | penultimate | antepenultimate | latin)"
        ))
    })
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawWeight {
    Flag(bool),
    Full {
        #[serde(default)]
        heavy: Vec<String>,
        #[serde(default)]
        attract: bool,
    },
}

#[derive(Deserialize)]
struct RawException {
    #[serde(default)]
    affix: Option<String>,
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    syllable: Option<usize>,
}

/// Accept either the shorthand `stress: "penultimate"` or the explicit
/// `stress: { primary: "penultimate", secondary: "alternating", … }`.
#[derive(Deserialize)]
#[serde(untagged)]
enum RawStress {
    Short(String),
    Full {
        primary: String,
        #[serde(default)]
        secondary: Option<String>,
        #[serde(default)]
        direction: Option<String>,
        #[serde(default)]
        weight: Option<RawWeight>,
        #[serde(default)]
        exceptions: Vec<RawException>,
    },
}

impl<'de> Deserialize<'de> for StressRule {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;
        let (name, secondary, direction, weight, exceptions) = match RawStress::deserialize(d)? {
            RawStress::Short(s) => (s, None, None, None, Vec::new()),
            RawStress::Full { primary, secondary, direction, weight, exceptions } => {
                (primary, secondary, direction, weight, exceptions)
            }
        };
        let primary = StressPlacement::parse(&name).ok_or_else(|| {
            D::Error::custom(format!(
                "unknown stress placement `{name}` (initial | final | penultimate | \
                 antepenultimate | latin)"
            ))
        })?;
        let direction = match direction.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
            None => Direction::Both,
            Some(d) => match d.as_str() {
                "left" | "leftward" | "leftwards" | "start" => Direction::Left,
                "right" | "rightward" | "rightwards" | "end" => Direction::Right,
                "both" => Direction::Both,
                other => {
                    return Err(D::Error::custom(format!("unknown stress direction `{other}` (left | right | both)")));
                }
            },
        };
        let secondary = match secondary.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
            None => Secondary::None,
            Some(s) => match s.as_str() {
                "none" | "" => Secondary::None,
                "alternating" | "alternate" => Secondary::Alternating(direction),
                other => {
                    return Err(D::Error::custom(format!("unknown secondary stress `{other}` (alternating | none)")));
                }
            },
        };
        let weight = match weight {
            None | Some(RawWeight::Flag(false)) => None,
            Some(RawWeight::Flag(true)) => Some(Weight { attract: true, ..Default::default() }),
            Some(RawWeight::Full { heavy, attract }) => {
                let mut w = Weight { closed: heavy.is_empty(), long: heavy.is_empty(), attract };
                for h in &heavy {
                    match h.trim().to_ascii_uppercase().as_str() {
                        "CVC" | "CLOSED" => w.closed = true,
                        "CVV" | "LONG" => w.long = true,
                        "CVVC" => {
                            w.closed = true;
                            w.long = true;
                        }
                        other => {
                            return Err(D::Error::custom(format!(
                                "unknown heavy syllable shape `{other}` (CVC | CVV)"
                            )));
                        }
                    }
                }
                Some(w)
            }
        };
        let mut out = Vec::new();
        for e in exceptions {
            match (e.affix, e.root) {
                (Some(id), None) => {
                    let raw = e.kind.unwrap_or_default();
                    let kind = AffixStress::parse(&raw).ok_or_else(|| {
                        D::Error::custom(format!(
                            "stress exception for affix `{id}`: unknown kind `{raw}` (attract | pre_stressing | neutral)"
                        ))
                    })?;
                    out.push(StressException::Affix { id, kind });
                }
                (None, Some(word)) => {
                    let syllable = e.syllable.filter(|&s| s > 0).ok_or_else(|| {
                        D::Error::custom(format!("stress exception for root `{word}` needs `syllable` (1-based)"))
                    })?;
                    out.push(StressException::Root { word, syllable });
                }
                _ => return Err(D::Error::custom("a stress exception names exactly one of `affix` or `root`")),
            }
        }
        Ok(StressRule { primary, secondary, weight, exceptions: out })
    }
}

impl std::fmt::Display for StressPlacement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Initial => "initial",
            Self::Final => "final",
            Self::Penultimate => "penultimate",
            Self::Antepenultimate => "antepenultimate",
            Self::LatinRule => "latin (heavy penult, otherwise antepenult)",
        })
    }
}

impl std::fmt::Display for StressRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.primary.fmt(f)?;
        if let Some(w) = &self.weight
            && w.attract
        {
            f.write_str(", a heavy syllable draws it")?;
        }
        if let Secondary::Alternating(d) = self.secondary {
            f.write_str(match d {
                Direction::Left => ", secondary on alternate syllables before it",
                Direction::Right => ", secondary on alternate syllables after it",
                Direction::Both => ", secondary on alternate syllables",
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placements_parse_with_their_aliases() {
        for (s, p) in [
            ("initial", StressPlacement::Initial),
            ("FIRST", StressPlacement::Initial),
            ("final", StressPlacement::Final),
            ("ultimate", StressPlacement::Final),
            (" penult ", StressPlacement::Penultimate),
            ("antepenultimate", StressPlacement::Antepenultimate),
            ("quantity_sensitive", StressPlacement::LatinRule),
        ] {
            assert_eq!(StressPlacement::parse(s), Some(p), "{s}");
        }
        assert_eq!(StressPlacement::parse("second"), None);
    }

    #[test]
    fn both_wire_forms_deserialize_and_a_bad_name_is_named() {
        let short: StressRule = crate::hjson_guard::from_str(r#""penultimate""#).unwrap();
        let full: StressRule = crate::hjson_guard::from_str(r#"{ primary: "penultimate" }"#).unwrap();
        assert_eq!(short, full);
        assert_eq!(short.primary, StressPlacement::Penultimate);
        assert_eq!(short.secondary, Secondary::None);
        let e = crate::hjson_guard::from_str::<StressRule>(r#""second""#).unwrap_err().to_string();
        assert!(e.contains("unknown stress placement `second`"), "{e}");
    }

    #[test]
    fn display_round_trips_through_parse() {
        for p in [
            StressPlacement::Initial,
            StressPlacement::Final,
            StressPlacement::Penultimate,
            StressPlacement::Antepenultimate,
        ] {
            assert_eq!(StressPlacement::parse(&p.to_string()), Some(p));
        }
        assert!(StressRule::of(StressPlacement::LatinRule).to_string().starts_with("latin"));
    }

    #[test]
    fn the_lp_h_fields_deserialize() {
        let r: StressRule = crate::hjson_guard::from_str(
            r#"{
                primary: "penultimate", secondary: "alternating", direction: "left"
                weight: { heavy: ["CVC"], attract: true }
                exceptions: [ { affix: "pst", kind: "attract" }, { affix: "pl", kind: "neutral" },
                              { affix: "q", kind: "pre-stressing" }, { root: "kalama", syllable: 1 } ]
            }"#,
        )
        .unwrap();
        assert_eq!(r.secondary, Secondary::Alternating(Direction::Left));
        assert_eq!(r.weight, Some(Weight { closed: true, long: false, attract: true }));
        assert_eq!(r.affix("pst"), Some(AffixStress::Attract));
        assert_eq!(r.affix("pl"), Some(AffixStress::Neutral));
        assert_eq!(r.affix("q"), Some(AffixStress::PreStressing));
        assert_eq!(r.affix("x"), None);
        assert_eq!(r.root("Kalama"), Some(1));
        assert!(r.to_string().contains("heavy syllable draws it"), "{r}");
        let flag: StressRule = crate::hjson_guard::from_str(r#"{ primary: "final", weight: true }"#).unwrap();
        assert_eq!(flag.weight, Some(Weight { closed: true, long: true, attract: true }));
        for bad in [
            r#"{ primary: "final", secondary: "every" }"#,
            r#"{ primary: "final", weight: { heavy: ["CCV"] } }"#,
            r#"{ primary: "final", exceptions: [ { affix: "a", kind: "loud" } ] }"#,
            r#"{ primary: "final", exceptions: [ { root: "a" } ] }"#,
        ] {
            assert!(crate::hjson_guard::from_str::<StressRule>(bad).is_err(), "{bad}");
        }
    }
}
