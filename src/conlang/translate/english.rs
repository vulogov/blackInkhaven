//! LANG-3 Tier 1 (RBMT) — English lemma helpers.
//!
//! 3.26 LP-I moved sentence analysis into [`super::source`], where English
//! is one `SourceAnalyzer` beside Russian, German, French and Spanish. What
//! stays here is English's own lemmatisation (plural nouns, third-person
//! verbs) and the question-mark test the shared pass uses. Pure and
//! deterministic.

/// A trailing `?` (after any closing quote or bracket).
pub(crate) fn ends_in_question_mark(text: &str) -> bool {
    text.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '\u{201d}' | '\u{2019}'))
        .ends_with('?')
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tricky_plurals() {
        assert_eq!(depluralize("boxes"), ("box".into(), true));
        assert_eq!(depluralize("cities"), ("city".into(), true));
        assert_eq!(depluralize("grass"), ("grass".into(), false));
        assert_eq!(depluralize("stone"), ("stone".into(), false));
    }

    #[test]
    fn verbs_and_question_marks() {
        assert_eq!(delemmatize_verb("watches"), "watch");
        assert_eq!(delemmatize_verb("carries"), "carry");
        assert_eq!(delemmatize_verb("goes"), "go");
        assert!(ends_in_question_mark("does it?\u{201d}"));
        assert!(!ends_in_question_mark("it does."));
    }
}
