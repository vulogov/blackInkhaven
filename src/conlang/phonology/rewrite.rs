//! Generic ordered context-rewrite engine (LANG-1 P1.6; LANG-PROSE LP-A).
//!
//! The shared core behind allophony, diachronic sound change, varieties,
//! ablaut and tone sandhi: apply a list of [`AllophonyRule`]s in order to a
//! sequence of string items, each rule a pass over the previous rule's output
//! (feeding order). Contexts are read off the rule's *input*, so one pass is
//! simultaneous: a rule never sees its own output within the pass (unless the
//! rule is `iterative`).
//!
//! Atoms (see [`PatternAtom`]): a class name or a literal item, `#` (word
//! edge), and since LP-A a feature matrix `[+voice -son]`, a set `{p, t}`, an
//! optional group `(C)`, a repetition `C*`, a syllable boundary `$` (word
//! edges count) and a morpheme boundary `+`. Morpheme boundaries travel *out
//! of band* — a `bounds` vector beside the items, carried through every
//! rewrite — so no consumer ever sees a `+` in a form.
//!
//! The replacement ([`RhsAtom`]) is literal segments, or — aligned position
//! by position with the target — a set (`{p t k} > {b d g}`), a class whose
//! members line up with the target's class, or a feature change
//! (`[-voice] > [+voice]`: the inventory segment that differs only there).
//! Pure and deterministic.

use std::collections::BTreeMap;

use crate::conlang::features::{self, Feat, FEATURE_NAMES};
use crate::conlang::types::{AllophonyRule, Direction, FeatureSpec, PatternAtom, Phonology, RhsAtom};

type Classes = BTreeMap<String, Vec<String>>;

/// The most passes an `iterative` rule gets before it is stopped.
const MAX_ITERATIONS: usize = 32;
/// The most variant forms [`variants`] returns.
const MAX_VARIANTS: usize = 8;

/// What a rule set is evaluated against: the class map, and — when the rules
/// run over phonemes — the phonology, for feature changes (the inventory to
/// pick from) and `$` (syllabification).
#[derive(Clone, Copy)]
pub struct Env<'a> {
    pub classes: &'a Classes,
    pub phon: Option<&'a Phonology>,
}

impl<'a> Env<'a> {
    pub fn classes(classes: &'a Classes) -> Self {
        Env { classes, phon: None }
    }

    pub fn phonology(phon: &'a Phonology) -> Self {
        Env { classes: &phon.classes, phon: Some(phon) }
    }
}

/// Apply every non-optional rule in order to `items` (class map only — the
/// tone-sandhi entry point and the historical signature).
pub fn apply_ordered(items: &[String], rules: &[AllophonyRule], classes: &Classes) -> Vec<String> {
    apply_in(items, rules, Env::classes(classes))
}

/// Apply every non-optional rule in order, with the full environment.
pub fn apply_in(items: &[String], rules: &[AllophonyRule], env: Env) -> Vec<String> {
    let bounds = vec![false; items.len() + 1];
    apply_marked(items, &bounds, rules, env).0
}

/// [`apply_in`] over a form that carries morpheme boundaries: `bounds[i]` is
/// a boundary before `items[i]` (`bounds.len() == items.len() + 1`). Returns
/// the surface and its boundaries, moved through every insertion and
/// deletion (a boundary inside a rewritten span is dropped).
pub fn apply_marked(
    items: &[String],
    bounds: &[bool],
    rules: &[AllophonyRule],
    env: Env,
) -> (Vec<String>, Vec<bool>) {
    let enabled: Vec<bool> = rules.iter().map(|r| !r.optional).collect();
    run(items, bounds, rules, &enabled, env)
}

