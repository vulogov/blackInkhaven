//! Structural validation of a loaded phonology (LANG-BUGFIX-1, LB-1 / LB-2).
//!
//! Parsing is deliberately tolerant — an unknown constraint kind no longer
//! disables the language (LB-1) — so the checks that used to be hard parse
//! errors, plus the ones that were never made at all (LB-2: undeclared class
//! names, rule targets that can never match), live here as [`Finding`]s.
//! The CLI loader prints them as warnings; `language doctor` reports them.

use std::fmt;

use super::template::TemplateAtom;
use super::{AllophonyRule, PatternAtom, Phonology, PhonotacticConstraint};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Something is off but the block still works as the author probably
    /// intended (a bigram over a non-phoneme, a class member outside the
    /// inventory).
    Warning,
    /// Part of the block is silently ignored or can never apply (an unknown
    /// constraint kind, an undeclared class, a rule target that spans two
    /// segments).
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

/// One validation finding, located by the HJSON path it concerns
/// (`constraints[2]`, `templates.root[0] "C V N"`, `allophony[1] "ai > e"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub location: String,
    pub message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.severity.as_str(), self.location, self.message)
    }
}

/// What a rule / constraint symbol resolves to inside one symbol space.
enum Symbol {
    Class,
    Unit,
    /// Not a unit itself, but a concatenation of ≥ 2 declared units.
    Sequence(Vec<String>),
    Unknown,
}

/// A symbol space: the declared units (phoneme IPA, or tone labels) plus
/// the class names that may stand for a set of them.
struct Vocabulary<'a> {
    units: Vec<&'a str>,
    classes: Vec<&'a str>,
}

impl<'a> Vocabulary<'a> {
    fn classify(&self, s: &str) -> Symbol {
        if self.classes.contains(&s) {
            return Symbol::Class;
        }
        if self.units.contains(&s) {
            return Symbol::Unit;
        }
        match self.split(s) {
            Some(parts) if parts.len() >= 2 => Symbol::Sequence(parts),
            _ => Symbol::Unknown,
        }
    }

    /// Greedy longest-unit decomposition of `s`; `None` unless the whole
    /// string is covered (shared with rule resolution, LI-4).
    fn split(&self, s: &str) -> Option<Vec<String>> {
        super::allophony::split_units(s, &self.units)
    }
}

