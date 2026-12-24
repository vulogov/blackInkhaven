//! LANG-3 — translation (RFC `Documentation/PROPOSALS/LANG-3_PLAN.md`).
//!
//! The three-tier translation stack. This module currently implements **Tier 1**
//! — the pure-Rust, deterministic *rule-based* spine (RBMT) — which is the only
//! tier that needs no downloaded model and works fully offline. The neural tiers
//! (per-language fine-tuned NMT, optional tiny-LLM resolver) and the routing /
//! merge layer that chooses between them arrive in later phases; the [`Tier`]
//! enum already names them so the public surface is stable.
//!
//! **Why RBMT is feasible for a conlang** (and not for an arbitrary natural
//! language): a LANG-1 language carries a complete formal description — a
//! phoneme inventory, a morphology spec, typological grammar tags, and a lexicon
//! whose every headword records an English gloss. So translation is mostly
//! *orchestration* over the LANG-1 engines:
//!
//! 1. A [`source::SourceAnalyzer`] (English, Russian, German, French or
//!    Spanish, 3.26 LP-I) recovers the clause from the source: verb
//!    categories, arguments, obliques, possessors and one level of
//!    subordination or coordination.
//! 2. [`lexmap`] maps each source lemma to a conlang headword by its gloss.
//! 3. [`crate::conlang::syntax::assemble`] does the heavy lifting already built
//!    for LANG-1 — ordering by `word_order`, case-marking by `alignment`,
//!    inflecting via the morphology spec, running agreement, and applying
//!    allophony — so the translator reuses it wholesale rather than reimplements
//!    word order, case, and inflection.
//!
//! Every output carries a per-constituent [`TraceEntry`] (which lexicon entry,
//! what decision, what confidence) and a list of any English words the lexicon
//! could not cover, so the result is always inspectable and honest.

pub mod corpus;
pub mod english;
pub mod eval;
pub mod export;
pub mod lexmap;
pub mod memory;
pub mod reverse;
pub mod source;

use std::collections::BTreeMap;

use crate::conlang::syntax::{self, Clause, ComplementSentence, NounPhrase, Oblique, RelativeClause, Word};
use crate::conlang::types::grammar::GrammarSpec;
use crate::conlang::types::morphology::Morphology;
use crate::conlang::types::variety::Variety;
use crate::conlang::Phonology;
use crate::language_entry::DictionaryEntry;

use lexmap::{GlossIndex, Mapping, PosHint};
use source::{SourceLang, SrcClause, SrcNp, SrcSentence};

/// Which tier produced a translation. Only Tier 1 (the rule-based spine) exists
/// today; the neural tiers (`Nmt`, a per-language fine-tuned model) and the
/// optional tiny-LLM `Resolver` get their variants when those phases land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// The rule-based spine (this module).
    Rbmt,
}

impl Tier {
    /// A short human label.
    pub fn label(self) -> &'static str {
        match self {
            Tier::Rbmt => "Tier 1 RBMT",
        }
    }
}

/// The decision that produced one target constituent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Mapped to a lexicon headword by its gloss.
    LexiconLookup { word: String, pos: String },
    /// No lexicon entry carries this meaning; the source word was passed through
    /// marked (`«word»`) and listed in [`Translation::unresolved`].
    Untranslatable,
}

/// An alternative rendering the author can choose instead of the primary — a
/// rule-based output displaced by a translation-memory hit, or a near-match
/// retrieved from memory. The merge layer never silently picks; it surfaces
/// these.
#[derive(Debug, Clone, PartialEq)]
pub struct Alternative {
    /// The alternative conlang surface.
    pub text: String,
    /// Where it came from (`"rbmt"` / `"translation-memory"`).
    pub source: &'static str,
    /// `0.0..=1.0`.
    pub confidence: f32,
    /// Why it is offered.
    pub rationale: String,
}

/// A per-constituent record of how the source became the target.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceEntry {
    /// The English lemma.
    pub source: String,
    /// The constituent's role: `"subject"`, `"verb"`, `"object"`,
    /// `"recipient"`, `"oblique"`, `"possessor"`, `"adjective"`, … .
    pub role: &'static str,
    /// The conlang root chosen (before inflection).
    pub target: String,
    pub decision: Decision,
    /// `0.0..=1.0`.
    pub confidence: f32,
}

/// A finished translation.
#[derive(Debug, Clone)]
pub struct Translation {
    /// The English source.
    pub source: String,
    /// The conlang surface string.
    pub target: String,
    /// `(surface, gloss)` for each rendered word, for an interlinear display.
    pub words: Vec<(String, String)>,
    /// A literal back-rendering in subject–verb–object order.
    pub literal: String,
    /// Aggregate confidence over the content words, `0.0..=1.0`.
    pub confidence: f32,
    /// The per-constituent decision trace.
    pub trace: Vec<TraceEntry>,
    /// English content words the lexicon could not cover (candidates for
    /// coining or for `add-word`).
    pub unresolved: Vec<String>,
    /// Alternative renderings the author may pick instead (from the translation
    /// memory). Empty unless the merge layer surfaced any.
    pub alternatives: Vec<Alternative>,
    /// Which tier produced this.
    pub tier: Tier,
    /// 3.26 LP-I — the language the source was read in.
    pub source_language: SourceLang,
    /// 3.26 LP-I — the variety the target was rendered in, if any.
    pub variety: Option<String>,
}

