//! 3.26 LP-I — source-language analysers (D7).
//!
//! Translation used to read English only. Here English is one
//! [`SourceAnalyzer`] beside Russian, German, French and Spanish, all at the
//! same reach. Each analyser knows its language's function words (articles,
//! pronouns, negation, auxiliaries, adpositions, conjunctions, relativizers,
//! complementizers, demonstratives, numerals, evidential adverbs) and offers
//! lemma candidates for its inflected nouns, verbs and adjectives. One shared
//! structuring pass ([`analyze`]) then reads the sentence against the
//! lexicon, which decides which candidate is a word of the language. The pass
//! recovers the verb's tense, aspect, mood and evidential, the subject,
//! object, recipient and oblique phrases, possessors, any number of
//! adjectives with a numeral and a demonstrative, one relative clause, a
//! complement clause after a verb of speech or thought, and coordination with
//! *and* / *but*. Every analyser maps to the same [`SrcSentence`], so an
//! author translates from the language they write in.
//!
//! The reach is deliberately the RBMT's: positional subject–verb–object
//! roles (case endings and articles only break ties between two bare
//! objects), one level of embedding, and suffix-stripping lemmatisation
//! checked against the lexicon. Deeper nesting stays the neural tier's
//! question (LANG-3). Pure and deterministic.

use super::english;
use super::lexmap::{GlossIndex, PosHint};

/// A source language the translator reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceLang {
    En,
    Ru,
    De,
    Fr,
    Es,
}

impl SourceLang {
    /// From a code or a name, any case (`ru`, `russian`, `русский`).
    pub fn from_label(s: &str) -> Option<Self> {
        Some(match s.trim().to_lowercase().as_str() {
            "en" | "eng" | "english" => SourceLang::En,
            "ru" | "rus" | "russian" | "русский" => SourceLang::Ru,
            "de" | "deu" | "ger" | "german" | "deutsch" => SourceLang::De,
            "fr" | "fra" | "fre" | "french" | "français" | "francais" => SourceLang::Fr,
            "es" | "spa" | "spanish" | "español" | "espanol" => SourceLang::Es,
            _ => return None,
        })
    }

    pub fn code(self) -> &'static str {
        match self {
            SourceLang::En => "en",
            SourceLang::Ru => "ru",
            SourceLang::De => "de",
            SourceLang::Fr => "fr",
            SourceLang::Es => "es",
        }
    }

    /// The source language of `text` when none is given: Cyrillic is
    /// Russian; otherwise the project language when it is one of the five,
    /// else English.
    pub fn detect(text: &str, project_language: &str) -> Self {
        if text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)) {
            return SourceLang::Ru;
        }
        match SourceLang::from_label(project_language) {
            Some(SourceLang::Ru) | None => SourceLang::En,
            Some(l) => l,
        }
    }

    /// This language's analyser.
    pub fn analyzer(self) -> &'static dyn SourceAnalyzer {
        match self {
            SourceLang::En => &ENGLISH,
            SourceLang::Ru => &RUSSIAN,
            SourceLang::De => &GERMAN,
            SourceLang::Fr => &FRENCH,
            SourceLang::Es => &SPANISH,
        }
    }
}

/// What a function word does in the clause.
#[derive(Debug, Clone, PartialEq)]
pub enum Func {
    /// An article; some carry a case (`dem` → dative, `des` → genitive).
    Article(Option<&'static str>),
    /// A subject pronoun: person and plural.
    Pronoun(&'static str, bool),
    /// An object pronoun (not a headword; dropped).
    ObjPronoun,
    Neg,
    /// An auxiliary and the categories it sets; `swallow` is a word it
    /// takes after it (`va a` + infinitive).
    Aux(&'static [(&'static str, &'static str)], Option<&'static str>),
    /// English `do` / `does` / `did` (support, or a main verb).
    Do(Option<&'static str>),
    /// An adposition and its relation (`dat`, `loc`, `ins`, `all`, `abl`,
    /// `temp`, `gen`).
    Prep(&'static str),
    /// English possessive `'s`.
    Possessive,
    /// A conjunction: `and` or `but`.
    Conj(&'static str),
    Rel,
    Comp,
    /// A relativizer, complementizer or demonstrative, by context
    /// (`that`, `que`, `что`).
    That,
    QParticle,
    Dem,
    /// A numeral and its value.
    Num(u32),
    /// An evidential adverb and its value (`rep`, `infr`).
    Evidential(&'static str),
}

/// One verb reading of a token.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VerbForm {
    pub lemma: String,
    pub tense: Option<&'static str>,
    pub aspect: Option<&'static str>,
    pub person: Option<&'static str>,
    pub plural: Option<bool>,
    /// A participle or infinitive: the categories come from the auxiliary.
    pub nonfinite: bool,
}

/// One noun reading of a token.
#[derive(Debug, Clone, PartialEq)]
pub struct NounForm {
    pub lemma: String,
    pub plural: bool,
    pub case: Option<&'static str>,
}

/// The tables an analyser is built from.
pub struct Tables {
    pub lang: SourceLang,
    pub functions: &'static [(&'static str, FuncSpec)],
    /// `(suffix, replacement, plural, case)`, longest suffix first.
    pub noun_rules: &'static [(&'static str, &'static str, bool, Option<&'static str>)],
    /// `(suffix, replacements, tense, person, plural, nonfinite)`.
    pub verb_rules: &'static [VerbRule],
    /// `(form, lemma, tense, nonfinite)`.
    pub irregular: &'static [(&'static str, &'static str, Option<&'static str>, bool)],
    /// `(suffix, replacements)`.
    pub adj_rules: &'static [(&'static str, &'static [&'static str])],
    /// Split elided articles and pronouns (`l'oiseau` → `l'`, `oiseau`).
    pub elision: bool,
    /// Umlaut-folded candidates (`Vögel` → `vogel`).
    pub umlaut: bool,
}

