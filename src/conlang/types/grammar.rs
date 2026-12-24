//! Grammar typological spec (LANG-1 P3.4 · 1.7 Wave-2 typed blocks).
//!
//! The language's answers to the typological questionnaire — a map of
//! WALS-aligned feature id → chosen value — stored as a `{ grammar: { … } }`
//! HJSON paragraph under the Grammar chapter. The catalog of features +
//! options lives in `conlang::grammar`; the AI grammar book (P6) reads these
//! tags.
//!
//! 1.7 adds optional *typed grammar blocks* alongside the flat feature map — the
//! schema the later syntax engine reads. This slice ships two: `ug_parameters`
//! (principles-and-parameters settings) and `verb_classes` (verb valence). Both
//! default to empty, so existing `{ grammar: … }` blocks are unchanged.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One verb class: a name and its valence (argument structure).
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct VerbClass {
    pub name: String,
    /// `intransitive` | `transitive` | `ditransitive` | `impersonal` (validated
    /// against `conlang::grammar::VERB_VALENCES`).
    #[serde(default)]
    pub valence: String,
    /// Optional free-text note (an example verb, a subclass label).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// 3.26 LP-I — how an intransitive subject of this class is marked in an
    /// active–stative language: `agent` (agentive, the default) or `patient`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
    /// 3.26 LP-I — the verbs of this class: headwords or their glosses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verbs: Vec<String>,
}

/// 3.26 LP-I — one verb category the language marks (tense, aspect, mood,
/// evidential) and how: by an affix (a cell of the verb's paradigm), by an
/// auxiliary (a separate word with its own paradigm) or by a particle.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct VerbFeature {
    /// `tense` | `aspect` | `mood` | `evidential`.
    pub feature: String,
    /// `affix` (the default) | `auxiliary` | `particle`.
    #[serde(default)]
    pub by: String,
    /// The auxiliary or particle used for every value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
    /// Value → auxiliary or particle, when each value has its own word.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub words: BTreeMap<String, String>,
    /// The auxiliary's paradigm (its cells carry the value and agreement).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paradigm: Option<String>,
    /// `before` | `after` the verb. Unset: before, or after in a verb-final
    /// language.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub position: String,
}

impl VerbFeature {
    /// The marking strategy, normalised (`affix` when unset).
    pub fn strategy(&self) -> &str {
        match self.by.trim().to_lowercase().as_str() {
            "auxiliary" | "aux" => "auxiliary",
            "particle" | "word" => "particle",
            _ => "affix",
        }
    }
}

/// 3.26 LP-I — one case of the language: the id the syntax asks for (`nom`,
/// `erg`, `dat`, `loc`, …) and the spellings its paradigm cells use. Written
/// as a bare string (`"erg"`) or as `{ id, spellings }`.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct CaseDef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spellings: Vec<String>,
}

impl<'de> Deserialize<'de> for CaseDef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Id(String),
            Full {
                id: String,
                #[serde(default)]
                spellings: Vec<String>,
                #[serde(default)]
                name: Option<String>,
            },
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Id(id) => CaseDef { id, spellings: Vec::new() },
            Raw::Full { id, mut spellings, name } => {
                if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
                    spellings.push(n);
                }
                CaseDef { id, spellings }
            }
        })
    }
}

/// 3.26 LP-I — split ergativity: an ergative language is ergative only where
/// the split says (`by: aspect`, `ergative: ["pfv"]`; `by: tense`; or
/// `by: person`, `ergative: ["3"]`) and accusative elsewhere.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct SplitErgativity {
    /// `aspect` | `tense` | `person`.
    pub by: String,
    /// The values (aspects, tenses or persons of the agent) that are ergative.
    #[serde(default)]
    pub ergative: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct GrammarSpec {
    #[serde(default)]
    pub grammar: BTreeMap<String, String>,
    /// Principles-and-parameters settings (`head_final`, `pro_drop`, …), each a
    /// parameter id → value. Validated against `conlang::grammar::UG_PARAMETERS`.
    #[serde(default)]
    pub ug_parameters: BTreeMap<String, String>,
    /// The language's verb classes by valence.
    #[serde(default)]
    pub verb_classes: Vec<VerbClass>,
    /// 3.26 LP-I — the verb categories the language marks, and how.
    #[serde(default)]
    pub verb_features: Vec<VerbFeature>,
    /// 3.26 LP-I — the language's cases and their spellings. Empty: the
    /// default set (nom, acc, erg, abs, dat, gen, …).
    #[serde(default)]
    pub cases: Vec<CaseDef>,
    /// 3.26 LP-I — where an ergative language is ergative.
    #[serde(default)]
    pub split_ergativity: Option<SplitErgativity>,
}

