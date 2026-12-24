//! Morphology (LANG-1 P3.1).
//!
//! Morpheme inventory + paradigm templates, reconstructed from the typed
//! HJSON block in the language's `Morphology` chapter. A paradigm template
//! lists cells (feature bundles) and the morpheme sequence each cell applies
//! to a root; the generator (`morphology::paradigm`) realizes them into
//! surface forms, running the P1.3 allophony engine across the affix
//! boundaries. P3.1 covers prefix + suffix affixes; infix / circumfix /
//! processes (ablaut, reduplication) arrive in later P3 increments.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::AllophonyRule;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AffixPosition {
    Prefix,
    Suffix,
    Infix,
    Circumfix,
}

impl AffixPosition {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "prefix" => Some(Self::Prefix),
            "suffix" => Some(Self::Suffix),
            "infix" => Some(Self::Infix),
            "circumfix" => Some(Self::Circumfix),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for AffixPosition {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(d)?;
        AffixPosition::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown affix position `{s}` (prefix | suffix | infix | circumfix)"
            ))
        })
    }
}

/// A non-concatenative morphological *process* — one that changes the stem
/// itself rather than gluing an affix to its edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MorphProcess {
    /// Internal sound change (e.g. a vowel swap: `sing` → `sang`), expressed as
    /// SPE `rules` applied to the stem.
    Ablaut,
    /// Copying part (or all) of the stem; the `reduplicate` mode says how much.
    Reduplication,
    /// LP-H — root-and-pattern (templatic) morphology: the root's consonants
    /// fill the `C` slots of a vocalic `pattern` (`CaCiC`, `maCCuuC`). A digit
    /// slot names a radical by number, so `Ca22aC` geminates the second.
    Template,
}

impl<'de> Deserialize<'de> for MorphProcess {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(d)?;
        match s.trim().to_ascii_lowercase().as_str() {
            "ablaut" | "apophony" => Ok(Self::Ablaut),
            "reduplication" | "reduplicate" | "reduplicative" => Ok(Self::Reduplication),
            "root_pattern" | "template" | "templatic" | "pattern" => Ok(Self::Template),
            other => Err(serde::de::Error::custom(format!(
                "unknown morphological process `{other}` (ablaut | reduplication | root_pattern)"
            ))),
        }
    }
}

/// One morpheme. Most are *concatenative* affixes (a `form` glued at a
/// `position`: prefix / suffix / infix / circumfix). A morpheme may instead be
/// a non-concatenative `process` (ablaut or reduplication) that reshapes the
/// stem.
#[derive(Debug, Clone, Deserialize)]
pub struct MorphemeSpec {
    /// Reference id used by paradigm cells.
    pub id: String,
    /// Leipzig-style gloss tag (`PL`, `PST`, `DAT`).
    #[serde(default)]
    pub gloss: String,
    /// The affix's written form (`i`, `ne`, `ge`). For a circumfix, a `_` marks
    /// where the stem goes (`ge_t` → `ge` + stem + `t`).
    #[serde(default)]
    pub form: String,
    /// Where a concatenative affix attaches. Absent for a `process` morpheme.
    #[serde(default)]
    pub position: Option<AffixPosition>,
    /// Grammatical category (`number`, `tense`, `case`) — used to group affixes
    /// in the reference grammar.
    #[serde(default)]
    pub category: String,
    /// The value within the category (`plural`, `past`, `dative`).
    #[serde(default)]
    pub value: String,
    /// How close this affix sits to the root when several affixes of the same
    /// side stack: `0` = any position (the declared order is kept), `1` =
    /// immediately next to the root, `2` = the next slot out, and so on. A
    /// lower non-zero value is closer to the root; `0` affixes drift outermost.
    #[serde(default)]
    pub precedence: u8,
    /// A non-concatenative process instead of an affix (`ablaut` /
    /// `reduplication`).
    #[serde(default)]
    pub process: Option<MorphProcess>,
    /// SPE rules applied to the stem for an `ablaut` process (`i > a`).
    #[serde(default)]
    pub rules: Vec<AllophonyRule>,
    /// The reduplication mode: `full` | `initial_cv` | `initial_syllable` |
    /// `final_syllable`.
    #[serde(default)]
    pub reduplicate: Option<String>,
    /// Where an *infix* lands inside the stem: `before_first_vowel` (the
    /// default — i.e. after the first consonant) or `after_first_vowel`.
    #[serde(default)]
    pub anchor: Option<String>,
    /// LP-H — the vocalic pattern of a `root_pattern` process (`CaCiC`).
    #[serde(default)]
    pub pattern: Option<String>,
    /// LP-H — the affix's tone melody (`"H"`, `"L H"`), mapped onto its own
    /// syllables; an affix with no vowel carries a floating tone that docks on
    /// the nearest syllable of the stem.
    #[serde(default)]
    pub tone: Option<String>,
}

