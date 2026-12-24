//! Sentence assembly (LANG-1 syntax, widened in 3.26 LP-I).
//!
//! The grammar pillar's capstone: take a clause's parts and build a surface
//! clause that obeys the language's own grammar. It orders the constituents by
//! `word_order`, case-marks the arguments by `alignment` (accusative, ergative,
//! tripartite, active–stative, or split ergative), runs agreement (adjective,
//! numeral and demonstrative ↔ noun, verb ↔ subject), realises tense, aspect,
//! mood and evidential by affix, auxiliary or particle as the Grammar chapter
//! declares, and marks obliques and possessors by case or adposition. It
//! emits the surface clause with an interlinear gloss and a literal line in
//! the Leipzig conventions (`NEG`, `Q`, `PST`). Pure and deterministic. It
//! degrades gracefully: a missing paradigm or case leaves a word in its bare
//! form, and a category the language declares but cannot yet spell is marked
//! in the gloss only, never as an invented word.

use std::collections::BTreeMap;

use crate::conlang::morphology::paradigm;
use crate::conlang::types::grammar::GrammarSpec;
use crate::conlang::types::morphology::Morphology;
use crate::conlang::Phonology;

/// A single word: its root and a short gloss.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Word {
    pub root: String,
    pub gloss: String,
}

impl Word {
    pub fn new(root: &str, gloss: &str) -> Self {
        Word { root: root.to_string(), gloss: gloss.to_string() }
    }
}

/// A noun phrase: a head noun, its number, and its modifiers.
#[derive(Debug, Clone, Default)]
pub struct NounPhrase {
    pub head: Word,
    pub number: String,
    /// 3.26 LP-I — attributive adjectives, in source order (any number).
    pub adjectives: Vec<Word>,
    /// 3.26 LP-I — a cardinal numeral.
    pub numeral: Option<Word>,
    /// 3.26 LP-I — a demonstrative.
    pub demonstrative: Option<Word>,
    /// 3.26 LP-I — the possessor (`the bird's stone`), realised by the
    /// `possessive` strategy: genitive case, a possessive affix on the head,
    /// or a construct form.
    pub possessor: Option<Box<NounPhrase>>,
    /// 3.26 LP-I — a relative clause modifying the head.
    pub relative: Option<Box<RelativeClause>>,
}

impl NounPhrase {
    /// A bare noun phrase: the head and its number.
    pub fn of(head: Word, number: &str) -> Self {
        NounPhrase { head, number: number.to_string(), ..Default::default() }
    }
}

/// 3.26 LP-I — an oblique phrase (location, instrument, time, direction…):
/// a noun phrase in a semantic relation to the verb, marked by a case of that
/// name or by an adposition.
#[derive(Debug, Clone, Default)]
pub struct Oblique {
    /// The relation, as a case id: `loc`, `ins`, `com`, `all`, `abl`, `temp`.
    pub relation: String,
    pub np: NounPhrase,
    /// The language's adposition for the relation, when it has one.
    pub adposition: Option<Word>,
}

/// A clause to assemble. The object is optional (intransitive when absent).
#[derive(Debug, Clone, Default)]
pub struct Clause {
    pub subject: Option<NounPhrase>,
    pub verb: Option<Word>,
    /// The subject's person, for verb agreement (`1` / `2` / `3`).
    pub verb_person: String,
    /// 3.26 LP-I — the subject's number when no subject noun phrase carries
    /// it (a pronoun subject). Empty: the subject phrase's number.
    pub verb_number: String,
    pub object: Option<NounPhrase>,
    /// 3.26 LP-I — the recipient of a ditransitive verb, marked by the
    /// `ditransitive` alignment (dative, secundative or double object).
    pub indirect_object: Option<NounPhrase>,
    /// 3.26 LP-I — oblique phrases, in source order.
    pub obliques: Vec<Oblique>,
    /// 3.26 LP-I — the verb's categories, as Leipzig values (`pst`, `pfv`,
    /// `sbjv`, `rep` …). `None`: unmarked. Each is realised as the Grammar
    /// chapter's `verb_features` declares, or tried as a paradigm cell when
    /// it declares nothing.
    pub tense: Option<String>,
    pub aspect: Option<String>,
    pub mood: Option<String>,
    pub evidential: Option<String>,
    /// Paradigm names for nouns and verbs (defaults `noun` / `verb`).
    pub noun_paradigm: String,
    pub verb_paradigm: String,
    /// Negate the clause (its polarity), realized per the `negation`
    /// typology strategy.
    pub negated: bool,
    /// The negative element when the language has one (glossed `NEG`): a
    /// particle/auxiliary sits before the verb, an affix fuses onto it. `None`
    /// → negation shows only in the gloss, never as an invented word.
    pub negator: Option<Word>,
    /// Make it a polar (yes/no) question, realized per the `question` typology
    /// strategy (particle / inversion / intonation / morphology).
    pub question: bool,
    /// The question particle when the language uses one (glossed `Q`).
    pub question_particle: Option<Word>,
}

impl Clause {
    /// The verb categories that are set, in a fixed order.
    pub fn verb_categories(&self) -> Vec<(&'static str, &str)> {
        [("tense", &self.tense), ("aspect", &self.aspect), ("mood", &self.mood), ("evidential", &self.evidential)]
            .into_iter()
            .filter_map(|(k, v)| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(|v| (k, v)))
            .collect()
    }
}

/// The assembled clause.
#[derive(Debug, Clone)]
pub struct RenderedClause {
    /// `(surface, gloss)` for each word, in the language's order.
    pub words: Vec<(String, String)>,
    /// The surface clause as a single string.
    pub surface: String,
    /// A literal rendering in subject–verb–object order, in the glosses'
    /// language with Leipzig labels for the grammar (`bird NEG see.PST
    /// stone`), never an English paraphrase.
    pub literal: String,
}

/// Roles a constituent can play.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Subject,
    Verb,
    Object,
}

/// Assemble a clause from its parts, obeying the language's typology (the
/// flat feature map only; see [`assemble_in`] for the full Grammar chapter).
pub fn assemble(
    phon: &Phonology,
    morph: &Morphology,
    typology: &BTreeMap<String, String>,
    clause: &Clause,
) -> RenderedClause {
    assemble_in(phon, morph, &GrammarSpec::of_typology(typology), clause)
}

/// 3.26 LP-I — assemble a clause against the whole Grammar chapter: the
/// feature map plus `verb_features`, `cases`, `verb_classes` and
/// `split_ergativity`.
pub fn assemble_in(phon: &Phonology, morph: &Morphology, spec: &GrammarSpec, clause: &Clause) -> RenderedClause {
    Ctx { phon, morph, spec }.clause(clause)
}

/// The language a clause is assembled in.
struct Ctx<'a> {
    phon: &'a Phonology,
    morph: &'a Morphology,
    spec: &'a GrammarSpec,
}

/// The cases each argument role takes in one clause.
#[derive(Debug, Default, PartialEq)]
struct Cases {
    subject: Option<String>,
    object: Option<String>,
    recipient: Option<String>,
    /// The theme of a ditransitive (the object) when it differs from the
    /// monotransitive object case (secundative alignment).
    theme: Option<String>,
}

