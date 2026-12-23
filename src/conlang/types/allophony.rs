//! Allophony rules (LANG-1 P1.3).
//!
//! Synchronic surface-form derivation: stored phonemes are *underlying*;
//! ordered allophony rules rewrite them into the *surface* form shown in the
//! editor and the grammar book. Rules use the familiar SPE string notation
//!
//!   `k > tʃ / _ i`        palatalize /k/ to [tʃ] before /i/
//!   `d > t / _ #`         final devoicing
//!   `∅ > ə / C _ C`       epenthesis between two consonants
//!   `V > ∅ / _ #`         final-vowel deletion
//!
//! `>` (or `→`) separates target from replacement; `/` introduces the
//! context; `_` marks the target slot; `#` is a word boundary; `∅` / `0` is
//! the empty string (insertion when on the left, deletion when on the right).
//! A context token is a class name when one is declared, else a literal
//! phoneme — resolved at evaluation time against the inventory.
//!
//! Target and replacement are *sequences* (LANG-IMPROVE-1 LI-4): tokens are
//! split on whitespace exactly like a context, so `a i > e / _ #`
//! monophthongises a diphthong and `t > t s / _ i` emits two segments. A
//! single joined token (`ai > e`, `t > ts`) that is neither a declared unit
//! nor a class is split against the inventory when the rule is resolved
//! ([`AllophonyRule::resolve`], run by `Phonology::normalize` and by the
//! language model for every other rule set), so both spellings are the same
//! rule.

use serde::Deserialize;

/// One element of a context (or the target): a symbol (class-or-phoneme,
/// resolved against the inventory at eval time), a word boundary, or one of
/// the LANG-PROSE LP-A atoms — a feature matrix, a set, an optional group, a
/// repetition, a syllable or a morpheme boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternAtom {
    Symbol(String),
    /// `#` — the edge of the word.
    Boundary,
    /// `[+voice -son]` — any segment whose feature row agrees (LP-A).
    Features(FeatureSpec),
    /// `{p, t, k}` — any one of the members (each a class or a literal).
    Set(Vec<String>),
    /// `(C)` / `(C V)` — the group, or nothing. Contexts only.
    Optional(Vec<PatternAtom>),
    /// `C*` / `(C V)*` — zero or more of the group. Contexts only.
    Repeat(Vec<PatternAtom>),
    /// `$` — a syllable boundary (word edges count). Contexts only.
    Syllable,
    /// `+` — a morpheme boundary, carried by paradigm assembly. Contexts only.
    Morpheme,
}

/// A feature matrix: `(value, feature)` pairs, `true` for `+`.
pub type FeatureSpec = Vec<(bool, String)>;

/// One element of a replacement (LP-A): a literal segment, a set mapped by
/// position against the target, or a feature change of the aligned segment.
/// A literal that names a class, aligned with a class or set in the target,
/// also maps by position (`Cvl > Cvd` with equal-sized classes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RhsAtom {
    Literal(String),
    Set(Vec<String>),
    Features(FeatureSpec),
}

impl RhsAtom {
    /// The author's spelling of the atom.
    pub fn display(&self) -> String {
        match self {
            RhsAtom::Literal(s) => s.clone(),
            RhsAtom::Set(m) => format!("{{{}}}", m.join(", ")),
            RhsAtom::Features(f) => display_features(f),
        }
    }
}

/// `[+voice -son]`.
pub fn display_features(f: &FeatureSpec) -> String {
    let inner: Vec<String> = f.iter().map(|(v, n)| format!("{}{n}", if *v { '+' } else { '-' })).collect();
    format!("[{}]", inner.join(" "))
}

/// Which way a rule scans the word (LP-A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

/// A single ordered rewrite rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllophonyRule {
    pub name: String,
    /// Target segments, matched in order. Empty = ∅ (the rule inserts).
    pub lhs: Vec<PatternAtom>,
    /// Replacement, emitted in order. Empty = ∅ (the rule deletes).
    pub rhs: Vec<RhsAtom>,
    /// Left context (segments that must immediately precede the target).
    pub left: Vec<PatternAtom>,
    /// Right context (segments that must immediately follow the target).
    pub right: Vec<PatternAtom>,
    /// Optional rules describe a variant pronunciation; the canonical
    /// surface derivation skips them, and `rewrite::variants` lists them.
    pub optional: bool,
    /// Scan direction (`direction: rtl`), default left to right.
    pub direction: Direction,
    /// Re-apply until nothing changes (`iterative: true`), bounded.
    pub iterative: bool,
    /// The original SPE rule string (`k > tʃ / _ i`), for display.
    pub source: String,
    /// 3.26 LP-E — when the change happened (a diachronic rule) or set in (a
    /// variety's change): a Timeline year or an era name. `None` = undated.
    pub since: Option<String>,
}