fn template_text(pattern: &[TemplateAtom]) -> String {
    pattern
        .iter()
        .map(|a| match a {
            TemplateAtom::Class(c) => c.clone(),
            TemplateAtom::OptionalClass(c) => format!("({c})"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn finding(severity: Severity, location: impl Into<String>, message: impl Into<String>) -> Finding {
    Finding { severity, location: location.into(), message: message.into() }
}

/// Explain an unresolvable symbol in a rule position (`target`, `replacement`,
/// `context`).
fn symbol_problem(vocab: &Vocabulary, what: &str, sym: &str, unit_noun: &str) -> Option<(Severity, String)> {
    match vocab.classify(sym) {
        Symbol::Class | Symbol::Unit => None,
        // A loaded rule has had its joined tokens split (LI-4), so a sequence
        // reaching here was built without `resolve` — it is one symbol to the
        // matcher and can only match a unit spelled exactly so.
        Symbol::Sequence(parts) => Some((
            if what == "replacement" { Severity::Warning } else { Severity::Error },
            format!(
                "{what} `{sym}` spans {} {unit_noun}s ({}) and is read as one segment — write it as `{}`",
                parts.len(),
                parts.join(" "),
                parts.join(" ")
            ),
        )),
        Symbol::Unknown => {
            // A replacement may legitimately be a surface allophone that is not
            // in the (underlying) inventory; a target or context cannot match
            // anything that is not declared.
            if what == "replacement" {
                None
            } else {
                Some((Severity::Error, format!("{what} `{sym}` is neither a declared {unit_noun} nor a class")))
            }
        }
    }
}

/// A joined token the author wrote (`abc`) that the inventory split one way
/// (`ab c`) but could also split another (`a bc`): the rule fires on the
/// greedy reading, and the author should spell out the one they meant.
fn ambiguous_split(vocab: &Vocabulary, what: &str, tok: &str, unit_noun: &str) -> Option<String> {
    if vocab.classes.contains(&tok) || vocab.units.contains(&tok) {
        return None;
    }
    let greedy = vocab.split(tok).filter(|p| p.len() >= 2)?;
    let other = super::allophony::alternative_split(tok, &vocab.units, &greedy)?;
    Some(format!(
        "{what} `{tok}` is read as the {unit_noun}s `{}` but could also be `{}` — write it with spaces",
        greedy.join(" "),
        other.join(" ")
    ))
}

/// LP-A — a feature matrix or a position-by-position mapping that cannot do
/// what it says for part of the inventory: a segment with no feature row, a
/// feature change with no inventory target, classes of unequal size. The
/// engine leaves those segments unchanged; say so instead of staying silent.
fn check_mapping(phon: &Phonology, location: &str, rule: &AllophonyRule, out: &mut Vec<Finding>) {
    use crate::conlang::phonology::rewrite::{self, Env};
    use crate::conlang::types::RhsAtom;

    let env = Env::phonology(phon);
    let inventory: Vec<&str> = phon.phonemes.iter().map(|p| p.ipa.as_str()).collect();
    let unrowed: Vec<&str> =
        inventory.iter().copied().filter(|p| rewrite::lenient_features(p).is_none()).collect();
    let uses_features = rule
        .lhs
        .iter()
        .chain(&rule.left)
        .chain(&rule.right)
        .any(|a| matches!(a, PatternAtom::Features(_)))
        || rule.rhs.iter().any(|r| matches!(r, RhsAtom::Features(_)));
    if uses_features && !unrowed.is_empty() {
        out.push(finding(
            Severity::Warning,
            location,
            format!(
                "{} not in the feature table, so a `[±feature]` matrix never matches {}",
                unrowed.join(", "),
                if unrowed.len() == 1 { "it" } else { "them" }
            ),
        ));
    }
    if rule.rhs.len() != rule.lhs.len() {
        return;
    }
    for (l, r) in rule.lhs.iter().zip(&rule.rhs) {
        match r {
            RhsAtom::Features(spec) => {
                let stuck: Vec<&str> = inventory
                    .iter()
                    .copied()
                    .filter(|p| rewrite::segment_matches(env, l, p))
                    .filter(|p| rewrite::feature_change(env, p, spec).is_none())
                    .collect();
                if !stuck.is_empty() {
                    out.push(finding(
                        Severity::Warning,
                        location,
                        format!(
                            "`{}` has no inventory segment for {} — {} unchanged",
                            r.display(),
                            stuck.iter().map(|p| format!("/{p}/")).collect::<Vec<_>>().join(", "),
                            if stuck.len() == 1 { "it stays" } else { "they stay" }
                        ),
                    ));
                }
            }
            RhsAtom::Literal(target) if phon.classes.contains_key(target) => {
                let from_len = match l {
                    PatternAtom::Symbol(s) => phon.classes.get(s).map(Vec::len),
                    PatternAtom::Set(m) => Some(m.len()),
                    _ => None,
                };
                let to_len = phon.classes[target].len();
                if let Some(n) = from_len
                    && n != to_len
                {
                    out.push(finding(
                        Severity::Warning,
                        location,
                        format!(
                            "maps {n} member(s) onto class `{target}`'s {to_len} by position — the extra member(s) stay unchanged"
                        ),
                    ));
                }
            }
            _ => {}
        }
    }
}

fn check_rule(vocab: &Vocabulary, location: &str, rule: &AllophonyRule, unit_noun: &str, out: &mut Vec<Finding>) {
    for atom in &rule.lhs {
        for s in atom.symbols() {
            if let Some((sev, msg)) = symbol_problem(vocab, "target", s, unit_noun) {
                out.push(finding(sev, location, msg));
            }
        }
    }
    for r in &rule.rhs {
        let syms: Vec<&str> = match r {
            crate::conlang::types::RhsAtom::Literal(s) => vec![s.as_str()],
            crate::conlang::types::RhsAtom::Set(m) => m.iter().map(String::as_str).collect(),
            crate::conlang::types::RhsAtom::Features(_) => Vec::new(),
        };
        for s in syms {
            if let Some((sev, msg)) = symbol_problem(vocab, "replacement", s, unit_noun) {
                out.push(finding(sev, location, msg));
            }
        }
    }
    for atom in rule.left.iter().chain(rule.right.iter()) {
        for s in atom.symbols() {
            if let Some((sev, msg)) = symbol_problem(vocab, "context", s, unit_noun) {
                out.push(finding(sev, location, msg));
            }
        }
    }
    // LI-4: a joined token that was split against the inventory is fine
    // unless the split was ambiguous.
    if let Some((lhs, rhs)) = rule.source_tokens() {
        for (what, toks) in [("target", &lhs), ("replacement", &rhs)] {
            for tok in toks {
                if let Some(msg) = ambiguous_split(vocab, what, tok, unit_noun) {
                    out.push(finding(Severity::Warning, location, msg));
                }
            }
        }
    }
}

impl Phonology {
    /// Validate the block's internal references (LB-1 / LB-2). An empty
    /// result means every class, constraint, template and rule refers to
    /// something declared and can apply as written.
    pub fn validate(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        let vocab = Vocabulary {
            units: self.phonemes.iter().map(|p| p.ipa.as_str()).collect(),
            classes: self.classes.keys().map(String::as_str).collect(),
        };

        // Duplicate phonemes shadow each other in every lookup.
        for (i, p) in self.phonemes.iter().enumerate() {
            if self.phonemes[..i].iter().any(|q| q.ipa == p.ipa) {
                out.push(finding(
                    Severity::Warning,
                    format!("phonemes[{i}]"),
                    format!("phoneme `{}` is declared more than once", p.ipa),
                ));
            }
        }

        for (name, members) in &self.classes {
            for m in members {
                if !vocab.units.contains(&m.as_str()) {
                    out.push(finding(
                        Severity::Warning,
                        format!("classes.{name}"),
                        format!("member `{m}` is not in the phoneme inventory"),
                    ));
                }
            }
        }

        for (i, c) in self.constraints.iter().enumerate() {
            let loc = format!("constraints[{i}]");
            match c {
                PhonotacticConstraint::Unknown(kind) => out.push(finding(
                    Severity::Error,
                    loc,
                    format!(
                        "unknown constraint kind `{kind}` — this constraint is ignored (known: max_cluster_size, no_geminate, forbid_bigram, forbid_in_onset, forbid_in_coda, sonority_sequencing)"
                    ),
                )),
                PhonotacticConstraint::ForbidInOnset(classes) | PhonotacticConstraint::ForbidInCoda(classes) => {
                    for cl in classes {
                        if !vocab.classes.contains(&cl.as_str()) {
                            out.push(finding(
                                Severity::Error,
                                loc.clone(),
                                format!("class `{cl}` is not declared in `classes` — the constraint never fires"),
                            ));
                        }
                    }
                }
                PhonotacticConstraint::ForbidBigram(a, b) => {
                    for s in [a, b] {
                        if !vocab.units.contains(&s.as_str()) {
                            out.push(finding(
                                Severity::Warning,
                                loc.clone(),
                                format!("`{s}` is not a phoneme in the inventory — the bigram can never occur"),
                            ));
                        }
                    }
                }
                PhonotacticConstraint::MaxClusterSize(_)
                | PhonotacticConstraint::NoGeminate
                | PhonotacticConstraint::SonoritySequencing => {}
            }
        }

        for (role, templates) in &self.templates {
            for (i, t) in templates.iter().enumerate() {
                let loc = format!("templates.{role}[{i}] \"{}\"", template_text(&t.pattern));
                for atom in &t.pattern {
                    let cl = atom.class_name();
                    if !vocab.classes.contains(&cl) {
                        out.push(finding(
                            Severity::Error,
                            loc.clone(),
                            format!("class `{cl}` is not declared in `classes` — the template can never be filled"),
                        ));
                    }
                }
            }
        }

        for (i, d) in self.diphthongs.iter().enumerate() {
            if crate::conlang::phonology::syllable::split_diphthong(self, d).is_none() {
                out.push(finding(
                    Severity::Warning,
                    format!("diphthongs[{i}] \"{d}\""),
                    "not a sequence of two or more declared vowels — it never forms a nucleus",
                ));
            }
        }

        for (i, r) in self.allophony.iter().enumerate() {
            let loc = format!("allophony[{i}] \"{}\"", r.source);
            check_rule(&vocab, &loc, r, "phoneme", &mut out);
            check_mapping(self, &loc, r, &mut out);
        }

        for (i, scheme) in self.romanizations.iter().enumerate() {
            for (j, rule) in scheme.contextual.iter().enumerate() {
                let loc = format!("romanizations[{i}].contextual[{j}] \"{}\"", rule.roman);
                if !vocab.units.contains(&rule.ipa.as_str()) {
                    out.push(finding(
                        Severity::Warning,
                        loc.clone(),
                        format!("`{}` is not a phoneme in the inventory", rule.ipa),
                    ));
                }
                for atom in rule.before.iter().chain(rule.after.iter()) {
                    if let PatternAtom::Symbol(s) = atom {
                        if let Some((sev, msg)) = symbol_problem(&vocab, "context", s, "phoneme") {
                            out.push(finding(sev, loc.clone(), msg));
                        }
                    }
                }
            }
        }

        if let Some(t) = &self.tone {
            // LP-G — the kind is checked. Every tone needs a tone-bearing
            // unit (a syllable nucleus), and a contour system names its
            // contours; a pitch accent contrasts an accent with its absence.
            use super::tone::ToneKind;
            let has_tbu = self.phonemes.iter().any(|p| p.kind == super::phoneme::PhonemeKind::Vowel);
            if !has_tbu {
                out.push(finding(
                    Severity::Error,
                    "tone",
                    "a tone system needs tone-bearing units: the inventory declares no vowel to carry a tone",
                ));
            }
            match (t.kind, t.tones.is_empty()) {
                (ToneKind::Contour, true) => out.push(finding(
                    Severity::Error,
                    "tone.tones",
                    "a contour system needs its contour labels in `tone.tones`",
                )),
                (_, true) => out.push(finding(
                    Severity::Warning,
                    "tone.tones",
                    "the tone system declares no tones, so no entry tone can be checked",
                )),
                (ToneKind::PitchAccent, false) if t.tones.len() > 2 => out.push(finding(
                    Severity::Warning,
                    "tone.tones",
                    format!(
                        "a pitch-accent system contrasts an accent (`{}`) with its absence; {} labels read as a register or contour system",
                        t.tones[0],
                        t.tones.len()
                    ),
                )),
                _ => {}
            }
            let tones = Vocabulary {
                units: t.tones.iter().map(String::as_str).collect(),
                classes: t.classes.keys().map(String::as_str).collect(),
            };
            for (name, members) in &t.classes {
                for m in members {
                    if !tones.units.contains(&m.as_str()) {
                        out.push(finding(
                            Severity::Warning,
                            format!("tone.classes.{name}"),
                            format!("member `{m}` is not in `tone.tones`"),
                        ));
                    }
                }
            }
            if !t.tones.is_empty() {
                for (i, r) in t.sandhi.iter().enumerate() {
                    check_rule(&tones, &format!("tone.sandhi[{i}] \"{}\"", r.source), r, "tone", &mut out);
                }
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phon(body: &str) -> Phonology {
        Phonology::from_hjson(body).expect("parses").expect("non-empty")
    }

    const CLEAN: &str = r#"{
        phonemes: [
            { ipa: "p", kind: "consonant" }, { ipa: "t", kind: "consonant" }, { ipa: "k", kind: "consonant" },
            { ipa: "tʃ", kind: "consonant" }, { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }
        ],
        classes: { C: ["p", "t", "k"], V: ["a", "i"] },
        templates: { root: [ { pattern: "C V (C)" } ] },
        constraints: [ { kind: "no_geminate" }, { kind: "forbid_in_coda", classes: ["C"] }, { kind: "forbid_bigram", a: "t", b: "i" } ],
        allophony: [ { rule: "k > tʃ / _ i" }, { rule: "k > x / V _ V" } ],
        tone: { kind: "register", tones: ["H", "L"], classes: { T: ["H", "L"] }, sandhi: [ { rule: "L > H / H _" } ] }
    }"#;

    fn messages(p: &Phonology) -> Vec<String> {
        p.validate().iter().map(|f| f.to_string()).collect()
    }

    #[test]
    fn a_clean_block_has_no_findings() {
        assert_eq!(messages(&phon(CLEAN)), Vec::<String>::new());
    }

    #[test]
    fn an_unknown_constraint_kind_loads_and_is_reported() {
        // LB-1: the typo no longer locks out the language.
        let p = phon(r#"{ phonemes: [ { ipa: "a", kind: "vowel" } ], constraints: [ { kind: "bogus_kind_typo" }, { kind: "no_geminate" } ] }"#);
        assert_eq!(p.constraints.len(), 2);
        assert!(matches!(&p.constraints[0], PhonotacticConstraint::Unknown(k) if k == "bogus_kind_typo"));
        let f = p.validate();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Error);
        assert_eq!(f[0].location, "constraints[0]");
        assert!(f[0].message.contains("unknown constraint kind `bogus_kind_typo`"), "{}", f[0].message);
    }

    #[test]
    fn undeclared_classes_in_constraints_and_templates_are_errors() {
        let p = phon(r#"{
            phonemes: [ { ipa: "t", kind: "consonant" }, { ipa: "a", kind: "vowel" } ],
            classes: { C: ["t"], V: ["a"] },
            templates: { root: [ { pattern: "C V N" } ] },
            constraints: [ { kind: "forbid_in_coda", classes: ["NoSuchClass"] } ]
        }"#);
        let m = messages(&p);
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(m[0].starts_with("error: constraints[0]: class `NoSuchClass` is not declared"), "{}", m[0]);
        assert!(m[1].starts_with("error: templates.root[0] \"C V N\": class `N` is not declared"), "{}", m[1]);
    }

    #[test]
    fn a_multi_segment_rule_target_is_split_and_clean() {
        // LI-4 (inverting LB-2): `ai > e` is read as `a i > e` and fires.
        let p = phon(r#"{
            phonemes: [ { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }, { ipa: "e", kind: "vowel" } ],
            allophony: [ { rule: "ai > e / _" }, { rule: "a i > e / _ #" } ]
        }"#);
        assert_eq!(p.allophony[0].lhs.len(), 2);
        assert_eq!(messages(&p), Vec::<String>::new());
    }

    #[test]
    fn an_ambiguous_joined_token_warns_with_both_readings() {
        // `abc` over {ab, a, bc, c}: greedy reads `ab c`, but `a bc` is also a cover.
        let p = phon(r#"{
            phonemes: [
                { ipa: "ab", kind: "consonant" }, { ipa: "a", kind: "vowel" },
                { ipa: "bc", kind: "consonant" }, { ipa: "c", kind: "consonant" }, { ipa: "e", kind: "vowel" }
            ],
            allophony: [ { rule: "abc > e / _ #" }, { rule: "e > abc / _ #" }, { rule: "ab c > e / _" } ]
        }"#);
        assert_eq!(p.allophony[0].lhs.len(), 2); // greedy split still applies
        let f = p.validate();
        let m: Vec<String> = f.iter().map(ToString::to_string).collect();
        assert_eq!(f.len(), 2, "{m:?}");
        assert!(f.iter().all(|x| x.severity == Severity::Warning), "{m:?}");
        assert!(m[0].starts_with("warning: allophony[0] \"abc > e / _ #\": target `abc` is read as the phonemes `ab c` but could also be `a bc`"), "{}", m[0]);
        assert!(m[1].contains("replacement `abc` is read as the phonemes `ab c`"), "{}", m[1]);
    }

    #[test]
    fn a_hand_built_sequence_symbol_is_still_reported() {
        // A rule that never went through `resolve` (built in code) keeps one
        // joined symbol; the matcher reads it as one segment, so say so.
        let mut p = phon(r#"{
            phonemes: [ { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }, { ipa: "e", kind: "vowel" } ]
        }"#);
        p.allophony.push(AllophonyRule {
            since: None,
            name: "hand".into(),
            lhs: vec![PatternAtom::Symbol("ai".into())],
            rhs: vec![crate::conlang::types::RhsAtom::Literal("e".into())],
            left: vec![],
            right: vec![],
            optional: false,
            direction: Default::default(),
            iterative: false,
            source: String::new(),
        });
        let m = messages(&p);
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(m[0].starts_with("error: allophony[0] \"\": target `ai` spans 2 phonemes (a i) and is read as one segment — write it as `a i`"), "{}", m[0]);
    }

    #[test]
    fn unknown_context_symbols_are_errors_but_surface_replacements_are_fine() {
        let p = phon(r#"{
            phonemes: [ { ipa: "k", kind: "consonant" }, { ipa: "a", kind: "vowel" } ],
            classes: { V: ["a"] },
            allophony: [ { rule: "k > x / V _ V" }, { rule: "k > x / Q _" } ]
        }"#);
        let m = messages(&p);
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(m[0].contains("context `Q` is neither a declared phoneme nor a class"), "{}", m[0]);
    }

    #[test]
    fn a_multi_segment_replacement_is_split_and_clean() {
        // LI-4: `t > ts` emits the two declared segments `t` `s`.
        let p = phon(r#"{
            phonemes: [ { ipa: "t", kind: "consonant" }, { ipa: "s", kind: "consonant" }, { ipa: "a", kind: "vowel" } ],
            allophony: [ { rule: "t > ts / _ a" } ]
        }"#);
        assert_eq!(p.allophony[0].rhs_strings(), vec!["t".to_string(), "s".to_string()]);
        assert_eq!(messages(&p), Vec::<String>::new());
    }

    #[test]
    fn class_members_and_bigrams_outside_the_inventory_warn() {
        let p = phon(r#"{
            phonemes: [ { ipa: "t", kind: "consonant" }, { ipa: "a", kind: "vowel" } ],
            classes: { C: ["t", "d"] },
            constraints: [ { kind: "forbid_bigram", a: "t", b: "u" } ]
        }"#);
        let m = messages(&p);
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(m[0].starts_with("warning: classes.C: member `d` is not in the phoneme inventory"), "{}", m[0]);
        assert!(m[1].starts_with("warning: constraints[0]: `u` is not a phoneme"), "{}", m[1]);
    }

    #[test]
    fn tone_sandhi_is_checked_against_the_tone_labels() {
        let p = phon(r#"{
            phonemes: [ { ipa: "a", kind: "vowel" } ],
            tone: { kind: "register", tones: ["H", "L"], classes: { T: ["H", "M"] }, sandhi: [ { rule: "L > H / R _" } ] }
        }"#);
        let m = messages(&p);
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(m[0].starts_with("warning: tone.classes.T: member `M` is not in `tone.tones`"), "{}", m[0]);
        assert!(m[1].starts_with("error: tone.sandhi[0] \"L > H / R _\": context `R` is neither a declared tone nor a class"), "{}", m[1]);
    }

    #[test]
    fn the_tone_kind_is_validated() {
        // LP-G: no vowel → no tone-bearing unit.
        let p = phon(r#"{
            phonemes: [ { ipa: "t", kind: "consonant" } ],
            tone: { kind: "register", tones: ["H", "L"] }
        }"#);
        let m = messages(&p);
        assert!(m.iter().any(|x| x.starts_with("error: tone: a tone system needs tone-bearing units")), "{m:?}");
        // A contour system without its labels is an error; a register one warns.
        let p = phon(r#"{ phonemes: [ { ipa: "a", kind: "vowel" } ], tone: { kind: "contour", tones: [] } }"#);
        assert_eq!(messages(&p), vec!["error: tone.tones: a contour system needs its contour labels in `tone.tones`".to_string()]);
        let p = phon(r#"{ phonemes: [ { ipa: "a", kind: "vowel" } ], tone: { kind: "level" } }"#);
        assert!(messages(&p)[0].starts_with("warning: tone.tones: the tone system declares no tones"));
        // Pitch accent with a register-sized inventory warns; with two, clean.
        let p = phon(r#"{ phonemes: [ { ipa: "a", kind: "vowel" } ], tone: { kind: "pitch_accent", tones: ["H", "M", "L"] } }"#);
        assert!(messages(&p)[0].contains("a pitch-accent system contrasts an accent (`H`)"), "{:?}", messages(&p));
        let p = phon(r#"{ phonemes: [ { ipa: "a", kind: "vowel" } ], tone: { kind: "pitch_accent", tones: ["H", "L"] } }"#);
        assert!(messages(&p).is_empty());
    }

    #[test]
    fn invalid_diphthongs_warn() {
        let p = phon(r#"{
            phonemes: [ { ipa: "t", kind: "consonant" }, { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" } ],
            diphthongs: ["ai", "at", "a"]
        }"#);
        let m = messages(&p);
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(m[0].starts_with("warning: diphthongs[1] \"at\": not a sequence of two or more declared vowels"), "{}", m[0]);
        assert!(m[1].starts_with("warning: diphthongs[2] \"a\": not a sequence"), "{}", m[1]);
    }

    #[test]
    fn duplicate_phonemes_warn() {
        let p = phon(r#"{ phonemes: [ { ipa: "a", kind: "vowel" }, { ipa: "a", kind: "vowel" } ] }"#);
        let m = messages(&p);
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(m[0].starts_with("warning: phonemes[1]: phoneme `a` is declared more than once"), "{}", m[0]);
    }
    #[test]
    fn lp_a_mappings_that_cannot_land_are_reported() {
        let p = phon(r#"{
            phonemes: [ { ipa: "p", kind: "consonant" }, { ipa: "t", kind: "consonant" }, { ipa: "b", kind: "consonant" },
                        { ipa: "a", kind: "vowel" } ],
            classes: { Vl: ["p", "t"], Vd: ["b"] },
            allophony: [ { rule: "[-voice] > [+voice] / a _ a" }, { rule: "Vl > Vd / _ #" } ]
        }"#);
        let m = messages(&p);
        assert!(m.iter().any(|x| x.contains("no inventory segment for /t/")), "{m:?}");
        assert!(m.iter().any(|x| x.contains("maps 2 member(s) onto class `Vd`'s 1")), "{m:?}");
    }

}