impl Ctx<'_> {
    fn typ(&self, key: &str) -> Option<&str> {
        self.spec.grammar.get(key).map(|s| s.trim()).filter(|s| !s.is_empty())
    }

    fn order(&self) -> &str {
        self.typ("word_order").unwrap_or("svo")
    }

    /// Object before verb (`sov`, `osv`, `ovs`): the head-final side.
    fn verb_final(&self) -> bool {
        let o = self.order().to_lowercase();
        match (o.find('o'), o.find('v')) {
            (Some(oi), Some(vi)) => oi < vi,
            _ => false,
        }
    }

    fn clause(&self, clause: &Clause) -> RenderedClause {
        let cases = self.cases(clause);
        let subject = clause.subject.as_ref().map(|np| self.np(np, cases.subject.as_deref(), clause).0);
        let object_case = if clause.indirect_object.is_some() { cases.theme.as_deref().or(cases.object.as_deref()) } else { cases.object.as_deref() };
        let object = clause.object.as_ref().map(|np| self.np(np, object_case, clause).0);
        let recipient = clause.indirect_object.as_ref().map(|np| self.np(np, cases.recipient.as_deref(), clause).0);
        let obliques: Vec<Vec<(String, String)>> = clause.obliques.iter().map(|o| self.oblique(o, clause)).collect();

        let q_strategy = self.typ("question").unwrap_or("particle");
        let verb = clause.verb.as_ref().map(|v| self.verb_block(v, clause, q_strategy));

        // Word order: a `word_order`-strategy question fronts the verb
        // (inversion); otherwise the language's declared order. The
        // recipient sits just before the object, and obliques before a final
        // verb or after everything else.
        let invert = clause.question && q_strategy == "word_order";
        let order_roles = if invert { front_verb(self.order()) } else { word_order(self.order()) };
        let verb_final = self.verb_final() && !invert;
        let mut words: Vec<(String, String)> = Vec::new();
        let mut object_done = false;
        let push_objects = |words: &mut Vec<(String, String)>| {
            if let Some(r) = &recipient {
                words.extend(r.iter().cloned());
            }
            if let Some(o) = &object {
                words.extend(o.iter().cloned());
            }
        };
        for role in &order_roles {
            match role {
                Role::Subject => {
                    if let Some(s) = &subject {
                        words.extend(s.iter().cloned());
                    }
                }
                Role::Verb => {
                    if verb_final {
                        for o in &obliques {
                            words.extend(o.iter().cloned());
                        }
                    }
                    if let Some(v) = &verb {
                        words.extend(v.iter().cloned());
                    }
                }
                Role::Object => {
                    push_objects(&mut words);
                    object_done = true;
                }
            }
        }
        if !object_done {
            push_objects(&mut words);
        }
        if !verb_final || verb.is_none() {
            for o in &obliques {
                words.extend(o.iter().cloned());
            }
        }

        // A question particle sits at the clause edge.
        if clause.question
            && q_strategy == "particle"
            && let Some(qp) = &clause.question_particle
        {
            words.push((qp.root.clone(), "Q".into()));
        }

        let mut surface = join(&words);
        if clause.question {
            surface.push('?');
        }
        let literal = literal(clause);
        RenderedClause { words, surface, literal }
    }

    /// The alignment's cases for subject, object and recipient.
    fn cases(&self, clause: &Clause) -> Cases {
        let transitive = clause.object.is_some() || clause.indirect_object.is_some();
        let alignment = self.typ("alignment").unwrap_or("nominative_accusative").to_lowercase();
        let some = |s: &str| Some(s.to_string());
        let kind = if alignment.contains("tripartite") {
            "tripartite"
        } else if alignment.contains("active") || alignment.contains("stative") || alignment.contains("split_intransitive") {
            "active"
        } else if alignment.contains("ergative") {
            if self.ergative_here(clause) { "ergative" } else { "accusative" }
        } else {
            "accusative"
        };
        let (a, s, p) = match kind {
            "ergative" => ("erg", "abs", "abs"),
            "tripartite" => ("erg", "nom", "acc"),
            "active" => {
                let patient = clause
                    .verb
                    .as_ref()
                    .and_then(|v| self.spec.verb_class_of(&v.root, &v.gloss))
                    .is_some_and(|c| c.subject.trim().eq_ignore_ascii_case("patient"));
                ("agt", if patient { "pat" } else { "agt" }, "pat")
            }
            _ => ("nom", "nom", "acc"),
        };
        let ditransitive = self.typ("ditransitive").unwrap_or("indirective").to_lowercase();
        let (recipient, theme) = if ditransitive.contains("secundative") {
            (some(p), some("ins"))
        } else if ditransitive.contains("double") || ditransitive.contains("neutral") {
            (some(p), None)
        } else {
            (some("dat"), None)
        };
        Cases {
            subject: some(if transitive { a } else { s }),
            object: transitive.then(|| p.to_string()),
            recipient,
            theme,
        }
    }

    /// Split ergativity: is an ergative language ergative in this clause?
    fn ergative_here(&self, clause: &Clause) -> bool {
        let Some(split) = &self.spec.split_ergativity else { return true };
        let hit = |v: Option<&str>| v.is_some_and(|v| split.ergative.iter().any(|e| same_value(e, v)));
        match split.by.trim().to_lowercase().as_str() {
            "aspect" => hit(clause.aspect.as_deref()),
            "tense" => hit(clause.tense.as_deref()),
            "person" => hit(Some(if clause.verb_person.is_empty() { "3" } else { clause.verb_person.as_str() })),
            _ => true,
        }
    }

    /// The spellings a paradigm cell may use for `case`. A declared `cases`
    /// list is the whole inventory: a case it lacks has no spelling.
    fn case_spellings(&self, case: &str) -> Vec<String> {
        if !self.spec.cases.is_empty() {
            let defaults = default_case_spellings(case);
            return self
                .spec
                .cases
                .iter()
                .find(|c| {
                    c.id.eq_ignore_ascii_case(case)
                        || c.spellings.iter().any(|s| s.eq_ignore_ascii_case(case))
                        || defaults.iter().any(|d| c.id.eq_ignore_ascii_case(d))
                })
                .map(|c| std::iter::once(c.id.clone()).chain(c.spellings.iter().cloned()).collect())
                .unwrap_or_default();
        }
        let d = default_case_spellings(case);
        if d.is_empty() { vec![case.to_string()] } else { d.into_iter().map(str::to_string).collect() }
    }

    /// Does a cell feature value match the wanted one?
    fn matches(&self, key: &str, wanted: &str, cell: &str) -> bool {
        if key == "case" {
            return self.case_spellings(wanted).iter().any(|s| s.eq_ignore_ascii_case(cell));
        }
        same_value(wanted, cell)
    }

    /// Inflect `word` through `paradigm_name` to the closest cell: every
    /// wanted feature if a cell has them all, else the largest subset
    /// (earlier features preferred), the cell with fewest other features
    /// winning a tie. Returns the form, its gloss and the features matched.
    /// No paradigm, or no cell for any non-empty subset, leaves it bare.
    fn realize(&self, paradigm_name: &str, word: &Word, wanted: &[(String, String)]) -> ((String, String), Vec<String>) {
        let bare = || ((word.root.clone(), word.gloss.clone()), Vec::new());
        let Some(template) = self.morph.paradigm(paradigm_name) else {
            return bare();
        };
        let rows = paradigm::generate(self.phon, self.morph, template, &word.root, &word.gloss);
        if rows.is_empty() {
            return bare();
        }
        if wanted.is_empty() {
            // Nothing asked for: a featureless cell if the paradigm has one,
            // else the bare root (not an arbitrary first cell).
            return match rows.iter().find(|r| r.features.is_empty()) {
                Some(r) => ((r.form.clone(), r.gloss.clone()), Vec::new()),
                None => bare(),
            };
        }
        let n = wanted.len().min(8);
        let mut masks: Vec<u32> = (1..(1u32 << n)).collect();
        // Larger subsets first; among equals, the one keeping earlier features.
        masks.sort_by_key(|m| (std::cmp::Reverse(m.count_ones()), std::cmp::Reverse(m.reverse_bits())));
        for m in masks {
            let subset: Vec<&(String, String)> = (0..n).filter(|i| m & (1 << i) != 0).map(|i| &wanted[i]).collect();
            let best = rows
                .iter()
                .filter(|r| subset.iter().all(|(k, v)| r.features.get(k).is_some_and(|rv| self.matches(k, v, rv))))
                .min_by_key(|r| r.features.len());
            if let Some(r) = best {
                return ((r.form.clone(), r.gloss.clone()), subset.iter().map(|(k, _)| k.clone()).collect());
            }
        }
        bare()
    }

    /// Render a noun phrase in `case`: its modifiers ordered by the
    /// language, its possessor and relative clause placed. Returns the words
    /// and whether the case was realised by a cell.
    fn np(&self, np: &NounPhrase, case: Option<&str>, clause: &Clause) -> (Vec<(String, String)>, bool) {
        let mut feats: Vec<(String, String)> = Vec::new();
        if let Some(c) = case {
            feats.push(("case".into(), c.to_string()));
        }
        if !np.number.is_empty() {
            feats.push(("number".into(), np.number.clone()));
        }
        // The possessive strategy may mark the head itself.
        let strategy = self.typ("possessive").unwrap_or("genitive").to_lowercase();
        let mut head_feats = feats.clone();
        let mut head_mark: Option<&str> = None;
        if np.possessor.is_some() {
            if strategy.contains("affix") || strategy.contains("head") {
                head_feats.push(("possessor".into(), "3".into()));
                head_mark = Some("possessor");
            } else if strategy.contains("construct") {
                head_feats.push(("state".into(), "construct".into()));
                head_mark = Some("state");
            }
        }
        let (mut noun, matched) = self.realize(&clause.noun_paradigm, &np.head, &head_feats);
        if let Some(k) = head_mark
            && !matched.iter().any(|m| m == k)
        {
            noun.1 = format!("{}.{}", noun.1, if k == "state" { "CSTR" } else { "POSS" });
        }
        let case_matched = case.is_none() || matched.iter().any(|m| m == "case");

        // Modifiers agree with the head in case and number.
        let dep = |kind: &str, w: &Word| -> (String, String) {
            let paradigm = self
                .morph
                .agreement_for(kind)
                .map(|r| r.paradigm.clone())
                .or_else(|| (kind == "adjective").then(|| clause.noun_paradigm.clone()));
            match paradigm {
                Some(p) => self.realize(&p, w, &feats).0,
                None => (w.root.clone(), w.gloss.clone()),
            }
        };
        let adjectives: Vec<(String, String)> = np.adjectives.iter().map(|a| dep("adjective", a)).collect();
        let numeral = np.numeral.as_ref().map(|n| dep("numeral", n));
        let demonstrative = np.demonstrative.as_ref().map(|d| dep("demonstrative", d));

        let mut core: Vec<(String, String)> = Vec::new();
        for slot in self.np_order() {
            match slot {
                "dem" => core.extend(demonstrative.iter().cloned()),
                "num" => core.extend(numeral.iter().cloned()),
                "adj" => core.extend(adjectives.iter().cloned()),
                _ => core.push(noun.clone()),
            }
        }

        // The possessor: genitive case unless the head carries the marking.
        if let Some(p) = &np.possessor {
            let genitive = head_mark.is_none();
            let (pw, _) = self.np(p, genitive.then_some("gen"), clause);
            let possessor_first = match self.typ("genitive_order") {
                Some(o) => !o.to_lowercase().contains("possessed_first"),
                None => !strategy.contains("construct"),
            };
            core = if possessor_first { [pw, core].concat() } else { [core, pw].concat() };
        }

        // The relative clause, by `relative_clause`.
        if let Some(rc) = &np.relative {
            let embedded = self.relative_words(rc);
            let prenominal = self.typ("relative_clause").is_some_and(|s| s.eq_ignore_ascii_case("prenominal"));
            core = if prenominal { [embedded, core].concat() } else { [core, embedded].concat() };
        }
        (core, case_matched)
    }

    /// The order of a noun phrase's slots: `np_order` (`"dem num adj noun"`)
    /// when declared, else from the demonstrative, numeral and adjective
    /// orders, mirror-image after the noun.
    fn np_order(&self) -> Vec<&'static str> {
        let slot = |t: &str| -> Option<&'static str> {
            match t.to_lowercase().as_str() {
                "dem" | "demonstrative" | "d" => Some("dem"),
                "num" | "numeral" | "n#" | "q" => Some("num"),
                "adj" | "adjective" | "a" => Some("adj"),
                "noun" | "n" | "head" => Some("noun"),
                _ => None,
            }
        };
        if let Some(o) = self.typ("np_order") {
            let mut out: Vec<&'static str> = Vec::new();
            for t in o.split(|c: char| c.is_whitespace() || c == '-' || c == ',' || c == '_') {
                if let Some(s) = slot(t)
                    && !out.contains(&s)
                {
                    out.push(s);
                }
            }
            for s in ["dem", "num", "adj", "noun"] {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
            return out;
        }
        let after = |key: &str, words: &[&str]| self.typ(key).is_some_and(|v| words.iter().any(|w| v.to_lowercase().contains(w)));
        let dem_after = after("demonstrative_order", &["noun_first"]);
        let num_after = after("numeral_order", &["noun_first"]);
        let adj_after = after("adjective_order", &["postnominal", "noun_adjective"]);
        let mut before: Vec<&'static str> = Vec::new();
        let mut post: Vec<&'static str> = Vec::new();
        for (s, a) in [("dem", dem_after), ("num", num_after), ("adj", adj_after)] {
            if a { post.insert(0, s) } else { before.push(s) }
        }
        before.push("noun");
        before.extend(post);
        before
    }

    /// The words of a relative clause: the embedded clause with the head's
    /// role gapped, and the relativizer at the join.
    fn relative_words(&self, rc: &RelativeClause) -> Vec<(String, String)> {
        let embedded = self.clause(&rc.embedded_clause());
        let prenominal = self.typ("relative_clause").is_some_and(|s| s.eq_ignore_ascii_case("prenominal"));
        let rel = rc.relativizer.as_ref().map(|w| (w.root.clone(), "REL".to_string()));
        let mut out = Vec::new();
        if prenominal {
            out.extend(embedded.words);
            out.extend(rel);
        } else {
            out.extend(rel);
            out.extend(embedded.words);
        }
        out
    }

    /// An oblique phrase: a case of its relation when the paradigm has one,
    /// else its adposition (before or after by `adposition`, or by head
    /// direction), else the relation in the gloss only.
    fn oblique(&self, ob: &Oblique, clause: &Clause) -> Vec<(String, String)> {
        let mode = self.typ("adposition").unwrap_or("").to_lowercase();
        let prefer_adp = (mode.contains("pre") || mode.contains("post")) && ob.adposition.is_some();
        if !prefer_adp {
            let (words, matched) = self.np(&ob.np, Some(&ob.relation), clause);
            if matched || ob.adposition.is_none() || mode == "none" {
                let mut words = words;
                if !matched && let Some(h) = words.iter_mut().find(|(_, g)| g.starts_with(&ob.np.head.gloss)) {
                    h.1 = format!("{}.{}", h.1, ob.relation.to_uppercase());
                }
                return words;
            }
        }
        let (words, _) = self.np(&ob.np, None, clause);
        let adp = ob.adposition.as_ref().map(|a| (a.root.clone(), a.gloss.clone()));
        let postposition = if mode.contains("post") {
            true
        } else if mode.contains("pre") {
            false
        } else {
            self.verb_final()
        };
        if postposition { [words, adp.into_iter().collect()].concat() } else { [adp.into_iter().collect(), words].concat() }
    }

    /// The verb and everything that rides on it: agreement, the verb
    /// categories (affix, auxiliary, particle), negation and question
    /// morphology.
    fn verb_block(&self, v: &Word, clause: &Clause, q_strategy: &str) -> Vec<(String, String)> {
        let rule = self.morph.agreement_for("verb");
        let number = if !clause.verb_number.is_empty() {
            Some(clause.verb_number.clone())
        } else {
            clause.subject.as_ref().map(|s| s.number.clone())
        };
        let agrees = rule.is_some() && (clause.subject.is_some() || !clause.verb_number.is_empty());
        let mut agreement: Vec<(String, String)> = Vec::new();
        if agrees {
            let r = rule.expect("checked");
            for (k, val) in [("person", Some(clause.verb_person.clone())), ("number", number.clone())] {
                if let Some(val) = val.filter(|x| !x.is_empty())
                    && r.features.iter().any(|f| f == k)
                {
                    agreement.push((k.to_string(), val));
                }
            }
        }

        // Sort the categories by how the language marks them.
        let mut affix: Vec<(String, String, bool)> = Vec::new(); // (feature, value, declared)
        let mut before: Vec<(String, String)> = Vec::new();
        let mut after: Vec<(String, String)> = Vec::new();
        let mut aux_carries_agreement = false;
        for (feature, value) in clause.verb_categories() {
            let label = leipzig(value);
            match self.spec.verb_feature(feature) {
                None => affix.push((feature.to_string(), value.to_string(), false)),
                Some(vf) => match (vf.strategy(), word_for(vf, value)) {
                    ("affix", _) => affix.push((feature.to_string(), value.to_string(), true)),
                    (strategy, word) => {
                        let Some(word) = word else {
                            // Declared, but no word to say it with: gloss only.
                            affix.push((feature.to_string(), value.to_string(), true));
                            continue;
                        };
                        let item = match (strategy, vf.paradigm.as_deref()) {
                            // An auxiliary with its own paradigm carries the
                            // value and the agreement in its cells.
                            ("auxiliary", Some(paradigm)) => {
                                let mut wanted = vec![(feature.to_string(), value.to_string())];
                                if !aux_carries_agreement {
                                    wanted.extend(agreement.iter().cloned());
                                    aux_carries_agreement = true;
                                }
                                self.realize(paradigm, &Word::new(word, "AUX"), &wanted).0
                            }
                            ("auxiliary", None) => {
                                aux_carries_agreement = true;
                                (word.to_string(), label.clone())
                            }
                            _ => (word.to_string(), label.clone()),
                        };
                        let place_after = match vf.position.trim().to_lowercase().as_str() {
                            "after" => true,
                            "before" => false,
                            _ => self.verb_final(),
                        };
                        if place_after { after.push(item) } else { before.push(item) }
                    }
                },
            }
        }

        // The main verb: agreement (unless an auxiliary took it) and the affixal
        // categories, through the agreement rule's paradigm or the verb's own.
        let mut wanted: Vec<(String, String)> = if aux_carries_agreement { Vec::new() } else { agreement.clone() };
        wanted.extend(affix.iter().map(|(f, v, _)| (f.clone(), v.clone())));
        let paradigm = match rule {
            Some(r) if agrees && !aux_carries_agreement => r.paradigm.clone(),
            _ => clause.verb_paradigm.clone(),
        };
        // With an auxiliary carrying the categories, the main verb is bare.
        let (mut main, mut matched) = if aux_carries_agreement && wanted.is_empty() {
            ((v.root.clone(), v.gloss.clone()), Vec::new())
        } else {
            self.realize(&paradigm, v, &wanted)
        };
        if paradigm != clause.verb_paradigm && affix.iter().any(|(f, _, _)| !matched.contains(f)) {
            // The agreement paradigm lacks the category: try the verb's own.
            let (m2, matched2) = self.realize(&clause.verb_paradigm, v, &wanted);
            if matched2.len() > matched.len() {
                main = m2;
                matched = matched2;
            }
        }
        for (f, value, declared) in &affix {
            if *declared && !matched.iter().any(|m| m == f) {
                main.1 = format!("{}.{}", main.1, leipzig(value));
            }
        }

        let mut block: Vec<(String, String)> = Vec::new();
        block.extend(before);
        block.push(main);
        block.extend(after);
        // Negation attaches to the first element of the verb complex: a
        // particle/auxiliary as a separate word before it, an affix fused onto
        // its form. With no negator form, mark only the gloss.
        if clause.negated {
            let strategy = self.typ("negation").unwrap_or("particle");
            apply_negation(&mut block, strategy, clause.negator.as_ref());
        }
        // Morphological question marking tags the verb (an interrogative affix).
        if clause.question && q_strategy == "morphology"
            && let Some(first) = block.first_mut()
        {
            first.1 = format!("{}.Q", first.1);
        }
        block
    }
}

