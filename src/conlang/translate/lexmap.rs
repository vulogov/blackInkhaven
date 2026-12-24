//! LANG-3 Tier 1 (RBMT) — English lemma → conlang headword mapping.
//!
//! The bridge that makes RBMT feasible for a conlang: because a LANG-1 lexicon
//! records each headword's English gloss, mapping *into* the conlang is a lookup
//! over those glosses (the reverse of how the lexicon is normally read). The
//! index is built once from the dictionary and matches an English lemma against
//! each entry's gloss, content-token-wise and article/infinitive-tolerant, with
//! an optional part-of-speech hint to break homograph ties (the noun *water* vs.
//! the verb *water*).
//!
//! Pure and deterministic.

use std::collections::HashMap;

use crate::language_entry::DictionaryEntry;

/// One indexed sense: the conlang headword, its part of speech, and the gloss
/// reduced to content tokens.
struct Sense {
    word: String,
    pos: String,
    tokens: Vec<String>,
}

/// A built index over a language's lexicon.
pub struct GlossIndex {
    senses: Vec<Sense>,
    /// 3.18 LI-2 — folded gloss token → the senses carrying it, in index
    /// order, so `has_sense` / `map` consult one bucket instead of scanning
    /// (and lowercasing) every sense per lookup. Order within a bucket is
    /// the sense order, so "first match wins" is unchanged.
    by_token: HashMap<String, Vec<usize>>,
}

/// The result of mapping one English lemma.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mapping {
    /// Found a headword whose gloss matches.
    Found { word: String, pos: String },
    /// No lexicon entry carries this meaning.
    Missing,
}

/// Lowercase, split on non-alphanumerics, drop articles and infinitive markers
/// across the supported working languages — the same reduction the gap finder
/// uses, so the two agree on what "covers" a concept.
fn content_tokens(s: &str) -> Vec<String> {
    crate::conlang::gaps::content_reduce(
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| w.to_lowercase())
            .collect(),
    )
}

/// Does a part-of-speech string name the wanted broad class?
fn pos_is(pos: &str, want: PosHint) -> bool {
    let p = pos.to_lowercase();
    match want {
        PosHint::Noun => p.starts_with('n'),     // noun
        PosHint::Verb => p.starts_with('v'),     // verb
        PosHint::Adjective => p.starts_with("adj"), // adjective (not adverb)
    }
}

/// A coarse part-of-speech hint to disambiguate homographs and to classify a
/// source word during analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosHint {
    Noun,
    Verb,
    Adjective,
}

impl GlossIndex {
    /// Build the index from a language's dictionary entries.
    pub fn build(entries: &[DictionaryEntry]) -> Self {
        let senses: Vec<Sense> = entries
            .iter()
            .filter(|e| !e.word.trim().is_empty() && !e.translation.trim().is_empty())
            .map(|e| Sense {
                word: e.word.clone(),
                pos: e.pos.clone(),
                tokens: content_tokens(&e.translation),
            })
            .collect();
        let mut by_token: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, s) in senses.iter().enumerate() {
            for t in &s.tokens {
                let bucket = by_token.entry(t.clone()).or_default();
                if bucket.last() != Some(&i) {
                    bucket.push(i);
                }
            }
        }
        GlossIndex { senses, by_token }
    }

    /// The senses whose gloss carries `needle`, in index order.
    fn carrying(&self, needle: &str) -> impl Iterator<Item = &Sense> + '_ {
        self.by_token.get(needle).into_iter().flatten().map(move |&i| &self.senses[i])
    }

    /// Does the lexicon record a sense of the given broad class carrying this
    /// English lemma? Used during analysis to classify a source word (is *bright*
    /// an adjective here? is *see* a verb?).
    pub fn has_sense(&self, lemma: &str, hint: PosHint) -> bool {
        let needle = lemma.to_lowercase();
        self.carrying(&needle).any(|s| pos_is(&s.pos, hint))
    }

    /// Map one English lemma to a conlang headword, preferring senses whose part
    /// of speech matches `hint`. An exact single-token gloss beats a multi-word
    /// gloss that merely contains the lemma.
    pub fn map(&self, lemma: &str, hint: PosHint) -> Mapping {
        let needle = lemma.to_lowercase();
        let found = |s: &Sense| Mapping::Found { word: s.word.clone(), pos: s.pos.clone() };

        // Pass 1: exact single-token gloss with a matching POS (the cleanest hit).
        if let Some(s) = self.carrying(&needle).find(|s| pos_is(&s.pos, hint) && s.tokens.len() == 1) {
            return found(s);
        }
        // Pass 2: the lemma appears among a multi-word gloss's content tokens,
        // POS matching.
        if let Some(s) = self.carrying(&needle).find(|s| pos_is(&s.pos, hint)) {
            return found(s);
        }
        // Pass 3: ignore the POS hint — any sense carrying the meaning.
        if let Some(s) = self
            .carrying(&needle)
            .find(|s| s.tokens.len() == 1)
            .or_else(|| self.carrying(&needle).next())
        {
            return found(s);
        }
        Mapping::Missing
    }

    /// LP-G — the headword for a grammatical function word: the first sense
    /// whose whole gloss is one of `glosses` (`not`, `Q`, …), whatever its part
    /// of speech, in the order the glosses are given. `None` when the lexicon
    /// records none, so the caller marks the function in the gloss only.
    pub fn function_word(&self, glosses: &[&str]) -> Option<String> {
        glosses.iter().find_map(|g| {
            let needle = g.to_lowercase();
            self.carrying(&needle).find(|s| s.tokens.len() == 1).map(|s| s.word.clone())
        })
    }
}

