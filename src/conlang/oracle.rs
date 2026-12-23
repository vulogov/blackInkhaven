//! LING-1 L-P6 (Wave 3) — the Oracle.
//!
//! Deterministic well-formedness checks over a candidate word, layered by
//! linguistic level. Where `audit` scans the finished lexicon, the Oracle judges
//! *arbitrary* input — a word you are about to coin, or one found in the prose —
//! and says whether it could be a word of the language and why not.
//!
//! [`check_word`] covers levels 1–2 over a candidate word: phonotactics (unknown
//! segments + declared constraint violations, reusing the phonology validator) and
//! morphology (does it analyse as root + affixes?). [`check_clause`] adds levels
//! 3–4 over a whole clause: agreement (does the verb inflect for its subject's
//! features?) and syntax (does the argument count match the verb's valence?),
//! reusing the agreement generator and the argument linker.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::conlang::parse::Analyzer;
use crate::conlang::phonology::validator;
use crate::conlang::types::Phonology;
use crate::conlang::types::morphology::Morphology;
use crate::language_entry::DictionaryEntry;

/// One Oracle finding, tagged by level.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Finding {
    /// `phonotactics` | `morphology` | `agreement` | `syntax`.
    pub level: &'static str,
    pub message: String,
}

/// The Oracle report for one word.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct OracleReport {
    pub word: String,
    pub findings: Vec<Finding>,
}