/// Run `rules` with an explicit on/off mask (the variant and report paths).
pub(crate) fn run(
    items: &[String],
    bounds: &[bool],
    rules: &[AllophonyRule],
    enabled: &[bool],
    env: Env,
) -> (Vec<String>, Vec<bool>) {
    // An insertion rule (empty focus, empty context) emits its RHS at every
    // position, so one pass can double the length; k such rules chain to 2^k·L.
    // Bound the working sequence so a pathological hand-authored phonology can't
    // OOM/hang every surface derivation. len·64 is far beyond any real allophony.
    let cap = items.len().saturating_mul(64).max(256);
    let mut seq = items.to_vec();
    let mut b = normalized_bounds(bounds, items.len());
    for (rule, on) in rules.iter().zip(enabled) {
        if !*on {
            continue;
        }
        (seq, b) = apply_one(&seq, &b, rule, env);
        if seq.len() > cap {
            seq.truncate(cap);
            b.truncate(cap + 1);
        }
    }
    (seq, b)
}

/// Apply one rule (respecting its direction and `iterative`).
pub fn apply_one(seq: &[String], bounds: &[bool], rule: &AllophonyRule, env: Env) -> (Vec<String>, Vec<bool>) {
    let mut cur = (seq.to_vec(), normalized_bounds(bounds, seq.len()));
    let passes = if rule.iterative { MAX_ITERATIONS } else { 1 };
    let cap = seq.len().saturating_mul(64).max(256);
    for _ in 0..passes {
        let next = match rule.direction {
            Direction::Ltr => pass(&cur.0, &cur.1, rule, env),
            Direction::Rtl => {
                let (rs, rb) = reversed(&cur.0, &cur.1);
                let flipped = flip(rule);
                let (os, ob) = pass(&rs, &rb, &flipped, env);
                reversed(&os, &ob)
            }
        };
        let done = next.0 == cur.0;
        cur = next;
        if done || cur.0.len() > cap {
            break;
        }
    }
    cur
}

/// Whether `rule` would change `seq` (the report's "fires").
pub fn fires(seq: &[String], rule: &AllophonyRule, env: Env) -> bool {
    let b = vec![false; seq.len() + 1];
    apply_one(seq, &b, rule, env).0 != seq
}

/// The variant surfaces the optional rules produce: each optional rule on by
/// itself (in its place in the order), then all of them together — distinct,
/// different from the canonical form, at most [`MAX_VARIANTS`].
pub fn variants(items: &[String], rules: &[AllophonyRule], env: Env) -> Vec<Vec<String>> {
    let optional: Vec<usize> = rules.iter().enumerate().filter(|(_, r)| r.optional).map(|(i, _)| i).collect();
    if optional.is_empty() {
        return Vec::new();
    }
    let bounds = vec![false; items.len() + 1];
    let base: Vec<bool> = rules.iter().map(|r| !r.optional).collect();
    let canonical = run(items, &bounds, rules, &base, env).0;
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut masks: Vec<Vec<bool>> = optional
        .iter()
        .map(|&i| {
            let mut m = base.clone();
            m[i] = true;
            m
        })
        .collect();
    if optional.len() > 1 {
        masks.push(vec![true; rules.len()]);
    }
    for m in masks {
        let v = run(items, &bounds, rules, &m, env).0;
        if v != canonical && !out.contains(&v) {
            out.push(v);
            if out.len() >= MAX_VARIANTS {
                break;
            }
        }
    }
    out
}

fn normalized_bounds(bounds: &[bool], n: usize) -> Vec<bool> {
    let mut b = bounds.to_vec();
    b.resize(n + 1, false);
    b
}

fn reversed(seq: &[String], bounds: &[bool]) -> (Vec<String>, Vec<bool>) {
    let s: Vec<String> = seq.iter().rev().cloned().collect();
    let b: Vec<bool> = bounds.iter().rev().copied().collect();
    (s, b)
}

/// The mirror image of a rule, for a right-to-left scan over a reversed form.
fn flip(rule: &AllophonyRule) -> AllophonyRule {
    fn rev_atoms(atoms: &[PatternAtom]) -> Vec<PatternAtom> {
        atoms
            .iter()
            .rev()
            .map(|a| match a {
                PatternAtom::Optional(g) => PatternAtom::Optional(rev_atoms(g)),
                PatternAtom::Repeat(g) => PatternAtom::Repeat(rev_atoms(g)),
                other => other.clone(),
            })
            .collect()
    }
    AllophonyRule {
        lhs: rule.lhs.iter().rev().cloned().collect(),
        rhs: rule.rhs.iter().rev().cloned().collect(),
        left: rev_atoms(&rule.right),
        right: rev_atoms(&rule.left),
        direction: Direction::Ltr,
        iterative: false,
        ..rule.clone()
    }
}