/// A function word's role, as written in the tables.
#[derive(Clone, Copy)]
pub enum FuncSpec {
    Article(Option<&'static str>),
    Pronoun(&'static str, bool),
    ObjPronoun,
    Neg,
    Aux(&'static [(&'static str, &'static str)], Option<&'static str>),
    Do(Option<&'static str>),
    Prep(&'static str),
    Conj(&'static str),
    Rel,
    Comp,
    That,
    QParticle,
    Dem,
    Num(u32),
    Evidential(&'static str),
}

/// One verb ending rule.
pub struct VerbRule {
    pub suffix: &'static str,
    pub replacements: &'static [&'static str],
    pub tense: Option<&'static str>,
    pub aspect: Option<&'static str>,
    pub person: Option<&'static str>,
    pub plural: Option<bool>,
    pub nonfinite: bool,
}

const fn vr(
    suffix: &'static str,
    replacements: &'static [&'static str],
    tense: Option<&'static str>,
    person: Option<&'static str>,
    plural: Option<bool>,
) -> VerbRule {
    VerbRule { suffix, replacements, tense, aspect: None, person, plural, nonfinite: false }
}

const fn vp(suffix: &'static str, replacements: &'static [&'static str]) -> VerbRule {
    VerbRule { suffix, replacements, tense: None, aspect: None, person: None, plural: None, nonfinite: true }
}

const fn vi(suffix: &'static str, replacements: &'static [&'static str]) -> VerbRule {
    VerbRule { suffix, replacements, tense: Some("pst"), aspect: Some("ipfv"), person: None, plural: None, nonfinite: false }
}

/// A source-language analyser. The tables drive the default methods;
/// English overrides the lemma candidates with its own rules.
pub trait SourceAnalyzer: Sync {
    fn tables(&self) -> &Tables;

    fn lang(&self) -> SourceLang {
        self.tables().lang
    }

    /// Lowercased word tokens (elisions split where the language has them).
    fn tokens(&self, text: &str) -> Vec<String> {
        let t = self.tables();
        let folded = text.replace('\u{2019}', "'");
        let mut out = Vec::new();
        for raw in folded.split(|c: char| !c.is_alphanumeric() && c != '\'') {
            let raw = raw.trim_matches('\'');
            if raw.is_empty() {
                continue;
            }
            let lower = raw.to_lowercase();
            if t.elision
                && let Some(i) = lower.find('\'')
                && i + 1 < lower.len()
            {
                out.push(lower[..=i].to_string());
                out.push(lower[i + 1..].to_string());
                continue;
            }
            if t.lang == SourceLang::En
                && let Some(stem) = lower.strip_suffix("'s")
                && !stem.is_empty()
                && stem != "it" && stem != "he" && stem != "she" && stem != "that" && stem != "what"
            {
                out.push(stem.to_string());
                out.push("'s".to_string());
                continue;
            }
            out.push(lower);
        }
        out
    }

    /// The function a token plays, if it is a function word.
    fn function(&self, tok: &str) -> Option<Func> {
        if self.lang() == SourceLang::En && tok == "'s" {
            return Some(Func::Possessive);
        }
        if self.lang() == SourceLang::En && (tok.ends_with("n't") || tok == "cannot") {
            // A negative contraction; `didn't` also sets the past.
            return Some(Func::Neg);
        }
        let spec = self.tables().functions.iter().find(|(w, _)| *w == tok).map(|(_, s)| *s)?;
        Some(match spec {
            FuncSpec::Article(c) => Func::Article(c),
            FuncSpec::Pronoun(p, pl) => Func::Pronoun(p, pl),
            FuncSpec::ObjPronoun => Func::ObjPronoun,
            FuncSpec::Neg => Func::Neg,
            FuncSpec::Aux(cats, sw) => Func::Aux(cats, sw),
            FuncSpec::Do(t) => Func::Do(t),
            FuncSpec::Prep(r) => Func::Prep(r),
            FuncSpec::Conj(c) => Func::Conj(c),
            FuncSpec::Rel => Func::Rel,
            FuncSpec::Comp => Func::Comp,
            FuncSpec::That => Func::That,
            FuncSpec::QParticle => Func::QParticle,
            FuncSpec::Dem => Func::Dem,
            FuncSpec::Num(n) => Func::Num(n),
            FuncSpec::Evidential(e) => Func::Evidential(e),
        })
    }

    /// Noun readings, the token itself (singular) included.
    fn nouns(&self, tok: &str) -> Vec<NounForm> {
        let t = self.tables();
        let mut out = vec![NounForm { lemma: tok.to_string(), plural: false, case: None }];
        let push = |lemma: String, plural: bool, case: Option<&'static str>, out: &mut Vec<NounForm>| {
            if !lemma.is_empty() && !out.iter().any(|n| n.lemma == lemma) {
                out.push(NounForm { lemma, plural, case });
            }
        };
        for (suf, rep, plural, case) in t.noun_rules {
            if let Some(stem) = tok.strip_suffix(suf)
                && stem.chars().count() >= 2
            {
                push(format!("{stem}{rep}"), *plural, *case, &mut out);
            }
        }
        if t.umlaut {
            for n in out.clone() {
                let folded = fold_umlaut(&n.lemma);
                if folded != n.lemma {
                    push(folded, true, n.case, &mut out);
                }
            }
            // German dative plural `-n` over a plural ending (`Kindern`).
            if let Some(stem) = tok.strip_suffix('n') {
                for (suf, rep, _, _) in t.noun_rules {
                    if let Some(s2) = stem.strip_suffix(suf)
                        && s2.chars().count() >= 2
                    {
                        push(fold_umlaut(&format!("{s2}{rep}")), true, Some("dat"), &mut out);
                        push(format!("{s2}{rep}"), true, Some("dat"), &mut out);
                    }
                }
            }
        }
        out
    }

    /// Verb readings: irregular forms, then the ending rules.
    fn verbs(&self, tok: &str) -> Vec<VerbForm> {
        let t = self.tables();
        let mut out: Vec<VerbForm> = Vec::new();
        for (form, lemma, tense, nonfinite) in t.irregular {
            if *form == tok {
                out.push(VerbForm { lemma: lemma.to_string(), tense: *tense, nonfinite: *nonfinite, ..Default::default() });
            }
        }
        let mut stems: Vec<(String, &VerbRule)> = Vec::new();
        for r in t.verb_rules {
            if let Some(stem) = tok.strip_suffix(r.suffix)
                && stem.chars().count() >= 2
            {
                stems.push((stem.to_string(), r));
            }
        }
        // German participles: ge-…-t / ge-…-en.
        if t.lang == SourceLang::De
            && let Some(inner) = tok.strip_prefix("ge")
        {
            for (suf, rep) in [("t", "en"), ("en", "en")] {
                if let Some(stem) = inner.strip_suffix(suf)
                    && stem.chars().count() >= 2
                {
                    out.push(VerbForm { lemma: format!("{stem}{rep}"), nonfinite: true, ..Default::default() });
                }
            }
        }
        for (stem, r) in stems {
            for rep in r.replacements {
                let lemma = format!("{stem}{rep}");
                if out.iter().any(|v| v.lemma == lemma && v.tense == r.tense) {
                    continue;
                }
                out.push(VerbForm {
                    lemma: lemma.clone(),
                    tense: r.tense,
                    aspect: r.aspect,
                    person: r.person,
                    plural: r.plural,
                    nonfinite: r.nonfinite,
                });
                if t.umlaut {
                    let f = fold_umlaut(&lemma);
                    if f != lemma {
                        out.push(VerbForm { lemma: f, tense: r.tense, aspect: r.aspect, person: r.person, plural: r.plural, nonfinite: r.nonfinite });
                    }
                }
            }
        }
        if !out.iter().any(|v| v.lemma == tok) {
            out.push(VerbForm { lemma: tok.to_string(), ..Default::default() });
        }
        out
    }

    /// Adjective readings, the token itself first.
    fn adjectives(&self, tok: &str) -> Vec<String> {
        let mut out = vec![tok.to_string()];
        for (suf, reps) in self.tables().adj_rules {
            if let Some(stem) = tok.strip_suffix(suf)
                && stem.chars().count() >= 2
            {
                for r in *reps {
                    let l = format!("{stem}{r}");
                    if !out.contains(&l) {
                        out.push(l);
                    }
                }
            }
        }
        out
    }

    /// Peel a sentence-initial question form (`do`-support, `est-ce que`),
    /// returning whether one was there.
    fn lead_question(&self, tokens: &mut Vec<String>) -> bool {
        match self.lang() {
            SourceLang::Fr => {
                if tokens.len() >= 3 && tokens[0] == "est" && tokens[1] == "ce" && (tokens[2] == "que" || tokens[2] == "qu'") {
                    tokens.drain(..3);
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

fn fold_umlaut(s: &str) -> String {
    s.replace('ä', "a").replace('ö', "o").replace('ü', "u").replace('ß', "ss")
}

// ── English ────────────────────────────────────────────────────────────────

struct English;

const PST: Option<&str> = Some("pst");

impl SourceAnalyzer for English {
    fn tables(&self) -> &Tables {
        &EN_TABLES
    }

    fn nouns(&self, tok: &str) -> Vec<NounForm> {
        let (lemma, plural) = english::depluralize(tok);
        let mut out = vec![NounForm { lemma: lemma.clone(), plural, case: None }];
        // 3.26 (audit C12) — `-ses` / `-zes` is also `-se` / `-ze` + `s`:
        // `houses` → `house` (not only `hous`), `sizes` → `size`.
        if let Some(stem) = tok.strip_suffix('s').filter(|st| st.ends_with('e') && *st != lemma && st.chars().count() >= 3) {
            out.push(NounForm { lemma: stem.to_string(), plural: true, case: None });
        }
        if lemma != tok {
            out.push(NounForm { lemma: tok.to_string(), plural: false, case: None });
        }
        out
    }

    fn verbs(&self, tok: &str) -> Vec<VerbForm> {
        let mut out: Vec<VerbForm> = Vec::new();
        for (form, lemma, tense, nonfinite) in EN_TABLES.irregular {
            if *form == tok {
                out.push(VerbForm { lemma: lemma.to_string(), tense: *tense, nonfinite: *nonfinite, ..Default::default() });
            }
        }
        let add = |lemma: String, tense: Option<&'static str>, person: Option<&'static str>, nonfinite: bool, out: &mut Vec<VerbForm>| {
            if lemma.chars().count() >= 2 && !out.iter().any(|v| v.lemma == lemma && v.tense == tense && v.nonfinite == nonfinite) {
                out.push(VerbForm { lemma, tense, person, nonfinite, plural: person.map(|_| false), ..Default::default() });
            }
        };
        let undouble = |s: &str| -> Option<String> {
            let c: Vec<char> = s.chars().collect();
            (c.len() >= 3 && c[c.len() - 1] == c[c.len() - 2]).then(|| c[..c.len() - 1].iter().collect())
        };
        if let Some(stem) = tok.strip_suffix("ied") {
            add(format!("{stem}y"), PST, None, false, &mut out);
        }
        if let Some(stem) = tok.strip_suffix("ed") {
            add(stem.to_string(), PST, None, false, &mut out);
            add(format!("{stem}e"), PST, None, false, &mut out);
            if let Some(u) = undouble(stem) {
                add(u, PST, None, false, &mut out);
            }
        }
        if let Some(stem) = tok.strip_suffix("ing") {
            add(stem.to_string(), None, None, true, &mut out);
            add(format!("{stem}e"), None, None, true, &mut out);
            if let Some(u) = undouble(stem) {
                add(u, None, None, true, &mut out);
            }
        }
        let lemma = english::delemmatize_verb(tok);
        if lemma != tok {
            add(lemma, Some("prs"), Some("3"), false, &mut out);
        }
        // 3.26 (audit C12) — `rises` / `uses` are `rise` / `use` + `s`.
        if let Some(stem) = tok.strip_suffix("es") {
            add(format!("{stem}e"), Some("prs"), Some("3"), false, &mut out);
        }
        add(tok.to_string(), Some("prs"), None, false, &mut out);
        out
    }
}

static ENGLISH: English = English;

static EN_TABLES: Tables = Tables {
    lang: SourceLang::En,
    functions: &[
        ("the", FuncSpec::Article(None)),
        ("a", FuncSpec::Article(None)),
        ("an", FuncSpec::Article(None)),
        ("i", FuncSpec::Pronoun("1", false)),
        ("we", FuncSpec::Pronoun("1", true)),
        ("you", FuncSpec::Pronoun("2", false)),
        ("he", FuncSpec::Pronoun("3", false)),
        ("she", FuncSpec::Pronoun("3", false)),
        ("it", FuncSpec::Pronoun("3", false)),
        ("they", FuncSpec::Pronoun("3", true)),
        ("me", FuncSpec::ObjPronoun),
        ("us", FuncSpec::ObjPronoun),
        ("him", FuncSpec::ObjPronoun),
        ("her", FuncSpec::ObjPronoun),
        ("them", FuncSpec::ObjPronoun),
        ("not", FuncSpec::Neg),
        ("never", FuncSpec::Neg),
        ("will", FuncSpec::Aux(&[("tense", "fut")], None)),
        ("shall", FuncSpec::Aux(&[("tense", "fut")], None)),
        ("would", FuncSpec::Aux(&[("mood", "cond")], None)),
        ("has", FuncSpec::Aux(&[("tense", "prs"), ("aspect", "prf")], None)),
        ("have", FuncSpec::Aux(&[("tense", "prs"), ("aspect", "prf")], None)),
        ("had", FuncSpec::Aux(&[("tense", "pst"), ("aspect", "prf")], None)),
        ("is", FuncSpec::Aux(&[("tense", "prs"), ("aspect", "prog")], None)),
        ("are", FuncSpec::Aux(&[("tense", "prs"), ("aspect", "prog")], None)),
        ("am", FuncSpec::Aux(&[("tense", "prs"), ("aspect", "prog")], None)),
        ("was", FuncSpec::Aux(&[("tense", "pst"), ("aspect", "prog")], None)),
        ("were", FuncSpec::Aux(&[("tense", "pst"), ("aspect", "prog")], None)),
        ("do", FuncSpec::Do(None)),
        ("does", FuncSpec::Do(None)),
        ("did", FuncSpec::Do(Some("pst"))),
        ("to", FuncSpec::Prep("dat")),
        ("in", FuncSpec::Prep("loc")),
        ("at", FuncSpec::Prep("loc")),
        ("on", FuncSpec::Prep("loc")),
        ("inside", FuncSpec::Prep("loc")),
        ("under", FuncSpec::Prep("loc")),
        ("with", FuncSpec::Prep("ins")),
        ("by", FuncSpec::Prep("ins")),
        ("from", FuncSpec::Prep("abl")),
        ("into", FuncSpec::Prep("all")),
        ("towards", FuncSpec::Prep("all")),
        ("toward", FuncSpec::Prep("all")),
        ("during", FuncSpec::Prep("temp")),
        ("before", FuncSpec::Prep("temp")),
        ("after", FuncSpec::Prep("temp")),
        ("until", FuncSpec::Prep("temp")),
        ("since", FuncSpec::Prep("temp")),
        ("of", FuncSpec::Prep("gen")),
        ("and", FuncSpec::Conj("and")),
        ("but", FuncSpec::Conj("but")),
        ("who", FuncSpec::Rel),
        ("whom", FuncSpec::Rel),
        ("which", FuncSpec::Rel),
        ("that", FuncSpec::That),
        ("this", FuncSpec::Dem),
        ("these", FuncSpec::Dem),
        ("those", FuncSpec::Dem),
        ("one", FuncSpec::Num(1)),
        ("two", FuncSpec::Num(2)),
        ("three", FuncSpec::Num(3)),
        ("four", FuncSpec::Num(4)),
        ("five", FuncSpec::Num(5)),
        ("six", FuncSpec::Num(6)),
        ("seven", FuncSpec::Num(7)),
        ("eight", FuncSpec::Num(8)),
        ("nine", FuncSpec::Num(9)),
        ("ten", FuncSpec::Num(10)),
        ("reportedly", FuncSpec::Evidential("rep")),
        ("allegedly", FuncSpec::Evidential("rep")),
        ("apparently", FuncSpec::Evidential("infr")),
        ("evidently", FuncSpec::Evidential("infr")),
        ("seemingly", FuncSpec::Evidential("infr")),
    ],
    noun_rules: &[],
    verb_rules: &[],
    irregular: &[
        ("saw", "see", PST, false), ("seen", "see", None, true),
        ("gave", "give", PST, false), ("given", "give", None, true),
        ("went", "go", PST, false), ("gone", "go", None, true),
        ("ate", "eat", PST, false), ("eaten", "eat", None, true),
        ("came", "come", PST, false), ("took", "take", PST, false), ("taken", "take", None, true),
        ("made", "make", PST, false), ("knew", "know", PST, false), ("known", "know", None, true),
        ("said", "say", PST, false), ("found", "find", PST, false), ("ran", "run", PST, false),
        ("slept", "sleep", PST, false), ("held", "hold", PST, false), ("fell", "fall", PST, false),
        ("fallen", "fall", None, true), ("spoke", "speak", PST, false), ("spoken", "speak", None, true),
        ("wrote", "write", PST, false), ("written", "write", None, true), ("told", "tell", PST, false),
        ("thought", "think", PST, false), ("brought", "bring", PST, false), ("flew", "fly", PST, false),
        ("flown", "fly", None, true), ("drank", "drink", PST, false), ("drunk", "drink", None, true),
        ("sang", "sing", PST, false), ("sat", "sit", PST, false), ("stood", "stand", PST, false),
        ("heard", "hear", PST, false), ("left", "leave", PST, false), ("felt", "feel", PST, false),
        ("kept", "keep", PST, false), ("met", "meet", PST, false), ("lost", "lose", PST, false),
        ("built", "build", PST, false), ("sent", "send", PST, false), ("sold", "sell", PST, false),
        ("got", "get", PST, false), ("became", "become", PST, false), ("began", "begin", PST, false),
        ("begun", "begin", None, true), ("broke", "break", PST, false), ("broken", "break", None, true),
        ("chose", "choose", PST, false), ("drove", "drive", PST, false), ("rode", "ride", PST, false),
        ("threw", "throw", PST, false), ("thrown", "throw", None, true), ("wore", "wear", PST, false),
        ("won", "win", PST, false), ("fought", "fight", PST, false), ("caught", "catch", PST, false),
        ("taught", "teach", PST, false), ("bought", "buy", PST, false), ("led", "lead", PST, false),
        ("fed", "feed", PST, false), ("hid", "hide", PST, false), ("hidden", "hide", None, true),
        ("swam", "swim", PST, false), ("grew", "grow", PST, false), ("grown", "grow", None, true),
        ("done", "do", None, true), ("had", "have", PST, false),
    ],
    adj_rules: &[],
    elision: false,
    umlaut: false,
};

// ── Russian ────────────────────────────────────────────────────────────────

struct Tabled(&'static Tables);

impl SourceAnalyzer for Tabled {
    fn tables(&self) -> &Tables {
        self.0
    }
}

static RUSSIAN: Tabled = Tabled(&RU_TABLES);
static GERMAN: Tabled = Tabled(&DE_TABLES);
static FRENCH: Tabled = Tabled(&FR_TABLES);
static SPANISH: Tabled = Tabled(&ES_TABLES);

const RU_INF: &[&str] = &["ть", "ать", "ять", "еть", "ить", "вать"];
const FUT: &[(&str, &str)] = &[("tense", "fut")];

static RU_TABLES: Tables = Tables {
    lang: SourceLang::Ru,
    functions: &[
        ("я", FuncSpec::Pronoun("1", false)),
        ("ты", FuncSpec::Pronoun("2", false)),
        ("он", FuncSpec::Pronoun("3", false)),
        ("она", FuncSpec::Pronoun("3", false)),
        ("оно", FuncSpec::Pronoun("3", false)),
        ("мы", FuncSpec::Pronoun("1", true)),
        ("вы", FuncSpec::Pronoun("2", true)),
        ("они", FuncSpec::Pronoun("3", true)),
        ("меня", FuncSpec::ObjPronoun), ("тебя", FuncSpec::ObjPronoun), ("его", FuncSpec::ObjPronoun),
        ("её", FuncSpec::ObjPronoun), ("ее", FuncSpec::ObjPronoun), ("ему", FuncSpec::ObjPronoun),
        ("ей", FuncSpec::ObjPronoun), ("нас", FuncSpec::ObjPronoun), ("вас", FuncSpec::ObjPronoun),
        ("их", FuncSpec::ObjPronoun), ("им", FuncSpec::ObjPronoun),
        ("не", FuncSpec::Neg),
        ("никогда", FuncSpec::Neg),
        ("буду", FuncSpec::Aux(FUT, None)), ("будешь", FuncSpec::Aux(FUT, None)), ("будет", FuncSpec::Aux(FUT, None)),
        ("будем", FuncSpec::Aux(FUT, None)), ("будете", FuncSpec::Aux(FUT, None)), ("будут", FuncSpec::Aux(FUT, None)),
        ("ли", FuncSpec::QParticle),
        ("к", FuncSpec::Prep("dat")), ("ко", FuncSpec::Prep("dat")),
        ("в", FuncSpec::Prep("loc")), ("во", FuncSpec::Prep("loc")), ("на", FuncSpec::Prep("loc")), ("у", FuncSpec::Prep("loc")),
        ("под", FuncSpec::Prep("loc")),
        ("с", FuncSpec::Prep("ins")), ("со", FuncSpec::Prep("ins")),
        ("из", FuncSpec::Prep("abl")), ("от", FuncSpec::Prep("abl")),
        ("до", FuncSpec::Prep("temp")), ("после", FuncSpec::Prep("temp")),
        ("и", FuncSpec::Conj("and")),
        ("но", FuncSpec::Conj("but")), ("а", FuncSpec::Conj("but")),
        ("который", FuncSpec::Rel), ("которая", FuncSpec::Rel), ("которое", FuncSpec::Rel), ("которые", FuncSpec::Rel),
        ("которого", FuncSpec::Rel), ("которую", FuncSpec::Rel), ("которой", FuncSpec::Rel), ("которых", FuncSpec::Rel),
        ("кто", FuncSpec::Rel),
        ("что", FuncSpec::That), ("чтобы", FuncSpec::Comp),
        ("этот", FuncSpec::Dem), ("эта", FuncSpec::Dem), ("это", FuncSpec::Dem), ("эти", FuncSpec::Dem),
        ("этого", FuncSpec::Dem), ("этому", FuncSpec::Dem), ("эту", FuncSpec::Dem), ("этой", FuncSpec::Dem),
        ("тот", FuncSpec::Dem), ("та", FuncSpec::Dem), ("то", FuncSpec::Dem), ("те", FuncSpec::Dem),
        ("один", FuncSpec::Num(1)), ("одна", FuncSpec::Num(1)), ("одно", FuncSpec::Num(1)),
        ("два", FuncSpec::Num(2)), ("две", FuncSpec::Num(2)), ("три", FuncSpec::Num(3)), ("четыре", FuncSpec::Num(4)),
        ("пять", FuncSpec::Num(5)), ("шесть", FuncSpec::Num(6)), ("семь", FuncSpec::Num(7)), ("восемь", FuncSpec::Num(8)),
        ("девять", FuncSpec::Num(9)), ("десять", FuncSpec::Num(10)),
        ("якобы", FuncSpec::Evidential("rep")),
        ("видимо", FuncSpec::Evidential("infr")), ("кажется", FuncSpec::Evidential("infr")),
    ],
    noun_rules: &[
        ("ами", "а", true, Some("ins")), ("ами", "", true, Some("ins")), ("ами", "о", true, Some("ins")),
        ("ями", "я", true, Some("ins")), ("ями", "ь", true, Some("ins")),
        ("ах", "а", true, Some("loc")), ("ах", "", true, Some("loc")), ("ях", "я", true, Some("loc")),
        ("ам", "а", true, Some("dat")), ("ам", "", true, Some("dat")), ("ям", "я", true, Some("dat")),
        ("ов", "", true, Some("gen")), ("ев", "й", true, Some("gen")),
        ("ой", "а", false, Some("ins")), ("ей", "я", false, Some("ins")), ("ей", "ь", true, Some("gen")),
        ("ом", "", false, Some("ins")), ("ом", "о", false, Some("ins")), ("ем", "е", false, Some("ins")),
        ("у", "а", false, Some("acc")), ("ю", "я", false, Some("acc")),
        ("у", "", false, Some("dat")), ("у", "о", false, Some("dat")), ("ю", "ь", false, Some("dat")),
        ("е", "а", false, Some("dat")), ("е", "", false, Some("loc")), ("е", "о", false, Some("loc")),
        ("ы", "а", true, None), ("и", "а", true, None), ("и", "я", true, None), ("и", "ь", true, None),
        ("ы", "", true, None), ("и", "", true, None),
        ("а", "", false, Some("gen")), ("а", "о", true, None), ("я", "ь", false, Some("gen")), ("я", "е", true, None),
    ],
    verb_rules: &[
        vr("ешь", RU_INF, Some("prs"), Some("2"), Some(false)), vr("ёшь", RU_INF, Some("prs"), Some("2"), Some(false)),
        vr("ишь", RU_INF, Some("prs"), Some("2"), Some(false)),
        vr("ете", RU_INF, Some("prs"), Some("2"), Some(true)), vr("ёте", RU_INF, Some("prs"), Some("2"), Some(true)),
        vr("ите", RU_INF, Some("prs"), Some("2"), Some(true)),
        vr("ет", RU_INF, Some("prs"), Some("3"), Some(false)), vr("ёт", RU_INF, Some("prs"), Some("3"), Some(false)),
        vr("ит", RU_INF, Some("prs"), Some("3"), Some(false)),
        vr("ем", RU_INF, Some("prs"), Some("1"), Some(true)), vr("ём", RU_INF, Some("prs"), Some("1"), Some(true)),
        vr("им", RU_INF, Some("prs"), Some("1"), Some(true)),
        vr("ют", RU_INF, Some("prs"), Some("3"), Some(true)), vr("ут", RU_INF, Some("prs"), Some("3"), Some(true)),
        vr("ят", RU_INF, Some("prs"), Some("3"), Some(true)), vr("ат", RU_INF, Some("prs"), Some("3"), Some(true)),
        vr("ю", RU_INF, Some("prs"), Some("1"), Some(false)), vr("у", RU_INF, Some("prs"), Some("1"), Some(false)),
        vr("ла", &["ть"], Some("pst"), None, Some(false)), vr("ло", &["ть"], Some("pst"), None, Some(false)),
        vr("ли", &["ть"], Some("pst"), None, Some(true)), vr("л", &["ть"], Some("pst"), None, Some(false)),
        vp("ть", &["ть"]), vp("ти", &["ти"]),
    ],
    irregular: &[
        ("ест", "есть", Some("prs"), false), ("ел", "есть", PST, false), ("ела", "есть", PST, false),
        ("идёт", "идти", Some("prs"), false), ("идет", "идти", Some("prs"), false), ("шёл", "идти", PST, false),
        ("шел", "идти", PST, false), ("шла", "идти", PST, false), ("шли", "идти", PST, false),
        ("даёт", "давать", Some("prs"), false), ("дает", "давать", Some("prs"), false),
        ("дал", "дать", PST, false), ("дала", "дать", PST, false), ("даст", "дать", Some("fut"), false),
        ("хочет", "хотеть", Some("prs"), false), ("спит", "спать", Some("prs"), false),
    ],
    adj_rules: &[
        ("ого", &["ый", "ий", "ой"]), ("его", &["ий"]), ("ому", &["ый", "ой"]), ("ему", &["ий"]),
        ("ый", &["ый"]), ("ий", &["ий"]), ("ой", &["ый", "ой"]), ("ая", &["ый", "ой", "ий"]), ("яя", &["ий"]),
        ("ое", &["ый", "ой"]), ("ее", &["ий"]), ("ые", &["ый", "ой"]), ("ие", &["ий"]), ("ую", &["ый", "ой"]),
        ("юю", &["ий"]), ("ей", &["ий"]), ("ым", &["ый", "ой"]), ("им", &["ий"]), ("ых", &["ый", "ой"]), ("их", &["ий"]),
    ],
    elision: false,
    umlaut: false,
};

// ── German ─────────────────────────────────────────────────────────────────

const DE_INF: &[&str] = &["en", "n"];
const PRF_PRS: &[(&str, &str)] = &[("tense", "prs"), ("aspect", "prf")];
const PRF_PST: &[(&str, &str)] = &[("tense", "pst"), ("aspect", "prf")];
const COND: &[(&str, &str)] = &[("mood", "cond")];
const PAST: &[(&str, &str)] = &[("tense", "pst")];

static DE_TABLES: Tables = Tables {
    lang: SourceLang::De,
    functions: &[
        ("der", FuncSpec::Article(None)), ("die", FuncSpec::Article(None)), ("das", FuncSpec::Article(None)),
        ("den", FuncSpec::Article(Some("acc"))), ("dem", FuncSpec::Article(Some("dat"))), ("des", FuncSpec::Article(Some("gen"))),
        ("ein", FuncSpec::Article(None)), ("eine", FuncSpec::Article(None)), ("einen", FuncSpec::Article(Some("acc"))),
        ("einem", FuncSpec::Article(Some("dat"))), ("einer", FuncSpec::Article(Some("dat"))), ("eines", FuncSpec::Article(Some("gen"))),
        ("ich", FuncSpec::Pronoun("1", false)), ("du", FuncSpec::Pronoun("2", false)), ("er", FuncSpec::Pronoun("3", false)),
        ("sie", FuncSpec::Pronoun("3", false)), ("es", FuncSpec::Pronoun("3", false)), ("wir", FuncSpec::Pronoun("1", true)),
        ("ihr", FuncSpec::Pronoun("2", true)),
        ("mich", FuncSpec::ObjPronoun), ("dich", FuncSpec::ObjPronoun), ("ihn", FuncSpec::ObjPronoun),
        ("ihm", FuncSpec::ObjPronoun), ("ihnen", FuncSpec::ObjPronoun), ("uns", FuncSpec::ObjPronoun), ("euch", FuncSpec::ObjPronoun),
        ("nicht", FuncSpec::Neg), ("nie", FuncSpec::Neg), ("niemals", FuncSpec::Neg),
        ("kein", FuncSpec::Neg), ("keine", FuncSpec::Neg), ("keinen", FuncSpec::Neg), ("keinem", FuncSpec::Neg),
        ("wird", FuncSpec::Aux(FUT, None)), ("werde", FuncSpec::Aux(FUT, None)), ("wirst", FuncSpec::Aux(FUT, None)),
        ("werden", FuncSpec::Aux(FUT, None)), ("werdet", FuncSpec::Aux(FUT, None)),
        ("hat", FuncSpec::Aux(PRF_PRS, None)), ("habe", FuncSpec::Aux(PRF_PRS, None)), ("hast", FuncSpec::Aux(PRF_PRS, None)),
        ("haben", FuncSpec::Aux(PRF_PRS, None)), ("habt", FuncSpec::Aux(PRF_PRS, None)),
        ("hatte", FuncSpec::Aux(PRF_PST, None)), ("hatten", FuncSpec::Aux(PRF_PST, None)),
        ("ist", FuncSpec::Aux(PRF_PRS, None)), ("sind", FuncSpec::Aux(PRF_PRS, None)), ("bin", FuncSpec::Aux(PRF_PRS, None)),
        ("war", FuncSpec::Aux(PAST, None)), ("waren", FuncSpec::Aux(PAST, None)),
        ("würde", FuncSpec::Aux(COND, None)), ("würden", FuncSpec::Aux(COND, None)),
        ("zu", FuncSpec::Prep("dat")), ("zum", FuncSpec::Prep("dat")), ("zur", FuncSpec::Prep("dat")),
        ("in", FuncSpec::Prep("loc")), ("im", FuncSpec::Prep("loc")), ("an", FuncSpec::Prep("loc")), ("am", FuncSpec::Prep("loc")),
        ("auf", FuncSpec::Prep("loc")), ("bei", FuncSpec::Prep("loc")), ("beim", FuncSpec::Prep("loc")), ("unter", FuncSpec::Prep("loc")),
        ("mit", FuncSpec::Prep("ins")), ("aus", FuncSpec::Prep("abl")),
        ("von", FuncSpec::Prep("gen")), ("vom", FuncSpec::Prep("gen")),
        ("während", FuncSpec::Prep("temp")), ("vor", FuncSpec::Prep("temp")), ("nach", FuncSpec::Prep("temp")),
        ("seit", FuncSpec::Prep("temp")), ("bis", FuncSpec::Prep("temp")),
        ("und", FuncSpec::Conj("and")), ("aber", FuncSpec::Conj("but")),
        ("welcher", FuncSpec::Rel), ("welche", FuncSpec::Rel), ("welches", FuncSpec::Rel), ("welchen", FuncSpec::Rel),
        ("dass", FuncSpec::Comp),
        ("dieser", FuncSpec::Dem), ("diese", FuncSpec::Dem), ("dieses", FuncSpec::Dem), ("diesen", FuncSpec::Dem),
        ("diesem", FuncSpec::Dem), ("jener", FuncSpec::Dem), ("jene", FuncSpec::Dem), ("jenes", FuncSpec::Dem),
        ("eins", FuncSpec::Num(1)), ("zwei", FuncSpec::Num(2)), ("drei", FuncSpec::Num(3)), ("vier", FuncSpec::Num(4)),
        ("fünf", FuncSpec::Num(5)), ("sechs", FuncSpec::Num(6)), ("sieben", FuncSpec::Num(7)), ("acht", FuncSpec::Num(8)),
        ("neun", FuncSpec::Num(9)), ("zehn", FuncSpec::Num(10)),
        ("angeblich", FuncSpec::Evidential("rep")),
        ("anscheinend", FuncSpec::Evidential("infr")), ("offenbar", FuncSpec::Evidential("infr")),
    ],
    noun_rules: &[
        ("en", "", true, None), ("en", "e", true, None), ("er", "", true, None), ("es", "", false, Some("gen")),
        ("e", "", true, None), ("n", "", true, None), ("s", "", true, None),
    ],
    verb_rules: &[
        vr("test", DE_INF, Some("pst"), Some("2"), Some(false)), vr("ten", DE_INF, Some("pst"), Some("3"), Some(true)),
        vr("te", DE_INF, Some("pst"), Some("3"), Some(false)),
        vr("st", DE_INF, Some("prs"), Some("2"), Some(false)), vr("et", DE_INF, Some("prs"), Some("3"), Some(false)),
        vr("t", DE_INF, Some("prs"), Some("3"), Some(false)), vr("e", DE_INF, Some("prs"), Some("1"), Some(false)),
        vr("en", DE_INF, Some("prs"), Some("3"), Some(true)), vr("n", &["n"], Some("prs"), Some("3"), Some(true)),
    ],
    irregular: &[
        ("sieht", "sehen", Some("prs"), false), ("siehst", "sehen", Some("prs"), false), ("sah", "sehen", PST, false),
        ("sahen", "sehen", PST, false), ("gesehen", "sehen", None, true),
        ("gibt", "geben", Some("prs"), false), ("gab", "geben", PST, false), ("gaben", "geben", PST, false),
        ("gegeben", "geben", None, true),
        ("ging", "gehen", PST, false), ("gegangen", "gehen", None, true),
        ("isst", "essen", Some("prs"), false), ("aß", "essen", PST, false), ("gegessen", "essen", None, true),
        ("kam", "kommen", PST, false), ("gekommen", "kommen", None, true),
        ("nimmt", "nehmen", Some("prs"), false), ("nahm", "nehmen", PST, false), ("genommen", "nehmen", None, true),
        ("weiß", "wissen", Some("prs"), false), ("wusste", "wissen", PST, false),
        ("schläft", "schlafen", Some("prs"), false), ("schlief", "schlafen", PST, false), ("geschlafen", "schlafen", None, true),
        ("fällt", "fallen", Some("prs"), false), ("fiel", "fallen", PST, false), ("gefallen", "fallen", None, true),
        ("flog", "fliegen", PST, false), ("geflogen", "fliegen", None, true),
        ("spricht", "sprechen", Some("prs"), false), ("sprach", "sprechen", PST, false),
        ("trank", "trinken", PST, false), ("fand", "finden", PST, false), ("hielt", "halten", PST, false),
    ],
    adj_rules: &[("em", &[""]), ("en", &[""]), ("er", &[""]), ("es", &[""]), ("e", &[""])],
    elision: false,
    umlaut: true,
};

// ── French ─────────────────────────────────────────────────────────────────

const FR_ER: &[&str] = &["er"];
const FR_IR: &[&str] = &["ir"];

static FR_TABLES: Tables = Tables {
    lang: SourceLang::Fr,
    functions: &[
        ("le", FuncSpec::Article(None)), ("la", FuncSpec::Article(None)), ("les", FuncSpec::Article(None)),
        ("l'", FuncSpec::Article(None)), ("un", FuncSpec::Article(None)), ("une", FuncSpec::Article(None)),
        ("je", FuncSpec::Pronoun("1", false)), ("j'", FuncSpec::Pronoun("1", false)), ("tu", FuncSpec::Pronoun("2", false)),
        ("il", FuncSpec::Pronoun("3", false)), ("elle", FuncSpec::Pronoun("3", false)), ("on", FuncSpec::Pronoun("3", false)),
        ("nous", FuncSpec::Pronoun("1", true)), ("vous", FuncSpec::Pronoun("2", true)),
        ("ils", FuncSpec::Pronoun("3", true)), ("elles", FuncSpec::Pronoun("3", true)),
        ("lui", FuncSpec::ObjPronoun), ("leur", FuncSpec::ObjPronoun), ("me", FuncSpec::ObjPronoun), ("m'", FuncSpec::ObjPronoun),
        ("te", FuncSpec::ObjPronoun), ("t'", FuncSpec::ObjPronoun), ("se", FuncSpec::ObjPronoun), ("s'", FuncSpec::ObjPronoun),
        ("ne", FuncSpec::Neg), ("n'", FuncSpec::Neg), ("pas", FuncSpec::Neg), ("jamais", FuncSpec::Neg),
        ("a", FuncSpec::Aux(PAST, None)), ("ai", FuncSpec::Aux(PAST, None)), ("as", FuncSpec::Aux(PAST, None)),
        ("avons", FuncSpec::Aux(PAST, None)), ("avez", FuncSpec::Aux(PAST, None)), ("ont", FuncSpec::Aux(PAST, None)),
        ("est", FuncSpec::Aux(PAST, None)), ("sont", FuncSpec::Aux(PAST, None)), ("suis", FuncSpec::Aux(PAST, None)),
        ("va", FuncSpec::Aux(FUT, None)), ("vais", FuncSpec::Aux(FUT, None)), ("vas", FuncSpec::Aux(FUT, None)),
        ("allons", FuncSpec::Aux(FUT, None)), ("allez", FuncSpec::Aux(FUT, None)), ("vont", FuncSpec::Aux(FUT, None)),
        ("à", FuncSpec::Prep("dat")), ("au", FuncSpec::Prep("dat")), ("aux", FuncSpec::Prep("dat")),
        ("dans", FuncSpec::Prep("loc")), ("en", FuncSpec::Prep("loc")), ("sur", FuncSpec::Prep("loc")),
        ("sous", FuncSpec::Prep("loc")), ("chez", FuncSpec::Prep("loc")),
        ("avec", FuncSpec::Prep("ins")), ("par", FuncSpec::Prep("ins")),
        ("de", FuncSpec::Prep("gen")), ("d'", FuncSpec::Prep("gen")), ("du", FuncSpec::Prep("gen")), ("des", FuncSpec::Prep("gen")),
        ("depuis", FuncSpec::Prep("temp")), ("pendant", FuncSpec::Prep("temp")), ("avant", FuncSpec::Prep("temp")),
        ("après", FuncSpec::Prep("temp")), ("vers", FuncSpec::Prep("all")),
        ("et", FuncSpec::Conj("and")), ("mais", FuncSpec::Conj("but")),
        ("qui", FuncSpec::Rel), ("lequel", FuncSpec::Rel), ("laquelle", FuncSpec::Rel), ("dont", FuncSpec::Rel),
        ("que", FuncSpec::That), ("qu'", FuncSpec::That),
        ("ce", FuncSpec::Dem), ("cet", FuncSpec::Dem), ("cette", FuncSpec::Dem), ("ces", FuncSpec::Dem),
        ("deux", FuncSpec::Num(2)), ("trois", FuncSpec::Num(3)), ("quatre", FuncSpec::Num(4)), ("cinq", FuncSpec::Num(5)),
        ("six", FuncSpec::Num(6)), ("sept", FuncSpec::Num(7)), ("huit", FuncSpec::Num(8)), ("neuf", FuncSpec::Num(9)),
        ("dix", FuncSpec::Num(10)),
        ("apparemment", FuncSpec::Evidential("infr")), ("visiblement", FuncSpec::Evidential("infr")),
        ("prétendument", FuncSpec::Evidential("rep")),
    ],
    noun_rules: &[("aux", "al", true, None), ("s", "", true, None), ("x", "", true, None)],
    verb_rules: &[
        vr("eront", FR_ER, Some("fut"), Some("3"), Some(true)), vr("era", FR_ER, Some("fut"), Some("3"), Some(false)),
        vr("aient", FR_ER, Some("pst"), Some("3"), Some(true)), vi("ait", FR_ER), vi("ais", FR_ER),
        vr("issent", FR_IR, Some("prs"), Some("3"), Some(true)),
        vr("ent", FR_ER, Some("prs"), Some("3"), Some(true)), vr("ons", FR_ER, Some("prs"), Some("1"), Some(true)),
        vr("ez", FR_ER, Some("prs"), Some("2"), Some(true)), vr("es", FR_ER, Some("prs"), Some("2"), Some(false)),
        vr("e", FR_ER, Some("prs"), Some("3"), Some(false)),
        vr("it", FR_IR, Some("prs"), Some("3"), Some(false)), vr("is", FR_IR, Some("prs"), Some("1"), Some(false)),
        vp("é", FR_ER), vp("ée", FR_ER), vp("i", FR_IR), vp("er", FR_ER), vp("ir", FR_IR),
    ],
    irregular: &[
        ("vois", "voir", Some("prs"), false), ("voit", "voir", Some("prs"), false), ("voient", "voir", Some("prs"), false),
        ("voyons", "voir", Some("prs"), false), ("vu", "voir", None, true), ("vit", "voir", PST, false),
        ("voyait", "voir", PST, false), ("verra", "voir", Some("fut"), false), ("voir", "voir", None, true),
        ("donne", "donner", Some("prs"), false),
        ("dort", "dormir", Some("prs"), false), ("dors", "dormir", Some("prs"), false), ("dorment", "dormir", Some("prs"), false),
        ("dormi", "dormir", None, true),
        ("fait", "faire", Some("prs"), false), ("font", "faire", Some("prs"), false),
        ("dit", "dire", Some("prs"), false), ("disent", "dire", Some("prs"), false),
        ("vient", "venir", Some("prs"), false), ("viennent", "venir", Some("prs"), false), ("venu", "venir", None, true),
        ("prend", "prendre", Some("prs"), false), ("prennent", "prendre", Some("prs"), false), ("pris", "prendre", None, true),
        ("sait", "savoir", Some("prs"), false), ("savent", "savoir", Some("prs"), false), ("su", "savoir", None, true),
        ("boit", "boire", Some("prs"), false), ("bu", "boire", None, true),
        ("allé", "aller", None, true),
    ],
    adj_rules: &[("es", &["", "e"]), ("e", &[""]), ("s", &[""]), ("x", &[""])],
    elision: true,
    umlaut: false,
};

// ── Spanish ────────────────────────────────────────────────────────────────

const ES_AR: &[&str] = &["ar"];
const ES_ER_IR: &[&str] = &["er", "ir"];
const ES_ALL: &[&str] = &["ar", "er", "ir"];

static ES_TABLES: Tables = Tables {
    lang: SourceLang::Es,
    functions: &[
        ("el", FuncSpec::Article(None)), ("la", FuncSpec::Article(None)), ("los", FuncSpec::Article(None)),
        ("las", FuncSpec::Article(None)), ("un", FuncSpec::Article(None)), ("una", FuncSpec::Article(None)),
        ("unos", FuncSpec::Article(None)), ("unas", FuncSpec::Article(None)), ("lo", FuncSpec::Article(None)),
        ("yo", FuncSpec::Pronoun("1", false)), ("tú", FuncSpec::Pronoun("2", false)), ("él", FuncSpec::Pronoun("3", false)),
        ("ella", FuncSpec::Pronoun("3", false)), ("usted", FuncSpec::Pronoun("3", false)),
        ("nosotros", FuncSpec::Pronoun("1", true)), ("nosotras", FuncSpec::Pronoun("1", true)),
        ("vosotros", FuncSpec::Pronoun("2", true)), ("vosotras", FuncSpec::Pronoun("2", true)),
        ("ellos", FuncSpec::Pronoun("3", true)), ("ellas", FuncSpec::Pronoun("3", true)), ("ustedes", FuncSpec::Pronoun("3", true)),
        ("le", FuncSpec::ObjPronoun), ("les", FuncSpec::ObjPronoun), ("me", FuncSpec::ObjPronoun), ("te", FuncSpec::ObjPronoun),
        ("nos", FuncSpec::ObjPronoun), ("os", FuncSpec::ObjPronoun), ("se", FuncSpec::ObjPronoun),
        ("no", FuncSpec::Neg), ("nunca", FuncSpec::Neg), ("jamás", FuncSpec::Neg),
        ("ha", FuncSpec::Aux(PAST, None)), ("he", FuncSpec::Aux(PAST, None)), ("has", FuncSpec::Aux(PAST, None)),
        ("hemos", FuncSpec::Aux(PAST, None)), ("han", FuncSpec::Aux(PAST, None)),
        ("va", FuncSpec::Aux(FUT, Some("a"))), ("voy", FuncSpec::Aux(FUT, Some("a"))), ("vas", FuncSpec::Aux(FUT, Some("a"))),
        ("vamos", FuncSpec::Aux(FUT, Some("a"))), ("van", FuncSpec::Aux(FUT, Some("a"))),
        ("a", FuncSpec::Prep("dat")), ("al", FuncSpec::Prep("dat")),
        ("en", FuncSpec::Prep("loc")), ("sobre", FuncSpec::Prep("loc")), ("bajo", FuncSpec::Prep("loc")),
        ("con", FuncSpec::Prep("ins")), ("desde", FuncSpec::Prep("abl")),
        ("de", FuncSpec::Prep("gen")), ("del", FuncSpec::Prep("gen")),
        ("durante", FuncSpec::Prep("temp")), ("antes", FuncSpec::Prep("temp")), ("después", FuncSpec::Prep("temp")),
        ("hacia", FuncSpec::Prep("all")),
        ("y", FuncSpec::Conj("and")), ("e", FuncSpec::Conj("and")), ("pero", FuncSpec::Conj("but")),
        ("quien", FuncSpec::Rel), ("quienes", FuncSpec::Rel), ("cual", FuncSpec::Rel),
        ("que", FuncSpec::That),
        ("este", FuncSpec::Dem), ("esta", FuncSpec::Dem), ("estos", FuncSpec::Dem), ("estas", FuncSpec::Dem),
        ("ese", FuncSpec::Dem), ("esa", FuncSpec::Dem), ("esos", FuncSpec::Dem), ("esas", FuncSpec::Dem),
        ("aquel", FuncSpec::Dem), ("aquella", FuncSpec::Dem),
        ("dos", FuncSpec::Num(2)), ("tres", FuncSpec::Num(3)), ("cuatro", FuncSpec::Num(4)), ("cinco", FuncSpec::Num(5)),
        ("seis", FuncSpec::Num(6)), ("siete", FuncSpec::Num(7)), ("ocho", FuncSpec::Num(8)), ("nueve", FuncSpec::Num(9)),
        ("diez", FuncSpec::Num(10)),
        ("supuestamente", FuncSpec::Evidential("rep")), ("aparentemente", FuncSpec::Evidential("infr")),
    ],
    noun_rules: &[("es", "", true, None), ("s", "", true, None)],
    verb_rules: &[
        vr("aron", ES_AR, Some("pst"), Some("3"), Some(true)), vr("ieron", ES_ER_IR, Some("pst"), Some("3"), Some(true)),
        vi("aban", ES_AR), vi("aba", ES_AR), vi("ían", ES_ER_IR), vi("ía", ES_ER_IR),
        vr("ió", ES_ER_IR, Some("pst"), Some("3"), Some(false)), vr("ó", ES_AR, Some("pst"), Some("3"), Some(false)),
        vr("án", &[""], Some("fut"), Some("3"), Some(true)), vr("á", &[""], Some("fut"), Some("3"), Some(false)),
        vr("amos", ES_AR, Some("prs"), Some("1"), Some(true)), vr("emos", ES_ER_IR, Some("prs"), Some("1"), Some(true)),
        vr("imos", &["ir"], Some("prs"), Some("1"), Some(true)),
        vr("an", ES_AR, Some("prs"), Some("3"), Some(true)), vr("en", ES_ER_IR, Some("prs"), Some("3"), Some(true)),
        vr("as", ES_AR, Some("prs"), Some("2"), Some(false)), vr("es", ES_ER_IR, Some("prs"), Some("2"), Some(false)),
        vr("a", ES_AR, Some("prs"), Some("3"), Some(false)), vr("e", ES_ER_IR, Some("prs"), Some("3"), Some(false)),
        vr("o", ES_ALL, Some("prs"), Some("1"), Some(false)),
        vp("ado", ES_AR), vp("ido", ES_ER_IR), vp("ar", ES_AR), vp("er", &["er"]), vp("ir", &["ir"]),
    ],
    irregular: &[
        ("ve", "ver", Some("prs"), false), ("ven", "ver", Some("prs"), false), ("veo", "ver", Some("prs"), false),
        ("vio", "ver", PST, false), ("vi", "ver", PST, false), ("visto", "ver", None, true), ("veía", "ver", PST, false),
        ("ver", "ver", None, true),
        ("da", "dar", Some("prs"), false), ("dan", "dar", Some("prs"), false), ("dio", "dar", PST, false),
        ("dieron", "dar", PST, false), ("dado", "dar", None, true), ("dar", "dar", None, true),
        ("fue", "ir", PST, false), ("ido", "ir", None, true),
        ("dice", "decir", Some("prs"), false), ("dicen", "decir", Some("prs"), false), ("dijo", "decir", PST, false),
        ("dicho", "decir", None, true),
        ("hace", "hacer", Some("prs"), false), ("hizo", "hacer", PST, false), ("hecho", "hacer", None, true),
        ("duerme", "dormir", Some("prs"), false), ("duermen", "dormir", Some("prs"), false), ("durmió", "dormir", PST, false),
        ("sabe", "saber", Some("prs"), false), ("saben", "saber", Some("prs"), false), ("supo", "saber", PST, false),
        ("cae", "caer", Some("prs"), false), ("cayó", "caer", PST, false),
    ],
    adj_rules: &[("os", &["o"]), ("as", &["o", "a"]), ("a", &["o"]), ("es", &[""]), ("s", &[""])],
    elision: false,
    umlaut: false,
};

// ── the shared structuring pass ────────────────────────────────────────────

/// A noun phrase read from the source, in source lemmas.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SrcNp {
    pub head: String,
    pub number: String,
    pub adjectives: Vec<String>,
    pub numeral: Option<String>,
    pub demonstrative: Option<String>,
    pub possessor: Option<Box<SrcNp>>,
    pub relative: Option<Box<SrcRel>>,
    /// A case the article or ending shows (`dat`, `gen`), for role ties.
    pub case: Option<&'static str>,
}

/// A relative clause read from the source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SrcRel {
    pub head_is_subject: bool,
    pub verb: String,
    pub other: Option<String>,
    /// The relativizer as written (`that`, `который`).
    pub word: String,
    pub tense: Option<String>,
    pub negated: bool,
}

/// An oblique phrase read from the source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SrcOblique {
    pub relation: String,
    /// The adposition as written (`in`, `в`).
    pub prep: String,
    pub np: SrcNp,
}

/// One clause read from the source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SrcClause {
    pub subject: Option<SrcNp>,
    /// A subject pronoun filled the subject slot (no nominal subject).
    pub pronoun_subject: bool,
    pub verb: Option<String>,
    pub person: String,
    /// `sg` / `pl` from a pronoun or the verb's ending; empty otherwise.
    pub number: String,
    pub object: Option<SrcNp>,
    pub indirect: Option<SrcNp>,
    pub obliques: Vec<SrcOblique>,
    pub tense: Option<String>,
    pub aspect: Option<String>,
    pub mood: Option<String>,
    pub evidential: Option<String>,
    pub negated: bool,
    /// The negator as written (`not`, `не`).
    pub neg_word: String,
    pub question: bool,
}

/// A sentence read from the source. One is built per sentence and consumed
/// at once, so the simple variant stays unboxed.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum SrcSentence {
    Simple(SrcClause),
    /// Clauses joined by *and* / *but*; `conj` as written, `kind` the
    /// meaning.
    Coordinated { clauses: Vec<SrcClause>, conj: String, kind: &'static str },
    /// A matrix clause whose object is a complement clause.
    Complement { matrix: Box<SrcClause>, comp: String, complement: Box<SrcClause> },
}

/// A stretch of tokens after an adposition (its relation and the word).
type Segment = (Option<(&'static str, String)>, Vec<Tk>);

#[derive(Debug, Clone)]
enum Tk {
    Word(String, Option<Box<SrcRel>>),
    F(Func, String),
}

struct Pass<'a> {
    an: &'a dyn SourceAnalyzer,
    idx: &'a GlossIndex,
}

impl Pass<'_> {
    fn verb(&self, tok: &str) -> Option<VerbForm> {
        self.an.verbs(tok).into_iter().find(|v| self.idx.has_sense(&v.lemma, PosHint::Verb))
    }

    fn noun(&self, tok: &str) -> Option<NounForm> {
        self.an.nouns(tok).into_iter().find(|n| self.idx.has_sense(&n.lemma, PosHint::Noun))
    }

    fn adjective(&self, tok: &str) -> Option<String> {
        self.an.adjectives(tok).into_iter().find(|a| self.idx.has_sense(a, PosHint::Adjective))
    }

    fn is_verb(&self, t: &Tk) -> bool {
        matches!(t, Tk::Word(w, _) if self.verb(w).is_some())
    }

    /// The noun form a token is read as: a lexicon noun, else the first
    /// candidate (an unknown word is passed through as a noun).
    fn noun_or_guess(&self, tok: &str) -> NounForm {
        self.noun(tok).unwrap_or_else(|| self.an.nouns(tok).into_iter().next().unwrap_or(NounForm { lemma: tok.to_string(), plural: false, case: None }))
    }

    fn classify(&self, tokens: &[String]) -> Vec<Tk> {
        let mut out: Vec<Tk> = tokens
            .iter()
            .map(|t| match self.an.function(t) {
                Some(f) => Tk::F(f, t.clone()),
                None => Tk::Word(t.clone(), None),
            })
            .collect();
        // An auxiliary or `do` with no verb after it is the main verb
        // (`the man does the work`, `the bird had a stone`).
        for i in 0..out.len() {
            let demote = match &out[i] {
                Tk::F(Func::Aux(..), _) | Tk::F(Func::Do(_), _) => !out[i + 1..].iter().any(|t| self.is_verb(t)),
                _ => false,
            };
            if demote
                && let Tk::F(_, w) = &out[i]
            {
                out[i] = Tk::Word(w.clone(), None);
            }
        }
        out
    }

    /// The whole sentence.
    fn sentence(&self, text: &str) -> SrcSentence {
        let mut tokens = self.an.tokens(text);
        let mut lead_q = self.an.lead_question(&mut tokens);
        let mut toks = self.classify(&tokens);
        // English `do`-support inversion: a leading do/does/did (or its
        // negative contraction) is a polar question.
        if self.an.lang() == SourceLang::En
            && let Some(Tk::F(f, w)) = toks.first()
        {
            let neg_do = w.strip_suffix("n't").is_some_and(|s| matches!(s, "do" | "does" | "did"));
            if matches!(f, Func::Do(_)) || neg_do {
                lead_q = true;
                if neg_do {
                    let past = w.starts_with("did");
                    toks[0] = Tk::F(Func::Neg, "not".into());
                    if past {
                        toks.insert(0, Tk::F(Func::Do(Some("pst")), "did".into()));
                    }
                }
            }
        }
        let question = lead_q || english::ends_in_question_mark(text);

        // Coordination: a conjunction with a verb on both sides.
        let mut cuts: Vec<(usize, &'static str)> = Vec::new();
        let mut from = 0;
        for i in 0..toks.len() {
            if let Tk::F(Func::Conj(kind), _) = &toks[i]
                && toks[from..i].iter().any(|t| self.is_verb(t))
                && toks[i + 1..].iter().any(|t| self.is_verb(t))
            {
                cuts.push((i, kind));
                from = i + 1;
            }
        }
        if let Some(&(first_cut, kind)) = cuts.first() {
            let conj = match &toks[first_cut] {
                Tk::F(_, w) => w.clone(),
                Tk::Word(w, _) => w.clone(),
            };
            let mut clauses = Vec::new();
            let mut start = 0;
            for &(c, _) in &cuts {
                clauses.push(self.clause(&toks[start..c], question));
                start = c + 1;
            }
            clauses.push(self.clause(&toks[start..], question));
            // A conjunct with no subject of its own shares the first one's.
            let (first_subject, first_pron, person, number) =
                (clauses[0].subject.clone(), clauses[0].pronoun_subject, clauses[0].person.clone(), clauses[0].number.clone());
            for c in clauses.iter_mut().skip(1) {
                if c.subject.is_none() && !c.pronoun_subject {
                    c.subject = first_subject.clone();
                    c.pronoun_subject = first_pron;
                    c.person = person.clone();
                    if c.number.is_empty() {
                        c.number = number.clone();
                    }
                }
            }
            return SrcSentence::Coordinated { clauses, conj, kind };
        }

        // A complement clause: a complementizer right after a verb.
        for i in 1..toks.len() {
            let is_comp = matches!(&toks[i], Tk::F(Func::Comp, _) | Tk::F(Func::That, _));
            if is_comp && self.is_verb(&toks[i - 1]) && toks[i + 1..].iter().any(|t| self.is_verb(t)) {
                let comp = match &toks[i] {
                    Tk::F(_, w) => w.clone(),
                    Tk::Word(w, _) => w.clone(),
                };
                let matrix = self.clause(&toks[..i], false);
                let complement = self.clause(&toks[i + 1..], question);
                return SrcSentence::Complement { matrix: Box::new(matrix), comp, complement: Box::new(complement) };
            }
        }
        SrcSentence::Simple(self.clause(&toks, question))
    }

    /// One clause.
    fn clause(&self, toks: &[Tk], question: bool) -> SrcClause {
        let mut c = SrcClause { person: "3".into(), question, ..Default::default() };
        let mut toks: Vec<Tk> = toks.to_vec();
        // The relative clause first: its own negation stays its own.
        self.attach_relative(&mut toks);

        // Polarity, question particles and evidential adverbs ride anywhere.
        toks.retain(|t| match t {
            Tk::F(Func::Neg, w) => {
                c.negated = true;
                if c.neg_word.is_empty() || matches!(c.neg_word.as_str(), "ne" | "n'") {
                    c.neg_word = w.clone();
                }
                if w.starts_with("didn") {
                    c.tense.get_or_insert("pst".into());
                }
                false
            }
            Tk::F(Func::QParticle, _) => {
                c.question = true;
                false
            }
            Tk::F(Func::Evidential(e), _) => {
                c.evidential = Some(e.to_string());
                false
            }
            Tk::F(Func::ObjPronoun, _) => false,
            _ => true,
        });

        // The finite element: the first auxiliary, `do`, or verb.
        let verb_at = toks.iter().position(|t| self.is_verb(t));
        let finite_at = toks
            .iter()
            .position(|t| matches!(t, Tk::F(Func::Aux(..), _) | Tk::F(Func::Do(_), _)))
            .filter(|a| verb_at.is_some_and(|v| *a < v))
            .or(verb_at);

        let Some(finite) = finite_at else {
            return self.verbless(toks, c);
        };
        let vi = verb_at.expect("a finite element implies a verb");

        // Categories from the auxiliaries.
        let mut swallow: Option<&'static str> = None;
        for t in &toks[finite..vi] {
            match t {
                Tk::F(Func::Aux(cats, sw), _) => {
                    for (k, v) in cats.iter() {
                        let slot = match *k {
                            "tense" => &mut c.tense,
                            "aspect" => &mut c.aspect,
                            "mood" => &mut c.mood,
                            _ => &mut c.evidential,
                        };
                        if slot.is_none() || *k == "aspect" {
                            *slot = Some(v.to_string());
                        }
                    }
                    if sw.is_some() {
                        swallow = *sw;
                    }
                }
                Tk::F(Func::Do(Some(t)), _) => {
                    c.tense = Some(t.to_string());
                }
                _ => {}
            }
        }
        let Tk::Word(vw, _) = &toks[vi] else { unreachable!("is_verb checked a word") };
        let form = self.verb(vw).expect("is_verb");
        c.verb = Some(form.lemma.clone());
        if !form.nonfinite {
            if c.tense.is_none() {
                c.tense = form.tense.map(str::to_string);
            }
            if c.aspect.is_none() {
                c.aspect = form.aspect.map(str::to_string);
            }
        } else if c.aspect.as_deref() == Some("prog") && !vw.ends_with("ing") && self.an.lang() == SourceLang::En {
            // `was seen` / `is given`: a passive, not a progressive.
            c.aspect = None;
        }
        if c.tense.is_none() && !form.nonfinite {
            c.tense = Some("prs".into());
        }

        // The subject: a pronoun, or the noun phrase before the finite element.
        let before: Vec<Tk> = toks[..finite]
            .iter()
            .filter(|t| {
                if let Tk::F(Func::Pronoun(p, pl), _) = t {
                    if !c.pronoun_subject {
                        c.pronoun_subject = true;
                        c.person = p.to_string();
                        c.number = if *pl { "pl".into() } else { "sg".into() };
                    }
                    return false;
                }
                true
            })
            .cloned()
            .collect();
        let (subjects, mut obliques) = self.region(&before);
        if !c.pronoun_subject {
            c.subject = subjects.into_iter().next();
        }

        // After the verb: objects, the recipient and obliques.
        let mut after: Vec<Tk> = Vec::new();
        for (i, t) in toks.iter().enumerate().skip(finite) {
            if i == vi || matches!(t, Tk::F(Func::Aux(..), _) | Tk::F(Func::Do(_), _)) {
                continue;
            }
            if let Tk::F(Func::Pronoun(p, pl), _) = t
                && !c.pronoun_subject
                && c.subject.is_none()
            {
                // Inverted subject pronoun (`do you see …`).
                c.pronoun_subject = true;
                c.person = p.to_string();
                c.number = if *pl { "pl".into() } else { "sg".into() };
                continue;
            }
            after.push(t.clone());
        }
        if let Some(sw) = swallow
            && let Some(pos) = after.iter().position(|t| matches!(t, Tk::F(_, w) if w == sw))
        {
            after.remove(pos);
        }
        let (mut bare, more) = self.region(&after);
        // Inversion (`does the bird see …`, `видит ли птица …`): with nothing
        // before the finite element, the first phrase after it is the subject.
        if c.subject.is_none() && !c.pronoun_subject && before.is_empty() && !bare.is_empty() && (c.question || finite < vi) {
            c.subject = Some(bare.remove(0));
        }
        if c.subject.is_none() && !c.pronoun_subject {
            // Pro-drop: person and number from the verb's ending.
            if let Some(p) = form.person {
                c.person = p.to_string();
            }
            if let Some(pl) = form.plural {
                c.number = if pl { "pl".into() } else { "sg".into() };
            }
        }
        let mut dative: Vec<SrcOblique> = Vec::new();
        for ob in more {
            if ob.relation == "dat" {
                dative.push(ob);
            } else {
                obliques.push(ob);
            }
        }
        match bare.len() {
            0 => {}
            1 => c.object = bare.pop(),
            _ => {
                let second = bare.remove(1);
                let first = bare.remove(0);
                if second.case == Some("dat") && first.case != Some("dat") {
                    c.indirect = Some(second);
                    c.object = Some(first);
                } else {
                    c.indirect = Some(first);
                    c.object = Some(second);
                }
            }
        }
        for d in dative {
            if c.object.is_some() && c.indirect.is_none() {
                c.indirect = Some(d.np);
            } else if c.object.is_none() && self.an.lang() == SourceLang::Es {
                // Spanish marks a personal direct object with `a`.
                c.object = Some(d.np);
            } else {
                obliques.push(SrcOblique { relation: "all".into(), ..d });
            }
        }
        c.obliques = obliques;
        c
    }

    /// A clause with no verb the lexicon knows: positional, as the English
    /// analyser always read it (subject, verb, object by place).
    fn verbless(&self, toks: Vec<Tk>, mut c: SrcClause) -> SrcClause {
        let mut words: Vec<String> = Vec::new();
        for t in &toks {
            match t {
                Tk::Word(w, _) => words.push(w.clone()),
                Tk::F(Func::Pronoun(p, pl), _) if words.is_empty() && !c.pronoun_subject => {
                    c.pronoun_subject = true;
                    c.person = p.to_string();
                    c.number = if *pl { "pl".into() } else { "sg".into() };
                }
                _ => {}
            }
        }
        let np = |w: &str| {
            let n = self.noun_or_guess(w);
            SrcNp { head: n.lemma, number: if n.plural { "pl".into() } else { "sg".into() }, ..Default::default() }
        };
        let verb = |w: &str| self.an.verbs(w).into_iter().next().map(|v| v.lemma).unwrap_or_else(|| w.to_string());
        if c.pronoun_subject {
            if let Some(v) = words.first() {
                c.verb = Some(verb(v));
            }
            if words.len() >= 2 {
                c.object = Some(np(words.last().expect("len checked")));
            }
            return c;
        }
        match words.as_slice() {
            [] => {}
            [s] => c.subject = Some(np(s)),
            [s, v] => {
                c.subject = Some(np(s));
                c.verb = Some(verb(v));
            }
            [s, v, o, ..] => {
                c.subject = Some(np(s));
                c.verb = Some(verb(v));
                c.object = Some(np(o));
            }
        }
        c
    }

    /// Find one relative clause, take its words out of the stream, and hang
    /// it on its head noun.
    fn attach_relative(&self, toks: &mut Vec<Tk>) {
        let Some(r) = (1..toks.len()).find(|&i| {
            let rel = matches!(&toks[i], Tk::F(Func::Rel, _) | Tk::F(Func::That, _));
            rel && matches!(&toks[i - 1], Tk::Word(w, None) if !self.is_verb(&toks[i - 1]) || self.noun(w).is_some())
                && toks[i + 1..].iter().any(|t| self.is_verb(t))
        }) else {
            return;
        };
        let word = match &toks[r] {
            Tk::F(_, w) => w.clone(),
            Tk::Word(w, _) => w.clone(),
        };
        // Skip negation and auxiliaries straight after the relativizer.
        let mut j = r + 1;
        let mut negated = false;
        let mut tense: Option<String> = None;
        while j < toks.len() {
            match &toks[j] {
                Tk::F(Func::Neg, _) => negated = true,
                Tk::F(Func::Aux(cats, _), _) => {
                    if let Some((_, v)) = cats.iter().find(|(k, _)| *k == "tense") {
                        tense = Some(v.to_string());
                    }
                }
                Tk::F(Func::Do(t), _) => tense = t.map(str::to_string).or(tense),
                _ => break,
            }
            j += 1;
        }
        let (rel, end) = if j < toks.len() && self.is_verb(&toks[j]) {
            // Subject gap: the verb, then its object up to the next verb.
            let Tk::Word(vw, _) = &toks[j] else { return };
            let form = self.verb(vw).expect("is_verb");
            let mut k = j + 1;
            let mut other = None;
            while k < toks.len() && !self.is_verb(&toks[k]) && !matches!(&toks[k], Tk::F(Func::Aux(..), _) | Tk::F(Func::Do(_), _) | Tk::F(Func::Neg, _)) {
                if let Tk::Word(w, _) = &toks[k]
                    && other.is_none()
                    && self.adjective(w).is_none_or(|_| self.noun(w).is_some())
                {
                    other = Some(self.noun_or_guess(w).lemma);
                }
                if matches!(&toks[k], Tk::F(Func::Prep(_), _)) {
                    break;
                }
                k += 1;
            }
            // Without a later verb the relative runs to the end; otherwise it
            // must leave the main verb its own.
            if !toks[k..].iter().any(|t| self.is_verb(t)) && toks[..r].iter().all(|t| !self.is_verb(t)) {
                // The only verb left would be inside the relative: not one.
                return;
            }
            let tense = tense.or(form.tense.map(str::to_string));
            (SrcRel { head_is_subject: true, verb: form.lemma, other, word, tense, negated }, k)
        } else {
            // Object gap: a subject, then the verb.
            let Some(vk) = (j..toks.len()).find(|&k| self.is_verb(&toks[k])) else { return };
            let other = toks[j..vk].iter().rev().find_map(|t| match t {
                Tk::Word(w, _) => Some(self.noun_or_guess(w).lemma),
                _ => None,
            });
            for t in &toks[j..vk] {
                if matches!(t, Tk::F(Func::Neg, _)) {
                    negated = true;
                }
                if let Tk::F(Func::Do(Some(tv)), _) = t {
                    tense = Some(tv.to_string());
                }
            }
            let Tk::Word(vw, _) = &toks[vk] else { return };
            let form = self.verb(vw).expect("is_verb");
            if !toks[vk + 1..].iter().any(|t| self.is_verb(t)) && toks[..r].iter().all(|t| !self.is_verb(t)) {
                return;
            }
            let tense = tense.or(form.tense.map(str::to_string));
            (SrcRel { head_is_subject: false, verb: form.lemma, other, word, tense, negated }, vk + 1)
        };
        toks.drain(r..end);
        if let Tk::Word(_, slot) = &mut toks[r - 1] {
            *slot = Some(Box::new(rel));
        }
    }

    /// A stretch of noun phrases and adposition phrases: the bare noun
    /// phrases in order, and the adposition phrases as obliques. A genitive
    /// adposition (`of`, `de`, `von`) makes its phrase the possessor of the
    /// phrase before it.
    fn region(&self, toks: &[Tk]) -> (Vec<SrcNp>, Vec<SrcOblique>) {
        let mut bare: Vec<SrcNp> = Vec::new();
        let mut obliques: Vec<SrcOblique> = Vec::new();
        // Split at adpositions.
        let mut segments: Vec<Segment> = vec![(None, Vec::new())];
        for t in toks {
            match t {
                // A French `des`/`du` at a phrase start is an article.
                Tk::F(Func::Prep("gen"), w)
                    if matches!(w.as_str(), "des" | "du")
                        && segments.last().is_some_and(|(_, s)| !s.iter().any(|x| matches!(x, Tk::Word(..))))
                        && bare.is_empty()
                        && segments.len() == 1 =>
                {
                    segments.last_mut().expect("non-empty").1.push(Tk::F(Func::Article(None), w.clone()));
                }
                Tk::F(Func::Prep(rel), w) => segments.push((Some((rel, w.clone())), Vec::new())),
                other => segments.last_mut().expect("non-empty").1.push(other.clone()),
            }
        }
        for (prep, seg) in segments {
            let nps = self.nps(&seg);
            match prep {
                None => bare.extend(nps),
                Some(("gen", _)) => {
                    let Some(p) = nps.into_iter().next() else { continue };
                    let target = obliques.last_mut().map(|o| &mut o.np).or(bare.last_mut());
                    match target {
                        Some(t) if t.possessor.is_none() => t.possessor = Some(Box::new(p)),
                        _ => bare.push(p),
                    }
                }
                Some((rel, w)) => {
                    let mut it = nps.into_iter();
                    if let Some(np) = it.next() {
                        obliques.push(SrcOblique { relation: rel.to_string(), prep: w, np });
                    }
                    bare.extend(it);
                }
            }
        }
        (bare, obliques)
    }

    /// The noun phrases of an adposition-free stretch.
    fn nps(&self, toks: &[Tk]) -> Vec<SrcNp> {
        #[derive(Default)]
        struct Pending {
            adjectives: Vec<String>,
            numeral: Option<(String, u32)>,
            demonstrative: Option<String>,
            case: Option<&'static str>,
            possessor: Option<SrcNp>,
        }
        let mut out: Vec<SrcNp> = Vec::new();
        let mut cur: Option<SrcNp> = None;
        let mut pend = Pending::default();
        let close = |cur: &mut Option<SrcNp>, out: &mut Vec<SrcNp>| {
            if let Some(np) = cur.take() {
                out.push(np);
            }
        };
        let words: Vec<usize> = toks.iter().enumerate().filter(|(_, t)| matches!(t, Tk::Word(..))).map(|(i, _)| i).collect();
        for (i, t) in toks.iter().enumerate() {
            match t {
                Tk::F(Func::Article(case), _) => {
                    close(&mut cur, &mut out);
                    pend.case = *case;
                }
                Tk::F(Func::Dem, w) | Tk::F(Func::That, w) => {
                    close(&mut cur, &mut out);
                    pend.demonstrative = Some(w.clone());
                }
                Tk::F(Func::Num(n), w) => {
                    close(&mut cur, &mut out);
                    pend.numeral = Some((w.clone(), *n));
                }
                Tk::F(Func::Possessive, _) => {
                    pend.possessor = cur.take();
                }
                Tk::Word(w, rel) => {
                    let adj = self.adjective(w);
                    let noun = self.noun(w);
                    let last_word = words.last() == Some(&i);
                    if let Some(a) = adj.filter(|_| noun.is_none() && !(last_word && cur.is_none())) {
                        match cur.as_mut() {
                            // A postnominal adjective (French, Spanish).
                            Some(np) if pend.adjectives.is_empty() && pend.demonstrative.is_none() && pend.numeral.is_none() => {
                                np.adjectives.push(a)
                            }
                            _ => {
                                close(&mut cur, &mut out);
                                pend.adjectives.push(a);
                            }
                        }
                        continue;
                    }
                    let n = noun.unwrap_or_else(|| self.noun_or_guess(w));
                    // Russian marks a possessor by juxtaposition (`книга мальчика`).
                    if self.an.lang() == SourceLang::Ru
                        && let Some(np) = cur.as_mut()
                        && np.possessor.is_none()
                        && np.case != Some("dat")
                        && pend.adjectives.is_empty()
                        && pend.case.is_none()
                        && n.case == Some("gen")
                    {
                        np.possessor = Some(Box::new(SrcNp { head: n.lemma, number: if n.plural { "pl".into() } else { "sg".into() }, ..Default::default() }));
                        continue;
                    }
                    close(&mut cur, &mut out);
                    let p = std::mem::take(&mut pend);
                    let plural = n.plural || p.numeral.as_ref().is_some_and(|(_, v)| *v > 1);
                    cur = Some(SrcNp {
                        head: n.lemma,
                        number: if plural { "pl".into() } else { "sg".into() },
                        adjectives: p.adjectives,
                        numeral: p.numeral.map(|(w, _)| w),
                        demonstrative: p.demonstrative,
                        possessor: p.possessor.map(Box::new),
                        relative: rel.clone(),
                        case: p.case.or(n.case.filter(|c| *c == "dat")),
                    });
                }
                _ => {}
            }
        }
        close(&mut cur, &mut out);
        out
    }
}

/// Read `text` in `lang` against the lexicon.
pub fn analyze(lang: SourceLang, idx: &GlossIndex, text: &str) -> SrcSentence {
    Pass { an: lang.analyzer(), idx }.sentence(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn se_and_ze_plurals_and_verbs_reach_their_lemma() {
        // 3.26 (audit C12)
        let n: Vec<String> = English.nouns("houses").into_iter().map(|f| f.lemma).collect();
        assert!(n.contains(&"house".to_string()), "{n:?}");
        let n: Vec<String> = English.nouns("boxes").into_iter().map(|f| f.lemma).collect();
        assert!(n.contains(&"box".to_string()), "{n:?}");
        let v: Vec<String> = English.verbs("rises").into_iter().map(|f| f.lemma).collect();
        assert!(v.contains(&"rise".to_string()), "{v:?}");
    }
    use crate::language_entry::DictionaryEntry;

    fn idx(entries: &[(&str, &str, &str)]) -> GlossIndex {
        let e: Vec<DictionaryEntry> = entries
            .iter()
            .map(|(w, p, t)| DictionaryEntry { word: w.to_string(), pos: p.to_string(), translation: t.to_string(), ..Default::default() })
            .collect();
        GlossIndex::build(&e)
    }

    fn simple(s: SrcSentence) -> SrcClause {
        match s {
            SrcSentence::Simple(c) => c,
            other => panic!("not simple: {other:?}"),
        }
    }

    #[test]
    fn english_reads_tense_recipient_oblique_and_possessor() {
        let i = idx(&[("kira", "noun", "bird"), ("nami", "verb", "to see"), ("pata", "noun", "stone"), ("tiku", "noun", "child"),
            ("sola", "verb", "to give"), ("muru", "noun", "river"), ("mira", "adjective", "bright"), ("dasu", "adjective", "big"),
            ("susa", "verb", "to sleep")]);
        let c = simple(analyze(SourceLang::En, &i, "the bird saw the stone in the river"));
        assert_eq!(c.verb.as_deref(), Some("see"));
        assert_eq!(c.tense.as_deref(), Some("pst"));
        assert_eq!(c.subject.as_ref().map(|s| s.head.as_str()), Some("bird"));
        assert_eq!(c.object.as_ref().map(|s| s.head.as_str()), Some("stone"));
        assert_eq!(c.obliques.len(), 1);
        assert_eq!((c.obliques[0].relation.as_str(), c.obliques[0].np.head.as_str()), ("loc", "river"));

        let c = simple(analyze(SourceLang::En, &i, "the bird gave the child the stone"));
        assert_eq!(c.indirect.as_ref().map(|s| s.head.as_str()), Some("child"));
        assert_eq!(c.object.as_ref().map(|s| s.head.as_str()), Some("stone"));
        let c = simple(analyze(SourceLang::En, &i, "the bird will give the stone to the child"));
        assert_eq!(c.tense.as_deref(), Some("fut"));
        assert_eq!(c.indirect.as_ref().map(|s| s.head.as_str()), Some("child"));
        assert_eq!(c.object.as_ref().map(|s| s.head.as_str()), Some("stone"));

        let c = simple(analyze(SourceLang::En, &i, "the child's bird sees the two big bright stones"));
        let s = c.subject.unwrap();
        assert_eq!((s.head.as_str(), s.possessor.map(|p| p.head)), ("bird", Some("child".to_string())));
        let o = c.object.unwrap();
        assert_eq!(o.adjectives, vec!["big".to_string(), "bright".to_string()]);
        assert_eq!((o.numeral.as_deref(), o.number.as_str()), (Some("two"), "pl"));
        let c = simple(analyze(SourceLang::En, &i, "the bird of the child sleeps"));
        assert_eq!(c.subject.unwrap().possessor.map(|p| p.head), Some("child".to_string()));
    }

    #[test]
    fn english_reads_relative_complement_and_coordinate() {
        let i = idx(&[("kira", "noun", "bird"), ("nami", "verb", "to see"), ("pata", "noun", "stone"), ("susa", "verb", "to sleep"),
            ("tira", "verb", "to know"), ("muru", "noun", "river"), ("tasa", "verb", "to fall")]);
        let c = simple(analyze(SourceLang::En, &i, "the bird that sees the stone sleeps"));
        assert_eq!(c.verb.as_deref(), Some("sleep"));
        let rel = c.subject.unwrap().relative.unwrap();
        assert!(rel.head_is_subject);
        assert_eq!((rel.verb.as_str(), rel.other.as_deref()), ("see", Some("stone")));
        let c = simple(analyze(SourceLang::En, &i, "the stone that the bird sees falls"));
        let rel = c.subject.unwrap().relative.unwrap();
        assert!(!rel.head_is_subject);
        assert_eq!(rel.other.as_deref(), Some("bird"));
        match analyze(SourceLang::En, &i, "I know that the bird sees the stone") {
            SrcSentence::Complement { matrix, complement, .. } => {
                assert_eq!((matrix.person.as_str(), matrix.verb.as_deref()), ("1", Some("know")));
                assert_eq!(complement.object.map(|o| o.head), Some("stone".to_string()));
            }
            other => panic!("{other:?}"),
        }
        match analyze(SourceLang::En, &i, "the bird sees the stone and the river falls") {
            SrcSentence::Coordinated { clauses, kind, .. } => {
                assert_eq!(kind, "and");
                assert_eq!(clauses.len(), 2);
                assert_eq!(clauses[1].subject.as_ref().map(|s| s.head.as_str()), Some("river"));
            }
            other => panic!("{other:?}"),
        }
        // A shared subject carries into the second conjunct.
        match analyze(SourceLang::En, &i, "the bird sees the stone but sleeps") {
            SrcSentence::Coordinated { clauses, kind, .. } => {
                assert_eq!(kind, "but");
                assert_eq!(clauses[1].subject.as_ref().map(|s| s.head.as_str()), Some("bird"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_four_other_languages_read_the_same_clause() {
        let ru = idx(&[("kira", "noun", "птица"), ("nami", "verb", "видеть"), ("pata", "noun", "камень"), ("tiku", "noun", "мальчик"), ("sola", "verb", "дать")]);
        let c = simple(analyze(SourceLang::Ru, &ru, "птица не видит камень"));
        assert!(c.negated);
        assert_eq!((c.subject.unwrap().head.as_str(), c.verb.as_deref(), c.object.unwrap().head.as_str()), ("птица", Some("видеть"), "камень"));
        let c = simple(analyze(SourceLang::Ru, &ru, "птица видела камень"));
        assert_eq!(c.tense.as_deref(), Some("pst"));
        let c = simple(analyze(SourceLang::Ru, &ru, "видит ли птица камень"));
        assert!(c.question);
        assert_eq!((c.subject.unwrap().head.as_str(), c.object.unwrap().head.as_str()), ("птица", "камень"));
        let c = simple(analyze(SourceLang::Ru, &ru, "птица дала мальчику камень"));
        assert_eq!((c.indirect.unwrap().head.as_str(), c.object.unwrap().head.as_str()), ("мальчик", "камень"));

        let de = idx(&[("kira", "noun", "vogel"), ("nami", "verb", "sehen"), ("pata", "noun", "stein"), ("tiku", "noun", "kind"), ("sola", "verb", "geben")]);
        let c = simple(analyze(SourceLang::De, &de, "der Vogel sieht den Stein nicht"));
        assert!(c.negated);
        assert_eq!((c.subject.unwrap().head.as_str(), c.verb.as_deref(), c.object.unwrap().head.as_str()), ("vogel", Some("sehen"), "stein"));
        let c = simple(analyze(SourceLang::De, &de, "der Vogel hat den Stein gesehen"));
        assert_eq!((c.tense.as_deref(), c.aspect.as_deref()), (Some("prs"), Some("prf")));
        assert_eq!(c.object.unwrap().head, "stein");
        let c = simple(analyze(SourceLang::De, &de, "der Vogel gab dem Kind den Stein"));
        assert_eq!((c.indirect.unwrap().head.as_str(), c.object.unwrap().head.as_str()), ("kind", "stein"));

        let fr = idx(&[("kira", "noun", "oiseau"), ("nami", "verb", "voir"), ("pata", "noun", "pierre"), ("mira", "adjective", "blanc")]);
        let c = simple(analyze(SourceLang::Fr, &fr, "l'oiseau blanc ne voit pas la pierre"));
        assert!(c.negated);
        let s = c.subject.unwrap();
        assert_eq!((s.head.as_str(), s.adjectives.clone()), ("oiseau", vec!["blanc".to_string()]));
        assert_eq!(c.object.unwrap().head, "pierre");
        let c = simple(analyze(SourceLang::Fr, &fr, "est-ce que l'oiseau voit la pierre"));
        assert!(c.question);
        let c = simple(analyze(SourceLang::Fr, &fr, "l'oiseau a vu la pierre"));
        assert_eq!(c.tense.as_deref(), Some("pst"));

        let es = idx(&[("kira", "noun", "pájaro"), ("nami", "verb", "ver"), ("pata", "noun", "piedra"), ("tiku", "noun", "niño"), ("sola", "verb", "dar")]);
        let c = simple(analyze(SourceLang::Es, &es, "el pájaro no ve la piedra"));
        assert!(c.negated);
        assert_eq!((c.subject.unwrap().head.as_str(), c.object.unwrap().head.as_str()), ("pájaro", "piedra"));
        let c = simple(analyze(SourceLang::Es, &es, "el pájaro dio la piedra al niño"));
        assert_eq!(c.tense.as_deref(), Some("pst"));
        assert_eq!((c.indirect.unwrap().head.as_str(), c.object.unwrap().head.as_str()), ("niño", "piedra"));
        let c = simple(analyze(SourceLang::Es, &es, "el pájaro va a ver la piedra"));
        assert_eq!(c.tense.as_deref(), Some("fut"));
        assert_eq!(c.object.unwrap().head, "piedra");
    }

    #[test]
    fn detection_reads_the_script_then_the_project_language() {
        assert_eq!(SourceLang::detect("птица видит", "en"), SourceLang::Ru);
        assert_eq!(SourceLang::detect("der Vogel", "de"), SourceLang::De);
        assert_eq!(SourceLang::detect("the bird", "english"), SourceLang::En);
        assert_eq!(SourceLang::detect("the bird", "japanese"), SourceLang::En);
        assert_eq!(SourceLang::from_label("Français"), Some(SourceLang::Fr));
    }
}