impl OracleReport {
    pub fn ok(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Run the Oracle over `word`. Builds a one-shot [`Analyzer`]; to judge many
/// words, build the analyzer once and call [`check_word_with`].
pub fn check_word(
    phon: &Phonology,
    morph: &Morphology,
    entries: &[DictionaryEntry],
    word: &str,
) -> OracleReport {
    check_word_with(phon, &Analyzer::new(phon, morph, entries), word)
}

/// Run the Oracle over `word` with a prebuilt analyzer (3.18 LI-2).
pub fn check_word_with(phon: &Phonology, analyzer: &Analyzer, word: &str) -> OracleReport {
    let mut r = OracleReport { word: word.to_string(), ..Default::default() };
    let seq = phon.segment(word);
    if seq.is_empty() {
        r.findings.push(Finding { level: "phonotactics", message: "empty or unsegmentable".into() });
        return r;
    }

    // ── Level 1: phonotactics ──
    let unknown: Vec<String> = seq
        .iter()
        .filter(|s| phon.phoneme(s).is_none())
        .map(|s| crate::conlang::types::norm::describe_segment(s))
        .collect();
    if !unknown.is_empty() {
        r.findings.push(Finding {
            level: "phonotactics",
            message: format!("segment(s) not in the inventory: {}", unknown.join(" ")),
        });
        // Un-analyzable at higher levels once the segments themselves are foreign.
        return r;
    }
    for v in validator::violations(phon, &seq) {
        r.findings.push(Finding { level: "phonotactics", message: format!("contains {v}") });
    }

    // ── Level 2: morphology ──
    // Skip if it is itself a dictionary word (a bare, listed root is fine).
    if !analyzer.is_listed(word) {
        let parse = analyzer.analyze(phon, word);
        if parse.parses.is_empty() {
            r.findings.push(Finding {
                level: "morphology",
                message: "no analysis: not a listed root, and no affix stripping reaches one".into(),
            });
        }
    }

    r
}

/// A clause to judge — the observed verb form and its arguments, plus what the
/// verb *should* agree with. Surface forms throughout; `verb_root` and
/// `subject_features` are what a level-3 agreement check needs to regenerate the
/// expected verb form.
#[derive(Debug, Clone)]
pub struct ClauseInput<'a> {
    /// The observed verb surface form.
    pub verb: &'a str,
    /// The verb's root, for regenerating its expected agreeing form (level 3).
    pub verb_root: Option<&'a str>,
    /// The verb's valence (`transitive` etc.); empty ⇒ inferred, no arity check.
    pub valence: &'a str,
    /// The clause's core arguments, subject first.
    pub args: &'a [String],
    /// The subject's grammatical features (e.g. `number: pl`), for agreement.
    pub subject_features: &'a BTreeMap<String, String>,
}

/// Run the Oracle's levels 3–4 over a clause: subject–verb agreement and
/// argument structure. Level-1/2 word checks are [`check_word`]'s job.
pub fn check_clause(phon: &Phonology, morph: &Morphology, clause: &ClauseInput) -> OracleReport {
    let mut r = OracleReport { word: clause.verb.to_string(), ..Default::default() };

    // ── Level 4: argument structure ──
    // Reuse the argument linker; surface only genuine arity mismatches, not its
    // informational "inferring from arity" note (which fires on an unknown valence).
    let link = crate::conlang::link::link(clause.verb, clause.valence, clause.args);
    for issue in link.issues.into_iter().filter(|i| !i.contains("inferring")) {
        r.findings.push(Finding { level: "syntax", message: issue });
    }

    // ── Level 3: subject–verb agreement ──
    // The verb is the dependent, the subject the head. Reuses the general
    // head–dependent check below.
    if let Some(root) = clause.verb_root {
        if let Some(f) = check_agreement(phon, morph, "verb", root, clause.verb, clause.subject_features) {
            r.findings.push(f);
        }
    }

    r
}

/// Check whether `dependent_form` — the surface form of a `dependent` word
/// (`verb`, `adjective`, `determiner`, …) built on `dependent_root` — correctly
/// agrees with a head whose grammatical features are `head_features`, under the
/// language's declared agreement rule for that dependent.
///
/// Generalises the subject–verb check to *any* head–dependent pair: an adjective
/// agreeing with its noun, a determiner with its noun, a verb with its subject.
/// Returns the agreement [`Finding`] when the form is wrong (naming the expected
/// one) or when the paradigm has no cell for the head's features; `None` when it
/// agrees, when the language declares no agreement rule for the dependent, or when
/// there are no head features to check against.
pub fn check_agreement(
    phon: &Phonology,
    morph: &Morphology,
    dependent: &str,
    dependent_root: &str,
    dependent_form: &str,
    head_features: &BTreeMap<String, String>,
) -> Option<Finding> {
    if head_features.is_empty() {
        return None;
    }
    let rule = morph.agreement_for(dependent)?;
    match crate::conlang::morphology::agreement::agree(
        phon,
        morph,
        rule,
        dependent_root,
        dependent,
        head_features,
    ) {
        Some(expected) if !expected.form.eq_ignore_ascii_case(dependent_form) => Some(Finding {
            level: "agreement",
            message: format!(
                "{dependent} `{dependent_form}` does not agree with its head — expected `{}` ({})",
                expected.form, expected.gloss
            ),
        }),
        None => Some(Finding {
            level: "agreement",
            message: format!(
                "cannot check {dependent} agreement — the paradigm has no cell for the head's features"
            ),
        }),
        _ => None,
    }
}

/// LP-C — a word whose root is listed but whose form no paradigm cell (and no
/// `inflection` entry) produces: an impossible inflection.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FormFinding {
    /// The listed root the parser reached (rendered headword).
    pub root: String,
    /// The root's gloss.
    pub gloss: String,
    /// What the word parses as, innermost first (`PL.DAT`, `REDUP`, …).
    pub parsed: String,
    /// The nearest valid form of the root, by edit distance over its surfaces.
    pub nearest: Option<String>,
    /// The nearest form's cell; empty for the bare root.
    pub nearest_cell: String,
}

impl FormFinding {
    /// `not a form of \`kata\` (parsed as PL.PL) — nearest: \`katan\` (PL)`.
    pub fn message(&self) -> String {
        let mut s = format!("not a form of `{}`", self.root);
        if !self.parsed.is_empty() {
            s.push_str(&format!(" (parsed as {})", self.parsed));
        }
        if let Some(n) = &self.nearest {
            let cell = if self.nearest_cell.is_empty() { "the bare root".to_string() } else { self.nearest_cell.clone() };
            s.push_str(&format!(" — nearest: `{n}` ({cell})"));
        }
        s
    }
}

