//! Sound-change application (LANG-1 P4.1).
//!
//! Apply an ordered diachronic rule chain to a proto-form to get the daughter
//! form, reusing the generic ordered-rewrite engine (sound changes *are*
//! ordered context rewrites over phonemes). Deriving a whole daughter lexicon
//! is the same applied to every proto entry. Pure and deterministic.

use crate::conlang::phonology::rewrite;
use crate::conlang::types::{AllophonyRule, Phonology};
use crate::language_entry::DictionaryEntry;

/// Apply the rule chain to a single written proto-form. Segments with `phon`
/// (the proto's inventory), runs the chain, and renders in `phon`'s
/// graphemes. (A distinct daughter romanization is a later refinement.)
pub fn derive_form(phon: &Phonology, rules: &[AllophonyRule], proto_form: &str) -> String {
    let seq = phon.segment(proto_form);
    let out = rewrite::apply_in(&seq, rules, rewrite::Env::phonology(phon));
    out.iter()
        .map(|ipa| phon.phoneme(ipa).map(|p| p.grapheme()).unwrap_or(ipa.as_str()))
        .collect()
}

/// 3.27 RS-J — the derived phonemes `seq` written in the **daughter's**
/// orthography: its default romanization scheme when it declares one, else
/// each phoneme's own grapheme in the daughter's inventory, falling back to
/// the proto's grapheme (a sound the daughter does not list) and then the IPA.
pub fn render_in(seq: &[String], proto: &Phonology, daughter: Option<&Phonology>) -> String {
    let daughter = daughter.filter(|d| !d.phonemes.is_empty());
    if let Some(d) = daughter
        && let Some(scheme) = d.scheme(None)
    {
        return crate::conlang::phonology::romanize::romanize(scheme, d, seq);
    }
    seq.iter()
        .map(|ipa| {
            daughter
                .and_then(|d| d.phoneme(ipa))
                .or_else(|| proto.phoneme(ipa))
                .map(|p| p.grapheme().to_string())
                .unwrap_or_else(|| ipa.clone())
        })
        .collect()
}