impl PatternAtom {
    /// NFC-normalise a symbol atom (LB-3); a boundary is unchanged.
    pub fn normalize(&mut self) {
        match self {
            PatternAtom::Symbol(s) => super::norm::nfc_in_place(s),
            PatternAtom::Set(m) => m.iter_mut().for_each(super::norm::nfc_in_place),
            PatternAtom::Optional(g) | PatternAtom::Repeat(g) => g.iter_mut().for_each(PatternAtom::normalize),
            _ => {}
        }
    }

    /// Every symbol the atom names (a set's members, a group's symbols), for
    /// validation against the inventory.
    pub fn symbols(&self) -> Vec<&str> {
        match self {
            PatternAtom::Symbol(s) => vec![s.as_str()],
            PatternAtom::Set(m) => m.iter().map(String::as_str).collect(),
            PatternAtom::Optional(g) | PatternAtom::Repeat(g) => g.iter().flat_map(PatternAtom::symbols).collect(),
            _ => Vec::new(),
        }
    }

    /// Whether the atom consumes no segment (`#`, `$`, `+`).
    pub fn is_zero_width(&self) -> bool {
        matches!(self, PatternAtom::Boundary | PatternAtom::Syllable | PatternAtom::Morpheme)
    }

    /// Whether the atom matches exactly one segment.
    pub fn is_segment(&self) -> bool {
        matches!(self, PatternAtom::Symbol(_) | PatternAtom::Features(_) | PatternAtom::Set(_))
    }
}

impl RhsAtom {
    fn normalize(&mut self) {
        match self {
            RhsAtom::Literal(s) => super::norm::nfc_in_place(s),
            RhsAtom::Set(m) => m.iter_mut().for_each(super::norm::nfc_in_place),
            RhsAtom::Features(_) => {}
        }
    }
}

impl AllophonyRule {
    /// NFC-normalise the target, replacement and both contexts (LB-3).
    pub fn normalize(&mut self) {
        self.lhs.iter_mut().for_each(PatternAtom::normalize);
        self.rhs.iter_mut().for_each(RhsAtom::normalize);
        self.left.iter_mut().for_each(PatternAtom::normalize);
        self.right.iter_mut().for_each(PatternAtom::normalize);
    }

    /// Resolve joined tokens against a symbol space (LI-4): a target,
    /// replacement or context symbol that is neither a declared unit nor a
    /// class, but is a concatenation of declared units, is split into those
    /// units (greedy longest match, as [`split_units`]). `ai > e` with `a`
    /// and `i` in the inventory becomes `a i > e`; a declared `ai` or a class
    /// named `ai` is left alone. Idempotent.
    pub fn resolve(&mut self, units: &[&str], classes: &[&str]) {
        let split = |s: &str| -> Option<Vec<String>> {
            if classes.contains(&s) || units.contains(&s) {
                return None;
            }
            split_units(s, units).filter(|parts| parts.len() >= 2)
        };
        fn resolve_atoms(atoms: &mut Vec<PatternAtom>, split: &dyn Fn(&str) -> Option<Vec<String>>) {
            let mut out = Vec::with_capacity(atoms.len());
            for atom in atoms.drain(..) {
                match atom {
                    PatternAtom::Symbol(s) => match split(&s) {
                        Some(parts) => out.extend(parts.into_iter().map(PatternAtom::Symbol)),
                        None => out.push(PatternAtom::Symbol(s)),
                    },
                    PatternAtom::Optional(mut g) => {
                        resolve_atoms(&mut g, split);
                        out.push(PatternAtom::Optional(g));
                    }
                    PatternAtom::Repeat(mut g) => {
                        resolve_atoms(&mut g, split);
                        out.push(PatternAtom::Repeat(g));
                    }
                    b => out.push(b),
                }
            }
            *atoms = out;
        }
        resolve_atoms(&mut self.lhs, &split);
        resolve_atoms(&mut self.left, &split);
        resolve_atoms(&mut self.right, &split);
        // A replacement aligned position-for-position with a mapping target
        // stays whole: splitting it would break the alignment.
        let mapping = self.rhs.iter().any(|r| !matches!(r, RhsAtom::Literal(_)));
        let mut rhs = Vec::with_capacity(self.rhs.len());
        for r in self.rhs.drain(..) {
            match r {
                RhsAtom::Literal(s) if !mapping => match split(&s) {
                    Some(parts) => rhs.extend(parts.into_iter().map(RhsAtom::Literal)),
                    None => rhs.push(RhsAtom::Literal(s)),
                },
                other => rhs.push(other),
            }
        }
        self.rhs = rhs;
    }