/// LP-C (D3) — judge `word` (lowercased) at the morphology level: flag it only
/// when every affixed parse reaches a listed root that declares its forms (a
/// paradigm or an `inflection` map) and none of those forms is the word. A word
/// with no resolvable root — or whose root lists no forms to judge against —
/// is left to the phonotactic level.
pub fn check_form(
    phon: &Phonology,
    analyzer: &Analyzer,
    forms: &crate::conlang::hover::FormIndex,
    word: &str,
) -> Option<FormFinding> {
    if forms.contains(word) || analyzer.is_known_surface(word) || analyzer.is_listed(word) {
        return None;
    }
    let parses: Vec<_> = analyzer.analyze(phon, word).parses.into_iter().filter(|p| !p.affixes.is_empty()).collect();
    if parses.is_empty() {
        return None;
    }
    // Every reading must be judgeable; one unjudgeable root keeps it quiet.
    let mut judged = Vec::new();
    for p in &parses {
        let entry = forms.headword_entry(&p.root)?;
        if forms.forms_of(entry).is_empty() {
            return None;
        }
        judged.push((p, entry));
    }
    let (p, entry) = judged[0];
    let root = p.root.to_lowercase();
    let mut best: Option<(usize, String, String)> = None;
    let candidates = std::iter::once((root.clone(), String::new())).chain(forms.forms_of(entry).iter().cloned());
    for (form, cell) in candidates {
        let d = crate::cli::doctor_scan::levenshtein(word, &form);
        if best.as_ref().is_none_or(|(bd, _, _)| d < *bd) {
            best = Some((d, form, cell));
        }
    }
    let parsed = p.affixes.iter().rev().cloned().collect::<Vec<_>>().join(".");
    let (nearest, nearest_cell) = match best {
        Some((_, f, c)) => (Some(f), c),
        None => (None, String::new()),
    };
    Some(FormFinding { root: p.root.clone(), gloss: p.gloss.clone(), parsed, nearest, nearest_cell })
}

/// One conlang word found in prose that the Oracle judged ill-formed: it breaks
/// the phonotactics, or (LP-C) it is no form of the listed root it parses to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProseFinding {
    pub word: String,
    /// The phonotactic findings against it.
    pub findings: Vec<Finding>,
    /// LP-C — the impossible-inflection verdict, when the root is listed.
    pub form: Option<FormFinding>,
}

/// Scan a prose paragraph — already tokenised into `words` — for conlang words
/// that break the language's *phonotactics* or (LP-C) its *morphology*.
///
/// Precision guard (the same one `scan-manuscript` uses): the scan only runs when
/// the paragraph is a *conlang context* — it contains at least one listed word or
/// produced form — so prose written in the working language is skipped. A word
/// is a candidate when it is no known form and segments (≥ 2 segments)
/// *entirely* into the inventory, i.e. it is unmistakably a word of this
/// language rather than natural prose. Each candidate is judged by
/// [`check_word`] (phonotactic findings only: an undefined word legitimately has
/// no analysis, and listing *well-formed* undefined words is `scan-manuscript`'s
/// job) and by [`check_form`] (D3: only a listed root is judged).
#[cfg(test)]
pub fn scan_prose(
    phon: &Phonology,
    morph: &Morphology,
    entries: &[DictionaryEntry],
    words: &[String],
) -> Vec<ProseFinding> {
    let forms = crate::conlang::hover::FormIndex::build(phon, morph, entries);
    scan_prose_with(phon, &Analyzer::new(phon, morph, entries), &forms, words)
}

/// [`scan_prose`] with a prebuilt analyzer and form index (3.18 LI-2 / LP-C):
/// both are built once per lexicon state — the `LanguageModel`'s — not once
/// per paragraph.
pub fn scan_prose_with(
    phon: &Phonology,
    analyzer: &Analyzer,
    forms: &crate::conlang::hover::FormIndex,
    words: &[String],
) -> Vec<ProseFinding> {
    scan(phon, analyzer, forms, words, false)
}

