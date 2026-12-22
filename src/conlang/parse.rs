//! LING-1 L-P5 (Wave 3) — the morphological parser.
//!
//! The existing gloss path *generates* forms and indexes them; it cannot analyse
//! a surface word it has not already produced. This parser works the other way:
//! given a surface form, it strips the language's known affixes and asks whether
//! what remains is a root in the lexicon — a genuine reverse of the forward
//! generator (RFC amendment A-1), not a lookup. It returns every analysis it
//! finds, simplest first.
//!
//! It handles concatenative prefixes and suffixes (bottoming out at a dictionary
//! root) and the non-concatenative processes: full and partial reduplication, and
//! ablaut (reversed by generate-and-test against the roots). Scoring against a
//! morphotactic grammar is still to come.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::conlang::types::Phonology;
use crate::conlang::types::morphology::{AffixPosition, MorphProcess, Morphology};
use crate::conlang::types::phoneme::PhonemeKind;
use crate::language_entry::DictionaryEntry;

/// A root reached by undoing an ablaut process: `(rendered root, gloss, label)`.
type AblautForm = (String, String, String);

/// One analysis of a surface word.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Parse {
    /// The root form (rendered in the language's graphemes).
    pub root: String,
    /// The root's dictionary gloss.
    pub gloss: String,
    /// The affixes stripped to reach the root, outermost first (by gloss/id).
    pub affixes: Vec<String>,
}

/// The parse report for one surface form.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ParseReport {
    pub surface: String,
    pub segments: Vec<String>,
    /// Every analysis found, fewest affixes first.
    pub parses: Vec<Parse>,
}

const MAX_AFFIXES: usize = 6;

/// Parse `surface` against `morph`'s affixes and the `entries` lexicon.
///
/// Builds a one-shot [`Analyzer`]; callers that parse many words (the Oracle's
/// prose scan, the TUI, a Bund loop) hold one `Analyzer` — or the
/// `LanguageModel`'s — and call [`Analyzer::analyze`] instead.
pub fn parse(phon: &Phonology, morph: &Morphology, entries: &[DictionaryEntry], surface: &str) -> ParseReport {
    Analyzer::new(phon, morph, entries).analyze(phon, surface)
}

/// 3.18 LI-2 — the parser's precomputed tables: the root map (every
/// dictionary word's segmentation → its gloss), the pre-segmented
/// concatenative affixes, the ablaut images, and the listed headwords.
/// Building them walks and segments the whole lexicon, which `parse()` used
/// to do per word; build once per lexicon state and reuse.
pub struct Analyzer {
    roots: HashMap<Vec<String>, String>,
    affixes: Vec<(Vec<String>, String, bool)>,
    ablaut_forms: HashMap<Vec<String>, Vec<AblautForm>>,
    /// Lowercased headwords (ASCII fold), for the "is it itself a listed
    /// word?" check the Oracle makes.
    listed: HashSet<String>,
    /// Every lowercased surface form (headwords + inflections), for the
    /// prose scan's conlang-context guard.
    surface_forms: HashSet<String>,
}