/// One cell of a paradigm: a feature bundle + the morphemes (by id) it
/// applies to the root.
#[derive(Debug, Clone, Deserialize)]
pub struct ParadigmCell {
    #[serde(default)]
    pub features: BTreeMap<String, String>,
    #[serde(default)]
    pub morphemes: Vec<String>,
    /// LP-H — a stress shift that marks the cell (`stress: "final"`), alone or
    /// with affixes.
    #[serde(default, deserialize_with = "super::stress::de_opt_placement")]
    pub stress: Option<super::stress::StressPlacement>,
    /// LP-H — a tone replacement that marks the cell (`tone: "L"`): the
    /// melody replaces the root's own.
    #[serde(default)]
    pub tone: Option<String>,
}

/// LP-H — a word class's morphology: its default paradigm (for entries that
/// name none) and the categories every word of the class marks.
#[derive(Debug, Clone, Deserialize)]
pub struct WordClass {
    /// The part of speech (`verb`), compared case-insensitively with an
    /// entry's `type`.
    pub pos: String,
    #[serde(default)]
    pub paradigm: Option<String>,
    /// Categories (`tense`) a parse of this class must mark, by an affix or a
    /// zero-marked cell.
    #[serde(default)]
    pub required: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ParadigmTemplate {
    pub name: String,
    #[serde(default)]
    pub cells: Vec<ParadigmCell>,
}

/// A *derivational* rule — applies an affix to a root to coin a new lexeme
/// (an agent noun, a verbal noun, …), as opposed to an inflectional paradigm
/// cell (a grammatical form of the same lexeme).
#[derive(Debug, Clone, Deserialize)]
pub struct DerivationRule {
    pub name: String,
    /// Gloss tag for the derived sense (`AGENT`, `DIM`), used when no
    /// `gloss_template` is given.
    #[serde(default)]
    pub gloss: String,
    /// The affix form.
    #[serde(default)]
    pub form: String,
    pub position: AffixPosition,
    /// Applies only to roots of this part of speech (`None` = any).
    #[serde(default)]
    pub from_pos: Option<String>,
    /// Part of speech of the derived lexeme.
    #[serde(default)]
    pub to_pos: String,
    /// Optional gloss template; `{}` is replaced by the root's gloss
    /// (`"one who {}s"`, `"little {}"`).
    #[serde(default)]
    pub gloss_template: Option<String>,
}

/// An *agreement* (concord) rule: a `dependent` word copies grammatical
/// `features` from the `head` it modifies, and realises them through a named
/// `paradigm`. E.g. an adjective agrees with its noun in number and case; a
/// verb agrees with its subject in person and number.
#[derive(Debug, Clone, Deserialize)]
pub struct AgreementRule {
    /// The part of speech that agrees (`adjective`, `verb`, `determiner`).
    pub dependent: String,
    /// What it agrees with (`noun`, `subject`); informational, for the grammar.
    #[serde(default)]
    pub head: String,
    /// The features copied from the head (`number`, `case`, `gender`, `person`).
    #[serde(default)]
    pub features: Vec<String>,
    /// The paradigm used to realise the dependent's agreeing form.
    pub paradigm: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Morphology {
    /// Typological type (`agglutinative` / `fusional` / …); informational.
    #[serde(default)]
    #[allow(dead_code)]
    pub kind: String,
    #[serde(default)]
    pub morphemes: Vec<MorphemeSpec>,
    #[serde(default)]
    pub paradigms: Vec<ParadigmTemplate>,
    /// Derivational rules (P3.3).
    #[serde(default)]
    pub derivations: Vec<DerivationRule>,
    /// Agreement / concord rules (P3.x).
    #[serde(default)]
    pub agreement: Vec<AgreementRule>,
    /// LP-H — word classes: default paradigms and required categories.
    #[serde(default)]
    pub word_classes: Vec<WordClass>,
}

impl Morphology {
    /// Parse from a `Morphology`-chapter paragraph body (pure HJSON or a
    /// fenced ```` ```hjson ```` block, like the phonology / dictionary).
    pub fn from_hjson(body: &str) -> Result<Option<Self>, String> {
        if body.trim().is_empty() {
            return Ok(None);
        }
        let block = crate::language_entry::extract_hjson_block(body).unwrap_or(body);
        crate::hjson_guard::from_str::<Self>(block)
            .map(Some)
            .map_err(|e| format!("morphology HJSON parse failed: {e}"))
    }

    pub fn morpheme(&self, id: &str) -> Option<&MorphemeSpec> {
        self.morphemes.iter().find(|m| m.id == id)
    }