/// LP-D — [`scan_prose_with`] over the words of a `#lang` span of this
/// language: the span says what language it is in, so the conlang-context
/// guard does not apply.
pub fn scan_span_with(
    phon: &Phonology,
    analyzer: &Analyzer,
    forms: &crate::conlang::hover::FormIndex,
    words: &[String],
) -> Vec<ProseFinding> {
    scan(phon, analyzer, forms, words, true)
}

fn scan(
    phon: &Phonology,
    analyzer: &Analyzer,
    forms: &crate::conlang::hover::FormIndex,
    words: &[String],
    in_span: bool,
) -> Vec<ProseFinding> {
    use std::collections::HashSet;

    let known = |lc: &str| analyzer.is_known_surface(lc) || forms.contains(lc);
    // Conlang-context guard: skip prose with no anchoring listed word.
    if !in_span && !words.iter().any(|w| known(&w.to_lowercase())) {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for w in words {
        let lc = w.to_lowercase();
        if known(&lc) || !seen.insert(lc.clone()) {
            continue;
        }
        // Unmistakably a word of this language: ≥ 2 segments, all in the inventory.
        let seq = phon.segment(&lc);
        if seq.len() < 2 || !seq.iter().all(|s| phon.phoneme(s).is_some()) {
            continue;
        }
        let findings: Vec<Finding> = check_word_with(phon, analyzer, &lc)
            .findings
            .into_iter()
            .filter(|f| f.level == "phonotactics")
            .collect();
        let form = check_form(phon, analyzer, forms, &lc);
        if !findings.is_empty() || form.is_some() {
            out.push(ProseFinding { word: w.clone(), findings, form });
        }
    }
    out
}

/// LP-D — an agreement finding over two adjacent words of a span.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgreementFinding {
    /// The dependent word as written.
    pub word: String,
    /// The head it was checked against.
    pub head: String,
    pub finding: Finding,
}

/// LP-D (opt-in, `oracle.prose_agreement`) — the agreement rules over the
/// adjacent pairs of a span's `words`. A pair is checked only when both words
/// have exactly one reading (one entry, one cell), the dependent's part of
/// speech has a rule, and the other word's part of speech is the rule's head
/// and carries paradigm features. Either order counts: prose word order is
/// free, which is why this is off by default.
pub fn scan_agreement(
    phon: &Phonology,
    morph: &Morphology,
    entries: &[DictionaryEntry],
    forms: &crate::conlang::hover::FormIndex,
    words: &[String],
) -> Vec<AgreementFinding> {
    if morph.agreement.is_empty() {
        return Vec::new();
    }
    // (pos, root, features) for a word with a single reading.
    let label = |w: &str| {
        let hits = forms.lookup(w);
        let first = hits.first()?;
        if hits.iter().any(|h| h.entry != first.entry || h.cell != first.cell) {
            return None;
        }
        let e = entries.get(first.entry)?;
        Some((e.pos.trim().to_lowercase(), e.word.trim().to_string(), first.features.clone()))
    };
    let labels: Vec<_> = words.iter().map(|w| label(w)).collect();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for i in 0..words.len() {
        let Some((pos, root, _)) = &labels[i] else { continue };
        let Some(rule) = morph.agreement_for(pos) else { continue };
        let head_pos = rule.head.trim().to_lowercase();
        for j in [i.wrapping_sub(1), i + 1] {
            let Some(Some((hpos, _, hfeat))) = labels.get(j) else { continue };
            if *hpos != head_pos || hfeat.is_empty() {
                continue;
            }
            let feats: BTreeMap<String, String> = if rule.features.is_empty() {
                hfeat.clone()
            } else {
                hfeat.iter().filter(|(k, _)| rule.features.iter().any(|f| f.eq_ignore_ascii_case(k))).map(|(k, v)| (k.clone(), v.clone())).collect()
            };
            if let Some(f) = check_agreement(phon, morph, pos, root, &words[i], &feats) {
                if f.message.starts_with("cannot check") || !seen.insert((i, j)) {
                    continue;
                }
                out.push(AgreementFinding { word: words[i].clone(), head: words[j].clone(), finding: f });
                break;
            }
        }
    }
    out
}

