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
//! ablaut (reversed by generate-and-test against the roots).
//!
//! 3.26 LP-H — the analyser reads the paradigms themselves:
//!
//! - every cell's prefix chain and suffix chain go into a trie over segments
//!   (the underlying chain and its surface on its own), so a word's edges name
//!   the cells it could be. The stem between them is undone through the cell's
//!   stem-internal morphemes (a root-and-pattern template, ablaut,
//!   reduplication, an infix or circumfix) to candidate roots, and each
//!   candidate is verified by generating *that one cell* and comparing — so
//!   analysis no longer generates every form of every root, and allophony
//!   across the boundaries cannot fool it;
//! - an entry with no `paradigm` inflects by its word class's default;
//! - the free affix-stripping parses are scored against a morphotactic
//!   grammar: slot order (`precedence`), at most one affix per slot or
//!   category, and the word class's required categories. Every violation is
//!   recorded, and violating parses sort last;
//! - an unlisted word whose edges match a cell is offered as a *guess*
//!   (`?ROOT-3SG.PST`), apart from the parses, so D3's strict LP-C check is
//!   unchanged.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::conlang::morphology::paradigm::{self, PatternSlot, RootLex};
use crate::conlang::types::Phonology;
use crate::conlang::types::morphology::{AffixPosition, MorphProcess, Morphology, ParadigmCell};
use crate::conlang::types::phoneme::PhonemeKind;
use crate::language_entry::DictionaryEntry;

/// A root reached by undoing an ablaut process: `(rendered root, gloss, label)`.
type AblautForm = (String, String, String);

/// One analysis of a surface word.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Parse {
    /// The root form (rendered in the language's graphemes).
    pub root: String,
    /// The root's dictionary gloss.
    pub gloss: String,
    /// The affixes stripped to reach the root, outermost first (by gloss/id).
    pub affixes: Vec<String>,
    /// LP-H — the paradigm cell the parse was verified against (`DEF.PL`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<String>,
    /// LP-H — the paradigm it belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paradigm: Option<String>,
    /// LP-H — the cell's features.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub features: BTreeMap<String, String>,
    /// LP-H — generating the cell for the root gives back the word.
    pub verified: bool,
    /// LP-H — what the morphotactic grammar objects to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<String>,
}

/// The parse report for one surface form.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ParseReport {
    pub surface: String,
    pub segments: Vec<String>,
    /// Every analysis found: verified cells first, then by violations and by
    /// fewest affixes.
    pub parses: Vec<Parse>,
    /// LP-H — when no parse reaches a listed root: cells whose affixes the
    /// word's edges match, around an unknown root (`?ROOT`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guesses: Vec<Parse>,
}

const MAX_AFFIXES: usize = 6;
/// Cap on the candidate stems one cell's undoing may fan out to.
const MAX_CANDIDATES: usize = 64;

/// Parse `surface` against `morph`'s affixes and the `entries` lexicon.
///
/// Builds a one-shot [`Analyzer`]; callers that parse many words (the Oracle's
/// prose scan, the TUI, a Bund loop) hold one `Analyzer` — or the
/// `LanguageModel`'s — and call [`Analyzer::analyze`] instead.
pub fn parse(phon: &Phonology, morph: &Morphology, entries: &[DictionaryEntry], surface: &str) -> ParseReport {
    Analyzer::new(phon, morph, entries).analyze(phon, surface)
}

/// A stem-internal morpheme of a cell, as the analyser undoes it.
#[derive(Debug, Clone)]
enum Inner {
    Ablaut(usize),
    Redup(String),
    Infix(Vec<String>),
    Circumfix(Vec<String>, Vec<String>),
    Template(Vec<PatternSlot>),
}

/// One paradigm cell, compiled for analysis.
#[derive(Debug, Clone)]
struct CellInfo {
    paradigm: String,
    cell: ParadigmCell,
    /// The cell's gloss tags in word order (`DEF`, `PL`).
    tags: Vec<String>,
    inner: Vec<Inner>,
}

/// A trie over segments; each node lists the cells whose chain ends there.
#[derive(Debug)]
struct Trie {
    next: Vec<HashMap<String, usize>>,
    ends: Vec<Vec<usize>>,
}

impl Trie {
    fn new() -> Self {
        Self { next: vec![HashMap::new()], ends: vec![Vec::new()] }
    }