/// Where the context matcher reads: the input form, its morpheme boundaries
/// and (lazily) its syllable boundaries.
struct Ctx<'a> {
    seq: &'a [String],
    bounds: &'a [bool],
    syll: std::cell::OnceCell<Vec<bool>>,
    env: Env<'a>,
}

impl Ctx<'_> {
    fn syllable_at(&self, pos: usize) -> bool {
        if pos == 0 || pos == self.seq.len() {
            return true;
        }
        let marks = self.syll.get_or_init(|| syllable_marks(self.seq, self.env.phon));
        marks.get(pos).copied().unwrap_or(false)
    }

    fn morpheme_at(&self, pos: usize) -> bool {
        self.bounds.get(pos).copied().unwrap_or(false)
    }
}

/// `marks[i]` — a syllable boundary before `seq[i]`.
fn syllable_marks(seq: &[String], phon: Option<&Phonology>) -> Vec<bool> {
    let mut marks = vec![false; seq.len() + 1];
    let Some(phon) = phon else {
        return marks;
    };
    let mut off = 0usize;
    for syl in crate::conlang::phonology::syllable::syllabify(phon, seq) {
        marks[off] = true;
        off += syl.onset.len() + syl.nucleus.len() + syl.coda.len();
    }
    if off <= seq.len() {
        marks[off] = true;
    }
    marks
}

fn pass(seq: &[String], bounds: &[bool], rule: &AllophonyRule, env: Env) -> (Vec<String>, Vec<bool>) {
    let ctx = Ctx { seq, bounds, syll: std::cell::OnceCell::new(), env };
    let focus_len = rule.lhs.len();
    let mut out: Vec<String> = Vec::with_capacity(seq.len());
    let mut ob: Vec<bool> = Vec::with_capacity(seq.len() + 1);
    let mut i = 0usize;
    // Push the boundary that stands before input position `i`.
    let mark = |ob: &mut Vec<bool>, out_len: usize, at: bool| {
        if ob.len() <= out_len {
            ob.resize(out_len + 1, false);
        }
        if at {
            ob[out_len] = true;
        }
    };
    while i <= seq.len() {
        mark(&mut ob, out.len(), bounds.get(i).copied().unwrap_or(false));
        let focus_fits = i + focus_len <= seq.len();
        let matched = focus_fits
            && focus_matches(env, &rule.lhs, &seq[i..i + focus_len])
            && match_left(&ctx, &rule.left, i)
            && match_right(&ctx, &rule.right, i + focus_len);

        if matched {
            let rep = replacement(env, rule, &seq[i..i + focus_len]);
            let start = out.len();
            // A same-length rewrite keeps the boundaries inside it by position.
            if rep.len() == focus_len {
                for k in 1..focus_len {
                    if bounds.get(i + k).copied().unwrap_or(false) {
                        mark(&mut ob, start + k, true);
                    }
                }
            }
            out.extend(rep);
            if focus_len == 0 {
                if i < seq.len() {
                    out.push(seq[i].clone());
                }
                i += 1;
            } else {
                i += focus_len;
            }
        } else {
            if i < seq.len() {
                out.push(seq[i].clone());
            }
            i += 1;
        }
    }
    ob.resize(out.len() + 1, false);
    // Word edges are not morpheme boundaries.
    ob[0] = false;
    let n = out.len();
    ob[n] = false;
    (out, ob)
}

/// Every target atom matches its segment, in order (`focus.len() == lhs.len()`
/// is the caller's guarantee).
fn focus_matches(env: Env, lhs: &[PatternAtom], focus: &[String]) -> bool {
    lhs.len() == focus.len() && lhs.iter().zip(focus).all(|(atom, seg)| segment_matches(env, atom, seg))
}

