//! LANG-3 Tier 1 (RBMT) — a deterministic, dependency-free English analyzer.
//!
//! This is the first cut of the source-side parser RFC LANG-3's P0 describes. It
//! recovers a simple declarative clause — subject / verb / object — from English,
//! handling articles, number (`-s` plural), 3rd-person `-s` verbs, and subject
//! pronouns (for the verb's grammatical person). It is intentionally small and
//! predictable: the neural POS+dependency parser the RFC specifies is a later
//! swap *behind this same `analyze` interface*, at which point richer structure
//! (multi-word noun phrases, adjectives on any noun, subordinate clauses) comes
//! online. Until then the scope is one content word per constituent.
//!
//! Pure and deterministic: no I/O, no model, no allocation beyond the result.

/// A noun phrase recovered from English: a singular noun lemma, its number, and
/// an optional attributive adjective.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnglishNp {
    /// The noun, reduced to its singular lemma.
    pub head: String,
    /// `"sg"` or `"pl"` (the morphology paradigms' convention).
    pub number: String,
    /// An attributive adjective, when one is recovered. The positional
    /// [`analyze`] fallback never sets it; the lexicon-aware structuring pass in
    /// the parent module does.
    pub adjective: Option<String>,
}

impl EnglishNp {
    fn bare(head: String, number: String) -> Self {
        EnglishNp { head, number, adjective: None }
    }
}

/// A clause recovered from English. Any of the slots may be empty (an
/// unparseable input yields an all-`None` clause).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnglishClause {
    pub subject: Option<EnglishNp>,
    /// The verb, reduced to its lemma.
    pub verb: Option<String>,
    /// The subject's grammatical person — `"1"`, `"2"`, or `"3"` — from a subject
    /// pronoun, defaulting to `"3"`.
    pub verb_person: String,
    pub object: Option<EnglishNp>,
    /// LP-G — the clause is negated (`do/does/did not`, an `n't` contraction,
    /// `not`, `never`).
    pub negated: bool,
    /// LP-G — the clause is a polar question (a trailing `?`, or `do`-support
    /// inversion: *does the bird see the stone*).
    pub question: bool,
}

/// Articles dropped before analysis.
fn is_article(t: &str) -> bool {
    matches!(t, "the" | "a" | "an")
}

/// Subject pronouns → `(person, is_plural)`. Used to set the verb's person and,
/// when no nominal subject is present, to leave the subject slot empty (a
/// pronoun is not a lexicon headword) while still agreeing the verb.
fn subject_pronoun(t: &str) -> Option<(&'static str, bool)> {
    Some(match t {
        "i" => ("1", false),
        "we" => ("1", true),
        "you" => ("2", false),
        "he" | "she" | "it" => ("3", false),
        "they" => ("3", true),
        _ => return None,
    })
}

/// Lowercased word tokens, with typographic apostrophes folded to `'` so
/// *doesn’t* stays one token.
fn tokenize(text: &str) -> Vec<String> {
    text.replace('\u{2019}', "'")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .filter(|t| !is_article(t))
        .collect()
}

fn is_do(t: &str) -> bool {
    matches!(t, "do" | "does" | "did")
}

/// A negative contraction (`don't`, `isn't`, `can't`, `won't`) or `cannot`.
fn is_negative_contraction(t: &str) -> bool {
    t.ends_with("n't") || t == "cannot"
}