    fn insert<'a>(&mut self, segs: impl Iterator<Item = &'a String>, cell: usize) {
        let mut at = 0;
        for s in segs {
            at = match self.next[at].get(s) {
                Some(&n) => n,
                None => {
                    self.next.push(HashMap::new());
                    self.ends.push(Vec::new());
                    let n = self.next.len() - 1;
                    self.next[at].insert(s.clone(), n);
                    n
                }
            };
        }
        if !self.ends[at].contains(&cell) {
            self.ends[at].push(cell);
        }
    }

    /// Every `(length, cells)` whose chain is a prefix of `segs`.
    fn walk<'a>(&self, segs: impl Iterator<Item = &'a String>) -> Vec<(usize, &[usize])> {
        let mut out = vec![(0, self.ends[0].as_slice())];
        let mut at = 0;
        for (i, s) in segs.enumerate() {
            let Some(&n) = self.next[at].get(s) else { break };
            at = n;
            if !self.ends[at].is_empty() {
                out.push((i + 1, self.ends[at].as_slice()));
            }
        }
        out
    }
}

/// A listed root, as the analyser needs it.
#[derive(Debug, Clone)]
struct RootEntry {
    word: String,
    gloss: String,
    pos: String,
    /// The paradigm it inflects by (its own, or its word class's default).
    paradigm: Option<String>,
    stress: Option<usize>,
    tone: Option<String>,
}

/// 3.18 LI-2 — the parser's precomputed tables: the root map (every
/// dictionary word's segmentation → its gloss), the pre-segmented
/// concatenative affixes, the ablaut images, and the listed headwords.
/// Building them walks and segments the whole lexicon, which `parse()` used
/// to do per word; build once per lexicon state and reuse. LP-H adds the
/// compiled cells and their affix tries.
pub struct Analyzer {
    roots: HashMap<Vec<String>, String>,
    /// `(segments, label, is_prefix, morpheme index)`.
    affixes: Vec<(Vec<String>, String, bool, usize)>,
    ablaut_forms: HashMap<Vec<String>, Vec<AblautForm>>,
    /// LP-H — `(ablaut morpheme, image)` → the roots it comes from.
    ablaut_roots: HashMap<(usize, Vec<String>), Vec<Vec<String>>>,
    /// Lowercased headwords (ASCII fold), for the "is it itself a listed
    /// word?" check the Oracle makes.
    listed: HashSet<String>,
    /// Every lowercased surface form (headwords + inflections), for the
    /// prose scan's conlang-context guard.
    surface_forms: HashSet<String>,
    morph: Morphology,
    entries: Vec<RootEntry>,
    by_root: HashMap<Vec<String>, Vec<usize>>,
    /// LP-H — a root's consonants → the entries, for root-and-pattern cells.
    by_radicals: HashMap<Vec<String>, Vec<usize>>,
    cells: Vec<CellInfo>,
    prefix_trie: Trie,
    /// Over reversed segments.
    suffix_trie: Trie,
    /// Per word class (lowercased pos), the categories a zero-marked cell
    /// of its paradigm satisfies.
    zero_marked: HashMap<String, HashSet<String>>,
}