    /// The raw target and replacement tokens of [`AllophonyRule::source`],
    /// before any inventory split — what the author actually wrote. `None`
    /// when the source does not parse (a rule built by hand in code).
    pub fn source_tokens(&self) -> Option<(Vec<String>, Vec<String>)> {
        let (lhs, rhs, _, _) = parse_rule(&self.source).ok()?;
        let lhs = lhs
            .into_iter()
            .filter_map(|a| match a {
                PatternAtom::Symbol(mut s) => {
                    super::norm::nfc_in_place(&mut s);
                    Some(s)
                }
                _ => None,
            })
            .collect();
        let rhs = rhs
            .into_iter()
            .filter_map(|r| match r {
                RhsAtom::Literal(mut s) => {
                    super::norm::nfc_in_place(&mut s);
                    Some(s)
                }
                _ => None,
            })
            .collect();
        Some((lhs, rhs))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    /// The replacement as display strings (a literal, `{b, d, g}`, `[+voice]`).
    pub fn rhs_strings(&self) -> Vec<String> {
        self.rhs.iter().map(RhsAtom::display).collect()
    }
}

/// Greedy longest-unit decomposition of `s` over `units`; `None` unless the
/// whole string is covered. Shared by rule resolution and validation.
pub fn split_units(s: &str, units: &[&str]) -> Option<Vec<String>> {
    let mut sorted: Vec<&str> = units.iter().copied().filter(|u| !u.is_empty()).collect();
    sorted.sort_by_key(|u| std::cmp::Reverse(u.chars().count()));
    let mut out = Vec::new();
    let mut rest = s;
    'outer: while !rest.is_empty() {
        for u in &sorted {
            if rest.starts_with(u) {
                out.push((*u).to_string());
                rest = &rest[u.len()..];
                continue 'outer;
            }
        }
        return None;
    }
    Some(out)
}

/// A second full decomposition of `s` over `units` that differs from `not`,
/// when one exists — the evidence that a greedy split was ambiguous. Bounded
/// depth-first search; `None` when the decomposition is unique.
pub fn alternative_split(s: &str, units: &[&str], not: &[String]) -> Option<Vec<String>> {
    fn go<'a>(rest: &str, units: &[&'a str], path: &mut Vec<String>, not: &[String], budget: &mut usize) -> Option<Vec<String>> {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        if rest.is_empty() {
            return (path.as_slice() != not).then(|| path.clone());
        }
        for u in units {
            if !u.is_empty() && rest.starts_with(u) {
                path.push((*u).to_string());
                if let Some(found) = go(&rest[u.len()..], units, path, not, budget) {
                    return Some(found);
                }
                path.pop();
            }
        }
        None
    }
    let mut budget = 4096usize;
    go(s, units, &mut Vec::new(), not, &mut budget)
}

/// Wire form: `{ name: "palatalization", rule: "k > tʃ / _ i", optional: false,
/// direction: "rtl", iterative: true }` (the last two LP-A, both optional).
#[derive(Deserialize)]
struct RawRule {
    #[serde(default)]
    name: String,
    rule: String,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    iterative: bool,
    #[serde(default, deserialize_with = "crate::conlang::dating::de_opt_when")]
    since: Option<String>,
}

impl TryFrom<RawRule> for AllophonyRule {
    type Error = String;