impl Analyzer {
    pub fn new(phon: &Phonology, morph: &Morphology, entries: &[DictionaryEntry]) -> Self {
        // Roots: each dictionary word's segmentation → its gloss.
        let mut roots: HashMap<Vec<String>, String> = HashMap::new();
        for e in entries {
            let rs = phon.segment(&e.word);
            if !rs.is_empty() {
                roots.entry(rs).or_insert_with(|| e.translation.clone());
            }
        }

        // Pre-segment the concatenative affixes.
        let affixes: Vec<(Vec<String>, String, bool)> = morph
            .morphemes
            .iter()
            .filter_map(|m| match m.position {
                Some(AffixPosition::Suffix) => Some((phon.segment(&m.form), affix_label(&m.gloss, &m.id), false)),
                Some(AffixPosition::Prefix) => Some((phon.segment(&m.form), affix_label(&m.gloss, &m.id), true)),
                _ => None,
            })
            .filter(|(f, _, _)| !f.is_empty())
            .collect();

        // Ablaut forms: run every root forward through each ablaut morpheme's rules
        // and index it by the resulting (changed) surface. The parser reverses
        // generation, so a surface that matches an ablaut image analyses as that root
        // plus the ablaut morpheme. This is generate-and-test — running the real
        // forward rewriter — rather than trying to invert an SPE rule, which is not
        // generally invertible (context-sensitive / class-based rules).
        let mut ablaut_forms: HashMap<Vec<String>, Vec<AblautForm>> = HashMap::new();
        for m in &morph.morphemes {
            if !matches!(m.process, Some(MorphProcess::Ablaut)) || m.rules.is_empty() {
                continue;
            }
            let label = affix_label(&m.gloss, &m.id);
            for e in entries {
                let base = phon.segment(&e.word);
                if base.is_empty() {
                    continue;
                }
                let image = crate::conlang::phonology::rewrite::apply_in(&base, &m.rules, crate::conlang::phonology::rewrite::Env::phonology(phon));
                if image != base && !image.is_empty() {
                    ablaut_forms.entry(image).or_default().push((
                        render(phon, &base),
                        e.translation.clone(),
                        label.clone(),
                    ));
                }
            }
        }

        let listed = entries.iter().map(|e| e.word.to_ascii_lowercase()).collect();
        let surface_forms = entries
            .iter()
            .flat_map(|e| e.surface_forms().into_iter().map(|s| s.to_lowercase()))
            .collect();

        Self { roots, affixes, ablaut_forms, listed, surface_forms }
    }

    /// Is `word` itself a listed headword (ASCII case-insensitive, as the
    /// Oracle has always compared)?
    pub fn is_listed(&self, word: &str) -> bool {
        self.listed.contains(&word.to_ascii_lowercase())
    }

    /// Is `word` (already lowercased) a known surface form — a headword or an
    /// inflected form?
    pub fn is_known_surface(&self, lowercased: &str) -> bool {
        self.surface_forms.contains(lowercased)
    }

    /// Parse `surface` against the precomputed tables.
    pub fn analyze(&self, phon: &Phonology, surface: &str) -> ParseReport {
        let segs = phon.segment(surface);
        let mut report = ParseReport { surface: surface.to_string(), segments: segs.clone(), ..Default::default() };
        if segs.is_empty() {
            return report;
        }
        let mut applied: Vec<String> = Vec::new();
        strip(&segs, phon, &self.roots, &self.affixes, &self.ablaut_forms, &mut applied, &mut report.parses);

        // Fewest affixes first, then by root for stability.
        report.parses.sort_by(|a, b| a.affixes.len().cmp(&b.affixes.len()).then_with(|| a.root.cmp(&b.root)));
        report.parses.dedup();
        report
    }
}