/// The separate word a verb feature uses for `value` (`words` by value,
/// any spelling, else the one `word`).
fn word_for<'a>(vf: &'a crate::conlang::types::grammar::VerbFeature, value: &str) -> Option<&'a str> {
    vf.words
        .iter()
        .find(|(k, _)| same_value(k, value))
        .map(|(_, w)| w.as_str())
        .or(vf.word.as_deref())
        .filter(|w| !w.trim().is_empty())
}

/// Words joined into a surface string.
fn join(words: &[(String, String)]) -> String {
    words.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>().join(" ")
}

/// 3.26 LP-I — the canonical Leipzig value for a category value, and the
/// spellings a paradigm cell may use for it.
const VALUE_SPELLINGS: &[&[&str]] = &[
    &["pst", "past", "pret", "preterite"],
    &["prs", "present", "pres", "npst", "nonpast", "non_past"],
    &["fut", "future"],
    &["pfv", "perfective"],
    &["ipfv", "imperfective", "impf"],
    &["prog", "progressive", "cont", "continuous"],
    &["prf", "perfect"],
    &["hab", "habitual"],
    &["ind", "indicative", "real", "realis"],
    &["sbjv", "subjunctive", "subj"],
    &["imp", "imperative"],
    &["cond", "conditional"],
    &["irr", "irrealis"],
    &["opt", "optative"],
    &["rep", "reportative", "reported", "hearsay", "quotative"],
    &["infr", "inferential", "inferred"],
    &["dir", "direct", "witnessed", "visual"],
    &["sg", "singular"],
    &["pl", "plural"],
    &["du", "dual"],
];