/// 3.27 RS-J — [`derive_form`] written in the daughter's orthography, with the
/// derived phonemes.
pub fn derive_form_in(phon: &Phonology, rules: &[AllophonyRule], proto_form: &str, daughter: Option<&Phonology>) -> (String, Vec<String>) {
    let seq = phon.segment(proto_form);
    let out = rewrite::apply_in(&seq, rules, rewrite::Env::phonology(phon));
    (render_in(&out, phon, daughter), out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct DerivedEntry {
    pub proto_form: String,
    pub form: String,
    pub gloss: String,
    pub pos: String,
    /// 3.27 RS-J — the proto entry's lexical stress, when the daughter still
    /// has that syllable and declares no stress rule of its own.
    pub stress: Option<usize>,
    /// 3.27 RS-J — the proto entry's tone, when the daughter has a tone
    /// system and the word kept its syllable count.
    pub tone: Option<String>,
}

/// 3.27 RS-J — derive a daughter lexicon in the daughter's orthography,
/// carrying stress and tone where the daughter's rules allow (see
/// [`DerivedEntry`]). `daughter` is the daughter's phonology, when it has one.
pub fn derive_lexicon_in(
    phon: &Phonology,
    rules: &[AllophonyRule],
    entries: &[DictionaryEntry],
    daughter: Option<&Phonology>,
) -> Vec<DerivedEntry> {
    let d = daughter.filter(|d| !d.phonemes.is_empty());
    let sylls = |p: &Phonology, seq: &[String]| crate::conlang::phonology::syllable::syllabify(p, seq).len();
    entries
        .iter()
        .filter(|e| !e.word.trim().is_empty())
        .map(|e| {
            let proto_form = e.word.trim().to_string();
            let proto_seq = phon.segment(&proto_form);
            let (form, out) = derive_form_in(phon, rules, &proto_form, d);
            let n_out = sylls(d.unwrap_or(phon), &out);
            let stress = e
                .stress
                .filter(|_| d.is_none_or(|d| d.stress.is_none()))
                .filter(|i| *i < n_out);
            let tone = e
                .tone
                .clone()
                .filter(|_| d.is_some_and(|d| d.tone.is_some()))
                .filter(|_| n_out == sylls(phon, &proto_seq));
            DerivedEntry { form, proto_form, gloss: e.translation.trim().to_string(), pos: e.pos.trim().to_string(), stress, tone }
        })
        .collect()
}

/// 3.27 RS-J — the daughter's inventory after the chain: every phoneme the
/// derived lexicon uses, with the proto's definition when the sound is the
/// proto's, else a new phoneme (vowel or consonant by its IPA). With no proto
/// lexicon to derive, the proto inventory run through the chain one sound at a
/// time (only the unconditioned changes apply).
pub fn inventory_after(phon: &Phonology, rules: &[AllophonyRule], entries: &[DictionaryEntry]) -> Vec<crate::conlang::types::phoneme::Phoneme> {
    use crate::conlang::types::phoneme::{Phoneme, PhonemeKind};
    let mut seen: Vec<String> = Vec::new();
    let mut push = |seq: Vec<String>| {
        for ipa in seq {
            if !seen.contains(&ipa) {
                seen.push(ipa);
            }
        }
    };
    let words: Vec<&str> = entries.iter().map(|e| e.word.trim()).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        for p in &phon.phonemes {
            push(rewrite::apply_in(std::slice::from_ref(&p.ipa), rules, rewrite::Env::phonology(phon)));
        }
    } else {
        for w in words {
            let seq = phon.segment(w);
            push(rewrite::apply_in(&seq, rules, rewrite::Env::phonology(phon)));
        }
    }
    let mut out: Vec<Phoneme> = seen
        .into_iter()
        .map(|ipa| match phon.phoneme(&ipa) {
            Some(p) => p.clone(),
            None => {
                let vowel = ipa.chars().any(|c| "aeiouyæøœɑɒɐəɘɛɜɞɤɨɪɯɵɶʉʊʌʏ".contains(c));
                Phoneme { ipa, romanize: None, kind: if vowel { PhonemeKind::Vowel } else { PhonemeKind::Consonant }, sonority: None }
            }
        })
        .collect();
    // The proto's order, then the new sounds.
    out.sort_by_key(|p| phon.phonemes.iter().position(|q| q.ipa == p.ipa).unwrap_or(usize::MAX));
    out
}

/// Derive a daughter lexicon: apply the chain to every proto entry, carrying
/// the gloss + POS forward (in the proto's graphemes).
#[allow(dead_code)]
pub fn derive_lexicon(
    phon: &Phonology,
    rules: &[AllophonyRule],
    entries: &[DictionaryEntry],
) -> Vec<DerivedEntry> {
    derive_lexicon_in(phon, rules, entries, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daughter_writes_its_own_orthography_and_keeps_stress_and_tone_where_it_can() {
        let proto = phon();
        let rules = vec![AllophonyRule::parse("p > f / _ #").unwrap()];
        // The daughter writes /f/ as "ph".
        let daughter = Phonology::from_hjson(
            r#"{ phonemes: [ { ipa: "f", kind: "consonant", romanize: "ph" }, { ipa: "t", kind: "consonant" },
                 { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" } ] }"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(derive_form(&proto, &rules, "tap"), "taf");
        assert_eq!(derive_form_in(&proto, &rules, "tap", Some(&daughter)).0, "taph");
        let mut e = DictionaryEntry { word: "tapa".into(), translation: "hand".into(), ..Default::default() };
        e.stress = Some(1);
        e.tone = Some("H L".into());
        let d = derive_lexicon_in(&proto, &rules, std::slice::from_ref(&e), Some(&daughter));
        assert_eq!(d[0].stress, Some(1), "two syllables still: the stress carries");
        assert_eq!(d[0].tone, None, "the daughter has no tone system");
        let inv = inventory_after(&proto, &rules, &[DictionaryEntry { word: "tap".into(), ..Default::default() }]);
        assert_eq!(inv.iter().map(|p| p.ipa.as_str()).collect::<Vec<_>>(), vec!["t", "f", "a"], "the proto's order");
        let new = inventory_after(&proto, &[AllophonyRule::parse("a > ə").unwrap()], &[DictionaryEntry { word: "ta".into(), ..Default::default() }]);
        assert_eq!(new[1].ipa, "ə");
        assert!(matches!(new[1].kind, crate::conlang::types::phoneme::PhonemeKind::Vowel), "a new sound is classed by its IPA");
    }

    fn phon() -> Phonology {
        let body = r#"{
            phonemes: [
                { ipa: "p", kind: "consonant" }, { ipa: "t", kind: "consonant" },
                { ipa: "k", kind: "consonant" }, { ipa: "f", kind: "consonant" },
                { ipa: "h", kind: "consonant" }, { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }
            ],
            classes: { V: ["a", "i"] }
        }"#;
        Phonology::from_hjson(body).unwrap().unwrap()
    }

    fn rules(specs: &[&str]) -> Vec<AllophonyRule> {
        specs
            .iter()
            .map(|r| crate::hjson_guard::from_str(&format!("{{ rule: \"{r}\" }}")).unwrap())
            .collect()
    }

    #[test]
    fn applies_an_ordered_sound_change_chain() {
        // Final p → f; intervocalic k → h.
        let p = phon();
        let r = rules(&["p > f / _ #", "k > h / V _ V"]);
        assert_eq!(derive_form(&p, &r, "tap"), "taf"); // final p → f
        assert_eq!(derive_form(&p, &r, "aka"), "aha"); // intervocalic k → h
        assert_eq!(derive_form(&p, &r, "kata"), "kata"); // initial k unchanged
    }

    #[test]
    fn a_sequence_change_monophthongises() {
        // LI-4: `a i > e` consumes two proto segments and emits one.
        let p = phon();
        let r = rules(&["a i > e / _ #"]);
        assert_eq!(derive_form(&p, &r, "kai"), "ke");
        assert_eq!(derive_form(&p, &r, "kait"), "kait"); // not final
        // Written joined, resolved against the proto inventory.
        let mut joined = rules(&["ai > e / _ #"]);
        p.resolve_rules(&mut joined);
        assert_eq!(derive_form(&p, &joined, "kai"), "ke");
    }

    #[test]
    fn feeding_order_matters() {
        // p → t / _ #, then t → f / _ #  ⇒  final p ends up f (rule 1 feeds 2).
        let p = phon();
        let r = rules(&["p > t / _ #", "t > f / _ #"]);
        assert_eq!(derive_form(&p, &r, "tap"), "taf");
    }

    #[test]
    fn derive_lexicon_carries_gloss() {
        let p = phon();
        let r = rules(&["p > f / _ #"]);
        let e = DictionaryEntry { word: "tap".into(), pos: "noun".into(), translation: "water".into(), ..Default::default() };
        let d = derive_lexicon(&p, &r, std::slice::from_ref(&e));
        assert_eq!(d[0].proto_form, "tap");
        assert_eq!(d[0].form, "taf");
        assert_eq!(d[0].gloss, "water");
    }
}