/// LP-G — the glosses a lexicon may give its negator, most specific first.
pub const NEGATOR_GLOSSES: &[&str] = &["not", "neg", "negation", "negative"];
/// LP-G — the glosses a lexicon may give its polar-question particle.
pub const QUESTION_GLOSSES: &[&str] = &["q", "interrogative", "question", "whether"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gloss_made_only_of_foreign_stopwords_is_still_indexed() {
        // 3.26 (audit C13) — "to die": `die` is a German article.
        let e = DictionaryEntry { word: "mor".into(), pos: "v".into(), translation: "to die".into(), ..Default::default() };
        let idx = GlossIndex::build(&[e]);
        assert_eq!(idx.map("die", PosHint::Verb), Mapping::Found { word: "mor".into(), pos: "v".into() });
    }

    fn entry(word: &str, pos: &str, translation: &str) -> DictionaryEntry {
        DictionaryEntry {
            word: word.into(),
            pos: pos.into(),
            translation: translation.into(),
            ..Default::default()
        }
    }

    #[test]
    fn maps_by_gloss_with_pos_hint() {
        let entries = vec![
            entry("kira", "noun", "bird"),
            entry("nami", "verb", "to see"),
            entry("pata", "noun", "stone"),
        ];
        let idx = GlossIndex::build(&entries);
        assert_eq!(
            idx.map("bird", PosHint::Noun),
            Mapping::Found { word: "kira".into(), pos: "noun".into() }
        );
        // "to see" reduces to the content token "see".
        assert_eq!(
            idx.map("see", PosHint::Verb),
            Mapping::Found { word: "nami".into(), pos: "verb".into() }
        );
        assert_eq!(idx.map("dragon", PosHint::Noun), Mapping::Missing);
    }

    #[test]
    fn function_words_are_found_by_their_whole_gloss() {
        let entries = vec![
            entry("kira", "noun", "bird"),
            entry("sona", "noun", "not a bird"),
            entry("na", "particle", "not"),
            entry("ka", "particle", "Q"),
        ];
        let idx = GlossIndex::build(&entries);
        assert_eq!(idx.function_word(NEGATOR_GLOSSES).as_deref(), Some("na"));
        assert_eq!(idx.function_word(QUESTION_GLOSSES).as_deref(), Some("ka"));
        let bare = GlossIndex::build(&entries[..2]);
        assert_eq!(bare.function_word(NEGATOR_GLOSSES), None);
    }

    #[test]
    fn pos_hint_breaks_homograph_ties() {
        let entries = vec![
            entry("móru", "noun", "water"),
            entry("móruta", "verb", "to water"),
        ];
        let idx = GlossIndex::build(&entries);
        assert_eq!(
            idx.map("water", PosHint::Verb),
            Mapping::Found { word: "móruta".into(), pos: "verb".into() }
        );
        assert_eq!(
            idx.map("water", PosHint::Noun),
            Mapping::Found { word: "móru".into(), pos: "noun".into() }
        );
    }
}