fn value_spellings(v: &str) -> Option<&'static [&'static str]> {
    VALUE_SPELLINGS.iter().copied().find(|set| set.iter().any(|s| s.eq_ignore_ascii_case(v.trim())))
}

/// Two category values name the same thing (`pst` = `past`).
fn same_value(a: &str, b: &str) -> bool {
    if a.trim().eq_ignore_ascii_case(b.trim()) {
        return true;
    }
    value_spellings(a).is_some_and(|set| set.iter().any(|s| s.eq_ignore_ascii_case(b.trim())))
}

/// The Leipzig label for a value (`past` → `PST`).
pub fn leipzig(v: &str) -> String {
    value_spellings(v).map(|set| set[0]).unwrap_or(v.trim()).to_uppercase()
}

/// A relative clause modifying a head noun: "the bird **that sees the stone**".
/// The head plays a role inside the embedded clause (its subject or its object);
/// that role is the *gap*. The other argument (if any) is supplied, and an
/// optional relativizer ("that"/"which") marks the join.
#[derive(Debug, Clone, Default)]
pub struct RelativeClause {
    /// `true` → the head is the embedded verb's subject ("the bird that sees …");
    /// `false` → the head is its object ("the stone that the bird sees").
    pub head_is_subject: bool,
    /// The embedded verb.
    pub verb: Word,
    /// The non-head argument of the embedded clause, when transitive.
    pub other: Option<Word>,
    /// The relativizer word, when the language uses one (glossed `REL`).
    pub relativizer: Option<Word>,
    pub noun_paradigm: String,
    pub verb_paradigm: String,
    /// 3.26 LP-I — the embedded clause's verb categories and polarity.
    pub tense: Option<String>,
    pub negated: bool,
    pub negator: Option<Word>,
}

impl RelativeClause {
    /// The embedded clause, with the head's role gapped.
    fn embedded_clause(&self) -> Clause {
        let other_np = self.other.as_ref().map(|w| NounPhrase::of(w.clone(), "sg"));
        let (subject, object) = if self.head_is_subject { (None, other_np) } else { (other_np, None) };
        Clause {
            subject,
            verb: Some(self.verb.clone()),
            verb_person: "3".into(),
            object,
            tense: self.tense.clone(),
            negated: self.negated,
            negator: self.negator.clone(),
            noun_paradigm: self.noun_paradigm.clone(),
            verb_paradigm: self.verb_paradigm.clone(),
            ..Default::default()
        }
    }
}

/// Render a head noun modified by a relative clause, obeying the
/// `relative_clause` typology: `prenominal` puts the clause before the head
/// (Japanese, Chinese), anything else after it (English, the default). The
/// embedded clause is assembled by the same engine — with the head's role
/// gapped — so it case-marks and agrees correctly ("the bird that sees the
/// stone-ACC", "the stone that the bird-NOM sees").
pub fn relative_np(
    phon: &Phonology,
    morph: &Morphology,
    typology: &BTreeMap<String, String>,
    head: &Word,
    rc: &RelativeClause,
) -> RenderedClause {
    let spec = GrammarSpec::of_typology(typology);
    let ctx = Ctx { phon, morph, spec: &spec };
    let embedded = ctx.clause(&rc.embedded_clause());
    let mut words = vec![(head.root.clone(), head.gloss.clone())];
    let rel = ctx.relative_words(rc);
    let prenominal = ctx.typ("relative_clause").is_some_and(|s| s.eq_ignore_ascii_case("prenominal"));
    words = if prenominal { [rel, words].concat() } else { [words, rel].concat() };
    let surface = join(&words);
    let literal = format!("{} REL {}", head.gloss, embedded.literal);
    RenderedClause { words, surface, literal }
}