impl Analyzer {
    pub fn new(phon: &Phonology, morph: &Morphology, entries: &[DictionaryEntry]) -> Self {
        // Roots: each dictionary word's segmentation → its gloss.
        let mut roots: HashMap<Vec<String>, String> = HashMap::new();
        let mut by_root: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
        let mut infos = Vec::new();
        for e in entries {
            let rs = phon.segment(&e.word);
            if rs.is_empty() {
                continue;
            }
            roots.entry(rs.clone()).or_insert_with(|| e.translation.clone());
            by_root.entry(rs).or_default().push(infos.len());
            infos.push(RootEntry {
                word: e.word.trim().to_string(),
                gloss: e.translation.clone(),
                pos: e.pos.clone(),
                paradigm: morph.paradigm_for(e.paradigm.as_deref(), &e.pos).map(|t| t.name.clone()),
                stress: e.stress,
                tone: e.tone.clone(),
            });
        }

        // Pre-segment the concatenative affixes.
        let affixes: Vec<(Vec<String>, String, bool, usize)> = morph
            .morphemes
            .iter()
            .enumerate()
            .filter_map(|(i, m)| match m.position {
                Some(AffixPosition::Suffix) if m.process.is_none() => {
                    Some((phon.segment(&m.form), affix_label(&m.gloss, &m.id), false, i))
                }
                Some(AffixPosition::Prefix) if m.process.is_none() => {
                    Some((phon.segment(&m.form), affix_label(&m.gloss, &m.id), true, i))
                }
                _ => None,
            })
            .filter(|(f, _, _, _)| !f.is_empty())
            .collect();

        // Ablaut forms: run every root forward through each ablaut morpheme's rules
        // and index it by the resulting (changed) surface. The parser reverses
        // generation, so a surface that matches an ablaut image analyses as that root
        // plus the ablaut morpheme. This is generate-and-test — running the real
        // forward rewriter — rather than trying to invert an SPE rule, which is not
        // generally invertible (context-sensitive / class-based rules).
        let mut ablaut_forms: HashMap<Vec<String>, Vec<AblautForm>> = HashMap::new();
        let mut ablaut_roots: HashMap<(usize, Vec<String>), Vec<Vec<String>>> = HashMap::new();
        for (mi, m) in morph.morphemes.iter().enumerate() {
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
                    ablaut_forms.entry(image.clone()).or_default().push((
                        render(phon, &base),
                        e.translation.clone(),
                        label.clone(),
                    ));
                    let v = ablaut_roots.entry((mi, image)).or_default();
                    if !v.contains(&base) {
                        v.push(base);
                    }
                }
            }
        }

        // LP-H — compile every paradigm cell.
        let mut cells = Vec::new();
        let mut prefix_trie = Trie::new();
        let mut suffix_trie = Trie::new();
        let mut templatic = false;
        for tmpl in &morph.paradigms {
            for cell in &tmpl.cells {
                let id = cells.len();
                let (mut pre, mut suf, mut inner, mut inner_tags) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                for mid in &cell.morphemes {
                    let Some(mi) = morph.morphemes.iter().position(|m| m.id == *mid) else { continue };
                    let m = &morph.morphemes[mi];
                    let tag = (!m.gloss.is_empty()).then(|| m.gloss.clone());
                    let op = match (m.process, m.position) {
                        (Some(MorphProcess::Ablaut), _) => Some(Inner::Ablaut(mi)),
                        (Some(MorphProcess::Reduplication), _) => {
                            Some(Inner::Redup(m.reduplicate.clone().unwrap_or_else(|| "full".into())))
                        }
                        (Some(MorphProcess::Template), _) => {
                            templatic = true;
                            m.pattern.as_deref().map(|p| Inner::Template(paradigm::compile_pattern(phon, p)))
                        }
                        (None, Some(AffixPosition::Prefix)) => {
                            pre.push(m);
                            None
                        }
                        (None, Some(AffixPosition::Suffix)) => {
                            suf.push(m);
                            None
                        }
                        (None, Some(AffixPosition::Infix)) => Some(Inner::Infix(phon.segment(&m.form))),
                        (None, Some(AffixPosition::Circumfix)) => {
                            let (a, b) = m.form.split_once('_').unwrap_or((m.form.as_str(), ""));
                            Some(Inner::Circumfix(phon.segment(a), phon.segment(b)))
                        }
                        (None, None) => None,
                    };
                    if let Some(op) = op {
                        inner.push(op);
                        inner_tags.extend(tag);
                    }
                }
                paradigm::order_affixes(&mut pre, &mut suf);
                let chain = |ms: &[&crate::conlang::types::morphology::MorphemeSpec]| -> Vec<String> {
                    ms.iter().flat_map(|m| phon.segment(&m.form)).collect()
                };
                let (pchain, schain) = (chain(&pre), chain(&suf));
                for c in variants(phon, &pchain) {
                    prefix_trie.insert(c.iter(), id);
                }
                for c in variants(phon, &schain) {
                    suffix_trie.insert(c.iter().rev(), id);
                }
                let mut tags: Vec<String> = pre.iter().filter(|m| !m.gloss.is_empty()).map(|m| m.gloss.clone()).collect();
                tags.extend(inner_tags);
                tags.extend(suf.iter().filter(|m| !m.gloss.is_empty()).map(|m| m.gloss.clone()));
                cells.push(CellInfo { paradigm: tmpl.name.clone(), cell: cell.clone(), tags, inner });
            }
        }
        let mut by_radicals: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
        if templatic {
            for (i, e) in infos.iter().enumerate() {
                let r = paradigm::radicals(phon, &phon.segment(&e.word));
                if !r.is_empty() {
                    by_radicals.entry(r).or_default().push(i);
                }
            }
        }

        // Zero-marked categories per word class: a cell that has the feature
        // but no morpheme of that category marks it with nothing.
        let mut zero_marked: HashMap<String, HashSet<String>> = HashMap::new();
        for wc in &morph.word_classes {
            let Some(tmpl) = wc.paradigm.as_deref().and_then(|p| morph.paradigm(p)) else { continue };
            let set = zero_marked.entry(wc.pos.trim().to_lowercase()).or_default();
            for cell in &tmpl.cells {
                for cat in cell.features.keys() {
                    let marked = cell
                        .morphemes
                        .iter()
                        .filter_map(|id| morph.morpheme(id))
                        .any(|m| m.category.eq_ignore_ascii_case(cat));
                    if !marked {
                        set.insert(cat.to_lowercase());
                    }
                }
            }
        }

        let listed = entries.iter().map(|e| e.word.to_ascii_lowercase()).collect();
        let surface_forms = entries
            .iter()
            .flat_map(|e| e.surface_forms().into_iter().map(|s| s.to_lowercase()))
            .collect();

        Self {
            roots,
            affixes,
            ablaut_forms,
            ablaut_roots,
            listed,
            surface_forms,
            morph: morph.clone(),
            entries: infos,
            by_root,
            by_radicals,
            cells,
            prefix_trie,
            suffix_trie,
            zero_marked,
        }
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
        let matches = self.cell_matches(&segs);
        let mut parses = self.verified(phon, &segs, &matches);
        let mut free = Vec::new();
        let mut applied: Vec<(String, Option<usize>)> = Vec::new();
        self.strip(&segs, phon, &mut applied, &mut free);
        // A free parse that a verified cell already explains adds nothing.
        let key = |p: &Parse| {
            let mut a = p.affixes.clone();
            a.sort();
            (p.root.clone(), a)
        };
        let seen: HashSet<_> = parses.iter().map(key).collect();
        parses.extend(free.into_iter().filter(|p| !seen.contains(&key(p))));

        parses.sort_by(|a, b| {
            b.verified
                .cmp(&a.verified)
                .then_with(|| a.violations.len().cmp(&b.violations.len()))
                .then_with(|| a.affixes.len().cmp(&b.affixes.len()))
                .then_with(|| a.root.cmp(&b.root))
        });
        parses.dedup();
        if parses.is_empty() {
            report.guesses = self.guesses(phon, &segs, &matches);
        }
        report.parses = parses;
        report
    }

    /// Every `(prefix length, suffix length, cell)` the word's edges allow.
    fn cell_matches(&self, segs: &[String]) -> Vec<(usize, usize, usize)> {
        let n = segs.len();
        let pre = self.prefix_trie.walk(segs.iter());
        let suf = self.suffix_trie.walk(segs.iter().rev());
        let mut out = Vec::new();
        for (a, pc) in &pre {
            for (b, sc) in &suf {
                if a + b >= n {
                    continue;
                }
                for c in pc.iter().filter(|c| sc.contains(c)) {
                    out.push((*a, *b, *c));
                }
            }
        }
        out
    }

    /// The stems a cell's stem-internal morphemes could have come from, and
    /// the entries a root-and-pattern template reaches directly.
    fn undo(&self, phon: &Phonology, cell: &CellInfo, stem: &[String]) -> (Vec<Vec<String>>, Vec<usize>) {
        let mut cands: Vec<Vec<String>> = vec![stem.to_vec()];
        let mut direct = Vec::new();
        for op in cell.inner.iter().rev() {
            let mut next: Vec<Vec<String>> = Vec::new();
            for s in &cands {
                match op {
                    Inner::Template(slots) => {
                        if let Some(r) = paradigm::match_pattern(phon, s, slots)
                            && let Some(es) = self.by_radicals.get(&r)
                        {
                            direct.extend(es.iter().copied());
                        }
                    }
                    Inner::Ablaut(mi) => {
                        if let Some(rs) = self.ablaut_roots.get(&(*mi, s.clone())) {
                            next.extend(rs.iter().cloned());
                        }
                    }
                    Inner::Redup(mode) => next.extend(unreduplicate(s, mode)),
                    Inner::Infix(f) if !f.is_empty() => {
                        for i in 0..=s.len().saturating_sub(f.len()) {
                            if s[i..].starts_with(f) {
                                next.push([&s[..i], &s[i + f.len()..]].concat());
                            }
                        }
                    }
                    Inner::Infix(_) => next.push(s.clone()),
                    Inner::Circumfix(a, b) => {
                        if let Some(r) = s.strip_prefix(a.as_slice()).and_then(|r| r.strip_suffix(b.as_slice()))
                            && !r.is_empty()
                        {
                            next.push(r.to_vec());
                        }
                    }
                }
            }
            next.dedup();
            next.truncate(MAX_CANDIDATES);
            cands = next;
        }
        (cands, direct)
    }

    /// LP-H — the cell analyses: each candidate root that inflects by the
    /// cell's paradigm and, generated in that cell, gives back the word.
    fn verified(&self, phon: &Phonology, segs: &[String], matches: &[(usize, usize, usize)]) -> Vec<Parse> {
        let n = segs.len();
        let mut out: Vec<Parse> = Vec::new();
        for &(a, b, ci) in matches {
            let cell = &self.cells[ci];
            let (stems, direct) = self.undo(phon, cell, &segs[a..n - b]);
            let mut ids: Vec<usize> = stems.iter().filter_map(|s| self.by_root.get(s)).flatten().copied().collect();
            ids.extend(direct);
            ids.sort_unstable();
            ids.dedup();
            for i in ids {
                let e = &self.entries[i];
                if e.paradigm.as_deref() != Some(cell.paradigm.as_str()) {
                    continue;
                }
                let lex = RootLex { stress: e.stress, tone: e.tone.as_deref() };
                let row = paradigm::generate_cell(phon, &self.morph, &cell.cell, &e.word, &e.gloss, lex);
                if phon.segment(&row.form) != segs {
                    continue;
                }
                let p = Parse {
                    root: e.word.clone(),
                    gloss: e.gloss.clone(),
                    affixes: cell.tags.iter().rev().cloned().collect(),
                    cell: Some(cell.tags.join(".")),
                    paradigm: Some(cell.paradigm.clone()),
                    features: cell.cell.features.clone(),
                    verified: true,
                    violations: Vec::new(),
                };
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// LP-H — unknown-root guesses: a cell whose affixes the edges match (or
    /// whose template the stem fits) around a stem of the inventory.
    fn guesses(&self, phon: &Phonology, segs: &[String], matches: &[(usize, usize, usize)]) -> Vec<Parse> {
        let n = segs.len();
        let mut out: Vec<(usize, Parse)> = Vec::new();
        for &(a, b, ci) in matches {
            let cell = &self.cells[ci];
            let stem = &segs[a..n - b];
            let template = cell.inner.iter().find_map(|op| if let Inner::Template(t) = op { Some(t) } else { None });
            let root = match template {
                Some(slots) => match paradigm::match_pattern(phon, stem, slots) {
                    Some(r) => r.iter().map(|s| render(phon, std::slice::from_ref(s))).collect::<Vec<_>>().join("-"),
                    None => continue,
                },
                None if a + b > 0 && stem.len() >= 2 && stem.iter().all(|s| phon.phoneme(s).is_some()) => render(phon, stem),
                None => continue,
            };
            if cell.tags.is_empty() {
                continue;
            }
            let p = Parse {
                root,
                gloss: "?ROOT".into(),
                affixes: cell.tags.iter().rev().cloned().collect(),
                cell: Some(cell.tags.join(".")),
                paradigm: Some(cell.paradigm.clone()),
                features: cell.cell.features.clone(),
                verified: false,
                violations: Vec::new(),
            };
            if !out.iter().any(|(_, q)| q.root == p.root && q.cell == p.cell) {
                out.push((a + b + usize::from(template.is_some()), p));
            }
        }
        // The most affix material explained first.
        out.sort_by_key(|(k, _)| std::cmp::Reverse(*k));
        out.into_iter().take(3).map(|(_, p)| p).collect()
    }

    /// LP-H — what the morphotactic grammar says about a free parse:
    /// `applied` is outermost first.
    fn violations(&self, applied: &[(String, Option<usize>)], root: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for prefix in [true, false] {
            let side: Vec<&crate::conlang::types::morphology::MorphemeSpec> = applied
                .iter()
                .filter_map(|(_, i)| i.map(|i| &self.morph.morphemes[i]))
                .filter(|m| (m.position == Some(AffixPosition::Prefix)) == prefix)
                .collect();
            // Outermost first: `0` ("any") affixes, then non-increasing precedence.
            let mut last: Option<u8> = None;
            for m in &side {
                if m.precedence == 0 {
                    if last.is_some() {
                        out.push(format!("`{}` (any slot) sits inside a slotted affix", affix_label(&m.gloss, &m.id)));
                    }
                    continue;
                }
                if let Some(l) = last
                    && m.precedence > l
                {
                    out.push(format!(
                        "`{}` (slot {}) sits outside a slot-{l} affix — slot order is reversed",
                        affix_label(&m.gloss, &m.id),
                        m.precedence
                    ));
                }
                last = Some(m.precedence);
            }
            for (i, m) in side.iter().enumerate() {
                for o in &side[..i] {
                    let same_slot = m.precedence != 0 && m.precedence == o.precedence;
                    let same_cat = !m.category.is_empty() && m.category.eq_ignore_ascii_case(&o.category);
                    if same_slot || same_cat {
                        out.push(format!(
                            "`{}` and `{}` fill the same {}",
                            affix_label(&o.gloss, &o.id),
                            affix_label(&m.gloss, &m.id),
                            if same_cat { format!("category ({})", m.category) } else { format!("slot ({})", m.precedence) }
                        ));
                    }
                }
            }
        }
        if let Some(e) = self.by_root.get(root).and_then(|v| v.first()).map(|&i| &self.entries[i])
            && let Some(wc) = self.morph.word_class(&e.pos)
        {
            let zero = self.zero_marked.get(&wc.pos.trim().to_lowercase());
            for cat in &wc.required {
                let marked = applied
                    .iter()
                    .filter_map(|(_, i)| i.map(|i| &self.morph.morphemes[i]))
                    .any(|m| m.category.eq_ignore_ascii_case(cat));
                if !marked && !zero.is_some_and(|z| z.contains(&cat.to_lowercase())) {
                    out.push(format!("a {} must mark {cat}", wc.pos.trim()));
                }
            }
        }
        out
    }

    fn strip(&self, segs: &[String], phon: &Phonology, applied: &mut Vec<(String, Option<usize>)>, out: &mut Vec<Parse>) {
        let labels = |applied: &[(String, Option<usize>)]| applied.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>();
        // A root here is a complete analysis (the bare stem is also allowed).
        if let Some(gloss) = self.roots.get(segs) {
            out.push(Parse {
                root: render(phon, segs),
                gloss: gloss.clone(),
                affixes: labels(applied),
                violations: self.violations(applied, segs),
                ..Default::default()
            });
        }
        // Non-concatenative: ablaut. If this stem is the forward image of some root
        // under an ablaut morpheme, that root — plus the ablaut gloss (innermost) — is
        // an analysis. Ablaut changes the stem in place rather than shortening it, so
        // it is a terminal step, not a recursion.
        if let Some(forms) = self.ablaut_forms.get(segs) {
            for (root, gloss, label) in forms {
                let mut affixes = labels(applied);
                affixes.push(label.clone());
                let violations = self.violations(applied, &phon.segment(root));
                out.push(Parse { root: root.clone(), gloss: gloss.clone(), affixes, violations, ..Default::default() });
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
                applied.push(("REDUP".to_string(), None));
                self.strip(&segs[..half], phon, applied, out);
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
                    applied.push(("REDUP~".to_string(), None));
                    self.strip(&segs[k..], phon, applied, out);
                    applied.pop();
                }
            }
        }

        for (form, label, is_prefix, mi) in &self.affixes {
            let stripped: Option<&[String]> = if *is_prefix {
                segs.strip_prefix(form.as_slice())
            } else {
                segs.strip_suffix(form.as_slice())
            };
            if let Some(rem) = stripped {
                if rem.len() < segs.len() && !rem.is_empty() {
                    applied.push((label.clone(), Some(*mi)));
                    self.strip(rem, phon, applied, out);
                    applied.pop();
                }
            }
        }
    }
}

/// The surface variants of an affix chain: as written, and with allophony
/// run over it alone (so a word-final rule like devoicing still matches).
fn variants(phon: &Phonology, chain: &[String]) -> Vec<Vec<String>> {
    let mut v = vec![chain.to_vec()];
    if !chain.is_empty() {
        let s = crate::conlang::phonology::allophony_eval::surface_form(phon, chain);
        if s != chain && !s.is_empty() {
            v.push(s);
        }
    }
    v
}

/// The bases a reduplicated stem could come from, by the reduplication mode.
fn unreduplicate(s: &[String], mode: &str) -> Vec<Vec<String>> {
    let n = s.len();
    let mut out = Vec::new();
    match mode {
        "initial_cv" | "initial_syllable" => {
            for k in 1..=n / 2 {
                if s[..k] == s[k..2 * k] {
                    out.push(s[k..].to_vec());
                }
            }
        }
        "final_syllable" => {
            for k in 1..=n / 2 {
                if s[n - k..] == s[n - 2 * k..n - k] {
                    out.push(s[..n - k].to_vec());
                }
            }
        }
        _ => {
            if n >= 2 && n % 2 == 0 && s[..n / 2] == s[n / 2..] {
                out.push(s[..n / 2].to_vec());
            }
        }
    }
    out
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

    // ---- LP-H fixtures -------------------------------------------------

    fn entry_pos(w: &str, g: &str, pos: &str) -> DictionaryEntry {
        DictionaryEntry { word: w.into(), pos: pos.into(), translation: g.into(), ..Default::default() }
    }

    /// Every cell of every root, generated and analysed back, gives the cell.
    fn round_trip(phon: &Phonology, morph: &Morphology, lex: &[DictionaryEntry]) -> usize {
        let a = Analyzer::new(phon, morph, lex);
        let mut n = 0;
        for e in lex {
            let Some(t) = morph.paradigm_for(e.paradigm.as_deref(), &e.pos) else { continue };
            for row in crate::conlang::morphology::paradigm::generate(phon, morph, t, &e.word, &e.translation) {
                let r = a.analyze(phon, &row.form);
                assert!(
                    r.parses.iter().any(|p| p.verified && p.root == e.word && p.features == row.features),
                    "{} ({:?}) did not analyse back: {:?}",
                    row.form,
                    row.features,
                    r.parses
                );
                n += 1;
            }
        }
        n
    }

    fn semitic() -> (Phonology, Morphology) {
        let phon = Phonology::from_hjson(
            r#"{ phonemes: [
                { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" }, { ipa: "b", kind: "consonant" },
                { ipa: "s", kind: "consonant" }, { ipa: "l", kind: "consonant" }, { ipa: "m", kind: "consonant" },
                { ipa: "d", kind: "consonant" }, { ipa: "r", kind: "consonant" },
                { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }, { ipa: "u", kind: "vowel" }
            ] }"#,
        )
        .unwrap()
        .unwrap();
        let morph = Morphology::from_hjson(
            r#"{
                morphemes: [
                    { id: "pfv", gloss: "PFV", process: "root_pattern", pattern: "CaCaC" }
                    { id: "ptcp", gloss: "PTCP", process: "root_pattern", pattern: "maCCuuC" }
                    { id: "int", gloss: "INT", process: "root_pattern", pattern: "Ca22aC" }
                    { id: "3sgf", gloss: "3SG.F", form: "at", position: "suffix", category: "person" }
                    { id: "pl", gloss: "PL", form: "uu", position: "suffix", category: "number" }
                ]
                paradigms: [ { name: "verb", cells: [
                    { features: { aspect: "pfv" }, morphemes: ["pfv"] }
                    { features: { aspect: "pfv", person: "3sg.f" }, morphemes: ["pfv", "3sgf"] }
                    { features: { form: "ptcp" }, morphemes: ["ptcp"] }
                    { features: { form: "ptcp", number: "pl" }, morphemes: ["ptcp", "pl"] }
                    { features: { aspect: "int" }, morphemes: ["int"] }
                ] } ]
                word_classes: [ { pos: "verb", paradigm: "verb" } ]
            }"#,
        )
        .unwrap()
        .unwrap();
        (phon, morph)
    }

    #[test]
    fn root_and_pattern_generates_and_analyses_back() {
        let (phon, morph) = semitic();
        // No `paradigm` on the entries: the word class's default applies.
        let lex = [entry_pos("ktb", "write", "verb"), entry_pos("drs", "study", "verb")];
        let t = morph.paradigm_for(None, "verb").unwrap();
        let forms: Vec<String> = crate::conlang::morphology::paradigm::generate(&phon, &morph, t, "ktb", "write")
            .into_iter()
            .map(|r| r.form)
            .collect();
        assert_eq!(forms, ["katab", "katabat", "maktuub", "maktuubuu", "kattab"]);
        assert_eq!(round_trip(&phon, &morph, &lex), 10);
        let r = parse(&phon, &morph, &lex, "darasat");
        let p = &r.parses[0];
        assert_eq!((p.root.as_str(), p.cell.as_deref(), p.verified), ("drs", Some("PFV.3SG.F"), true));
        assert_eq!(p.affixes, ["3SG.F", "PFV"], "outermost first");
    }

    #[test]
    fn an_unlisted_root_in_a_known_shape_is_a_guess() {
        let (sp, morph) = semitic();
        let lex = [entry_pos("ktb", "write", "verb")];
        let r = parse(&sp, &morph, &lex, "salamat");
        assert!(r.parses.is_empty(), "{:?}", r.parses);
        assert!(
            r.guesses.iter().any(|g| g.root == "s-l-m" && g.gloss == "?ROOT" && g.cell.as_deref() == Some("PFV.3SG.F")),
            "{:?}",
            r.guesses
        );
        // A concatenative guess: an unknown stem with a known suffix.
        let m = Morphology::from_hjson(
            r#"{ morphemes: [ { id: "pl", gloss: "PL", form: "i", position: "suffix" } ]
                 paradigms: [ { name: "noun", cells: [ { features: { number: "sg" } }, { features: { number: "pl" }, morphemes: ["pl"] } ] } ] }"#,
        )
        .unwrap()
        .unwrap();
        let r = parse(&phon(), &m, &[entry("kata", "stone")], "tisai");
        assert!(r.guesses.iter().any(|g| g.root == "tisa" && g.cell.as_deref() == Some("PL")), "{:?}", r.guesses);
        // A listed root gets no guesses.
        assert!(parse(&phon(), &m, &[entry("kata", "stone")], "katai").guesses.is_empty());
    }

    #[test]
    fn concatenative_cells_round_trip_through_allophony() {
        // Final devoicing changes the DAT suffix (d → t); the trie holds the
        // chain's surface too, and verification generates the one cell.
        let phon = Phonology::from_hjson(
            r#"{ phonemes: [
                { ipa: "k", kind: "consonant" }, { ipa: "t", kind: "consonant" }, { ipa: "d", kind: "consonant" },
                { ipa: "n", kind: "consonant" }, { ipa: "s", kind: "consonant" },
                { ipa: "a", kind: "vowel" }, { ipa: "i", kind: "vowel" }
            ], allophony: [ { rule: "d > t / _ #" } ] }"#,
        )
        .unwrap()
        .unwrap();
        let morph = Morphology::from_hjson(
            r#"{
                morphemes: [
                    { id: "pl", gloss: "PL", form: "i", position: "suffix", precedence: 2, category: "number" }
                    { id: "dat", gloss: "DAT", form: "d", position: "suffix", precedence: 1, category: "case" }
                    { id: "def", gloss: "DEF", form: "na", position: "prefix" }
                    { id: "rd", gloss: "INTENS", process: "reduplication", reduplicate: "initial_cv" }
                ]
                paradigms: [ { name: "noun", cells: [
                    { features: { number: "sg" } }
                    { features: { number: "pl" }, morphemes: ["pl"] }
                    { features: { case: "dat" }, morphemes: ["dat"] }
                    { features: { case: "dat", number: "pl" }, morphemes: ["pl", "dat"] }
                    { features: { def: "yes", number: "pl" }, morphemes: ["def", "pl"] }
                    { features: { intens: "yes" }, morphemes: ["rd"] }
                ] } ]
            }"#,
        )
        .unwrap()
        .unwrap();
        let mut e = entry("kata", "stone");
        e.paradigm = Some("noun".into());
        let mut e2 = entry("sina", "tree");
        e2.paradigm = Some("noun".into());
        assert_eq!(round_trip(&phon, &morph, &[e.clone(), e2]), 12);
        let r = parse(&phon, &morph, &[e], "katat");
        assert!(r.parses[0].verified && r.parses[0].cell.as_deref() == Some("DAT"), "{:?}", r.parses);
    }

    #[test]
    fn free_parses_are_scored_against_the_morphotactics() {
        let m = Morphology::from_hjson(
            r#"{
                morphemes: [
                    { id: "pl", gloss: "PL", form: "i", position: "suffix", precedence: 2, category: "number" }
                    { id: "dat", gloss: "DAT", form: "s", position: "suffix", precedence: 1, category: "case" }
                    { id: "pst", gloss: "PST", form: "n", position: "suffix", category: "tense" }
                ]
                paradigms: [ { name: "verb", cells: [ { features: { tense: "pst" }, morphemes: ["pst"] } ] } ]
                word_classes: [ { pos: "verb", paradigm: "verb", required: ["tense"] } ]
            }"#,
        )
        .unwrap()
        .unwrap();
        let lex = [entry("kata", "stone"), entry_pos("tani", "go", "verb")];
        // DAT (slot 1) belongs inside PL (slot 2): `kata-s-i` is fine…
        let ok = parse(&phon(), &m, &lex, "katasi");
        assert!(ok.parses.iter().any(|p| p.root == "kata" && p.violations.is_empty()), "{:?}", ok.parses);
        // …`kata-i-s` puts it outside.
        let bad = parse(&phon(), &m, &lex, "kataisi");
        let p = bad.parses.iter().find(|p| p.root == "kata").unwrap();
        assert!(p.violations.iter().any(|v| v.contains("same category (number)")), "{:?}", p.violations);
        let bad = parse(&phon(), &m, &lex, "katais");
        let p = bad.parses.iter().find(|p| p.root == "kata").unwrap();
        assert!(p.violations.iter().any(|v| v.contains("slot order is reversed")), "{:?}", p.violations);
        // A verb must mark tense; the bare root is a parse, but a flagged one,
        // and the PST cell is verified.
        let r = parse(&phon(), &m, &lex, "tani");
        assert!(r.parses[0].violations.iter().any(|v| v.contains("a verb must mark tense")), "{:?}", r.parses);
        let r = parse(&phon(), &m, &lex, "tanin");
        assert!(r.parses[0].verified && r.parses[0].violations.is_empty(), "{:?}", r.parses);
    }

    #[test]
    fn a_stress_shift_cell_round_trips_and_differs_in_prosody() {
        let phon = Phonology::from_hjson(
            r#"{ phonemes: [ { ipa: "k", kind: "consonant" }, { ipa: "l", kind: "consonant" }, { ipa: "m", kind: "consonant" },
                 { ipa: "a", kind: "vowel" } ], stress: "penultimate" }"#,
        )
        .unwrap()
        .unwrap();
        let morph = Morphology::from_hjson(
            r#"{ paradigms: [ { name: "verb", cells: [
                   { features: { aspect: "ipfv" } }
                   { features: { aspect: "pfv" }, stress: "final" }
               ] } ]
               word_classes: [ { pos: "verb", paradigm: "verb" } ] }"#,
        )
        .unwrap()
        .unwrap();
        let lex = [entry_pos("kalama", "speak", "verb")];
        let t = morph.paradigm("verb").unwrap();
        let rows = crate::conlang::morphology::paradigm::generate(&phon, &morph, t, "kalama", "speak");
        assert_eq!(rows[0].form, rows[1].form, "the cells are homographs");
        assert_eq!(rows[0].prosody.stress.primary, Some(1));
        assert_eq!(rows[1].prosody.stress.primary, Some(2), "the stress shift marks the perfective");
        assert_eq!(round_trip(&phon, &morph, &lex), 2);
    }
}