/// LP-G — peel the polarity off a token stream, returning `(negated,
/// question)`: a leading `do`/`does`/`did` (or its negative contraction) is
/// question inversion; `not`, `never` and any negative contraction negate;
/// a `do` that only supports `not` / `never` is dropped. What remains is the
/// plain declarative clause the role assignment already handles.
///
/// Only `do`-support inverts: *is the bird …* / *can the bird …* are not
/// read as questions (the clause model has no copula or modal), though a
/// trailing `?` still marks them.
fn strip_polarity(tokens: &mut Vec<String>) -> (bool, bool) {
    let mut negated = false;
    let mut question = false;
    if let Some(first) = tokens.first() {
        let lead_do = is_do(first);
        let lead_neg_do = first
            .strip_suffix("n't")
            .is_some_and(|stem| matches!(stem, "do" | "does" | "did"));
        if lead_do || lead_neg_do {
            question = true;
            negated |= lead_neg_do;
            tokens.remove(0);
        }
    }
    let mut out = Vec::with_capacity(tokens.len());
    for (i, t) in tokens.iter().enumerate() {
        if t == "not" || t == "never" || is_negative_contraction(t) {
            negated = true;
            continue;
        }
        if is_do(t) && tokens.get(i + 1).is_some_and(|n| n == "not" || n == "never") {
            continue;
        }
        out.push(t.clone());
    }
    *tokens = out;
    (negated, question)
}

/// A trailing `?` (after any closing quote or bracket).
fn ends_in_question_mark(text: &str) -> bool {
    text.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '\u{201d}' | '\u{2019}'))
        .ends_with('?')
}

/// The article-stripped, pronoun-resolved token stream — the input a
/// lexicon-aware structuring pass works over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// Verb person from a leading subject pronoun (`"1"`/`"2"`/`"3"`).
    pub person: String,
    /// Whether a subject *pronoun* filled the subject slot (so no nominal
    /// subject is expected).
    pub pronoun_subject: bool,
    /// The remaining content tokens, lowercased, articles and any leading
    /// subject pronoun removed.
    pub tokens: Vec<String>,
    /// LP-G — the clause's polarity (see [`EnglishClause::negated`]).
    pub negated: bool,
    pub question: bool,
}

/// Tokenize, lowercase, drop articles, and peel a leading subject pronoun
/// (recording its person). The leftover tokens are handed to the structuring
/// pass, which assigns roles using the lexicon's parts of speech.
pub fn prepare(text: &str) -> Prepared {
    let mut tokens = tokenize(text);
    let (negated, question) = strip_polarity(&mut tokens);
    let question = question || ends_in_question_mark(text);
    let mut person = "3".to_string();
    let mut pronoun_subject = false;
    if let Some(first) = tokens.first() {
        if let Some((p, _plural)) = subject_pronoun(first) {
            person = p.to_string();
            pronoun_subject = true;
            tokens.remove(0);
        }
    }
    Prepared { person, pronoun_subject, tokens, negated, question }
}

/// Reduce an English noun to `(singular_lemma, is_plural)`.
pub fn depluralize(noun: &str) -> (String, bool) {
    let lower = noun;
    if let Some(stem) = lower.strip_suffix("ies") {
        // "cities" → "city", but not short -ie words ("dies" → "die", below).
        if stem.len() >= 3 {
            return (format!("{stem}y"), true);
        }
    }
    for suf in ["ses", "xes", "zes", "ches", "shes"] {
        if let Some(stem) = lower.strip_suffix(suf) {
            // "boxes" → "box", "watches" → "watch"
            return (format!("{stem}{}", &suf[..suf.len() - 2]), true);
        }
    }
    if lower.ends_with("ss") {
        // "grass" — not a plural.
        return (lower.to_string(), false);
    }
    if let Some(stem) = lower.strip_suffix('s') {
        if stem.len() >= 2 {
            return (stem.to_string(), true);
        }
    }
    (lower.to_string(), false)
}

