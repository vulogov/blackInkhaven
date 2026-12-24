//! Stress evaluation (LANG-1 P1.4).
//!
//! Given a syllabified word and the language's stress rule, return the index
//! of the syllable that carries primary stress. Pure and deterministic;
//! short words clamp gracefully (a monosyllable always stresses itself).
//!
//! 3.26 LP-H — [`pattern`] adds weight attraction and alternating secondary
//! stress, and [`pattern_in`] the morphology: stress-neutral, attracting and
//! pre-stressing affixes, a root's fixed stress and a paradigm cell's stress
//! shift. The pronunciation, `language stress`, scansion and the gloss card
//! all read stress through these.

use crate::conlang::phonology::syllable::Syllable;
use crate::conlang::types::stress::{AffixStress, Direction, Secondary, StressPlacement, StressRule, Weight};

/// LP-H — where a word's stresses fall (syllable indices).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct StressPattern {
    pub primary: Option<usize>,
    pub secondary: Vec<usize>,
}

/// LP-H — what the word's morphology tells the stress rule.
#[derive(Debug, Clone, Default)]
pub struct StressContext {
    /// Per syllable, the affix (morpheme id) its nucleus belongs to; `None`
    /// for the stem. Shorter than the word → the rest is stem.
    pub affix_of: Vec<Option<String>>,
    /// The root's fixed primary syllable, 1-based within the root (the entry's
    /// `stress`, or a `root` exception).
    pub lexical: Option<usize>,
    /// The first syllable of the root.
    pub root_start: usize,
    /// A paradigm cell's stress shift; it overrides everything else.
    pub cell: Option<StressPlacement>,
}

/// Index of the primary-stressed syllable, or `None` for an empty word.
#[cfg(test)]
pub fn primary_stress(rule: &StressRule, sylls: &[Syllable]) -> Option<usize> {
    pattern(rule, sylls).primary
}

/// LP-H — the word's stresses under `rule` alone: the placement, moved by a
/// heavy syllable when weight attracts, and the alternating secondaries.
pub fn pattern(rule: &StressRule, sylls: &[Syllable]) -> StressPattern {
    pattern_in(rule, sylls, &StressContext::default())
}

/// LP-H — the word's stresses with its morphology. In order: a cell's stress
/// shift wins outright; otherwise stress-neutral edge affixes leave the
/// domain, the rule places stress in what remains, a root's fixed stress
/// replaces it, and an attracting or pre-stressing affix (the last one wins)
/// moves it. Secondary stress then alternates from the primary.
pub fn pattern_in(rule: &StressRule, sylls: &[Syllable], cx: &StressContext) -> StressPattern {
    let n = sylls.len();
    if n == 0 {
        return StressPattern::default();
    }
    let affix = |i: usize| cx.affix_of.get(i).and_then(|a| a.as_deref());
    let primary = if let Some(p) = cx.cell {
        place(p, rule.weight.as_ref(), sylls)
    } else {
        let neutral = |i: usize| affix(i).and_then(|id| rule.affix(id)) == Some(AffixStress::Neutral);
        let mut lo = 0;
        while lo < n && neutral(lo) {
            lo += 1;
        }
        let mut hi = n;
        while hi > lo && neutral(hi - 1) {
            hi -= 1;
        }
        let (lo, hi) = if lo < hi { (lo, hi) } else { (0, n) };
        let mut primary = lo + place(rule.primary, rule.weight.as_ref(), &sylls[lo..hi]);
        if let Some(k) = cx.lexical.filter(|&k| k > 0) {
            primary = (cx.root_start + k - 1).min(n - 1);
        }
        let mut i = 0;
        while i < n {
            let Some(id) = affix(i) else {
                i += 1;
                continue;
            };
            match rule.affix(id) {
                Some(AffixStress::Attract) => primary = i,
                Some(AffixStress::PreStressing) if i > 0 => primary = i - 1,
                _ => {}
            }
            // Skip the rest of this affix's syllables.
            while i < n && affix(i) == Some(id) {
                i += 1;
            }
        }
        primary
    };
    let secondary = match rule.secondary {
        Secondary::None => Vec::new(),
        Secondary::Alternating(d) => {
            let mut v = Vec::new();
            if matches!(d, Direction::Left | Direction::Both) {
                v.extend((0..primary.saturating_sub(1)).rev().step_by(2).collect::<Vec<_>>().into_iter().rev());
            }
            if matches!(d, Direction::Right | Direction::Both) {
                v.extend((primary + 2..n).step_by(2));
            }
            v
        }
    };
    StressPattern { primary: Some(primary), secondary }
}