/// The right context, matched forward from `pos`, with backtracking over
/// optional and repeated groups.
fn match_right(ctx: &Ctx, atoms: &[PatternAtom], pos: usize) -> bool {
    let Some((first, rest)) = atoms.split_first() else {
        return true;
    };
    match first {
        PatternAtom::Boundary => pos == ctx.seq.len() && match_right(ctx, rest, pos),
        PatternAtom::Syllable => ctx.syllable_at(pos) && match_right(ctx, rest, pos),
        PatternAtom::Morpheme => ctx.morpheme_at(pos) && match_right(ctx, rest, pos),
        PatternAtom::Optional(g) => {
            let with: Vec<PatternAtom> = g.iter().chain(rest).cloned().collect();
            match_right(ctx, &with, pos) || match_right(ctx, rest, pos)
        }
        PatternAtom::Repeat(g) => {
            if match_right(ctx, rest, pos) {
                return true;
            }
            // One more copy of the group, then the repetition again — only
            // when the copy consumed a segment (no infinite zero-width loop).
            group_ends_right(ctx, g, pos).into_iter().any(|end| end > pos && match_right(ctx, atoms, end))
        }
        seg => pos < ctx.seq.len() && segment_matches(ctx.env, seg, &ctx.seq[pos]) && match_right(ctx, rest, pos + 1),
    }
}

/// Every position a forward match of `group` starting at `pos` can end at.
fn group_ends_right(ctx: &Ctx, group: &[PatternAtom], pos: usize) -> Vec<usize> {
    let mut ends = Vec::new();
    for end in pos..=ctx.seq.len() {
        if fixed_match_right(ctx, group, pos, end) {
            ends.push(end);
        }
    }
    ends
}

/// `group` matches exactly `seq[pos..end]`.
fn fixed_match_right(ctx: &Ctx, group: &[PatternAtom], pos: usize, end: usize) -> bool {
    let Some((first, rest)) = group.split_first() else {
        return pos == end;
    };
    match first {
        PatternAtom::Boundary => pos == ctx.seq.len() && fixed_match_right(ctx, rest, pos, end),
        PatternAtom::Syllable => ctx.syllable_at(pos) && fixed_match_right(ctx, rest, pos, end),
        PatternAtom::Morpheme => ctx.morpheme_at(pos) && fixed_match_right(ctx, rest, pos, end),
        PatternAtom::Optional(g) => {
            let with: Vec<PatternAtom> = g.iter().chain(rest).cloned().collect();
            fixed_match_right(ctx, &with, pos, end) || fixed_match_right(ctx, rest, pos, end)
        }
        PatternAtom::Repeat(g) => {
            if fixed_match_right(ctx, rest, pos, end) {
                return true;
            }
            (pos + 1..=end).any(|mid| fixed_match_right(ctx, g, pos, mid) && fixed_match_right(ctx, group, mid, end))
        }
        seg => {
            pos < end
                && segment_matches(ctx.env, seg, &ctx.seq[pos])
                && fixed_match_right(ctx, rest, pos + 1, end)
        }
    }
}

/// The left context, matched backward from `pos` (its last atom touches the
/// target).
fn match_left(ctx: &Ctx, atoms: &[PatternAtom], pos: usize) -> bool {
    let Some((last, rest)) = atoms.split_last() else {
        return true;
    };
    match last {
        PatternAtom::Boundary => pos == 0 && match_left(ctx, rest, pos),
        PatternAtom::Syllable => ctx.syllable_at(pos) && match_left(ctx, rest, pos),
        PatternAtom::Morpheme => ctx.morpheme_at(pos) && match_left(ctx, rest, pos),
        PatternAtom::Optional(g) => {
            let with: Vec<PatternAtom> = rest.iter().chain(g).cloned().collect();
            match_left(ctx, &with, pos) || match_left(ctx, rest, pos)
        }
        PatternAtom::Repeat(g) => {
            if match_left(ctx, rest, pos) {
                return true;
            }
            (0..pos).rev().any(|start| fixed_match_right(ctx, g, start, pos) && match_left(ctx, atoms, start))
        }
        seg => pos > 0 && segment_matches(ctx.env, seg, &ctx.seq[pos - 1]) && match_left(ctx, rest, pos - 1),
    }
}