/// 3.26 LP-I — how to translate: the source language (detected when
/// `None`: Cyrillic is Russian, anything else English) and an optional
/// variety to render the result in.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options<'a> {
    pub source: Option<SourceLang>,
    pub variety: Option<&'a Variety>,
}

/// Resolve one English lemma to a conlang root, returning the root, the
/// decision, and a confidence. An unmapped word is marked `«lemma»`.
fn resolve(idx: &GlossIndex, lemma: &str, hint: PosHint) -> (String, Decision, f32) {
    match idx.map(lemma, hint) {
        Mapping::Found { word, pos } => {
            let decision = Decision::LexiconLookup { word: word.clone(), pos };
            (word, decision, 0.9)
        }
        Mapping::Missing => (format!("«{lemma}»"), Decision::Untranslatable, 0.2),
    }
}

/// 3.26 LP-I — the English equivalents a function word's gloss may be
/// written with, by relation, after the source word itself.
fn relation_glosses(relation: &str) -> &'static [&'static str] {
    match relation {
        "loc" => &["in", "at", "on", "loc", "locative"],
        "ins" => &["with", "by", "ins", "instrumental"],
        "com" => &["with", "com", "comitative"],
        "abl" => &["from", "abl", "ablative"],
        "all" => &["towards", "into", "all", "allative"],
        "temp" => &["during", "when", "before", "after", "temp"],
        "dat" => &["dat", "dative"],
        _ => &[],
    }
}

/// `to see` and `see` name the same concept.
fn concept(s: &str) -> String {
    s.trim().to_lowercase().trim_start_matches("to ").trim().to_string()
}

/// Maps one source sentence onto the conlang's lexicon, recording the trace.
struct Mapper<'a> {
    idx: &'a GlossIndex,
    variety: Option<&'a Variety>,
    trace: &'a mut Vec<TraceEntry>,
    unresolved: &'a mut Vec<String>,
    /// The variety's suppletive words used, so its sound changes skip them.
    overridden: Vec<String>,
    /// Whether the language marks tense (else the unmarked present is dropped).
    marks_tense: bool,
}

impl Mapper<'_> {
    /// One content word: a headword, or `«lemma»` and listed as unresolved.
    fn content(&mut self, lemma: &str, hint: PosHint, role: &'static str) -> Word {
        let (mut root, decision, conf) = resolve(self.idx, lemma, hint);
        if matches!(decision, Decision::Untranslatable) {
            self.unresolved.push(lemma.to_string());
        } else if let Some(v) = self.variety
            && let Some((_, over)) = v.lexicon.iter().find(|(k, _)| concept(k) == concept(lemma))
        {
            // The variety's own word for the concept (suppletive).
            root = over.clone();
            self.overridden.push(over.clone());
        }
        self.trace.push(TraceEntry { source: lemma.to_string(), role, target: root.clone(), decision, confidence: conf });
        Word { root, gloss: lemma.to_string() }
    }

    /// A grammatical function word: the lexicon's entry whose whole gloss is
    /// the source word or one of `glosses`, traced; `None` when there is none.
    fn function(&mut self, src: &str, glosses: &[&str], role: &'static str, label: &str) -> Option<Word> {
        let mut all: Vec<&str> = Vec::new();
        if !src.trim().is_empty() {
            all.push(src);
        }
        all.extend_from_slice(glosses);
        self.idx.function_word(&all).map(|w| {
            self.trace.push(TraceEntry {
                source: if src.is_empty() { label.to_string() } else { src.to_string() },
                role,
                target: w.clone(),
                decision: Decision::LexiconLookup { word: w.clone(), pos: "particle".into() },
                confidence: 0.9,
            });
            Word { root: w, gloss: label.to_string() }
        })
    }

    fn np(&mut self, np: &SrcNp, role: &'static str) -> NounPhrase {
        let head = self.content(&np.head, PosHint::Noun, role);
        let adjectives = np.adjectives.iter().map(|a| self.content(a, PosHint::Adjective, "adjective")).collect();
        let numeral = np.numeral.as_ref().map(|n| self.content(n, PosHint::Adjective, "numeral"));
        let demonstrative = np
            .demonstrative
            .as_ref()
            .map(|d| self.function(d, &["this", "that", "dem"], "demonstrative", d).unwrap_or_else(|| self.content(d, PosHint::Adjective, "demonstrative")));
        let possessor = np.possessor.as_ref().map(|p| Box::new(self.np(p, "possessor")));
        let relative = np.relative.as_ref().map(|r| {
            let verb = self.content(&r.verb, PosHint::Verb, "relative verb");
            let other = r.other.as_ref().map(|o| self.content(o, PosHint::Noun, "relative argument"));
            let relativizer = self.function(&r.word, &["that", "which", "who", "rel"], "relativizer", "REL");
            let negator = if r.negated { self.function("", lexmap::NEGATOR_GLOSSES, "negation", "NEG") } else { None };
            Box::new(RelativeClause {
                head_is_subject: r.head_is_subject,
                verb,
                other,
                relativizer,
                noun_paradigm: "noun".into(),
                verb_paradigm: "verb".into(),
                tense: r.tense.clone().filter(|t| self.marks_tense || t != "prs"),
                negated: r.negated,
                negator,
            })
        });
        NounPhrase { head, number: np.number.clone(), adjectives, numeral, demonstrative, possessor, relative }
    }

    /// One source clause as a syntax clause.
    fn clause(&mut self, c: &SrcClause) -> Clause {
        let subject = c.subject.as_ref().map(|np| self.np(np, "subject"));
        let verb = c.verb.as_ref().map(|v| self.content(v, PosHint::Verb, "verb"));
        let indirect_object = c.indirect.as_ref().map(|np| self.np(np, "recipient"));
        let object = c.object.as_ref().map(|np| self.np(np, "object"));
        let obliques = c
            .obliques
            .iter()
            .map(|o| {
                let np = self.np(&o.np, "oblique");
                let adposition = self.function(&o.prep, relation_glosses(&o.relation), "adposition", &o.prep);
                Oblique { relation: o.relation.clone(), np, adposition }
            })
            .collect();
        let has_verb = verb.is_some();
        let negator = if c.negated && has_verb { self.function(&c.neg_word, lexmap::NEGATOR_GLOSSES, "negation", "NEG") } else { None };
        let question_particle = if c.question && has_verb { self.function("", lexmap::QUESTION_GLOSSES, "question", "Q") } else { None };
        let verb_number = if c.subject.is_none() { c.number.clone() } else { String::new() };
        Clause {
            subject,
            verb,
            verb_person: c.person.clone(),
            verb_number,
            object,
            indirect_object,
            obliques,
            tense: c.tense.clone().filter(|t| self.marks_tense || t != "prs"),
            aspect: c.aspect.clone(),
            mood: c.mood.clone(),
            evidential: c.evidential.clone(),
            noun_paradigm: "noun".into(),
            verb_paradigm: "verb".into(),
            negated: c.negated,
            negator,
            question: c.question,
            question_particle,
        }
    }
}