/// The placement's syllable in a non-empty word, with weight attraction.
fn place(p: StressPlacement, weight: Option<&Weight>, sylls: &[Syllable]) -> usize {
    let n = sylls.len();
    let heavy = |s: &Syllable| match weight {
        Some(w) => is_heavy_by(w, s),
        None => is_heavy(s),
    };
    if let Some(w) = weight
        && w.attract
    {
        // A heavy syllable in the three-syllable window at the stressed edge
        // takes the stress: the one nearest that edge.
        let hit = if p == StressPlacement::Initial {
            (0..n.min(3)).find(|&i| heavy(&sylls[i]))
        } else {
            (n.saturating_sub(3)..n).rev().find(|&i| heavy(&sylls[i]))
        };
        if let Some(i) = hit {
            return i;
        }
    }
    match p {
        StressPlacement::Initial => 0,
        StressPlacement::Final => n - 1,
        StressPlacement::Penultimate => n.saturating_sub(2),
        StressPlacement::Antepenultimate => n.saturating_sub(3),
        StressPlacement::LatinRule => match n {
            1 => 0,
            2 => 0, // penult == first
            _ => {
                let penult = n - 2;
                if heavy(&sylls[penult]) { penult } else { n - 3 }
            }
        },
    }
}

/// LP-H — heaviness by the language's `weight.heavy` shapes.
pub fn is_heavy_by(w: &Weight, s: &Syllable) -> bool {
    (w.closed && !s.coda.is_empty()) || (w.long && s.nucleus.len() > 1)
}