    fn try_from(r: RawRule) -> Result<Self, Self::Error> {
        let (lhs, rhs, left, right) = parse_rule(&r.rule)?;
        let direction = match r.direction.as_deref().map(|d| d.trim().to_ascii_lowercase()) {
            None => Direction::Ltr,
            Some(d) if d.is_empty() || d == "ltr" || d == "left_to_right" => Direction::Ltr,
            Some(d) if d == "rtl" || d == "right_to_left" => Direction::Rtl,
            Some(d) => return Err(format!("rule `{}`: direction `{d}` is not `ltr` or `rtl`", r.rule.trim())),
        };
        Ok(AllophonyRule {
            name: if r.name.trim().is_empty() {
                r.rule.trim().to_string()
            } else {
                r.name
            },
            lhs,
            rhs,
            left,
            right,
            optional: r.optional,
            direction,
            iterative: r.iterative,
            source: r.rule.trim().to_string(),
            since: r.since,
        })
    }
}

impl<'de> Deserialize<'de> for AllophonyRule {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        AllophonyRule::try_from(RawRule::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

impl AllophonyRule {
    #[cfg_attr(not(test), allow(dead_code))]
    /// Build a rule from its SPE string alone (tests).
    pub fn parse(rule: &str) -> Result<AllophonyRule, String> {
        AllophonyRule::try_from(RawRule {
            name: String::new(),
            rule: rule.into(),
            optional: false,
            direction: None,
            iterative: false,
            since: None,
        })
    }
}

/// Strip SPE slashes and whitespace from a token, and normalize the
/// empty-string markers (`∅`, `0`) to "".
fn clean(tok: &str) -> String {
    let t = tok.trim().trim_matches(|c| c == '/' || c == '[' || c == ']').trim();
    if t == "∅" || t == "0" {
        String::new()
    } else {
        t.to_string()
    }
}

/// Feature names and their short forms (LP-A), mapped to the names of
/// [`crate::conlang::features::FEATURE_NAMES`].
fn feature_name(raw: &str) -> Option<&'static str> {
    let n = raw.trim().to_ascii_lowercase();
    let full = match n.as_str() {
        "syl" | "syllabic" => "syllabic",
        "cons" | "consonantal" => "consonantal",
        "son" | "sonorant" => "sonorant",
        "cont" | "continuant" => "continuant",
        "voi" | "voice" | "voiced" => "voice",
        "nas" | "nasal" => "nasal",
        "lat" | "lateral" => "lateral",
        "lab" | "labial" => "labial",
        "cor" | "coronal" => "coronal",
        "dor" | "dorsal" => "dorsal",
        "ant" | "anterior" => "anterior",
        "strid" | "strident" => "strident",
        "hi" | "high" => "high",
        "lo" | "low" => "low",
        "bk" | "back" => "back",
        "rd" | "round" => "round",
        _ => return None,
    };
    Some(full)
}

/// A raw token of a rule side: a plain word or a bracketed group with its
/// bracket and an optional trailing `*`.
#[derive(Debug, PartialEq)]
enum Tok {
    Word(String),
    Group(char, String, bool),
}

/// Split a rule side on whitespace, keeping `[…]`, `{…}` and `(…)` groups
/// whole (nesting allowed) and noting a `*` after a word or a group.
fn tokenize(part: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = part.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || c == ',' {
            i += 1;
            continue;
        }
        if matches!(c, '[' | '{' | '(') {
            let close = match c {
                '[' => ']',
                '{' => '}',
                _ => ')',
            };
            let mut depth = 0usize;
            let start = i;
            let mut end = None;
            while i < chars.len() {
                if matches!(chars[i], '[' | '{' | '(') {
                    depth += 1;
                } else if matches!(chars[i], ']' | '}' | ')') {
                    depth -= 1;
                    if depth == 0 {
                        if chars[i] != close {
                            return Err(format!("`{}` closes `{c}` with `{}`", part.trim(), chars[i]));
                        }
                        end = Some(i);
                        break;
                    }
                }
                i += 1;
            }
            let end = end.ok_or_else(|| format!("unclosed `{c}` in `{}`", part.trim()))?;
            let inner: String = chars[start + 1..end].iter().collect();
            i = end + 1;
            let star = i < chars.len() && chars[i] == '*';
            if star {
                i += 1;
            }
            out.push(Tok::Group(c, inner, star));
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && !matches!(chars[i], '[' | '{' | '(' | ',') {
            i += 1;
        }
        out.push(Tok::Word(chars[start..i].iter().collect()));
    }
    Ok(out)
}

/// `+voice -son` → the spec, when every item is a signed feature; `None`
/// when the bracket holds a phone (`[x]`, `[t s]`).
fn feature_spec(inner: &str) -> Result<Option<FeatureSpec>, String> {
    let items: Vec<&str> = inner.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()).collect();
    if items.is_empty() || !items.iter().all(|t| (t.starts_with('+') || t.starts_with('-')) && t.len() > 1) {
        return Ok(None);
    }
    let mut spec = Vec::with_capacity(items.len());
    for t in items {
        let (sign, name) = t.split_at(1);
        let full = feature_name(name).ok_or_else(|| {
            format!(
                "unknown feature `{name}` in `[{inner}]` (features: {})",
                crate::conlang::features::FEATURE_NAMES.join(", ")
            )
        })?;
        spec.push((sign == "+", full.to_string()));
    }
    Ok(Some(spec))
}