/// One clause of a multi-sentence input (LB-7): its text, the terminator run
/// that closed it (`.`, `!`, `?` — possibly several, empty when none), and
/// the whitespace that followed it (`" "` or `"\n"`, so a paragraph's line
/// breaks survive; empty after the last clause).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClauseSpan {
    pub text: String,
    pub terminator: String,
    pub joiner: String,
}

fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?')
}

/// Split input into clauses on sentence terminators (`.`, `!`, `?`) and line
/// breaks, keeping each clause's own punctuation so a translation can be
/// re-joined in the source's shape. A `.` between two alphanumerics (`3.5`,
/// `e.g`) is not a terminator; punctuation with no text before it (`...` at
/// the start) is glued to the previous clause or dropped. Whitespace-only
/// input yields no clauses.
pub fn split_clauses(text: &str) -> Vec<ClauseSpan> {
    fn flush(out: &mut Vec<ClauseSpan>, cur: &mut String, terminator: String, joiner: String) {
        let t = cur.trim();
        if !t.is_empty() {
            out.push(ClauseSpan { text: t.to_string(), terminator, joiner });
        } else if let Some(last) = out.last_mut() {
            last.terminator.push_str(&terminator);
            if !joiner.is_empty() {
                last.joiner = joiner;
            }
        }
        cur.clear();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let inner_dot = c == '.'
            && i > 0
            && chars[i - 1].is_alphanumeric()
            && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
        if is_terminator(c) && !inner_dot {
            let mut term = String::new();
            while i < chars.len() && is_terminator(chars[i]) {
                term.push(chars[i]);
                i += 1;
            }
            let mut joiner = String::new();
            while i < chars.len() && chars[i].is_whitespace() {
                if chars[i] == '\n' {
                    joiner = "\n".to_string();
                } else if joiner.is_empty() {
                    joiner = " ".to_string();
                }
                i += 1;
            }
            if i >= chars.len() {
                joiner.clear();
            }
            flush(&mut out, &mut cur, term, joiner);
        } else if c == '\n' {
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            let joiner = if i >= chars.len() { String::new() } else { "\n".to_string() };
            flush(&mut out, &mut cur, String::new(), joiner);
        } else {
            cur.push(c);
            i += 1;
        }
    }
    flush(&mut out, &mut cur, String::new(), String::new());
    out
}

/// Re-join per-clause renderings in the source's shape: each rendering,
/// then its clause's terminator and the whitespace that followed it.
pub fn join_clauses(rendered: &[String], spans: &[ClauseSpan]) -> String {
    let mut out = String::new();
    for (r, span) in rendered.iter().zip(spans) {
        out.push_str(r);
        out.push_str(&span.terminator);
        out.push_str(&span.joiner);
    }
    out.trim_end().to_string()
}

/// A rendered clause: surface, interlinear words, literal reading, and the
/// mean confidence of its constituents.
struct RenderedClause {
    surface: String,
    words: Vec<(String, String)>,
    literal: String,
    confidence: f32,
}