/// A syllable is *heavy* if it is closed (has a coda) or has a branching
/// nucleus (a long vowel / diphthong) — the standard weight criterion the
/// Latin rule turns on.
pub fn is_heavy(s: &Syllable) -> bool {
    !s.coda.is_empty() || s.nucleus.len() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syl(onset: &[&str], nucleus: &[&str], coda: &[&str]) -> Syllable {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect();
        Syllable { onset: v(onset), nucleus: v(nucleus), coda: v(coda) }
    }

    fn light(n: usize) -> Vec<Syllable> {
        (0..n).map(|_| syl(&["t"], &["a"], &[])).collect()
    }

    fn rule(p: StressPlacement) -> StressRule {
        StressRule::of(p)
    }

    #[test]
    fn fixed_placements() {
        let w = light(4);
        assert_eq!(primary_stress(&rule(StressPlacement::Initial), &w), Some(0));
        assert_eq!(primary_stress(&rule(StressPlacement::Final), &w), Some(3));
        assert_eq!(primary_stress(&rule(StressPlacement::Penultimate), &w), Some(2));
        assert_eq!(primary_stress(&rule(StressPlacement::Antepenultimate), &w), Some(1));
    }

    #[test]
    fn short_words_clamp() {
        let one = light(1);
        assert_eq!(primary_stress(&rule(StressPlacement::Penultimate), &one), Some(0));
        assert_eq!(primary_stress(&rule(StressPlacement::Antepenultimate), &one), Some(0));
        assert_eq!(primary_stress(&rule(StressPlacement::Final), &one), Some(0));
        assert_eq!(primary_stress(&rule(StressPlacement::Initial), &[]), None);
    }

    #[test]
    fn latin_rule_follows_penult_weight() {
        // 3 syllables, penult LIGHT → antepenult.
        let mut w = light(3);
        assert_eq!(primary_stress(&rule(StressPlacement::LatinRule), &w), Some(0));
        // penult HEAVY (closed) → penult.
        w[1] = syl(&["t"], &["a"], &["n"]);
        assert_eq!(primary_stress(&rule(StressPlacement::LatinRule), &w), Some(1));
        // penult heavy via long nucleus → penult.
        w[1] = syl(&["t"], &["a", "a"], &[]);
        assert_eq!(primary_stress(&rule(StressPlacement::LatinRule), &w), Some(1));
    }

    #[test]
    fn weight_classification() {
        assert!(!is_heavy(&syl(&["t"], &["a"], &[]))); // open short
        assert!(is_heavy(&syl(&["t"], &["a"], &["n"]))); // closed
        assert!(is_heavy(&syl(&[], &["a", "i"], &[]))); // diphthong
    }

    fn parse(body: &str) -> StressRule {
        crate::hjson_guard::from_str(body).unwrap()
    }

    #[test]
    fn a_heavy_syllable_draws_the_stress() {
        // Penultimate by default; a closed syllable in the last three takes it.
        let r = parse(r#"{ primary: "penultimate", weight: { heavy: ["CVC"], attract: true } }"#);
        let mut w = light(4);
        assert_eq!(pattern(&r, &w).primary, Some(2));
        w[1] = syl(&["t"], &["a"], &["n"]);
        assert_eq!(pattern(&r, &w).primary, Some(1));
        w[3] = syl(&["t"], &["a"], &["n"]);
        assert_eq!(pattern(&r, &w).primary, Some(3), "the heavy syllable nearest the edge wins");
        // A long vowel is not heavy when only CVC is.
        let mut w = light(4);
        w[1] = syl(&["t"], &["a", "a"], &[]);
        assert_eq!(pattern(&r, &w).primary, Some(2));
        // Outside the window, weight does nothing.
        let mut w = light(5);
        w[0] = syl(&["t"], &["a"], &["n"]);
        assert_eq!(pattern(&r, &w).primary, Some(3));
    }

    #[test]
    fn secondary_stress_alternates_from_the_primary() {
        let r = parse(r#"{ primary: "penultimate", secondary: "alternating" }"#);
        let p = pattern(&r, &light(7));
        assert_eq!(p.primary, Some(5));
        assert_eq!(p.secondary, vec![1, 3]);
        let r = parse(r#"{ primary: "initial", secondary: "alternating", direction: "right" }"#);
        assert_eq!(pattern(&r, &light(6)).secondary, vec![2, 4]);
        let r = parse(r#"{ primary: "initial" }"#);
        assert!(pattern(&r, &light(6)).secondary.is_empty());
    }

    #[test]
    fn affixes_attract_pre_stress_or_stay_neutral() {
        let r = parse(
            r#"{ primary: "initial", exceptions: [ { affix: "pst", kind: "attract" },
                 { affix: "neg", kind: "pre_stressing" }, { affix: "def", kind: "neutral" } ] }"#,
        );
        let cx = |tags: &[Option<&str>]| StressContext {
            affix_of: tags.iter().map(|t| t.map(str::to_string)).collect(),
            ..Default::default()
        };
        let w = light(4);
        // ka.ta + PST(1 syllable) + …: the attracting affix takes the stress.
        assert_eq!(pattern_in(&r, &w, &cx(&[None, None, Some("pst"), None])).primary, Some(2));
        // A pre-stressing suffix puts it on the syllable before itself.
        assert_eq!(pattern_in(&r, &w, &cx(&[None, None, None, Some("neg")])).primary, Some(2));
        // A neutral prefix leaves the domain: initial stress lands on the stem.
        assert_eq!(pattern_in(&r, &w, &cx(&[Some("def"), None, None, None])).primary, Some(1));
        // A root's fixed stress (2nd root syllable), after a neutral prefix.
        let fixed = StressContext { lexical: Some(2), root_start: 1, ..cx(&[Some("def")]) };
        assert_eq!(pattern_in(&r, &w, &fixed).primary, Some(2));
        // A cell's stress shift overrides everything.
        let shift = StressContext { cell: Some(StressPlacement::Final), ..cx(&[None, None, Some("pst")]) };
        assert_eq!(pattern_in(&r, &w, &shift).primary, Some(3));
    }
}