/// A one-segment atom against a segment.
pub(crate) fn segment_matches(env: Env, atom: &PatternAtom, seg: &str) -> bool {
    match atom {
        PatternAtom::Symbol(s) => symbol_matches(env.classes, s, seg),
        PatternAtom::Set(m) => m.iter().any(|s| symbol_matches(env.classes, s, seg)),
        PatternAtom::Features(spec) => features_match(spec, seg),
        _ => false,
    }
}

/// A `Symbol` matches a class member when the symbol names a declared class,
/// otherwise it matches the literal item.
fn symbol_matches(classes: &Classes, s: &str, seg: &str) -> bool {
    match classes.get(s) {
        Some(members) => members.iter().any(|m| m == seg),
        None => s == seg,
    }
}

/// The feature row of a segment, read leniently: the exact symbol, then
/// ASCII `g` as IPA `ɡ`, a two-letter affricate with its tie bar, and last
/// the base symbol with length marks and combining diacritics removed.
pub fn lenient_features(seg: &str) -> Option<&'static features::FeatureSet> {
    if let Some(f) = features::features(seg) {
        return Some(f);
    }
    let g = seg.replace('g', "ɡ");
    if let Some(f) = features::features(&g) {
        return Some(f);
    }
    let chars: Vec<char> = g.chars().collect();
    if chars.len() == 2 {
        let tied: String = [chars[0], '\u{0361}', chars[1]].iter().collect();
        if let Some(f) = features::features(&tied) {
            return Some(f);
        }
    }
    let base: String = g.chars().filter(|c| !is_modifier(*c)).collect();
    if base != g && !base.is_empty() {
        return lenient_features(&base);
    }
    None
}

/// Length marks and combining diacritics (but not the affricate tie bar).
fn is_modifier(c: char) -> bool {
    matches!(c, 'ː' | 'ˑ' | 'ʰ' | 'ʷ' | 'ʲ' | 'ˀ')
        || (('\u{0300}'..='\u{036F}').contains(&c) && c != '\u{0361}')
}

fn feature_index(name: &str) -> Option<usize> {
    FEATURE_NAMES.iter().position(|n| *n == name)
}

fn features_match(spec: &FeatureSpec, seg: &str) -> bool {
    let Some(fs) = lenient_features(seg) else {
        return false;
    };
    spec.iter().all(|(plus, name)| {
        feature_index(name).is_some_and(|i| fs.vals[i] == if *plus { Feat::Plus } else { Feat::Minus })
    })
}

/// The replacement for a matched focus.
fn replacement(env: Env, rule: &AllophonyRule, focus: &[String]) -> Vec<String> {
    let aligned = rule.rhs.len() == rule.lhs.len();
    rule.rhs
        .iter()
        .enumerate()
        .map(|(j, r)| match r {
            RhsAtom::Literal(s) => {
                // A class aligned with a class or set maps by member index.
                if aligned && env.classes.contains_key(s) {
                    let target = &env.classes[s];
                    return member_index(env, &rule.lhs[j], &focus[j])
                        .and_then(|k| target.get(k).cloned())
                        .unwrap_or_else(|| focus[j].clone());
                }
                s.clone()
            }
            RhsAtom::Set(members) => member_index(env, &rule.lhs[j], &focus[j])
                .and_then(|k| members.get(k).cloned())
                .unwrap_or_else(|| focus[j].clone()),
            RhsAtom::Features(spec) => feature_change(env, &focus[j], spec).unwrap_or_else(|| focus[j].clone()),
        })
        .collect()
}