/// A complement (subordinate) clause: a whole clause serving as the object of a
/// matrix verb of speech or cognition — "I **know that the bird sees the
/// stone**". The matrix has its own subject and verb; the embedded clause is
/// introduced by an optional complementizer ("that").
#[derive(Debug, Clone, Default)]
pub struct ComplementSentence {
    /// The matrix-clause subject ("I" in "I know …").
    pub matrix_subject: Option<Word>,
    /// The matrix verb ("know", "say", "think").
    pub matrix_verb: Word,
    /// The matrix subject's person, for verb agreement.
    pub matrix_person: String,
    /// The matrix subject's number.
    pub matrix_number: String,
    /// The complementizer introducing the embedded clause (glossed `COMP`).
    pub complementizer: Option<Word>,
    /// The embedded clause that is the matrix verb's object.
    pub complement: Clause,
    pub noun_paradigm: String,
    pub verb_paradigm: String,
    /// 3.26 LP-I — the matrix verb's tense and polarity.
    pub matrix_tense: Option<String>,
    pub matrix_negated: bool,
    pub matrix_negator: Option<Word>,
}

/// Assemble a sentence whose object is a complement clause. The embedded clause
/// runs through [`assemble`] (so it case-marks and agrees on its own), then the
/// matrix subject and verb are rendered and ordered around it by `word_order`:
/// the complement clause occupies the object slot, so a verb-final language puts
/// it before the matrix verb and an SVO language puts it after. The matrix verb
/// agrees with the matrix subject just as in a plain clause.
pub fn complement_sentence(
    phon: &Phonology,
    morph: &Morphology,
    typology: &BTreeMap<String, String>,
    cs: &ComplementSentence,
) -> RenderedClause {
    complement_in(phon, morph, &GrammarSpec::of_typology(typology), cs)
}

/// 3.26 LP-I — [`complement_sentence`] against the whole Grammar chapter.
pub fn complement_in(phon: &Phonology, morph: &Morphology, spec: &GrammarSpec, cs: &ComplementSentence) -> RenderedClause {
    let ctx = Ctx { phon, morph, spec };
    let embedded = ctx.clause(&cs.complement);
    // The matrix clause is a plain clause whose object slot the complement
    // block fills: its subject a bare noun phrase (a pronoun or a noun).
    let matrix = Clause {
        subject: cs.matrix_subject.as_ref().map(|w| NounPhrase::of(w.clone(), &cs.matrix_number)),
        verb: Some(cs.matrix_verb.clone()),
        verb_person: cs.matrix_person.clone(),
        verb_number: cs.matrix_number.clone(),
        tense: cs.matrix_tense.clone(),
        negated: cs.matrix_negated,
        negator: cs.matrix_negator.clone(),
        noun_paradigm: cs.noun_paradigm.clone(),
        verb_paradigm: cs.verb_paradigm.clone(),
        ..Default::default()
    };
    // The matrix subject is nominative: an intransitive-shaped clause would
    // give it the S case, so ask for the accusative system's subject case.
    let subj_words = matrix.subject.as_ref().map(|np| ctx.np(np, Some("nom"), &matrix).0);
    let verb_words = ctx.verb_block(&cs.matrix_verb, &matrix, "particle");

    let mut comp_block: Vec<(String, String)> = Vec::new();
    if let Some(c) = &cs.complementizer {
        comp_block.push((c.root.clone(), "COMP".into()));
    }
    comp_block.extend(embedded.words.iter().cloned());

    let mut words: Vec<(String, String)> = Vec::new();
    for role in word_order(ctx.order()) {
        match role {
            Role::Subject => words.extend(subj_words.iter().flatten().cloned()),
            Role::Verb => words.extend(verb_words.iter().cloned()),
            Role::Object => words.extend(comp_block.iter().cloned()),
        }
    }
    let surface = join(&words);
    let mut matrix_lit = literal(&matrix);
    if matrix_lit.ends_with('?') {
        matrix_lit.pop();
    }
    let literal = format!("{matrix_lit} COMP {}", embedded.literal).trim().to_string();
    RenderedClause { words, surface, literal }
}

/// Coordinate two or more rendered constituents (noun phrases or whole clauses)
/// with a conjunction — "the bird **and** the stone", "the bird sees **and** the
/// river falls". The conjunction sits medially between adjacent conjuncts
/// (glossed by its own gloss, or `CONJ` when none is given); with no conjunction
/// word the conjuncts are simply juxtaposed. The literal joins each conjunct's
/// literal with the connector.
pub fn coordinate(conjuncts: &[RenderedClause], conjunction: Option<&Word>) -> RenderedClause {
    let conj_gloss = conjunction.map(|w| {
        if w.gloss.trim().is_empty() {
            "CONJ".to_string()
        } else {
            w.gloss.clone()
        }
    });
    let mut words: Vec<(String, String)> = Vec::new();
    let mut literals: Vec<String> = Vec::new();
    for (i, c) in conjuncts.iter().enumerate() {
        if i > 0
            && let (Some(conj), Some(g)) = (conjunction, &conj_gloss)
        {
            words.push((conj.root.clone(), g.clone()));
        }
        words.extend(c.words.iter().cloned());
        literals.push(c.literal.clone());
    }
    let surface = join(&words);
    let connector = conj_gloss.as_deref().unwrap_or("and");
    let literal = literals.join(&format!(" {connector} "));
    RenderedClause { words, surface, literal }
}

/// Render a bare noun phrase (root + gloss, no case) as a `RenderedClause`, so a
/// noun can be a conjunct in [`coordinate`].
pub fn bare_np(word: &Word) -> RenderedClause {
    RenderedClause {
        words: vec![(word.root.clone(), word.gloss.clone())],
        surface: word.root.clone(),
        literal: word.gloss.clone(),
    }
}

/// Attach negation to the rendered verb words. `particle`/`auxiliary` insert a
/// separate negator word before the verb; `affix` fuses the negator onto the
/// verb form. Without a negator form, only the gloss is marked (`NEG`/`.NEG`),
/// so a language with no declared negator still reads as negated without an
/// invented word.
fn apply_negation(verb: &mut Vec<(String, String)>, strategy: &str, negator: Option<&Word>) {
    match strategy {
        "affix" => match (verb.first_mut(), negator) {
            (Some(first), Some(neg)) => {
                first.0 = format!("{}{}", neg.root, first.0);
                first.1 = format!("NEG-{}", first.1);
            }
            (Some(first), None) => first.1 = format!("{}.NEG", first.1),
            (None, _) => {}
        },
        // particle / auxiliary / anything else
        _ => match negator {
            Some(neg) => verb.insert(0, (neg.root.clone(), "NEG".into())),
            None => {
                if let Some(first) = verb.first_mut() {
                    first.1 = format!("NEG {}", first.1);
                }
            }
        },
    }
}

/// Role order with the verb fronted (inversion), preserving the relative order
/// of the remaining constituents.
fn front_verb(code: &str) -> Vec<Role> {
    let mut out = vec![Role::Verb];
    for r in word_order(code) {
        if r != Role::Verb {
            out.push(r);
        }
    }
    out
}

/// Short + long spellings a case might be written as in a paradigm cell (the
/// default inventory, for a language whose Grammar declares no `cases`).
fn default_case_spellings(case: &str) -> Vec<&'static str> {
    match case.to_lowercase().as_str() {
        "nom" | "nominative" => vec!["nom", "nominative"],
        "acc" | "accusative" => vec!["acc", "accusative"],
        "erg" | "ergative" => vec!["erg", "ergative"],
        "abs" | "absolutive" => vec!["abs", "absolutive"],
        "dat" | "dative" => vec!["dat", "dative"],
        "gen" | "genitive" => vec!["gen", "genitive"],
        "loc" | "locative" => vec!["loc", "locative"],
        "ins" | "instrumental" => vec!["ins", "instr", "instrumental"],
        "com" | "comitative" => vec!["com", "comitative"],
        "all" | "allative" => vec!["all", "allative"],
        "abl" | "ablative" => vec!["abl", "ablative"],
        "temp" | "temporal" => vec!["temp", "temporal"],
        "agt" | "agentive" | "active" => vec!["agt", "agentive", "active", "erg"],
        "pat" | "patientive" | "inactive" => vec!["pat", "patientive", "inactive", "abs"],
        _ => vec![],
    }
}

/// Order the roles by a word-order code (`sov`, `svo`, `vso`, …).
fn word_order(code: &str) -> Vec<Role> {
    let mut acc: Vec<Role> = Vec::new();
    for c in code.to_lowercase().chars() {
        let r = match c {
            's' => Role::Subject,
            'v' => Role::Verb,
            'o' => Role::Object,
            _ => continue,
        };
        if !acc.contains(&r) {
            acc.push(r);
        }
    }
    if acc.is_empty() {
        acc = vec![Role::Subject, Role::Verb, Role::Object];
    }
    acc
}