/// Translate one clause (no sentence terminators inside), appending its
/// decisions to `trace` / `unresolved`.
#[allow(clippy::too_many_arguments)]
fn translate_clause(
    idx: &GlossIndex,
    phon: &Phonology,
    morph: &Morphology,
    spec: &GrammarSpec,
    lang: SourceLang,
    variety: Option<&Variety>,
    text: &str,
    terminator: &str,
    trace: &mut Vec<TraceEntry>,
    unresolved: &mut Vec<String>,
) -> RenderedClause {
    let mut parse = source::analyze(lang, idx, text);
    // The splitter took the `?` off the clause text; it still marks a question.
    if terminator.contains('?') {
        match &mut parse {
            SrcSentence::Simple(c) => c.question = true,
            SrcSentence::Coordinated { clauses, .. } => clauses.iter_mut().for_each(|c| c.question = true),
            SrcSentence::Complement { complement, .. } => complement.question = true,
        }
    }
    let first = trace.len();
    let marks_tense = spec.verb_feature("tense").is_some()
        || spec.grammar.get("tense").is_some_and(|t| !t.trim().is_empty() && !t.trim().eq_ignore_ascii_case("none"));
    let mut m = Mapper { idx, variety, trace, unresolved, overridden: Vec::new(), marks_tense };

    let mut rendered = match &parse {
        SrcSentence::Simple(c) => syntax::assemble_in(phon, morph, spec, &m.clause(c)),
        SrcSentence::Coordinated { clauses, conj, kind } => {
            let parts: Vec<syntax::RenderedClause> =
                clauses.iter().map(|c| syntax::assemble_in(phon, morph, spec, &m.clause(c))).collect();
            let conjunction = m.function(conj, &[kind], "conjunction", kind);
            let mut r = syntax::coordinate(&parts, conjunction.as_ref());
            // Each conjunct closed its own question; keep one mark at the end.
            if clauses.iter().any(|c| c.question) {
                r.surface = r.surface.replace("? ", " ");
            }
            r
        }
        SrcSentence::Complement { matrix, comp, complement } => {
            let mc = m.clause(matrix);
            let comp_clause = m.clause(complement);
            let complementizer = m.function(comp, &["that", "comp"], "complementizer", "COMP");
            let cs = ComplementSentence {
                matrix_subject: mc.subject.as_ref().map(|s| s.head.clone()),
                matrix_verb: mc.verb.clone().unwrap_or_default(),
                matrix_person: mc.verb_person.clone(),
                matrix_number: if mc.verb_number.is_empty() { "sg".into() } else { mc.verb_number.clone() },
                complementizer,
                complement: comp_clause,
                noun_paradigm: "noun".into(),
                verb_paradigm: "verb".into(),
                matrix_tense: mc.tense.clone(),
                matrix_negated: mc.negated,
                matrix_negator: mc.negator.clone(),
            };
            let mut r = syntax::complement_in(phon, morph, spec, &cs);
            if complement.question {
                r.surface.push('?');
            }
            r
        }
    };
    let overridden = std::mem::take(&mut m.overridden);
    let question = match &parse {
        SrcSentence::Simple(c) => c.question,
        SrcSentence::Coordinated { clauses, .. } => clauses.iter().any(|c| c.question),
        SrcSentence::Complement { complement, .. } => complement.question,
    };
    // `assemble` closes a question with `?`; the source's own terminator is
    // re-attached by `join_clauses`, so drop it here rather than doubling it.
    if question {
        for s in [&mut rendered.surface, &mut rendered.literal] {
            if s.ends_with('?') {
                s.pop();
            }
        }
    }
    // 3.26 LP-I — into a variety: its sound changes over every word but its
    // own suppletive ones.
    if let Some(v) = variety {
        for (w, _) in rendered.words.iter_mut() {
            // 3.26 (audit C22) — an override protects its own word and its
            // inflections, not every word that merely contains two letters
            // of it (`ka` froze `kata`, `aka`, …).
            if !overridden.iter().any(|o| w == o || (o.chars().count() >= 3 && w.contains(o.as_str()))) {
                *w = crate::conlang::variety::render_form(phon, v, w);
            }
        }
        rendered.surface = rendered.words.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>().join(" ");
    }
    let own = &trace[first..];
    if rendered.surface.trim().is_empty() || own.is_empty() {
        // Nothing the analyser could place (an interjection, a stray
        // function word): keep the clause visible and marked rather than
        // letting it vanish from the output.
        let marked = format!("«{text}»");
        unresolved.push(text.to_string());
        trace.push(TraceEntry {
            source: text.to_string(),
            role: "clause",
            target: marked.clone(),
            decision: Decision::Untranslatable,
            confidence: 0.2,
        });
        return RenderedClause {
            surface: marked.clone(),
            words: vec![(marked.clone(), text.to_string())],
            literal: marked,
            confidence: 0.2,
        };
    }
    let confidence = own.iter().map(|t| t.confidence).sum::<f32>() / own.len() as f32;
    RenderedClause {
        surface: rendered.surface,
        words: rendered.words,
        literal: rendered.literal,
        confidence,
    }
}