    pub fn paradigm(&self, name: &str) -> Option<&ParadigmTemplate> {
        self.paradigms.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// LP-H — what in the block cannot work as written: a cell naming an
    /// undeclared morpheme, a `root_pattern` with no pattern or no `C` slot,
    /// a word class whose paradigm is not declared. `(location, message)`.
    pub fn validate(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (i, m) in self.morphemes.iter().enumerate() {
            if m.process == Some(MorphProcess::Template) {
                match m.pattern.as_deref().map(str::trim) {
                    None | Some("") => out.push((
                        format!("morphemes[{i}] `{}`", m.id),
                        "a root_pattern morpheme needs a `pattern` (`CaCiC`)".to_string(),
                    )),
                    Some(p) if !p.chars().any(|c| c == 'C' || c.is_ascii_digit()) => out.push((
                        format!("morphemes[{i}] `{}`", m.id),
                        format!("the pattern `{p}` has no `C` (or numbered) slot for the root's consonants"),
                    )),
                    _ => {}
                }
            }
        }
        for t in &self.paradigms {
            for (k, c) in t.cells.iter().enumerate() {
                for id in &c.morphemes {
                    if self.morpheme(id).is_none() {
                        out.push((
                            format!("paradigms `{}` cell {}", t.name, k + 1),
                            format!("morpheme `{id}` is not declared in `morphemes`"),
                        ));
                    }
                }
            }
        }
        for wc in &self.word_classes {
            if let Some(p) = &wc.paradigm
                && self.paradigm(p).is_none()
            {
                out.push((format!("word_classes `{}`", wc.pos), format!("paradigm `{p}` is not declared")));
            }
        }
        out
    }

    /// LP-H — the word class `pos` belongs to, if declared.
    pub fn word_class(&self, pos: &str) -> Option<&WordClass> {
        let pos = pos.trim();
        self.word_classes.iter().find(|c| c.pos.trim().eq_ignore_ascii_case(pos))
    }

    /// LP-H — the paradigm an entry inflects by: its own `paradigm`, or its
    /// word class's default.
    pub fn paradigm_for(&self, entry_paradigm: Option<&str>, pos: &str) -> Option<&ParadigmTemplate> {
        match entry_paradigm {
            Some(p) => self.paradigm(p),
            None => self.word_class(pos)?.paradigm.as_deref().and_then(|p| self.paradigm(p)),
        }
    }

    /// The agreement rule for a dependent part of speech, if any.
    pub fn agreement_for(&self, dependent: &str) -> Option<&AgreementRule> {
        self.agreement.iter().find(|a| a.dependent.eq_ignore_ascii_case(dependent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lp_h_fields_parse_and_validate() {
        let m = Morphology::from_hjson(
            r#"{
                morphemes: [
                    { id: "pfv", gloss: "PFV", process: "root_pattern", pattern: "CaCaC", tone: "H" }
                    { id: "bad", process: "template" }
                    { id: "flat", process: "pattern", pattern: "aa" }
                ]
                paradigms: [ { name: "verb", cells: [
                    { features: { aspect: "pfv" }, morphemes: ["pfv"], stress: "final", tone: "L" }
                    { features: {}, morphemes: ["nope"] }
                ] } ]
                word_classes: [ { pos: "Verb", paradigm: "verb", required: ["aspect"] }, { pos: "noun", paradigm: "noun" } ]
            }"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(m.morphemes[0].process, Some(MorphProcess::Template));
        assert_eq!(m.morphemes[0].tone.as_deref(), Some("H"));
        let cell = &m.paradigms[0].cells[0];
        assert_eq!(cell.stress, Some(super::super::stress::StressPlacement::Final));
        assert_eq!(cell.tone.as_deref(), Some("L"));
        assert_eq!(m.paradigm_for(None, "verb").map(|t| t.name.as_str()), Some("verb"));
        assert_eq!(m.paradigm_for(Some("verb"), "noun").map(|t| t.name.as_str()), Some("verb"));
        assert!(m.paradigm_for(None, "adjective").is_none());
        assert_eq!(m.word_class("verb").unwrap().required, ["aspect"]);
        let v: Vec<String> = m.validate().into_iter().map(|(at, msg)| format!("{at}: {msg}")).collect();
        assert_eq!(v.len(), 4, "{v:?}");
        assert!(v[0].contains("`bad`") && v[0].contains("needs a `pattern`"), "{v:?}");
        assert!(v[1].contains("`flat`") && v[1].contains("no `C`"), "{v:?}");
        assert!(v[2].contains("cell 2") && v[2].contains("`nope`"), "{v:?}");
        assert!(v[3].contains("word_classes `noun`"), "{v:?}");
        let e = Morphology::from_hjson(r#"{ paradigms: [ { name: "v", cells: [ { stress: "middle" } ] } ] }"#).unwrap_err();
        assert!(e.contains("unknown stress placement `middle`"), "{e}");
    }
}