/// The position of `seg` among the members of the target atom (a set's
/// members in order — a member that is itself a class counts as one slot —
/// or a class's members).
fn member_index(env: Env, atom: &PatternAtom, seg: &str) -> Option<usize> {
    match atom {
        PatternAtom::Set(m) => m.iter().position(|s| symbol_matches(env.classes, s, seg)),
        PatternAtom::Symbol(s) => env.classes.get(s).and_then(|members| members.iter().position(|m| m == seg)),
        _ => None,
    }
}

/// The segment `seg` becomes when the features in `spec` are set: a symbol
/// whose whole feature row equals `seg`'s with those values changed — chosen
/// from the inventory when there is one (else the feature table), preferring
/// one that keeps `seg`'s length marks and diacritics.
pub fn feature_change(env: Env, seg: &str, spec: &FeatureSpec) -> Option<String> {
    let src = lenient_features(seg)?;
    let mut want = src.vals;
    for (plus, name) in spec {
        let i = feature_index(name)?;
        want[i] = if *plus { Feat::Plus } else { Feat::Minus };
    }
    if want == src.vals {
        return Some(seg.to_string());
    }
    let marks: String = seg.chars().filter(|c| is_modifier(*c)).collect();
    let candidates: Vec<String> = match env.phon {
        Some(p) if !p.phonemes.is_empty() => p.phonemes.iter().map(|ph| ph.ipa.clone()).collect(),
        _ => features::symbols().map(str::to_string).collect(),
    };
    let mut hits: Vec<&String> =
        candidates.iter().filter(|c| lenient_features(c).is_some_and(|f| f.vals == want)).collect();
    hits.sort_by_key(|c| {
        let cm: String = c.chars().filter(|ch| is_modifier(*ch)).collect();
        (cm != marks, c.chars().count(), (*c).clone())
    });
    hits.first().map(|s| (*s).clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conlang::types::{Phoneme, PhonemeKind};

    fn rule(s: &str) -> AllophonyRule {
        AllophonyRule::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn seq(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn joined(v: &[String]) -> String {
        v.join(" ")
    }

    fn classes() -> Classes {
        [
            ("C".to_string(), seq("p t k b d g m n s")),
            ("V".to_string(), seq("a e i o u")),
            ("Vl".to_string(), seq("p t k")),
            ("Vd".to_string(), seq("b d g")),
        ]
        .into_iter()
        .collect()
    }

    fn phon() -> Phonology {
        let mut p = Phonology::default();
        for c in ["p", "t", "k", "b", "d", "ɡ", "m", "n", "s", "z", "f", "v"] {
            p.phonemes.push(Phoneme { ipa: c.into(), romanize: None, kind: PhonemeKind::Consonant, sonority: None });
        }
        for v in ["a", "e", "i", "o", "u", "aː"] {
            p.phonemes.push(Phoneme { ipa: v.into(), romanize: None, kind: PhonemeKind::Vowel, sonority: None });
        }
        p.classes = classes();
        p
    }

    fn run1(rules: &[&str], form: &str) -> String {
        let rs: Vec<AllophonyRule> = rules.iter().map(|r| rule(r)).collect();
        let c = classes();
        joined(&apply_ordered(&seq(form), &rs, &c))
    }

    fn run_p(rules: &[AllophonyRule], form: &str) -> String {
        let p = phon();
        joined(&apply_in(&seq(form), rules, Env::phonology(&p)))
    }

    #[test]
    fn the_module_doc_examples_still_hold() {
        assert_eq!(run1(&["k > tʃ / _ i"], "k i k a"), "tʃ i k a");
        assert_eq!(run1(&["d > t / _ #"], "a d a d"), "a d a t");
        assert_eq!(run1(&["∅ > ə / C _ C"], "a p t a"), "a p ə t a");
        assert_eq!(run1(&["V > ∅ / _ #"], "t a k a"), "t a k");
        assert_eq!(run1(&["a i > e / _ #"], "t a i"), "t e");
        assert_eq!(run1(&["t > t s / _ i"], "t i"), "t s i");
    }

    #[test]
    fn rules_feed_in_order_and_a_pass_reads_its_input() {
        // Feeding: the first rule creates the second's input.
        assert_eq!(run1(&["a > i / _ k", "k > tʃ / _ i"], "a k i"), "i tʃ i");
        // One pass is simultaneous: `a > b / a _` over `a a a` reads the input.
        assert_eq!(run1(&["a > b / a _"], "a a a"), "a b b");
    }

    #[test]
    fn feature_matrices_match_by_the_table() {
        let p = phon();
        let r = rule("[-voice -son] > [+voice] / V _ V");
        assert_eq!(run_p(std::slice::from_ref(&r), "a t a"), "a d a");
        assert_eq!(run_p(std::slice::from_ref(&r), "a s a"), "a z a");
        assert_eq!(run_p(std::slice::from_ref(&r), "a p a"), "a b a");
        // A voiced stop and a nasal are untouched; outside the context too.
        assert_eq!(run_p(std::slice::from_ref(&r), "a m a"), "a m a");
        assert_eq!(run_p(std::slice::from_ref(&r), "t a"), "t a");
        // ASCII `g` reads as IPA `ɡ`.
        assert!(features_match(&vec![(true, "voice".into()), (true, "dorsal".into())], "g"));
        // Devoicing picks the inventory member, not some other table symbol.
        assert_eq!(feature_change(Env::phonology(&p), "ɡ", &vec![(false, "voice".into())]).as_deref(), Some("k"));
    }

    #[test]
    fn sets_and_classes_map_position_by_position() {
        assert_eq!(run1(&["{p t k} > {b d g} / V _ V"], "a p a t a k a"), "a b a d a g a");
        assert_eq!(run1(&["Vl > Vd / V _ V"], "a k a"), "a g a");
        // A set in a context is a plain alternation.
        assert_eq!(run1(&["a > e / _ {t, k}"], "a t a k a p"), "e t e k a p");
        // A literal replacement still emits the literal.
        assert_eq!(run1(&["{p, t} > h / _ #"], "a p"), "a h");
    }

    #[test]
    fn optional_and_repeated_context_atoms() {
        // `(C)` — with or without a consonant before the boundary.
        let r = &["a > ə / _ (C) #"];
        assert_eq!(run1(r, "t a"), "t ə");
        assert_eq!(run1(r, "t a k"), "t ə k");
        assert_eq!(run1(r, "t a k t"), "t a k t");
        // `C*` — any number of consonants.
        let r = &["a > ə / _ C* #"];
        assert_eq!(run1(r, "t a k t s"), "t ə k t s");
        assert_eq!(run1(r, "t a k a"), "t a k ə");
        // A repeated group on the left.
        let r = &["i > e / # (C V)* C _"];
        assert_eq!(run1(r, "t a k i"), "t a k e");
        assert_eq!(run1(r, "t i"), "t e");
        assert_eq!(run1(r, "a k i"), "a k i");
    }

    #[test]
    fn syllable_boundaries_read_the_syllabification() {
        let mut p = phon();
        p.allophony = vec![rule("[-son] > [+voice] / V _ $")];
        // ap.ta: the /p/ closes its syllable; the /t/ opens one.
        let out = apply_in(&seq("a p t a"), &p.allophony, Env::phonology(&p));
        assert_eq!(joined(&out), "a b t a");
        // a.pa: no syllable ends after the /p/.
        let out = apply_in(&seq("a p a"), &p.allophony, Env::phonology(&p));
        assert_eq!(joined(&out), "a p a");
        // Without a phonology, `$` is only the word edge.
        let c = classes();
        let r = rule("a > e / _ $");
        assert_eq!(joined(&apply_ordered(&seq("t a t a"), std::slice::from_ref(&r), &c)), "t a t e");
    }

    #[test]
    fn morpheme_boundaries_travel_out_of_band() {
        let c = classes();
        let rules = [rule("t > s / _ + i"), rule("∅ > ə / C + _ C")];
        // root `kat` + suffix `i`, and root `kat` + suffix `ti`.
        let (s, b) = apply_marked(&seq("k a t i"), &[false, false, false, true, false], &rules[..1], Env::classes(&c));
        assert_eq!(joined(&s), "k a s i");
        assert_eq!(b, vec![false, false, false, true, false]);
        // The same string without the boundary does not change.
        assert_eq!(run1(&["t > s / _ + i"], "k a t i"), "k a t i");
        // An insertion keeps the boundary in front of what follows it.
        let (s, b) = apply_marked(&seq("k a t t i"), &[false, false, false, true, false, false], &rules[1..], Env::classes(&c));
        assert_eq!(joined(&s), "k a t ə t i");
        assert_eq!(b.iter().filter(|x| **x).count(), 1);
    }

    #[test]
    fn direction_and_iteration() {
        let c = classes();
        let mut ltr = rule("a > b / a _");
        assert_eq!(joined(&apply_ordered(&seq("a a a"), std::slice::from_ref(&ltr), &c)), "a b b");
        ltr.direction = Direction::Rtl;
        // Right to left: the context is still the rule's input, read from
        // the right — the leftmost `a` has no `a` before it.
        assert_eq!(joined(&apply_ordered(&seq("a a a"), std::slice::from_ref(&ltr), &c)), "a b b");
        // A spreading rule: iterative harmony left to right.
        let mut spread = rule("i > u / u C _");
        assert_eq!(joined(&apply_ordered(&seq("u t i t i"), std::slice::from_ref(&spread), &c)), "u t u t i");
        spread.iterative = true;
        assert_eq!(joined(&apply_ordered(&seq("u t i t i"), std::slice::from_ref(&spread), &c)), "u t u t u");
        // Right-to-left spreading from the end.
        let mut back = rule("i > u / _ C u");
        back.direction = Direction::Rtl;
        back.iterative = true;
        assert_eq!(joined(&apply_ordered(&seq("i t i t u"), std::slice::from_ref(&back), &c)), "u t u t u");
    }

    #[test]
    fn optional_rules_become_variants() {
        let c = classes();
        let mut opt = rule("t > ʔ / _ #");
        opt.optional = true;
        let mut opt2 = rule("a > ə / _ C #");
        opt2.optional = true;
        let rules = vec![rule("k > g / V _ V"), opt, opt2];
        let env = Env::classes(&c);
        assert_eq!(joined(&apply_in(&seq("a k a t"), &rules, env)), "a g a t");
        let v: Vec<String> = variants(&seq("a k a t"), &rules, env).iter().map(|v| joined(v)).collect();
        // Both on together gives `a g a ʔ` again (ʔ is not a C, so the
        // second rule cannot follow the first) — listed once.
        assert_eq!(v, vec!["a g a ʔ", "a g ə t"]);
        assert!(variants(&seq("a k a"), &rules[..1], env).is_empty());
    }

    #[test]
    fn the_insertion_cap_holds() {
        let c = classes();
        let rules: Vec<AllophonyRule> = (0..12).map(|_| rule("∅ > a")).collect();
        let out = apply_ordered(&seq("t"), &rules, &c);
        assert!(out.len() <= 256, "{}", out.len());
    }

    #[test]
    fn mapping_rules_that_do_not_line_up_are_refused() {
        assert!(AllophonyRule::parse("{p t} > {b d g}").unwrap_err().contains("same number"));
        assert!(AllophonyRule::parse("p t > [+voice]").unwrap_err().contains("same length"));
        assert!(AllophonyRule::parse("[+voice] > {a b}").unwrap_err().contains("set or a class"));
        assert!(AllophonyRule::parse("(C) > a").unwrap_err().contains("context"));
        assert!(AllophonyRule::parse("a > b*").unwrap_err().contains("context"));
        assert!(AllophonyRule::parse("a > b / _ [+wobbly]").unwrap_err().contains("unknown feature"));
        assert!(AllophonyRule::parse("a > b / _ (C").unwrap_err().contains("unclosed"));
        assert!(AllophonyRule::parse("a > + / _ C").unwrap_err().contains("boundary"));
    }
}