#[allow(clippy::too_many_arguments)]
fn strip(
    segs: &[String],
    phon: &Phonology,
    roots: &HashMap<Vec<String>, String>,
    affixes: &[(Vec<String>, String, bool)],
    ablaut_forms: &HashMap<Vec<String>, Vec<AblautForm>>,
    applied: &mut Vec<String>,
    out: &mut Vec<Parse>,
) {
    // A root here is a complete analysis (the bare stem is also allowed).
    if let Some(gloss) = roots.get(segs) {
        out.push(Parse { root: render(phon, segs), gloss: gloss.clone(), affixes: applied.clone() });
    }
    // Non-concatenative: ablaut. If this stem is the forward image of some root
    // under an ablaut morpheme, that root — plus the ablaut gloss (innermost) — is
    // an analysis. Ablaut changes the stem in place rather than shortening it, so
    // it is a terminal step, not a recursion.
    if let Some(forms) = ablaut_forms.get(segs) {
        for (root, gloss, label) in forms {
            let mut affixes = applied.clone();
            affixes.push(label.clone());
            out.push(Parse { root: root.clone(), gloss: gloss.clone(), affixes });
        }
    }
    if applied.len() >= MAX_AFFIXES {
        return;
    }

    // Non-concatenative: full reduplication (X X → REDUP + X). The reduplicant
    // reduces length by half, so the recursion terminates.
    if segs.len() >= 2 && segs.len() % 2 == 0 {
        let half = segs.len() / 2;
        if segs[..half] == segs[half..] {
            applied.push("REDUP".to_string());
            strip(&segs[..half], phon, roots, affixes, ablaut_forms, applied, out);
            applied.pop();
        }
    }

    // Non-concatenative: partial (initial-syllable) reduplication (CV~ + X). The
    // reduplicant copies the base's first syllable and prefixes it, so the
    // surface's opening syllable is duplicated — `segs[..k] == segs[k..2k]`. Try
    // the CV reduplicant (onset + first vowel) and the CVC (adding a coda), and
    // require a longer base after it so this is genuinely *partial*, not the full
    // reduplication handled above. Stripping `k ≥ 1` segments terminates.
    if let Some(cv) = first_syllable_len(phon, segs) {
        let cvc = if segs.get(cv).map(|s| phon.kind_of(s) == Some(PhonemeKind::Consonant)).unwrap_or(false) {
            Some(cv + 1)
        } else {
            None
        };
        for k in [Some(cv), cvc].into_iter().flatten() {
            if k >= 1 && segs.len() > 2 * k && segs[..k] == segs[k..2 * k] {
                applied.push("REDUP~".to_string());
                strip(&segs[k..], phon, roots, affixes, ablaut_forms, applied, out);
                applied.pop();
            }
        }
    }

    for (form, label, is_prefix) in affixes {
        let stripped: Option<&[String]> = if *is_prefix {
            segs.strip_prefix(form.as_slice())
        } else {
            segs.strip_suffix(form.as_slice())
        };
        if let Some(rem) = stripped {
            if rem.len() < segs.len() && !rem.is_empty() {
                applied.push(label.clone());
                strip(rem, phon, roots, affixes, ablaut_forms, applied, out);
                applied.pop();
            }
        }
    }
}

/// The length (in segments) of the initial CV syllable — leading onset
/// consonants plus the first vowel — or `None` when there is no vowel. This is
/// the light-syllable reduplicant a partial reduplication copies.
fn first_syllable_len(phon: &Phonology, segs: &[String]) -> Option<usize> {
    segs.iter().position(|s| phon.kind_of(s) == Some(PhonemeKind::Vowel)).map(|v| v + 1)
}

fn affix_label(gloss: &str, id: &str) -> String {
    if gloss.trim().is_empty() { id.to_string() } else { gloss.to_string() }
}