fn set_members(inner: &str) -> Vec<String> {
    inner
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(clean)
        .filter(|t| !t.is_empty())
        .collect()
}

fn word_atom(w: &str) -> Option<PatternAtom> {
    match w {
        "#" => Some(PatternAtom::Boundary),
        "$" => Some(PatternAtom::Syllable),
        "+" => Some(PatternAtom::Morpheme),
        _ => {
            let t = clean(w);
            (!t.is_empty()).then_some(PatternAtom::Symbol(t))
        }
    }
}

fn parse_atoms(part: &str) -> Result<Vec<PatternAtom>, String> {
    let mut out = Vec::new();
    for tok in tokenize(part)? {
        match tok {
            Tok::Word(w) => {
                let (w, star) = match w.strip_suffix('*') {
                    Some(base) if !base.is_empty() => (base.to_string(), true),
                    _ => (w, false),
                };
                if let Some(a) = word_atom(&w) {
                    if star {
                        if a.is_zero_width() {
                            return Err(format!("`{w}*` repeats a boundary"));
                        }
                        out.push(PatternAtom::Repeat(vec![a]));
                    } else {
                        out.push(a);
                    }
                }
            }
            Tok::Group(open, inner, star) => {
                let atoms = match open {
                    '[' => match feature_spec(&inner)? {
                        Some(spec) => vec![PatternAtom::Features(spec)],
                        // `[x]`, `[t s]` — SPE phone brackets around literals.
                        None => parse_atoms(&inner)?,
                    },
                    '{' => {
                        let m = set_members(&inner);
                        if m.is_empty() {
                            return Err(format!("empty set `{{{inner}}}`"));
                        }
                        vec![PatternAtom::Set(m)]
                    }
                    _ => {
                        let g = parse_atoms(&inner)?;
                        if g.is_empty() {
                            return Err(format!("empty group `({inner})`"));
                        }
                        vec![PatternAtom::Optional(g)]
                    }
                };
                if star {
                    let g = match atoms.as_slice() {
                        [PatternAtom::Optional(g)] => g.clone(),
                        _ => atoms,
                    };
                    if g.iter().all(PatternAtom::is_zero_width) {
                        return Err(format!("`{}` repeats nothing but boundaries", part.trim()));
                    }
                    out.push(PatternAtom::Repeat(g));
                } else {
                    out.extend(atoms);
                }
            }
        }
    }
    Ok(out)
}

fn parse_rhs(part: &str, rule: &str) -> Result<Vec<RhsAtom>, String> {
    let mut out = Vec::new();
    for tok in tokenize(part)? {
        match tok {
            Tok::Word(w) => {
                if w == "#" || w == "$" || w == "+" {
                    return Err(format!("allophony rule `{rule}` emits a boundary"));
                }
                if w.ends_with('*') && w.len() > 1 {
                    return Err(format!("allophony rule `{rule}`: `*` belongs in a context, not the replacement"));
                }
                let t = clean(&w);
                if !t.is_empty() {
                    out.push(RhsAtom::Literal(t));
                }
            }
            Tok::Group('[', inner, false) => match feature_spec(&inner)? {
                Some(spec) => out.push(RhsAtom::Features(spec)),
                None => out.extend(parse_rhs(&inner, rule)?),
            },
            Tok::Group('{', inner, false) => {
                let m = set_members(&inner);
                if m.is_empty() {
                    return Err(format!("empty set `{{{inner}}}` in `{rule}`"));
                }
                out.push(RhsAtom::Set(m));
            }
            Tok::Group(..) => {
                return Err(format!(
                    "allophony rule `{rule}`: `( )` and `*` belong in a context, not the replacement"
                ))
            }
        }
    }
    Ok(out)
}