/// The literal line, in subject–verb–object order: the glosses of the
/// clause's words with Leipzig labels for its grammar (`NEG`, `.PST`, `Q`).
fn literal(clause: &Clause) -> String {
    fn np(np: &NounPhrase) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(p) = &np.possessor {
            parts.push(format!("{}.GEN", np_inner(p)));
        }
        parts.push(np_inner(np));
        if let Some(rc) = &np.relative {
            parts.push(format!("REL {}", literal(&rc.embedded_clause())));
        }
        parts.join(" ")
    }
    fn np_inner(np: &NounPhrase) -> String {
        let mut parts: Vec<String> = Vec::new();
        parts.extend(np.demonstrative.iter().map(|w| w.gloss.clone()));
        parts.extend(np.numeral.iter().map(|w| w.gloss.clone()));
        parts.extend(np.adjectives.iter().map(|w| w.gloss.clone()));
        parts.push(np.head.gloss.clone());
        parts.join(" ")
    }
    let mut parts = Vec::new();
    if let Some(s) = &clause.subject {
        parts.push(np(s));
    }
    if let Some(v) = &clause.verb {
        if clause.negated {
            parts.push("NEG".to_string());
        }
        let mut g = v.gloss.clone();
        for (_, value) in clause.verb_categories() {
            g.push('.');
            g.push_str(&leipzig(value));
        }
        parts.push(g);
    }
    if let Some(r) = &clause.indirect_object {
        parts.push(format!("{}.DAT", np(r)));
    }
    if let Some(o) = &clause.object {
        parts.push(np(o));
    }
    for ob in &clause.obliques {
        parts.push(format!("{}.{}", np(&ob.np), ob.relation.to_uppercase()));
    }
    let mut s = parts.join(" ");
    if clause.question {
        s.push('?');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phon() -> Phonology {
        let body = r#"{ phonemes: [
            { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" },
            { ipa: "m", kind: "consonant" }, { ipa: "n", kind: "consonant" },
            { ipa: "r", kind: "consonant" }, { ipa: "s", kind: "consonant" },
            { ipa: "p", kind: "consonant" }, { ipa: "l", kind: "consonant" },
            { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }, { ipa: "u", kind: "vowel" }
        ] }"#;
        Phonology::from_hjson(body).unwrap().unwrap()
    }

    fn morph() -> Morphology {
        // Nouns take a case ending (-n accusative); the `noun` paradigm has nom
        // and acc cells. Adjectives agree in case via the same `noun` paradigm.
        let body = r#"{
            morphemes: [
                { id: "acc", gloss: "ACC", form: "n", position: "suffix", category: "case", value: "accusative" }
            ]
            paradigms: [ { name: "noun", cells: [
                { features: { case: "nom" }, morphemes: [] }
                { features: { case: "acc" }, morphemes: ["acc"] }
            ] } ]
            agreement: [
                { dependent: "adjective", head: "noun", features: ["case"], paradigm: "noun" }
            ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    fn clause() -> Clause {
        Clause {
            subject: Some(NounPhrase::of(Word::new("kira", "bird"), "sg")),
            verb: Some(Word { root: "nami".into(), gloss: "see".into() }),
            verb_person: "3".into(),
            object: Some(NounPhrase::of(Word::new("pata", "stone"), "sg")),
            noun_paradigm: "noun".into(),
            verb_paradigm: "verb".into(),
            ..Default::default()
        }
    }

    #[test]
    fn sov_clause_orders_and_case_marks() {
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "sov".to_string());
        t.insert("alignment".to_string(), "nominative_accusative".to_string());
        let r = assemble(&phon(), &morph(), &t, &clause());
        // SOV: subject (nom, bare) — object (acc, +n) — verb.
        assert_eq!(r.surface, "kira patan nami");
        assert_eq!(r.words[1].1, "stone-ACC");
        assert_eq!(r.literal, "bird see stone");
    }

    #[test]
    fn svo_reorders_the_verb() {
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        let r = assemble(&phon(), &morph(), &t, &clause());
        assert_eq!(r.surface, "kira nami patan"); // S V O
    }

    #[test]
    fn adjective_agrees_in_case() {
        let mut c = clause();
        c.object.as_mut().unwrap().adjectives = vec![Word::new("mira", "bright")];
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        let r = assemble(&phon(), &morph(), &t, &c);
        // The object's adjective takes accusative too: "miran patan".
        assert!(r.surface.contains("miran patan"), "got: {}", r.surface);
    }

    #[test]
    fn negation_particle_sits_before_the_verb() {
        let mut c = clause();
        c.negated = true;
        c.negator = Some(Word { root: "na".into(), gloss: "not".into() });
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        t.insert("negation".to_string(), "particle".to_string());
        let r = assemble(&phon(), &morph(), &t, &c);
        // S, then the negator before V, then O: "kira na nami patan".
        assert_eq!(r.surface, "kira na nami patan");
        assert!(r.words.iter().any(|(_, g)| g == "NEG"));
        assert!(r.literal.contains("NEG see"), "{}", r.literal);
    }

    #[test]
    fn negation_affix_fuses_onto_the_verb() {
        let mut c = clause();
        c.negated = true;
        c.negator = Some(Word { root: "na".into(), gloss: "not".into() });
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        t.insert("negation".to_string(), "affix".to_string());
        let r = assemble(&phon(), &morph(), &t, &c);
        // The negator prefixes the verb form: "nanami", glossed NEG-see.
        assert_eq!(r.surface, "kira nanami patan");
        assert!(r.words.iter().any(|(f, g)| f == "nanami" && g == "NEG-see"));
    }

    #[test]
    fn negation_without_a_form_marks_only_the_gloss() {
        let mut c = clause();
        c.negated = true; // no negator supplied
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        let r = assemble(&phon(), &morph(), &t, &c);
        // Surface unchanged; the verb gloss carries NEG, no invented word.
        assert_eq!(r.surface, "kira nami patan");
        assert!(r.words.iter().any(|(_, g)| g.contains("NEG")));
    }

    #[test]
    fn question_particle_lands_at_the_clause_edge() {
        let mut c = clause();
        c.question = true;
        c.question_particle = Some(Word { root: "ka".into(), gloss: "Q".into() });
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "sov".to_string());
        t.insert("question".to_string(), "particle".to_string());
        let r = assemble(&phon(), &morph(), &t, &c);
        // SOV then the Q particle, and a surface "?".
        assert_eq!(r.surface, "kira patan nami ka?");
        assert_eq!(r.words.last().unwrap().1, "Q");
    }

    #[test]
    fn question_word_order_fronts_the_verb() {
        let mut c = clause();
        c.question = true;
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        t.insert("question".to_string(), "word_order".to_string());
        let r = assemble(&phon(), &morph(), &t, &c);
        // Inversion: V fronted → "nami kira patan?".
        assert_eq!(r.surface, "nami kira patan?");
    }

    #[test]
    fn relative_clause_subject_gap_postnominal() {
        // "the bird that sees the stone" — head=bird is the embedded subject,
        // so the embedded clause keeps its object (accusative). Postnominal.
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        t.insert("relative_clause".to_string(), "postnominal".to_string());
        let rc = RelativeClause {
            head_is_subject: true,
            verb: Word { root: "nami".into(), gloss: "see".into() },
            other: Some(Word { root: "pata".into(), gloss: "stone".into() }),
            relativizer: Some(Word { root: "ya".into(), gloss: "that".into() }),
            noun_paradigm: "noun".into(),
            verb_paradigm: "verb".into(),
            ..Default::default()
        };
        let head = Word { root: "kira".into(), gloss: "bird".into() };
        let r = relative_np(&phon(), &morph(), &t, &head, &rc);
        // head, relativizer, then the embedded V O (object accusative).
        assert_eq!(r.surface, "kira ya nami patan");
        assert!(r.words.iter().any(|(_, g)| g == "REL"));
        assert!(r.words.iter().any(|(_, g)| g == "stone-ACC"));
        assert_eq!(r.literal, "bird REL see stone");
    }

    #[test]
    fn relative_clause_object_gap_prenominal() {
        // "[the bird sees] that stone" — head=stone is the embedded object,
        // so the embedded clause keeps its subject. Prenominal: clause first.
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        t.insert("relative_clause".to_string(), "prenominal".to_string());
        let rc = RelativeClause {
            head_is_subject: false,
            verb: Word { root: "nami".into(), gloss: "see".into() },
            other: Some(Word { root: "kira".into(), gloss: "bird".into() }),
            relativizer: None,
            noun_paradigm: "noun".into(),
            verb_paradigm: "verb".into(),
            ..Default::default()
        };
        let head = Word { root: "pata".into(), gloss: "stone".into() };
        let r = relative_np(&phon(), &morph(), &t, &head, &rc);
        // Prenominal, no relativizer: [bird see] then head stone.
        assert_eq!(r.surface, "kira nami pata");
        assert_eq!(r.words.last().unwrap().0, "pata"); // head last
        assert_eq!(r.literal, "stone REL bird see");
    }

    #[test]
    fn complement_clause_svo_follows_the_matrix_verb() {
        // "I know that the bird sees the stone" — matrix S V, then the
        // complement clause (with its object accusative).
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        let cs = ComplementSentence {
            matrix_subject: Some(Word { root: "mi".into(), gloss: "I".into() }),
            matrix_verb: Word { root: "tira".into(), gloss: "know".into() },
            matrix_person: "1".into(),
            matrix_number: "sg".into(),
            complementizer: Some(Word { root: "ya".into(), gloss: "that".into() }),
            complement: clause(), // kira nami pata(n)
            noun_paradigm: "noun".into(),
            verb_paradigm: "verb".into(),
            ..Default::default()
        };
        let r = complement_sentence(&phon(), &morph(), &t, &cs);
        // matrix S V, complementizer, then embedded S V O-ACC.
        assert_eq!(r.surface, "mi tira ya kira nami patan");
        assert!(r.words.iter().any(|(_, g)| g == "COMP"));
        assert!(r.words.iter().any(|(_, g)| g == "stone-ACC"));
        assert_eq!(r.literal, "I know COMP bird see stone");
    }

    #[test]
    fn complement_clause_sov_precedes_the_matrix_verb() {
        // A verb-final language puts the complement (the object) before the
        // matrix verb: "I [bird stone-ACC see] that know".
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "sov".to_string());
        let cs = ComplementSentence {
            matrix_subject: Some(Word { root: "mi".into(), gloss: "I".into() }),
            matrix_verb: Word { root: "tira".into(), gloss: "know".into() },
            matrix_person: "1".into(),
            matrix_number: "sg".into(),
            complementizer: Some(Word { root: "ya".into(), gloss: "that".into() }),
            complement: clause(),
            noun_paradigm: "noun".into(),
            verb_paradigm: "verb".into(),
            ..Default::default()
        };
        let r = complement_sentence(&phon(), &morph(), &t, &cs);
        // S, then complement block (O slot), then matrix V last.
        assert_eq!(r.surface, "mi ya kira patan nami tira");
        assert_eq!(r.words.last().unwrap().0, "tira"); // matrix verb final
    }

    #[test]
    fn coordinate_two_clauses_with_a_conjunction() {
        let mut t = BTreeMap::new();
        t.insert("word_order".to_string(), "svo".to_string());
        let c1 = assemble(&phon(), &morph(), &t, &clause()); // kira nami patan
        let mut c2c = clause();
        c2c.subject = Some(NounPhrase::of(Word::new("muru", "river"), "sg"));
        c2c.object = None; // intransitive
        c2c.verb = Some(Word { root: "tasa".into(), gloss: "fall".into() });
        let c2 = assemble(&phon(), &morph(), &t, &c2c); // muru tasa
        let conj = Word { root: "na".into(), gloss: "and".into() };
        let r = coordinate(&[c1, c2], Some(&conj));
        assert_eq!(r.surface, "kira nami patan na muru tasa");
        assert!(r.words.iter().any(|(f, g)| f == "na" && g == "and"));
        assert_eq!(r.literal, "bird see stone and river fall");
    }

    #[test]
    fn coordinate_noun_phrases() {
        let bird = bare_np(&Word { root: "kira".into(), gloss: "bird".into() });
        let stone = bare_np(&Word { root: "pata".into(), gloss: "stone".into() });
        let conj = Word { root: "na".into(), gloss: "and".into() };
        let r = coordinate(&[bird, stone], Some(&conj));
        assert_eq!(r.surface, "kira na pata");
        assert_eq!(r.literal, "bird and stone");
    }

    #[test]
    fn ergative_alignment_marks_the_subject() {
        let body = r#"{
            morphemes: [ { id: "erg", gloss: "ERG", form: "k", position: "suffix", category: "case" } ]
            paradigms: [ { name: "noun", cells: [
                { features: { case: "abs" }, morphemes: [] }
                { features: { case: "erg" }, morphemes: ["erg"] }
            ] } ]
        }"#;
        let m = Morphology::from_hjson(body).unwrap().unwrap();
        let mut t = BTreeMap::new();
        t.insert("alignment".to_string(), "ergative_absolutive".to_string());
        t.insert("word_order".to_string(), "sov".to_string());
        let r = assemble(&phon(), &m, &t, &clause());
        // Ergative: subject takes -k, object is bare absolutive.
        assert_eq!(r.words[0].1, "bird-ERG");
        assert_eq!(r.words[1].0, "pata"); // bare absolutive object
    }

    // ── 3.26 LP-I ────────────────────────────────────────────────────────

    /// Nouns with nom/acc/dat/loc/gen/erg/abs cells; verbs with past and
    /// present cells spelled long.
    fn wide_morph() -> Morphology {
        let body = r#"{
            morphemes: [
                { id: "acc", gloss: "ACC", form: "n", position: "suffix" }
                { id: "dat", gloss: "DAT", form: "ki", position: "suffix" }
                { id: "loc", gloss: "LOC", form: "ra", position: "suffix" }
                { id: "gen", gloss: "GEN", form: "su", position: "suffix" }
                { id: "erg", gloss: "ERG", form: "k", position: "suffix" }
                { id: "pst", gloss: "PST", form: "ta", position: "suffix" }
            ]
            paradigms: [
                { name: "noun", cells: [
                    { features: { case: "nom" }, morphemes: [] }
                    { features: { case: "acc" }, morphemes: ["acc"] }
                    { features: { case: "dat" }, morphemes: ["dat"] }
                    { features: { case: "loc" }, morphemes: ["loc"] }
                    { features: { case: "gen" }, morphemes: ["gen"] }
                    { features: { case: "erg" }, morphemes: ["erg"] }
                    { features: { case: "abs" }, morphemes: [] }
                ] }
                { name: "verb", cells: [
                    { features: { tense: "past" }, morphemes: ["pst"] }
                    { features: { tense: "present" }, morphemes: [] }
                ] }
            ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    fn spec(pairs: &[(&str, &str)]) -> GrammarSpec {
        GrammarSpec::of_typology(&pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }

    fn spec_hjson(body: &str) -> GrammarSpec {
        GrammarSpec::from_hjson(body).unwrap().unwrap()
    }

    fn surface(spec: &GrammarSpec, c: &Clause) -> String {
        assemble_in(&phon(), &wide_morph(), spec, c).surface
    }

    #[test]
    fn tense_by_affix_finds_the_cell_spelled_long() {
        let mut c = clause();
        c.tense = Some("pst".into());
        let r = assemble_in(&phon(), &wide_morph(), &spec(&[("word_order", "svo")]), &c);
        assert_eq!(r.surface, "kira namita patan");
        assert!(r.words.iter().any(|(w, g)| w == "namita" && g == "see-PST"), "{:?}", r.words);
        assert_eq!(r.literal, "bird see.PST stone");
    }

    #[test]
    fn a_declared_category_with_no_cell_marks_the_gloss_only() {
        let sp = spec_hjson(r#"{ grammar: { word_order: "svo" }, verb_features: [ { feature: "aspect", by: "affix" } ] }"#);
        let mut c = clause();
        c.aspect = Some("perfective".into());
        let r = assemble_in(&phon(), &wide_morph(), &sp, &c);
        assert_eq!(r.surface, "kira nami patan");
        assert!(r.words.iter().any(|(_, g)| g == "see.PFV"), "{:?}", r.words);
    }

    #[test]
    fn auxiliaries_and_particles_are_separate_words() {
        let sp = spec_hjson(
            r#"{ grammar: { word_order: "svo" }, verb_features: [
                { feature: "tense", by: "auxiliary", word: "esa" }
                { feature: "mood", by: "particle", words: { cond: "po" } }
            ] }"#,
        );
        let mut c = clause();
        c.tense = Some("pst".into());
        c.mood = Some("conditional".into());
        let r = assemble_in(&phon(), &wide_morph(), &sp, &c);
        // The auxiliary carries the tense, so the main verb is bare.
        assert_eq!(r.surface, "kira esa po nami patan");
        assert!(r.words.iter().any(|(w, g)| w == "esa" && g == "PST"));
        assert!(r.words.iter().any(|(w, g)| w == "po" && g == "COND"));
        // A verb-final language puts them after the verb.
        let sp = spec_hjson(
            r#"{ grammar: { word_order: "sov" }, verb_features: [ { feature: "tense", by: "particle", word: "esa" } ] }"#,
        );
        assert_eq!(assemble_in(&phon(), &wide_morph(), &sp, &c).surface, "kira patan nami esa");
    }

    #[test]
    fn ditransitive_alignments_mark_the_recipient() {
        let mut c = clause();
        c.indirect_object = Some(NounPhrase::of(Word::new("tiku", "child"), "sg"));
        assert_eq!(surface(&spec(&[("word_order", "svo")]), &c), "kira nami tikuki patan");
        assert_eq!(surface(&spec(&[("word_order", "sov")]), &c), "kira tikuki patan nami");
        // Secundative: the recipient takes the object case, the theme the instrumental.
        assert_eq!(surface(&spec(&[("word_order", "svo"), ("ditransitive", "secundative")]), &c), "kira nami tikun pata");
        assert_eq!(surface(&spec(&[("word_order", "svo"), ("ditransitive", "double_object")]), &c), "kira nami tikun patan");
        let r = assemble_in(&phon(), &wide_morph(), &spec(&[("word_order", "svo")]), &c);
        assert_eq!(r.literal, "bird see child.DAT stone");
    }

    #[test]
    fn obliques_take_a_case_or_an_adposition() {
        let mut c = clause();
        c.obliques.push(Oblique { relation: "loc".into(), np: NounPhrase::of(Word::new("muru", "river"), "sg"), adposition: Some(Word::new("en", "in")) });
        // A locative cell wins when the language has no adposition preference.
        assert_eq!(surface(&spec(&[("word_order", "svo")]), &c), "kira nami patan murura");
        // A prepositional language uses its adposition.
        assert_eq!(surface(&spec(&[("word_order", "svo"), ("adposition", "preposition")]), &c), "kira nami patan en muru");
        // No instrumental cell: the adposition, after the noun before a final verb.
        c.obliques[0].relation = "ins".into();
        assert_eq!(surface(&spec(&[("word_order", "sov")]), &c), "kira patan muru en nami");
        // Neither: the relation in the gloss only.
        c.obliques[0].adposition = None;
        let r = assemble_in(&phon(), &wide_morph(), &spec(&[("word_order", "svo")]), &c);
        assert_eq!(r.surface, "kira nami patan muru");
        assert!(r.words.iter().any(|(_, g)| g == "river.INS"), "{:?}", r.words);
        assert_eq!(r.literal, "bird see stone river.INS");
    }

    #[test]
    fn possessors_follow_the_possessive_strategy() {
        let mut c = clause();
        c.object = None;
        c.subject.as_mut().unwrap().possessor = Some(Box::new(NounPhrase::of(Word::new("tiku", "child"), "sg")));
        assert_eq!(surface(&spec(&[("word_order", "svo")]), &c), "tikusu kira nami");
        assert_eq!(surface(&spec(&[("word_order", "svo"), ("genitive_order", "possessed_first")]), &c), "kira tikusu nami");
        // A possessive affix marks the head; the possessor stays bare.
        let r = assemble_in(&phon(), &wide_morph(), &spec(&[("word_order", "svo"), ("possessive", "affix")]), &c);
        assert_eq!(r.surface, "tiku kira nami");
        assert!(r.words.iter().any(|(_, g)| g == "bird.POSS"), "{:?}", r.words);
        assert_eq!(r.literal, "child.GEN bird see");
    }

    #[test]
    fn noun_phrase_modifiers_follow_the_orders() {
        let mut c = clause();
        c.verb = None;
        c.object = None;
        let s = c.subject.as_mut().unwrap();
        s.adjectives = vec![Word::new("mira", "bright"), Word::new("dasu", "big")];
        s.numeral = Some(Word::new("tu", "two"));
        s.demonstrative = Some(Word::new("le", "this"));
        let m = Morphology::default();
        let r = assemble_in(&phon(), &m, &spec(&[]), &c);
        assert_eq!(r.surface, "le tu mira dasu kira");
        let r = assemble_in(&phon(), &m, &spec(&[("np_order", "noun adj num dem")]), &c);
        assert_eq!(r.surface, "kira mira dasu tu le");
        let r = assemble_in(&phon(), &m, &spec(&[("adjective_order", "postnominal")]), &c);
        assert_eq!(r.surface, "le tu kira mira dasu");
    }

    #[test]
    fn tripartite_active_stative_and_split_ergative_alignment() {
        let m = wide_morph();
        let mut intr = clause();
        intr.object = None;
        // Tripartite: A ergative, S nominative, P accusative.
        let tri = spec(&[("word_order", "svo"), ("alignment", "tripartite")]);
        assert_eq!(assemble_in(&phon(), &m, &tri, &clause()).surface, "kirak nami patan");
        assert_eq!(assemble_in(&phon(), &m, &tri, &intr).surface, "kira nami");
        // Active–stative: an agentive S is marked like A, a patientive one like P.
        let act = spec_hjson(
            r#"{ grammar: { word_order: "svo", alignment: "active_stative" },
                 verb_classes: [ { name: "fall", valence: "intransitive", subject: "patient", verbs: ["tasa"] } ] }"#,
        );
        assert_eq!(assemble_in(&phon(), &m, &act, &intr).surface, "kirak nami");
        intr.verb = Some(Word::new("tasa", "fall"));
        assert_eq!(assemble_in(&phon(), &m, &act, &intr).surface, "kira tasa");
        // Split ergativity by aspect: ergative in the perfective only.
        let split = spec_hjson(
            r#"{ grammar: { word_order: "svo", alignment: "ergative_absolutive" },
                 split_ergativity: { by: "aspect", ergative: ["pfv"] } }"#,
        );
        let mut c = clause();
        c.aspect = Some("pfv".into());
        assert_eq!(assemble_in(&phon(), &m, &split, &c).surface, "kirak nami pata");
        c.aspect = Some("ipfv".into());
        assert_eq!(assemble_in(&phon(), &m, &split, &c).surface, "kira nami patan");
    }

    #[test]
    fn declared_cases_are_the_whole_inventory() {
        let mut c = clause();
        c.indirect_object = Some(NounPhrase::of(Word::new("tiku", "child"), "sg"));
        let sp = spec_hjson(r#"{ grammar: { word_order: "svo" }, cases: [ "nom", { id: "obj", spellings: ["acc"] } ] }"#);
        // The object case is spelled `acc` in the cells; the language has no dative.
        assert_eq!(surface(&sp, &c), "kira nami tiku patan");
    }

    #[test]
    fn a_relative_clause_rides_inside_its_noun_phrase() {
        let mut c = clause();
        c.object = None;
        c.verb = Some(Word::new("susa", "sleep"));
        c.subject.as_mut().unwrap().relative = Some(Box::new(RelativeClause {
            head_is_subject: true,
            verb: Word::new("nami", "see"),
            other: Some(Word::new("pata", "stone")),
            relativizer: Some(Word::new("ya", "that")),
            noun_paradigm: "noun".into(),
            verb_paradigm: "verb".into(),
            ..Default::default()
        }));
        let r = assemble_in(&phon(), &wide_morph(), &spec(&[("word_order", "svo")]), &c);
        assert_eq!(r.surface, "kira ya nami patan susa");
        assert_eq!(r.literal, "bird REL see stone sleep");
        let r = assemble_in(&phon(), &wide_morph(), &spec(&[("word_order", "sov"), ("relative_clause", "prenominal")]), &c);
        assert_eq!(r.surface, "patan nami ya kira susa");
    }
}