/// LP-D — what the prose checks find in one paragraph body for one language.
#[derive(Debug, Default)]
pub struct ParagraphFindings {
    pub words: Vec<ProseFinding>,
    pub agreement: Vec<AgreementFinding>,
}

/// LP-D — run the prose checks of `language` (its book title; `model` is its
/// cached model) over a raw paragraph `body`. Prose outside any `#lang` span
/// gets [`scan_prose_with`] (the conlang-context guard applies); the words of
/// every span keyed to this language — by title or `iso_code` — get
/// [`scan_span_with`] (no guard) and, when `agreement` is on,
/// [`scan_agreement`]. Spans keyed to another language are left to it.
pub fn scan_paragraph(
    language: &str,
    model: &crate::conlang::model::LanguageModel,
    body: &str,
    agreement: bool,
) -> ParagraphFindings {
    use unicode_segmentation::UnicodeSegmentation;
    let words_of = |text: &str| -> Vec<String> {
        crate::audiobook::typst_to_plain(text).unicode_words().map(String::from).collect()
    };
    let mut out = ParagraphFindings::default();
    if model.phonology.is_none() {
        return out;
    }
    let (phon, analyzer, forms) = (model.phon(), model.analyzer(), model.forms());
    let outside = words_of(&crate::conlang::span::outside(body));
    if !outside.is_empty() {
        out.words = scan_prose_with(phon, analyzer, forms, &outside);
    }
    let iso = model.overview.as_ref().map(|o| o.iso_code.trim().to_string()).unwrap_or_default();
    let ours = |key: &str| {
        let k = crate::conlang::span::split_key(key).0;
        k.eq_ignore_ascii_case(language) || (!iso.is_empty() && k.eq_ignore_ascii_case(&iso))
    };
    for (key, inner) in crate::conlang::span::texts(body) {
        if !ours(&key) {
            continue;
        }
        let words = words_of(&inner);
        for f in scan_span_with(phon, analyzer, forms, &words) {
            if !out.words.iter().any(|g| g.word.eq_ignore_ascii_case(&f.word)) {
                out.words.push(f);
            }
        }
        if agreement {
            out.agreement.extend(scan_agreement(phon, model.morph(), &model.entries, forms, &words));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phon() -> Phonology {
        let body = r#"{
            phonemes: [
                { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" },
                { ipa: "n", kind: "consonant" }, { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }
            ],
            constraints: [ { kind: "no_geminate" } ]
        }"#;
        Phonology::from_hjson(body).unwrap().unwrap()
    }

    fn morph() -> Morphology {
        Morphology::from_hjson(r#"{ morphemes: [ { id: "pl", gloss: "PL", form: "i", position: "suffix" } ] }"#)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn check_word_is_case_and_normalisation_insensitive() {
        // LB-9: a capitalised headword is the same word.
        let upper = check_word(&phon(), &morph(), &[], "Kata");
        let lower = check_word(&phon(), &morph(), &[], "kata");
        assert_eq!(upper.findings.len(), lower.findings.len());
        assert!(!upper.findings.iter().any(|f| f.message.contains("not in the inventory")));

        // LB-3: an inventory declared with a decomposed `ã` accepts the
        // precomposed spelling and vice versa.
        let body = r#"{ phonemes: [ { ipa: "t", kind: "consonant" }, { ipa: "ã", kind: "vowel" } ] }"#;
        let p = Phonology::from_hjson(body).unwrap().unwrap();
        for w in ["t\u{00E3}", "ta\u{0303}"] {
            let r = check_word(&p, &morph(), &[], w);
            assert!(
                !r.findings.iter().any(|f| f.message.contains("not in the inventory")),
                "{w:?}: {:?}",
                r.findings
            );
        }
    }

    #[test]
    fn unknown_combining_mark_is_named_by_codepoint() {
        // `k` + U+0303 has no precomposed form, so NFC leaves the tilde as a
        // separate combining mark; it is foreign to the inventory and must not
        // print as a bare accent.
        let r = check_word(&phon(), &morph(), &[], "k\u{0303}a");
        let msg = &r.findings.iter().find(|f| f.message.contains("not in the inventory")).unwrap().message;
        assert!(msg.contains("U+0303"), "{msg}");
    }

    fn entry(w: &str) -> DictionaryEntry {
        DictionaryEntry { word: w.into(), pos: "noun".into(), translation: "x".into(), ..Default::default() }
    }

    #[test]
    fn a_well_formed_listed_word_passes() {
        let r = check_word(&phon(), &morph(), &[entry("kata")], "kata");
        assert!(r.ok(), "findings: {:?}", r.findings);
    }

    #[test]
    fn a_foreign_segment_is_flagged() {
        let r = check_word(&phon(), &morph(), &[entry("kata")], "kabu");
        assert!(r.findings.iter().any(|f| f.level == "phonotactics" && f.message.contains("not in the inventory")));
    }

    #[test]
    fn a_constraint_violation_is_flagged() {
        // "katta" has a geminate /tt/.
        let r = check_word(&phon(), &morph(), &[entry("kata")], "katta");
        assert!(r.findings.iter().any(|f| f.level == "phonotactics" && f.message.contains("geminate")));
    }

    #[test]
    fn an_unanalyzable_but_legal_word_is_flagged_at_morphology() {
        // "nika" is legal phonotactically but reaches no root.
        let r = check_word(&phon(), &morph(), &[entry("kata")], "nika");
        assert!(r.findings.iter().any(|f| f.level == "morphology"));
    }

    #[test]
    fn a_suffixed_form_of_a_root_passes() {
        // "katai" = kata + PL — the parser reaches the root, so no morphology finding.
        let r = check_word(&phon(), &morph(), &[entry("kata")], "katai");
        assert!(!r.findings.iter().any(|f| f.level == "morphology"), "findings: {:?}", r.findings);
    }

    // A morphology with subject–verb agreement: the verb conjugates for the
    // subject's number via the `vconj` paradigm (plural adds -i).
    fn agreeing_morph() -> Morphology {
        let body = r#"{
            morphemes: [ { id: "pl", gloss: "PL", form: "i", position: "suffix" } ]
            paradigms: [ { name: "vconj", cells: [
                { features: { number: "sg" }, morphemes: [] }
                { features: { number: "pl" }, morphemes: ["pl"] }
            ] } ]
            agreement: [ { dependent: "verb", head: "subject", features: ["number"], paradigm: "vconj" } ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    fn feats(pairs: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_well_formed_transitive_clause_passes() {
        let args = vec!["she".to_string(), "bird".to_string()];
        let none = feats(&[]);
        let clause = ClauseInput { verb: "kata", verb_root: None, valence: "transitive", args: &args, subject_features: &none };
        let r = check_clause(&phon(), &agreeing_morph(), &clause);
        assert!(r.ok(), "findings: {:?}", r.findings);
    }

    #[test]
    fn an_arity_mismatch_is_flagged_at_syntax() {
        // Two arguments for an intransitive verb.
        let args = vec!["she".to_string(), "bed".to_string()];
        let none = feats(&[]);
        let clause = ClauseInput { verb: "kata", verb_root: None, valence: "intransitive", args: &args, subject_features: &none };
        let r = check_clause(&phon(), &agreeing_morph(), &clause);
        assert!(r.findings.iter().any(|f| f.level == "syntax"), "findings: {:?}", r.findings);
    }

    #[test]
    fn a_verb_agreeing_with_its_subject_passes() {
        // Plural subject → the verb should be "katai"; it is.
        let args = vec!["she".to_string(), "bird".to_string()];
        let pl = feats(&[("number", "pl")]);
        let clause = ClauseInput {
            verb: "katai",
            verb_root: Some("kata"),
            valence: "transitive",
            args: &args,
            subject_features: &pl,
        };
        let r = check_clause(&phon(), &agreeing_morph(), &clause);
        assert!(!r.findings.iter().any(|f| f.level == "agreement"), "findings: {:?}", r.findings);
    }

    #[test]
    fn a_verb_not_agreeing_with_its_subject_is_flagged() {
        // Plural subject but the bare (singular) verb form → agreement finding.
        let args = vec!["she".to_string(), "bird".to_string()];
        let pl = feats(&[("number", "pl")]);
        let clause = ClauseInput {
            verb: "kata",
            verb_root: Some("kata"),
            valence: "transitive",
            args: &args,
            subject_features: &pl,
        };
        let r = check_clause(&phon(), &agreeing_morph(), &clause);
        assert!(
            r.findings.iter().any(|f| f.level == "agreement" && f.message.contains("expected `katai`")),
            "findings: {:?}",
            r.findings
        );
    }

    // A morphology whose adjectives agree with their noun in number (plural -i).
    fn adj_morph() -> Morphology {
        let body = r#"{
            morphemes: [ { id: "pl", gloss: "PL", form: "i", position: "suffix" } ]
            paradigms: [ { name: "adj", cells: [
                { features: { number: "sg" }, morphemes: [] }
                { features: { number: "pl" }, morphemes: ["pl"] }
            ] } ]
            agreement: [ { dependent: "adjective", head: "noun", features: ["number"], paradigm: "adj" } ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    #[test]
    fn an_adjective_agreeing_with_a_plural_noun_passes() {
        // "katai" = kata + PL, modifying a plural noun → no finding.
        let pl = feats(&[("number", "pl")]);
        assert!(check_agreement(&phon(), &adj_morph(), "adjective", "kata", "katai", &pl).is_none());
    }

    #[test]
    fn an_adjective_not_agreeing_with_its_noun_is_flagged() {
        // bare "kata" modifying a plural noun → should be "katai".
        let pl = feats(&[("number", "pl")]);
        let f = check_agreement(&phon(), &adj_morph(), "adjective", "kata", "kata", &pl);
        assert!(
            f.is_some_and(|f| f.level == "agreement" && f.message.contains("expected `katai`")),
            "expected an agreement finding"
        );
    }

    #[test]
    fn a_dependent_with_no_declared_agreement_rule_is_not_an_error() {
        // The morphology declares no "determiner" rule → nothing to check.
        let pl = feats(&[("number", "pl")]);
        assert!(check_agreement(&phon(), &adj_morph(), "determiner", "kata", "kata", &pl).is_none());
    }

    fn words(ws: &[&str]) -> Vec<String> {
        ws.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn scan_flags_an_illformed_conlang_word_in_context() {
        // "kata" anchors the conlang context; "katta" has an illegal geminate.
        let out = scan_prose(&phon(), &morph(), &[entry("kata")], &words(&["kata", "katta"]));
        assert!(
            out.iter().any(|p| p.word == "katta" && p.findings.iter().any(|f| f.level == "phonotactics")),
            "got: {out:?}"
        );
    }

    #[test]
    fn scan_skips_prose_with_no_conlang_word() {
        let out = scan_prose(&phon(), &morph(), &[entry("kata")], &words(&["hello", "world"]));
        assert!(out.is_empty());
    }

    #[test]
    fn scan_does_not_flag_a_wellformed_undefined_word() {
        // "nika" is legal but undefined — scan-manuscript's job, not a phonotactic warning.
        let out = scan_prose(&phon(), &morph(), &[entry("kata")], &words(&["kata", "nika"]));
        assert!(out.is_empty(), "got: {out:?}");
    }

    #[test]
    fn scan_ignores_natural_language_words() {
        // "sun" has segments outside the inventory → not a word of this language.
        let out = scan_prose(&phon(), &morph(), &[entry("kata")], &words(&["kata", "sun"]));
        assert!(out.is_empty());
    }

    // LP-C — a noun paradigm with two cells, PL (-n) and DAT (-ki).
    fn form_morph() -> Morphology {
        let body = r#"{
            morphemes: [
                { id: "pl", gloss: "PL", form: "n", position: "suffix" }
                { id: "dat", gloss: "DAT", form: "ki", position: "suffix" }
            ]
            paradigms: [ { name: "noun", cells: [
                { features: { number: "pl" }, morphemes: ["pl"] }
                { features: { case: "dat" }, morphemes: ["dat"] }
            ] } ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    fn noun(w: &str) -> DictionaryEntry {
        DictionaryEntry { paradigm: Some("noun".into()), ..entry(w) }
    }

    #[test]
    fn a_paradigm_form_is_not_flagged_and_anchors_the_context() {
        // "katan" is the PL cell; alone it is enough of a conlang context.
        let out = scan_prose(&phon(), &form_morph(), &[noun("kata")], &words(&["katan", "nika"]));
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn a_form_no_cell_produces_is_flagged_with_the_nearest_valid_form() {
        let out = scan_prose(&phon(), &form_morph(), &[noun("kata")], &words(&["kata", "katanki"]));
        assert_eq!(out.len(), 1, "{out:?}");
        let f = out[0].form.as_ref().expect("form finding");
        assert_eq!(f.root, "kata");
        assert_eq!(f.parsed, "PL.DAT");
        assert_eq!(f.nearest.as_deref(), Some("kataki"));
        assert_eq!(f.nearest_cell, "DAT");
        assert!(f.message().contains("not a form of `kata`"), "{}", f.message());
        assert!(out[0].findings.is_empty(), "phonotactically fine");
    }

    #[test]
    fn d3_an_unlisted_root_or_a_root_without_forms_stays_quiet() {
        // "tinan" parses to no listed root; "nikan" reaches "nika", which has
        // no paradigm to judge against.
        let entries = [noun("kata"), entry("nika")];
        let out = scan_prose(&phon(), &form_morph(), &entries, &words(&["kata", "tinan", "nikan"]));
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn lp_d_a_span_needs_no_anchoring_word() {
        let m = form_morph();
        let entries = [noun("kata")];
        let a = Analyzer::new(&phon(), &m, &entries);
        let f = crate::conlang::hover::FormIndex::build(&phon(), &m, &entries);
        // No listed word in the run: the prose scan stays quiet, the span scan does not.
        assert!(scan_prose_with(&phon(), &a, &f, &words(&["katanki"])).is_empty());
        let out = scan_span_with(&phon(), &a, &f, &words(&["katanki"]));
        assert_eq!(out.len(), 1, "{out:?}");
    }

    #[test]
    fn lp_d_agreement_over_adjacent_pairs_in_a_span() {
        // Adjectives agree with their noun in number; nouns and adjectives
        // both inflect for it.
        let body = r#"{
            morphemes: [ { id: "pl", gloss: "PL", form: "n", position: "suffix" } ]
            paradigms: [
                { name: "noun", cells: [ { features: { number: "sg" }, morphemes: [] }, { features: { number: "pl" }, morphemes: ["pl"] } ] }
                { name: "adj", cells: [ { features: { number: "sg" }, morphemes: [] }, { features: { number: "pl" }, morphemes: ["pl"] } ] }
            ]
            agreement: [ { dependent: "adjective", head: "noun", features: ["number"], paradigm: "adj" } ]
        }"#;
        let m = Morphology::from_hjson(body).unwrap().unwrap();
        let entries = [
            noun("kata"),
            DictionaryEntry { pos: "adjective".into(), paradigm: Some("adj".into()), ..entry("tika") },
        ];
        let f = crate::conlang::hover::FormIndex::build(&phon(), &m, &entries);
        // Plural noun, singular adjective → flagged, naming the expected form.
        let bad = scan_agreement(&phon(), &m, &entries, &f, &words(&["katan", "tika"]));
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert_eq!(bad[0].word, "tika");
        assert!(bad[0].finding.message.contains("expected `tikan`"), "{}", bad[0].finding.message);
        // Both plural → fine.
        assert!(scan_agreement(&phon(), &m, &entries, &f, &words(&["katan", "tikan"])).is_empty());
    }
}