#[allow(clippy::type_complexity)]
fn parse_rule(
    s: &str,
) -> Result<(Vec<PatternAtom>, Vec<RhsAtom>, Vec<PatternAtom>, Vec<PatternAtom>), String> {
    // `/` is overloaded — it delimits `/k/` phonemes *and* introduces the
    // context. The real separator is the last `/` before the `_` target
    // marker; a rule with no `_` has no context.
    let (change, context) = match s.find('_') {
        Some(upos) => match s[..upos].rfind('/') {
            Some(sep) => (&s[..sep], Some(&s[sep + 1..])),
            None => return Err(format!("allophony rule `{s}` has a `_` context but no `/`")),
        },
        None => (s, None),
    };

    let arrow = change.find('>').or_else(|| change.find('→'));
    let arrow = arrow.ok_or_else(|| format!("allophony rule `{s}` has no `>` / `→`"))?;
    let (lhs_str, rhs_str) = change.split_at(arrow);
    // skip the arrow char(s)
    let rhs_str = rhs_str.trim_start_matches(['>', '→']);

    // Target and replacement are whitespace-separated sequences, like a
    // context: `a i > e`, `t > t s`, `∅ > ə`. A lone `∅` / `0` is the empty
    // sequence.
    let lhs = parse_atoms(lhs_str).map_err(|e| format!("allophony rule `{s}`: {e}"))?;
    let rhs = parse_rhs(rhs_str, s.trim())?;
    if lhs.is_empty() && rhs.is_empty() {
        return Err(format!("allophony rule `{s}` is ∅ > ∅ (no-op)"));
    }
    if lhs.contains(&PatternAtom::Boundary) {
        return Err(format!("allophony rule `{s}` targets a boundary"));
    }
    if lhs.iter().any(|a| !a.is_segment()) {
        return Err(format!(
            "allophony rule `{s}`: the target takes segments, classes, `{{…}}` sets and `[±feature]` matrices — boundaries, `( )` and `*` belong in the context"
        ));
    }
    // A mapping replacement (a set, a feature change, or a class aligned with
    // a class) is read position by position, so it must line up.
    if rhs.iter().any(|r| !matches!(r, RhsAtom::Literal(_))) && rhs.len() != lhs.len() {
        return Err(format!(
            "allophony rule `{s}`: a `{{…}}` set or a `[±feature]` change in the replacement maps position by position, so target and replacement need the same length ({} vs {})",
            lhs.len(),
            rhs.len()
        ));
    }
    for (l, r) in lhs.iter().zip(&rhs) {
        if let (RhsAtom::Set(rm), PatternAtom::Set(lm)) = (r, l)
            && rm.len() != lm.len()
        {
            return Err(format!(
                "allophony rule `{s}`: the set {} maps onto {} — they need the same number of members",
                r.display(),
                format_args!("{{{}}}", lm.join(", "))
            ));
        }
        if matches!(r, RhsAtom::Set(_)) && matches!(l, PatternAtom::Features(_)) {
            return Err(format!(
                "allophony rule `{s}`: a set in the replacement needs a set or a class at the same place in the target"
            ));
        }
    }

    let (left, right) = match context {
        Some(ctx) => {
            let (l, r) = ctx
                .split_once('_')
                .ok_or_else(|| format!("allophony rule `{s}` context has no `_`"))?;
            (
                parse_atoms(l).map_err(|e| format!("allophony rule `{s}`: {e}"))?,
                parse_atoms(r).map_err(|e| format!("allophony rule `{s}`: {e}"))?,
            )
        }
        None => (Vec::new(), Vec::new()),
    };

    Ok((lhs, rhs, left, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(rule: &str) -> AllophonyRule {
        AllophonyRule::parse(rule).expect("parses")
    }

    fn sym(s: &str) -> PatternAtom {
        PatternAtom::Symbol(s.into())
    }

    fn strs(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    fn lits(parts: &[&str]) -> Vec<RhsAtom> {
        parts.iter().map(|s| RhsAtom::Literal(s.to_string())).collect()
    }

    #[test]
    fn parses_substitution_with_right_context() {
        let r = parsed("k > tʃ / _ i");
        assert_eq!(r.lhs, vec![sym("k")]);
        assert_eq!(r.rhs, lits(&["tʃ"]));
        assert!(r.left.is_empty());
        assert_eq!(r.right, vec![sym("i")]);
    }

    #[test]
    fn parses_final_devoicing_with_boundary() {
        let r = parsed("d > t / _ #");
        assert_eq!(r.rhs, lits(&["t"]));
        assert_eq!(r.right, vec![PatternAtom::Boundary]);
    }

    #[test]
    fn parses_epenthesis_and_deletion() {
        let ins = parsed("∅ > ə / C _ C");
        assert!(ins.lhs.is_empty());
        assert_eq!(ins.rhs, lits(&["ə"]));
        assert_eq!(ins.left, vec![sym("C")]);

        let del = parsed("V > 0 / _ #");
        assert_eq!(del.lhs, vec![sym("V")]);
        assert!(del.rhs.is_empty());
    }

    #[test]
    fn strips_spe_brackets() {
        let r = parsed("/k/ > [x] / V _ V");
        assert_eq!(r.lhs, vec![sym("k")]);
        assert_eq!(r.rhs, lits(&["x"]));
        assert_eq!(r.left, vec![sym("V")]);
        assert_eq!(r.right, vec![sym("V")]);
    }

    #[test]
    fn whitespace_splits_target_and_replacement_into_sequences() {
        // LI-4: a diphthong target and a two-segment replacement.
        let mono = parsed("a i > e / _ #");
        assert_eq!(mono.lhs, vec![sym("a"), sym("i")]);
        assert_eq!(mono.rhs, lits(&["e"]));
        assert_eq!(mono.right, vec![PatternAtom::Boundary]);

        let affr = parsed("t > t s / _ i");
        assert_eq!(affr.lhs, vec![sym("t")]);
        assert_eq!(affr.rhs, lits(&["t", "s"]));

        let ins = parsed("∅ > a i / C _ #");
        assert!(ins.lhs.is_empty());
        assert_eq!(ins.rhs, lits(&["a", "i"]));
    }

    #[test]
    fn a_boundary_in_the_target_or_replacement_is_rejected() {
        let bad = |rule: &str| {
            AllophonyRule::parse(rule).expect_err("rejected")
        };
        assert!(bad("a # > e").contains("targets a boundary"));
        assert!(bad("a > # / _").contains("emits a boundary"));
        assert!(bad("0 > ∅").contains("no-op"));
    }

    #[test]
    fn resolve_splits_joined_tokens_against_the_inventory() {
        let units = ["a", "i", "e", "t", "s", "tʃ"];
        let classes = ["V"];

        let mut mono = parsed("ai > e / _ #");
        mono.resolve(&units, &classes);
        assert_eq!(mono.lhs, vec![sym("a"), sym("i")]);
        assert_eq!(mono, {
            let mut spaced = parsed("a i > e / _ #");
            spaced.source = "ai > e / _ #".into();
            spaced.name = "ai > e / _ #".into();
            spaced
        });

        let mut affr = parsed("t > ts / _ ai");
        affr.resolve(&units, &classes);
        assert_eq!(affr.rhs, lits(&["t", "s"]));
        assert_eq!(affr.right, vec![sym("a"), sym("i")]);

        // A declared unit, a class, and an unknown surface replacement stay whole.
        let mut keep = parsed("tʃ > x / V _");
        keep.resolve(&units, &classes);
        assert_eq!(keep.lhs, vec![sym("tʃ")]);
        assert_eq!(keep.rhs, lits(&["x"]));
        assert_eq!(keep.left, vec![sym("V")]);

        // Idempotent.
        let again = mono.clone();
        mono.resolve(&units, &classes);
        assert_eq!(mono, again);
    }

    #[test]
    fn split_units_is_greedy_and_alternative_split_finds_ambiguity() {
        let units = ["ab", "a", "bc", "c"];
        let greedy = split_units("abc", &units).unwrap();
        assert_eq!(greedy, strs(&["ab", "c"]));
        assert_eq!(alternative_split("abc", &units, &greedy), Some(strs(&["a", "bc"])));
        assert_eq!(split_units("abx", &units), None);

        let unique = ["a", "i"];
        let g = split_units("ai", &unique).unwrap();
        assert_eq!(alternative_split("ai", &unique, &g), None);
    }

    #[test]
    fn source_tokens_report_what_the_author_wrote() {
        let mut r = parsed("ai > ts / _ #");
        r.resolve(&["a", "i", "t", "s"], &[]);
        assert_eq!(r.lhs.len(), 2);
        assert_eq!(r.source_tokens(), Some((strs(&["ai"]), strs(&["ts"]))));
    }
}