/// Reduce an English present-tense verb to its lemma (undo the 3rd-singular
/// `-s` / `-es`). Leaves a bare-stem verb (plural subject: "birds *see*")
/// untouched.
pub fn delemmatize_verb(verb: &str) -> String {
    // The -oes verbs ("does" → "do", "goes" → "go"), before the plain -s strip
    // would leave "doe".
    if matches!(verb, "does" | "goes") {
        return verb[..verb.len() - 2].to_string();
    }
    if let Some(stem) = verb.strip_suffix("ies") {
        if stem.len() >= 3 {
            return format!("{stem}y"); // "carries" → "carry"
        }
        // short -ie verbs: "dies" → "die", "lies" → "lie" (strip just -s below).
    }
    for suf in ["ses", "xes", "zes", "ches", "shes"] {
        if let Some(stem) = verb.strip_suffix(suf) {
            return format!("{stem}{}", &suf[..suf.len() - 2]); // "watches" → "watch"
        }
    }
    if verb.ends_with("ss") {
        return verb.to_string();
    }
    if let Some(stem) = verb.strip_suffix('s') {
        if stem.len() >= 2 {
            return stem.to_string();
        }
    }
    verb.to_string()
}

/// Analyze a simple English clause into subject / verb / object.
///
/// Recognised shapes (after dropping articles): an optional leading subject
/// pronoun, then a nominal subject (unless a pronoun took that role), a verb,
/// and an optional object — one content word each. Unrecognised input degrades
/// to whatever slots can be filled, leaving the rest `None`.
pub fn analyze(text: &str) -> EnglishClause {
    let mut tokens = tokenize(text);
    let (negated, question) = strip_polarity(&mut tokens);

    let mut clause = EnglishClause {
        verb_person: "3".into(),
        negated,
        question: question || ends_in_question_mark(text),
        ..Default::default()
    };
    if tokens.is_empty() {
        return clause;
    }

    // A leading subject pronoun sets person; the subject slot then stays empty
    // (pronouns are not headwords), and the remaining tokens are verb [+ object].
    let mut rest = tokens.as_slice();
    if let Some((person, _plural)) = subject_pronoun(&tokens[0]) {
        clause.verb_person = person.to_string();
        rest = &tokens[1..];
        match rest {
            [v] => clause.verb = Some(delemmatize_verb(v)),
            [v, o] => {
                clause.verb = Some(delemmatize_verb(v));
                let (lemma, plural) = depluralize(o);
                clause.object = Some(EnglishNp::bare(lemma, number(plural)));
            }
            [v, rest_obj @ ..] if !rest_obj.is_empty() => {
                clause.verb = Some(delemmatize_verb(v));
                let o = rest_obj.last().unwrap();
                let (lemma, plural) = depluralize(o);
                clause.object = Some(EnglishNp::bare(lemma, number(plural)));
            }
            _ => {}
        }
        return clause;
    }

    // Nominal subject: [subject, verb] or [subject, verb, object].
    match rest {
        [s, v] => {
            let (lemma, plural) = depluralize(s);
            clause.subject = Some(EnglishNp::bare(lemma, number(plural)));
            clause.verb = Some(delemmatize_verb(v));
        }
        [s, v, o, ..] => {
            let (slemma, splural) = depluralize(s);
            clause.subject = Some(EnglishNp::bare(slemma, number(splural)));
            clause.verb = Some(delemmatize_verb(v));
            let (olemma, oplural) = depluralize(o);
            clause.object = Some(EnglishNp::bare(olemma, number(oplural)));
        }
        [s] => {
            // A lone noun: treat as a bare subject (no verb).
            let (lemma, plural) = depluralize(s);
            clause.subject = Some(EnglishNp::bare(lemma, number(plural)));
        }
        _ => {}
    }
    clause
}