fn render(phon: &Phonology, segs: &[String]) -> String {
    segs.iter().map(|ipa| phon.phoneme(ipa).map(|p| p.grapheme()).unwrap_or(ipa.as_str())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phon() -> Phonology {
        let body = r#"{
            phonemes: [
                { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" },
                { ipa: "n", kind: "consonant" }, { ipa: "s", kind: "consonant" },
                { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }
            ]
        }"#;
        Phonology::from_hjson(body).unwrap().unwrap()
    }

    fn morph() -> Morphology {
        let body = r#"{
            morphemes: [
                { id: "pl",  gloss: "PL",  form: "i",  position: "suffix" }
                { id: "dat", gloss: "DAT", form: "s",  position: "suffix" }
                { id: "def", gloss: "DEF", form: "na", position: "prefix" }
            ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    fn entry(w: &str, g: &str) -> DictionaryEntry {
        DictionaryEntry { word: w.into(), pos: "noun".into(), translation: g.into(), ..Default::default() }
    }

    #[test]
    fn parses_a_suffixed_form_to_its_root() {
        // "katai" = kata + PL.
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "katai");
        // The 1-affix analysis should be present.
        assert!(r.parses.iter().any(|p| p.root == "kata" && p.affixes == vec!["PL".to_string()]));
    }

    #[test]
    fn parses_a_stacked_affix_form() {
        // "nakatas" = DEF + kata + DAT.
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "nakatas");
        assert!(r.parses.iter().any(|p| {
            p.root == "kata" && p.affixes.contains(&"DEF".to_string()) && p.affixes.contains(&"DAT".to_string())
        }));
    }

    #[test]
    fn a_bare_root_parses_with_no_affixes() {
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "kata");
        assert!(r.parses.iter().any(|p| p.root == "kata" && p.affixes.is_empty()));
    }

    #[test]
    fn an_unanalyzable_form_yields_no_parses() {
        let lex = [entry("kata", "stone")];
        // "sini" strips to nothing in the lexicon.
        let r = parse(&phon(), &morph(), &lex, "sini");
        assert!(r.parses.is_empty());
    }

    #[test]
    fn full_reduplication_is_analysed() {
        // "katakata" = REDUP + kata.
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "katakata");
        assert!(r.parses.iter().any(|p| p.root == "kata" && p.affixes == vec!["REDUP".to_string()]));
    }

    #[test]
    fn reduplication_combines_with_affixes() {
        // "katakatai" = REDUP + kata + PL.
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "katakatai");
        assert!(r.parses.iter().any(|p| {
            p.root == "kata"
                && p.affixes.contains(&"REDUP".to_string())
                && p.affixes.contains(&"PL".to_string())
        }));
    }

    #[test]
    fn partial_reduplication_is_analysed() {
        // "kakata" = ka~ + kata (the base's initial CV, "ka", prefixed).
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "kakata");
        assert!(
            r.parses.iter().any(|p| p.root == "kata" && p.affixes == vec!["REDUP~".to_string()]),
            "parses: {:?}",
            r.parses
        );
    }

    #[test]
    fn partial_reduplication_combines_with_affixes() {
        // "kakatai" = ka~ + kata + PL.
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "kakatai");
        assert!(r.parses.iter().any(|p| {
            p.root == "kata"
                && p.affixes.contains(&"REDUP~".to_string())
                && p.affixes.contains(&"PL".to_string())
        }));
    }

    #[test]
    fn a_plain_suffixed_form_is_not_read_as_partial_reduplication() {
        // "katai" = kata + PL; its opening CV ("ka") is not duplicated, so no REDUP~.
        let lex = [entry("kata", "stone")];
        let r = parse(&phon(), &morph(), &lex, "katai");
        assert!(!r.parses.iter().any(|p| p.affixes.contains(&"REDUP~".to_string())), "parses: {:?}", r.parses);
    }

    // A morphology whose past tense is an ablaut (a → i): "kat" → "kit".
    fn ablaut_morph() -> Morphology {
        let body = r#"{
            morphemes: [
                { id: "pl",  gloss: "PL",  form: "i", position: "suffix" }
                { id: "pst", gloss: "PST", process: "ablaut", rules: [ { rule: "a > i" } ] }
            ]
        }"#;
        Morphology::from_hjson(body).unwrap().unwrap()
    }

    #[test]
    fn an_ablaut_form_analyses_to_its_root() {
        // "kit" is the a→i image of the root "kat", so it parses as kat + PST.
        let lex = [entry("kat", "cut")];
        let r = parse(&phon(), &ablaut_morph(), &lex, "kit");
        assert!(
            r.parses.iter().any(|p| p.root == "kat" && p.affixes == vec!["PST".to_string()]),
            "parses: {:?}",
            r.parses
        );
    }

    #[test]
    fn ablaut_combines_with_a_suffix() {
        // "kiti" = kat + PST(ablaut) + PL.
        let lex = [entry("kat", "cut")];
        let r = parse(&phon(), &ablaut_morph(), &lex, "kiti");
        assert!(r.parses.iter().any(|p| {
            p.root == "kat" && p.affixes.contains(&"PST".to_string()) && p.affixes.contains(&"PL".to_string())
        }));
    }

    #[test]
    fn a_bare_root_is_not_read_as_ablaut() {
        // "kat" contains the vowel the rule rewrites, so it is never an a→i image;
        // it parses only as the bare root.
        let lex = [entry("kat", "cut")];
        let r = parse(&phon(), &ablaut_morph(), &lex, "kat");
        assert!(r.parses.iter().any(|p| p.root == "kat" && p.affixes.is_empty()));
        assert!(!r.parses.iter().any(|p| p.affixes.contains(&"PST".to_string())), "parses: {:?}", r.parses);
    }
}