impl GrammarSpec {
    /// Whether the spec carries any typology content at all.
    pub fn has_content(&self) -> bool {
        !self.grammar.is_empty()
            || !self.ug_parameters.is_empty()
            || !self.verb_classes.is_empty()
            || !self.verb_features.is_empty()
            || !self.cases.is_empty()
            || self.split_ergativity.is_some()
    }

    /// 3.26 LP-I — a spec holding only the flat feature map (the shape the
    /// older `typology` callers pass).
    pub fn of_typology(typology: &BTreeMap<String, String>) -> Self {
        GrammarSpec { grammar: typology.clone(), ..Default::default() }
    }

    /// 3.26 LP-I — how the language marks a verb category, if it declares it.
    pub fn verb_feature(&self, feature: &str) -> Option<&VerbFeature> {
        self.verb_features.iter().find(|f| f.feature.trim().eq_ignore_ascii_case(feature))
    }

    /// 3.26 LP-I — the verb class a verb belongs to (by headword or gloss).
    pub fn verb_class_of(&self, root: &str, gloss: &str) -> Option<&VerbClass> {
        let gloss = gloss.trim().trim_start_matches("to ").trim();
        self.verb_classes.iter().find(|c| {
            c.verbs.iter().any(|v| {
                let v = v.trim();
                v.eq_ignore_ascii_case(root) || v.trim_start_matches("to ").trim().eq_ignore_ascii_case(gloss)
            })
        })
    }

    /// Parse a `{ grammar: { … } }` block (optionally with `ug_parameters` and
    /// `verb_classes`). Returns `None` for an empty spec so the loader can skip
    /// non-typology paragraphs in the Grammar chapter.
    pub fn from_hjson(body: &str) -> Result<Option<Self>, String> {
        if body.trim().is_empty() {
            return Ok(None);
        }
        let block = crate::language_entry::extract_hjson_block(body).unwrap_or(body);
        match crate::hjson_guard::from_str::<Self>(block) {
            Ok(s) if s.has_content() => Ok(Some(s)),
            Ok(_) => Ok(None),
            Err(e) => Err(format!("grammar HJSON parse failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lp_i_blocks_parse_in_both_shapes() {
        let s = GrammarSpec::from_hjson(
            r#"{ grammar: { alignment: "ergative_absolutive" }
                verb_classes: [ { name: "fall", valence: "intransitive", subject: "patient", verbs: ["tasa", "to fall"] } ]
                verb_features: [ { feature: "tense", by: "auxiliary", words: { pst: "esa" }, paradigm: "aux" } ]
                cases: [ "erg", { id: "abs", spellings: ["absolutive"], name: "zero" } ]
                split_ergativity: { by: "person", ergative: ["3"] } }"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(s.verb_feature("Tense").map(|f| f.strategy()), Some("auxiliary"));
        assert_eq!(s.cases[0], CaseDef { id: "erg".into(), spellings: vec![] });
        assert_eq!(s.cases[1].spellings, vec!["absolutive".to_string(), "zero".to_string()]);
        assert_eq!(s.split_ergativity.as_ref().map(|x| x.by.as_str()), Some("person"));
        assert_eq!(s.verb_class_of("tasa", "").map(|c| c.subject.as_str()), Some("patient"));
        assert_eq!(s.verb_class_of("xx", "to fall").map(|c| c.name.as_str()), Some("fall"));
        // A spec with only the new blocks still counts as content.
        assert!(GrammarSpec::from_hjson(r#"{ cases: ["nom"] }"#).unwrap().is_some());
    }
}