/// **Tier 1 (RBMT).** Translate English into the conlang deterministically,
/// reusing the LANG-1 syntax engine for ordering, case, inflection, and
/// agreement. `phon` / `morph` / `typology` describe the language; `entries`
/// are its dictionary.
///
/// Multi-sentence input is split on `.` / `!` / `?` and line breaks
/// ([`split_clauses`]); each clause is translated on its own and the
/// renderings are re-joined with the source punctuation. The reported
/// confidence is the **minimum** over the clauses, so one untranslatable
/// sentence is not averaged away by its neighbours (LB-7).
pub fn translate(
    phon: &Phonology,
    morph: &Morphology,
    typology: &BTreeMap<String, String>,
    entries: &[DictionaryEntry],
    text: &str,
) -> Translation {
    translate_with(&GlossIndex::build(entries), phon, morph, typology, text)
}

/// [`translate`] with a prebuilt gloss index (3.18 LI-2) — the
/// `LanguageModel`'s, or one built once for a batch of sentences.
pub fn translate_with(
    idx: &GlossIndex,
    phon: &Phonology,
    morph: &Morphology,
    typology: &BTreeMap<String, String>,
    text: &str,
) -> Translation {
    translate_in(idx, phon, morph, &GrammarSpec::of_typology(typology), text, &Options::default())
}

/// 3.26 LP-I — translate against the whole Grammar chapter, from a chosen
/// (or detected) source language, optionally into a variety.
pub fn translate_in(
    idx: &GlossIndex,
    phon: &Phonology,
    morph: &Morphology,
    spec: &GrammarSpec,
    text: &str,
    opts: &Options<'_>,
) -> Translation {
    let lang = opts.source.unwrap_or_else(|| SourceLang::detect(text, "en"));
    let perf = crate::store::perf_trace_enabled();
    let t0 = std::time::Instant::now();
    let spans = split_clauses(text);

    let mut trace: Vec<TraceEntry> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    let mut surfaces: Vec<String> = Vec::new();
    let mut literals: Vec<String> = Vec::new();
    let mut words: Vec<(String, String)> = Vec::new();
    let mut confidence: Option<f32> = None;

    for span in &spans {
        let r = translate_clause(
            idx,
            phon,
            morph,
            spec,
            lang,
            opts.variety,
            &span.text,
            &span.terminator,
            &mut trace,
            &mut unresolved,
        );
        surfaces.push(r.surface);
        literals.push(r.literal);
        words.extend(r.words);
        confidence = Some(confidence.map_or(r.confidence, |c| c.min(r.confidence)));
    }
    crate::store::perf_mark(perf, "conlang.translate", t0.elapsed());

    Translation {
        source: text.to_string(),
        target: join_clauses(&surfaces, &spans),
        words,
        literal: join_clauses(&literals, &spans),
        confidence: confidence.unwrap_or(0.0),
        trace,
        unresolved,
        alternatives: Vec::new(),
        tier: Tier::Rbmt,
        source_language: lang,
        variety: opts.variety.map(|v| v.id.clone()),
    }
}