/// The grammatical-number value, in the abbreviated convention the morphology
/// paradigms and the `sentence` command use (`sg` / `pl`).
fn number(plural: bool) -> String {
    if plural { "pl".into() } else { "sg".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svo_with_articles() {
        let c = analyze("the bird sees the stone");
        assert_eq!(c.subject, Some(EnglishNp::bare("bird".into(), "sg".into())));
        assert_eq!(c.verb.as_deref(), Some("see"));
        assert_eq!(c.object, Some(EnglishNp::bare("stone".into(), "sg".into())));
        assert_eq!(c.verb_person, "3");
    }

    #[test]
    fn plural_subject_and_object() {
        let c = analyze("birds see stones");
        assert_eq!(c.subject, Some(EnglishNp::bare("bird".into(), "pl".into())));
        assert_eq!(c.verb.as_deref(), Some("see"));
        assert_eq!(c.object, Some(EnglishNp::bare("stone".into(), "pl".into())));
    }

    #[test]
    fn pronoun_subject_sets_person() {
        let c = analyze("I see the stone");
        assert!(c.subject.is_none());
        assert_eq!(c.verb_person, "1");
        assert_eq!(c.verb.as_deref(), Some("see"));
        assert_eq!(c.object, Some(EnglishNp::bare("stone".into(), "sg".into())));
    }

    #[test]
    fn intransitive() {
        let c = analyze("the warrior sleeps");
        assert_eq!(c.subject, Some(EnglishNp::bare("warrior".into(), "sg".into())));
        assert_eq!(c.verb.as_deref(), Some("sleep"));
        assert!(c.object.is_none());
    }

    #[test]
    fn tricky_plurals() {
        assert_eq!(depluralize("boxes"), ("box".into(), true));
        assert_eq!(depluralize("cities"), ("city".into(), true));
        assert_eq!(depluralize("grass"), ("grass".into(), false));
        assert_eq!(depluralize("stone"), ("stone".into(), false));
    }

    #[test]
    fn empty_is_empty() {
        let c = analyze("   ");
        assert!(c.subject.is_none() && c.verb.is_none() && c.object.is_none());
    }

    #[test]
    fn negation_is_recovered_and_peeled() {
        // LP-G: do-support, contractions (straight and typographic), never.
        for text in [
            "the bird does not see the stone",
            "the bird doesn't see the stone",
            "the bird doesn\u{2019}t see the stone",
            "the bird never sees the stone",
        ] {
            let c = analyze(text);
            assert!(c.negated, "{text}");
            assert!(!c.question, "{text}");
            assert_eq!(c.subject, Some(EnglishNp::bare("bird".into(), "sg".into())), "{text}");
            assert_eq!(c.verb.as_deref(), Some("see"), "{text}");
            assert_eq!(c.object, Some(EnglishNp::bare("stone".into(), "sg".into())), "{text}");
        }
        let c = analyze("I do not see the stone");
        assert!(c.negated && c.subject.is_none());
        assert_eq!((c.verb_person.as_str(), c.verb.as_deref()), ("1", Some("see")));
        assert!(!analyze("the bird sees the stone").negated);
    }

    #[test]
    fn questions_by_inversion_and_by_the_mark() {
        let c = analyze("does the bird see the stone?");
        assert!(c.question && !c.negated);
        assert_eq!(c.subject, Some(EnglishNp::bare("bird".into(), "sg".into())));
        assert_eq!(c.verb.as_deref(), Some("see"));
        // Inversion alone, with no question mark.
        assert!(analyze("do the birds see the stone").question);
        // A pronoun subject after the inverted auxiliary still sets person.
        let p = prepare("do you see the stone");
        assert!(p.question && p.pronoun_subject);
        assert_eq!((p.person.as_str(), p.tokens.clone()), ("2", vec!["see".to_string(), "stone".to_string()]));
        // A negative inverted auxiliary is both.
        let c = analyze("doesn't the bird see the stone?");
        assert!(c.question && c.negated);
        assert_eq!(c.verb.as_deref(), Some("see"));
        // A trailing mark alone; and a declarative is neither.
        assert!(analyze("the bird sees the stone?").question);
        assert!(!analyze("the bird sees the stone.").question);
        // A main-verb `do` that supports nothing is kept.
        let c = analyze("the man does the work");
        assert!(!c.negated && !c.question);
        assert_eq!(c.verb.as_deref(), Some("do"));
        assert_eq!(c.object, Some(EnglishNp::bare("work".into(), "sg".into())));
    }
}