/// **Tier 2 (retrieval).** Layer a translation memory over a rule-based
/// translation: an *exact* remembered translation (an author-confirmed pair)
/// replaces the rule-based primary, which is kept as an alternative; a *near*
/// match (semantic when `query_embedding` is supplied and the memory is
/// embedded, else lexical) is surfaced as an alternative for the author to pick.
/// A miss leaves the rule-based output untouched. The memory never silently
/// overrides without keeping the rule-based reading visible — and the retrieval
/// strategy is entirely inside [`memory::TranslationMemory::best`], so this merge
/// policy is unchanged whether the match was lexical or semantic.
pub fn apply_memory(
    mut t: Translation,
    mem: &memory::TranslationMemory,
    query_embedding: Option<&[f32]>,
) -> Translation {
    match mem.best(&t.source, query_embedding) {
        memory::MemoryHit::Exact { conlang } => {
            if conlang != t.target {
                t.alternatives.insert(
                    0,
                    Alternative {
                        text: t.target.clone(),
                        source: "rbmt",
                        confidence: t.confidence,
                        rationale: "rule-based".to_string(),
                    },
                );
                t.target = conlang;
            }
            t.confidence = t.confidence.max(0.99);
        }
        memory::MemoryHit::Fuzzy { conlang, score, english } => {
            t.alternatives.push(Alternative {
                text: conlang,
                source: "translation-memory",
                confidence: score,
                rationale: format!("translation memory · {:.0}% match to \"{english}\"", score * 100.0),
            });
        }
        memory::MemoryHit::None => {}
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conlang::types::morphology::Morphology;

    fn entry(word: &str, pos: &str, translation: &str) -> DictionaryEntry {
        DictionaryEntry {
            word: word.into(),
            pos: pos.into(),
            translation: translation.into(),
            ..Default::default()
        }
    }

    fn lexicon() -> Vec<DictionaryEntry> {
        vec![
            entry("kira", "noun", "bird"),
            entry("nami", "verb", "to see"),
            entry("pata", "noun", "stone"),
        ]
    }

    #[test]
    fn translates_a_simple_svo_sentence() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "svo".to_string());
        let entries = lexicon();

        let t = translate(&phon, &morph, &typ, &entries, "the bird sees the stone");
        // All three content words resolved.
        assert!(t.unresolved.is_empty());
        assert_eq!(t.trace.len(), 3);
        // SVO order: the conlang roots appear subject, verb, object.
        assert_eq!(t.target, "kira nami pata");
        assert!(t.confidence > 0.8);
    }

    #[test]
    fn sov_order_is_respected() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "sov".to_string());
        let entries = lexicon();

        let t = translate(&phon, &morph, &typ, &entries, "the bird sees the stone");
        // SOV: subject, object, verb.
        assert_eq!(t.target, "kira pata nami");
    }

    #[test]
    fn recovers_and_places_an_adjective() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "svo".to_string());
        let mut entries = lexicon();
        entries.push(entry("mira", "adjective", "bright"));

        let t = translate(&phon, &morph, &typ, &entries, "the bright bird sees the stone");
        assert!(t.unresolved.is_empty(), "all words resolved: {:?}", t.unresolved);
        // Adjective before noun (default), then verb, then object.
        assert_eq!(t.target, "mira kira nami pata");
        // Four constituents traced: subject head, its adjective, verb, object.
        assert_eq!(t.trace.len(), 4);
    }

    #[test]
    fn memory_overrides_with_rbmt_as_alternative() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "svo".to_string());
        let entries = lexicon();

        let t = translate(&phon, &morph, &typ, &entries, "the bird sees the stone");
        assert_eq!(t.target, "kira nami pata");

        // An author-confirmed correction in the memory.
        let mut mem = memory::TranslationMemory::default();
        mem.add("the bird sees the stone", "kira pata-corrected nami");
        let t2 = apply_memory(t, &mem, None);
        assert_eq!(t2.target, "kira pata-corrected nami");
        // The rule-based reading is kept as an alternative, not discarded.
        assert_eq!(t2.alternatives.len(), 1);
        assert_eq!(t2.alternatives[0].text, "kira nami pata");
        assert!(t2.confidence > 0.98);
    }

    #[test]
    fn two_sentences_translate_in_order_with_their_punctuation() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "svo".to_string());
        let entries = lexicon();

        let t = translate(&phon, &morph, &typ, &entries, "the bird sees the stone. the stone sees the bird!");
        assert_eq!(t.target, "kira nami pata. pata nami kira!");
        assert_eq!(t.trace.len(), 6);
        assert!(t.unresolved.is_empty());
        assert!(t.confidence > 0.8);
        // A line break between sentences is kept as a line break.
        let t = translate(&phon, &morph, &typ, &entries, "the bird sees the stone\nthe stone sees the bird");
        assert_eq!(t.target, "kira nami pata\npata nami kira");
    }

    #[test]
    fn an_untranslatable_clause_is_kept_and_sets_the_confidence() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "svo".to_string());
        let entries = lexicon();

        // The first sentence used to be dropped and the confidence reported high.
        let t = translate(&phon, &morph, &typ, &entries, "the dragon. the bird sees the stone");
        assert_eq!(t.target, "«dragon». kira nami pata");
        assert_eq!(t.unresolved, vec!["dragon".to_string()]);
        // Minimum over clauses, not the mean: 0.2 for «dragon», 0.9 for the rest.
        assert!((t.confidence - 0.2).abs() < 1e-6, "{}", t.confidence);
        // A clause with nothing the analyser can place keeps its text, marked.
        let t = translate(&phon, &morph, &typ, &entries, "the. the bird sees the stone");
        assert_eq!(t.target, "«the». kira nami pata");
    }

    #[test]
    fn split_clauses_keeps_terminators_and_joiners() {
        let sp = split_clauses("the stone. the river flows");
        assert_eq!(sp.len(), 2);
        assert_eq!((sp[0].text.as_str(), sp[0].terminator.as_str(), sp[0].joiner.as_str()), ("the stone", ".", " "));
        assert_eq!((sp[1].text.as_str(), sp[1].terminator.as_str(), sp[1].joiner.as_str()), ("the river flows", "", ""));
        // Runs of punctuation, trailing punctuation, and newlines.
        let sp = split_clauses("wait... what?!\nnothing.");
        let flat: Vec<(&str, &str, &str)> = sp.iter().map(|s| (s.text.as_str(), s.terminator.as_str(), s.joiner.as_str())).collect();
        assert_eq!(flat, vec![("wait", "...", " "), ("what", "?!", "\n"), ("nothing", ".", "")]);
        // A decimal point is not a terminator; blank input has no clauses.
        assert_eq!(split_clauses("3.5 birds").len(), 1);
        assert!(split_clauses("  \n ").is_empty());
        // Leading punctuation with no text is dropped.
        assert_eq!(split_clauses("... the bird")[0].text, "the bird");
        assert_eq!(join_clauses(&["a".into(), "b".into()], &split_clauses("x. y")), "a. b");
    }

    fn polar_lexicon() -> Vec<DictionaryEntry> {
        let mut e = lexicon();
        e.push(entry("na", "particle", "not"));
        e.push(entry("ka", "particle", "Q"));
        e
    }

    #[test]
    fn negation_runs_the_language_strategy() {
        // LP-G: a negated English clause reaches the generator's negation.
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "svo".to_string());
        typ.insert("negation".to_string(), "particle".to_string());
        let t = translate(&phon, &morph, &typ, &polar_lexicon(), "the bird does not see the stone.");
        assert_eq!(t.target, "kira na nami pata.");
        assert!(t.unresolved.is_empty(), "{:?}", t.unresolved);
        assert!(t.trace.iter().any(|e| e.role == "negation" && e.target == "na"));
        assert!(t.words.iter().any(|(w, g)| w == "na" && g == "NEG"));
        // The literal line uses Leipzig labels, not an English paraphrase.
        assert_eq!(t.literal, "bird NEG see stone.");
        // Affix strategy fuses the negator.
        typ.insert("negation".to_string(), "affix".to_string());
        let t = translate(&phon, &morph, &typ, &polar_lexicon(), "the bird doesn't see the stone");
        assert_eq!(t.target, "kira nanami pata");
        // No negator in the lexicon: the gloss carries NEG, no word is coined.
        typ.insert("negation".to_string(), "particle".to_string());
        let t = translate(&phon, &morph, &typ, &lexicon(), "the bird never sees the stone");
        assert_eq!(t.target, "kira nami pata");
        assert!(t.words.iter().any(|(_, g)| g.starts_with("NEG")));
        assert!(t.unresolved.is_empty());
    }

    #[test]
    fn questions_run_the_language_strategy() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let mut typ = BTreeMap::new();
        typ.insert("word_order".to_string(), "svo".to_string());
        typ.insert("question".to_string(), "particle".to_string());
        // The particle sits at the clause edge; one `?`, the source's.
        let t = translate(&phon, &morph, &typ, &polar_lexicon(), "does the bird see the stone?");
        assert_eq!(t.target, "kira nami pata ka?");
        assert!(t.trace.iter().any(|e| e.role == "question" && e.target == "ka"));
        // Inversion strategy fronts the verb.
        typ.insert("question".to_string(), "word_order".to_string());
        let t = translate(&phon, &morph, &typ, &polar_lexicon(), "the bird sees the stone?");
        assert_eq!(t.target, "nami kira pata?");
        // Negated and interrogative together, in a two-sentence input.
        typ.insert("question".to_string(), "particle".to_string());
        let t = translate(&phon, &morph, &typ, &polar_lexicon(), "the bird sees the stone. doesn't the bird see the stone?");
        assert_eq!(t.target, "kira nami pata. kira na nami pata ka?");
    }

    #[test]
    fn unresolved_words_are_marked_and_listed() {
        let phon = Phonology::default();
        let morph = Morphology::default();
        let typ = BTreeMap::new();
        let entries = lexicon();

        let t = translate(&phon, &morph, &typ, &entries, "the dragon sees the stone");
        assert_eq!(t.unresolved, vec!["dragon".to_string()]);
        assert!(t.target.contains("«dragon»"));
        // Confidence drops with an untranslatable word.
        assert!(t.confidence < 0.8);
    }

    // ── 3.26 LP-I ────────────────────────────────────────────────────────

    fn wide_phon() -> Phonology {
        let body = r#"{ phonemes: [
            { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" }, { ipa: "m", kind: "consonant" },
            { ipa: "n", kind: "consonant" }, { ipa: "r", kind: "consonant" }, { ipa: "s", kind: "consonant" },
            { ipa: "p", kind: "consonant" }, { ipa: "l", kind: "consonant" }, { ipa: "y", kind: "consonant" },
            { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }, { ipa: "u", kind: "vowel" },
            { ipa: "e", kind: "vowel" }, { ipa: "o", kind: "vowel" }
        ] }"#;
        Phonology::from_hjson(body).unwrap().unwrap()
    }

    fn wide_morph() -> Morphology {
        let body = r#"{
            morphemes: [
                { id: "acc", gloss: "ACC", form: "n", position: "suffix" }
                { id: "dat", gloss: "DAT", form: "ki", position: "suffix" }
                { id: "loc", gloss: "LOC", form: "ra", position: "suffix" }
                { id: "gen", gloss: "GEN", form: "su", position: "suffix" }
                { id: "pst", gloss: "PST", form: "ta", position: "suffix" }
            ]
            paradigms: [
                { name: "noun", cells: [
                    { features: { case: "nom" }, morphemes: [] }
                    { features: { case: "acc" }, morphemes: ["acc"] }
                    { features: { case: "dat" }, morphemes: ["dat"] }
                    { features: { case: "loc" }, morphemes: ["loc"] }
                    { features: { case: "gen" }, morphemes: ["gen"] }
                ] }
                { name: "verb", cells: [
                    { features: { tense: "past" }, morphemes: ["pst"] }
                    { features: { tense: "present" }, morphemes: [] }
                ] }
            ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    fn wide_spec() -> GrammarSpec {
        GrammarSpec::from_hjson(r#"{ grammar: { word_order: "svo", tense: "past_present_future", negation: "particle" } }"#)
            .unwrap()
            .unwrap()
    }

    /// The test language's words, glossed in `lang`.
    fn wide_lexicon(lang: &str) -> Vec<DictionaryEntry> {
        let g: [&str; 10] = match lang {
            "ru" => ["птица", "видеть", "камень", "мальчик", "дать", "река", "спать", "знать", "NEG", "и"],
            "de" => ["vogel", "sehen", "stein", "kind", "geben", "fluss", "schlafen", "wissen", "NEG", "und"],
            "fr" => ["oiseau", "voir", "pierre", "enfant", "donner", "rivière", "dormir", "savoir", "NEG", "et"],
            "es" => ["pájaro", "ver", "piedra", "niño", "dar", "río", "dormir", "saber", "NEG", "y"],
            _ => ["bird", "to see", "stone", "child", "to give", "river", "to sleep", "to know", "NEG", "and"],
        };
        let pos = ["noun", "verb", "noun", "noun", "verb", "noun", "verb", "verb", "particle", "conjunction"];
        let roots = ["kira", "nami", "pata", "tiku", "sola", "muru", "susa", "tira", "na", "e"];
        let mut out: Vec<DictionaryEntry> = (0..10).map(|i| entry(roots[i], pos[i], g[i])).collect();
        out.push(entry("ya", "particle", "that"));
        out.push(entry("en", "particle", "in"));
        out
    }

    fn wide(text: &str) -> Translation {
        let idx = GlossIndex::build(&wide_lexicon("en"));
        translate_in(&idx, &wide_phon(), &wide_morph(), &wide_spec(), text, &Options::default())
    }

    #[test]
    fn tense_arguments_obliques_and_possessors_reach_the_engine() {
        let t = wide("the bird saw the stone");
        assert_eq!(t.target, "kira namita patan");
        assert_eq!(t.literal, "bird see.PST stone");
        let t = wide("the bird gave the child the stone");
        assert_eq!(t.target, "kira solata tikuki patan");
        assert!(t.trace.iter().any(|e| e.role == "recipient" && e.target == "tiku"));
        assert_eq!(wide("the bird will give the stone to the child").target, "kira sola tikuki patan");
        assert_eq!(wide("the bird sees the stone in the river").target, "kira nami patan murura");
        assert_eq!(wide("the child's bird sleeps").target, "tikusu kira susa");
        assert_eq!(wide("the bird of the child sleeps").target, "tikusu kira susa");
        assert!(wide("the bird saw the stone").unresolved.is_empty());
    }

    #[test]
    fn subordinate_and_coordinate_clauses_stay_one_sentence() {
        let t = wide("the bird that sees the stone sleeps");
        assert_eq!(t.target, "kira ya nami patan susa");
        assert!(t.unresolved.is_empty(), "{:?}", t.unresolved);
        let t = wide("I know that the bird sees the stone");
        assert_eq!(t.target, "tira ya kira nami patan");
        assert!(t.words.iter().any(|(w, g)| w == "ya" && g == "COMP"));
        let t = wide("the bird sees the stone and the child sleeps");
        assert_eq!(t.target, "kira nami patan e tiku susa");
        // A negated relative clause carries its own negator.
        assert_eq!(wide("the bird that does not see the stone sleeps").target, "kira ya na nami patan susa");
    }

    #[test]
    fn a_variety_renders_the_assembled_sentence() {
        let vs = crate::conlang::types::variety::Varieties::from_hjson(
            r#"{ varieties: [ { id: "lowland", sound_changes: [ { rule: "a > o" } ], lexicon: { "stone": "lit" } } ] }"#,
        )
        .unwrap()
        .unwrap();
        let v = vs.get("lowland").unwrap();
        let idx = GlossIndex::build(&wide_lexicon("en"));
        let opts = Options { source: None, variety: Some(v) };
        let t = translate_in(&idx, &wide_phon(), &wide_morph(), &wide_spec(), "the bird sees the stone", &opts);
        // Sound changes on every word; the variety's own word for "stone" is
        // suppletive, so they leave it (and its case ending) alone.
        assert_eq!(t.target, "kiro nomi litn");
        assert_eq!(t.variety.as_deref(), Some("lowland"));
    }

    #[test]
    fn each_source_language_translates_to_the_same_sentence() {
        // D7: the same clause from each of the five languages, with a lexicon
        // glossed in that language, gives the same conlang sentence.
        let cases: &[(SourceLang, &str, &str, &str)] = &[
            (SourceLang::En, "the bird does not see the stone", "the bird gave the child the stone", "the bird sees the stone in the river"),
            (SourceLang::Ru, "птица не видит камень", "птица дала мальчику камень", "птица видит камень в реке"),
            (SourceLang::De, "der Vogel sieht den Stein nicht", "der Vogel gab dem Kind den Stein", "der Vogel sieht den Stein im Fluss"),
            (SourceLang::Fr, "l'oiseau ne voit pas la pierre", "l'oiseau a donné la pierre à l'enfant", "l'oiseau voit la pierre dans la rivière"),
            (SourceLang::Es, "el pájaro no ve la piedra", "el pájaro dio la piedra al niño", "el pájaro ve la piedra en el río"),
        ];
        for (lang, neg, ditr, obl) in cases {
            let idx = GlossIndex::build(&wide_lexicon(lang.code()));
            let opts = Options { source: Some(*lang), variety: None };
            let go = |text: &str| translate_in(&idx, &wide_phon(), &wide_morph(), &wide_spec(), text, &opts);
            let t = go(neg);
            assert_eq!(t.target, "kira na nami patan", "{lang:?}: {neg} — {:?}", t.trace);
            assert!(t.unresolved.is_empty(), "{lang:?}: {:?}", t.unresolved);
            assert_eq!(go(ditr).target, "kira solata tikuki patan", "{lang:?}: {ditr}");
            assert_eq!(go(obl).target, "kira nami patan murura", "{lang:?}: {obl}");
            assert_eq!(t.source_language, *lang);
        }
    }
}
