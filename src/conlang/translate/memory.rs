//! LANG-3 Tier 2 (retrieval) — a translation memory over `(English → conlang)`
//! pairs (RFC Amendment A1).
//!
//! The retrieval datastore: a list of author-confirmed (or synthetic-corpus)
//! translations, looked up by the English source. The strategy lives in one
//! place — [`TranslationMemory::best`] — so the merge policy that consumes a hit
//! ([`super::apply_memory`]) never changes as retrieval improves: an **exact**
//! normalized match first, then (when a query embedding is supplied and the
//! pairs carry cached vectors) the best **semantic** cosine match, then a
//! **lexical** token-overlap match. Each pair caches its English source's
//! embedding (computed once by the app layer via the in-tree `fastembed`), so a
//! lookup only embeds the query.
//!
//! Persisted as the `.inkhaven/` sidecar JSON, in the advisory-sidecar pattern
//! (atomic writes), so the prose books are never touched.
//!
//! Pure and deterministic.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One remembered translation. `embedding` is the cached vector of the English
/// source (empty until computed by the app layer, which owns the embedder);
/// caching it means a lookup only embeds the *query*, not the whole memory.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pair {
    english: String,
    conlang: String,
    #[serde(default)]
    embedding: Vec<f32>,
}

/// A language's translation memory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranslationMemory {
    pairs: Vec<Pair>,
    /// LP-G — the lookup index over `pairs`, built on first use (a memory
    /// loaded from disk carries none) and kept in step by [`Self::add`].
    #[serde(skip)]
    index: std::sync::OnceLock<Index>,
}

/// LP-G — the translation-memory index: an exact-match hash over the
/// normalized token sequence, and token buckets for the lexical scan.
///
/// Before it, `add` re-tokenized every remembered pair to find a duplicate,
/// so seeding a memory of *n* sentences cost O(n²), and every lookup
/// tokenized the whole memory twice.
#[derive(Debug, Clone, Default)]
struct Index {
    /// The normalized token sequence (`tokens(english).join(" ")`) → its pair.
    exact: std::collections::HashMap<String, usize>,
    /// A distinct token → the pairs carrying it, ascending.
    buckets: std::collections::HashMap<String, Vec<usize>>,
    /// Each pair's distinct-token count (the Jaccard union needs it).
    sizes: Vec<usize>,
}

impl Index {
    fn build(pairs: &[Pair]) -> Self {
        let mut idx = Index::default();
        for (i, p) in pairs.iter().enumerate() {
            idx.insert(i, &tokens(&p.english));
        }
        idx
    }

    /// Index pair `i` (always the next pair: `i == sizes.len()`).
    fn insert(&mut self, i: usize, toks: &[String]) {
        self.exact.insert(toks.join(" "), i);
        let distinct: std::collections::BTreeSet<&String> = toks.iter().collect();
        for t in &distinct {
            self.buckets.entry((*t).clone()).or_default().push(i);
        }
        self.sizes.push(distinct.len());
    }

    /// The best lexical near match: Jaccard over the distinct tokens, read
    /// off the buckets, so only pairs sharing a token with the query are
    /// scored (a pair sharing none scores 0, so the prefilter loses nothing).
    /// Ties go to the earliest pair, as the linear scan did.
    fn lexical(&self, q: &[String]) -> Option<(usize, f32)> {
        let distinct: std::collections::BTreeSet<&String> = q.iter().collect();
        if distinct.is_empty() {
            return None;
        }
        let mut shared: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
        for t in &distinct {
            for &i in self.buckets.get(*t).into_iter().flatten() {
                *shared.entry(i).or_default() += 1;
            }
        }
        let mut best: Option<(usize, f32)> = None;
        for (i, inter) in shared {
            let union = distinct.len() + self.sizes[i] - inter;
            let s = if union == 0 { 0.0 } else { inter as f32 / union as f32 };
            if s >= FUZZY_THRESHOLD && best.map(|(_, b)| s > b).unwrap_or(true) {
                best = Some((i, s));
            }
        }
        best
    }
}

/// The result of looking an English source up in the memory.
#[derive(Debug, Clone, PartialEq)]
pub enum MemoryHit {
    /// An exact (normalized) match — an author-confirmed translation.
    Exact { conlang: String },
    /// A near match by token overlap (Jaccard ≥ threshold).
    Fuzzy { conlang: String, score: f32, english: String },
    /// Nothing close enough.
    None,
}

/// A near match must share at least this fraction of its tokens with the query.
const FUZZY_THRESHOLD: f32 = 0.5;

/// A semantic match must reach at least this cosine similarity. Semantic hits
/// only ever surface as *alternatives* (never override the primary), so a
/// generous threshold is low-stakes.
const SEMANTIC_THRESHOLD: f32 = 0.82;

/// Cosine similarity of two vectors, `-1.0..=1.0` (0 if shapes differ / empty).
fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for i in 0..a.len() {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

/// Lowercase content tokens, for normalization and overlap scoring.
fn tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// Token-set Jaccard similarity, `0.0..=1.0`. Deduplicates first — over a raw
/// slice a repeated query token over-counts the intersection and pushes the score
/// above 1.0 (and could underflow the union), mis-ranking fuzzy memory hits.
/// The lookup reads the same score off the index buckets
/// ([`Index::lexical`]); this form is the tests' reference.
#[cfg(test)]
fn jaccard(a: &[String], b: &[String]) -> f32 {
    use std::collections::BTreeSet;
    let sa: BTreeSet<&String> = a.iter().collect();
    let sb: BTreeSet<&String> = b.iter().collect();
    if sa.is_empty() || sb.is_empty() {
        return 0.0;
    }
    let inter = sa.intersection(&sb).count();
    let union = sa.len() + sb.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f32 / union as f32
    }
}

impl TranslationMemory {
    /// Add (or update) a remembered translation. Re-remembering the same English
    /// replaces the prior target — a correction supersedes — and clears any
    /// cached embedding so it is recomputed.
    pub fn add(&mut self, english: &str, conlang: &str) {
        let toks = tokens(english);
        match self.position(&toks) {
            Some(i) => {
                let p = &mut self.pairs[i];
                p.conlang = conlang.to_string();
                p.english = english.to_string();
                p.embedding.clear();
            }
            None => {
                let i = self.pairs.len();
                self.pairs.push(Pair {
                    english: english.to_string(),
                    conlang: conlang.to_string(),
                    embedding: Vec::new(),
                });
                // `position` built the index, so it is there to extend.
                if let Some(idx) = self.index.get_mut() {
                    idx.insert(i, &toks);
                }
            }
        }
    }

    /// The index, built on first use.
    fn index(&self) -> &Index {
        self.index.get_or_init(|| Index::build(&self.pairs))
    }

    /// The pair whose normalized token sequence is `toks`.
    fn position(&self, toks: &[String]) -> Option<usize> {
        self.index().exact.get(&toks.join(" ")).copied()
    }

    /// The English sources whose embedding has not been computed yet — the app
    /// layer embeds these and feeds them back via [`Self::set_embedding`].
    pub fn needs_embeddings(&self) -> Vec<String> {
        self.pairs.iter().filter(|p| p.embedding.is_empty()).map(|p| p.english.clone()).collect()
    }

    /// Cache the embedding of a remembered English source.
    pub fn set_embedding(&mut self, english: &str, embedding: Vec<f32>) {
        if let Some(i) = self.position(&tokens(english)) {
            self.pairs[i].embedding = embedding;
        }
    }

    /// The retrieval strategy, in one place so the merge policy never changes as
    /// it improves: an **exact** (normalized-token) match first; then, if a query
    /// embedding is given and the memory has cached vectors, the best **semantic**
    /// (cosine) match; then a **lexical** (token-overlap) near match. The exact
    /// path needs no embedding, so a seeded sentence costs nothing.
    pub fn best(&self, english: &str, query_embedding: Option<&[f32]>) -> MemoryHit {
        let q = tokens(english);
        if let Some(i) = self.position(&q) {
            return MemoryHit::Exact { conlang: self.pairs[i].conlang.clone() };
        }
        // Semantic, when a query vector is supplied and any pair is embedded.
        // A linear scan over the cached vectors: a synonym hit shares no
        // token with the query, so the token buckets cannot prefilter it.
        if let Some(qv) = query_embedding {
            let mut best: Option<(&Pair, f32)> = None;
            for p in &self.pairs {
                if p.embedding.is_empty() {
                    continue;
                }
                let s = cosine(qv, &p.embedding);
                if s >= SEMANTIC_THRESHOLD && best.map(|(_, b)| s > b).unwrap_or(true) {
                    best = Some((p, s));
                }
            }
            if let Some((p, score)) = best {
                return MemoryHit::Fuzzy {
                    conlang: p.conlang.clone(),
                    score,
                    english: p.english.clone(),
                };
            }
        }
        // Lexical fallback, over the token buckets.
        match self.index().lexical(&q) {
            Some((i, score)) => MemoryHit::Fuzzy {
                conlang: self.pairs[i].conlang.clone(),
                score,
                english: self.pairs[i].english.clone(),
            },
            None => MemoryHit::None,
        }
    }


    /// How many translations are remembered.
    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    /// Whether the memory is empty.
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// Every `(english, conlang)` pair, for listing/export.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.pairs.iter().map(|p| (p.english.as_str(), p.conlang.as_str()))
    }

    /// The sidecar path for a language's memory: one file-system-safe
    /// component derived from the language name (LB-11), so a title with a
    /// `/` or spaces cannot escape `.inkhaven/translation-memory/`.
    pub fn sidecar_path(project_root: &Path, language: &str) -> PathBuf {
        Self::memory_dir(project_root)
            .join(format!("{}.json", crate::conlang::types::norm::fs_safe_name(language)))
    }

    fn memory_dir(project_root: &Path) -> PathBuf {
        project_root.join(".inkhaven").join("translation-memory")
    }

    /// The pre-LB-11 sidecar name (`<lowercased title>.json`), read as a
    /// fallback so an existing memory is not orphaned by the slug change;
    /// the next `save` writes the slugged path.
    fn legacy_sidecar_path(project_root: &Path, language: &str) -> Option<PathBuf> {
        let legacy = language.to_lowercase();
        let safe = legacy.contains('/') || legacy.contains('\\') || legacy.contains("..");
        (!safe && legacy != crate::conlang::types::norm::fs_safe_name(language))
            .then(|| Self::memory_dir(project_root).join(format!("{legacy}.json")))
    }

    /// Load a language's memory (empty if none on disk).
    pub fn load(project_root: &Path, language: &str) -> std::io::Result<Self> {
        let path = Self::sidecar_path(project_root, language);
        let read = match std::fs::read_to_string(&path) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match Self::legacy_sidecar_path(project_root, language) {
                    Some(legacy) => match std::fs::read_to_string(&legacy) {
                        Ok(s) => Some(s),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                        Err(e) => return Err(e),
                    },
                    None => None,
                }
            }
            Err(e) => return Err(e),
        };
        match read {
            Some(s) => serde_json::from_str(&s)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
            None => Ok(Self::default()),
        }
    }

    /// Save a language's memory atomically.
    pub fn save(&self, project_root: &Path, language: &str) -> std::io::Result<()> {
        let path = Self::sidecar_path(project_root, language);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        crate::io_atomic::write(&path, &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jaccard_stays_within_unit_range_with_repeated_tokens() {
        // C7: a repeated query token used to over-count the intersection and push
        // the score above 1.0 (mis-ranking fuzzy hits).
        let a = tokens("the the bird");
        let b = tokens("the bird");
        let s = jaccard(&a, &b);
        assert!((0.0..=1.0).contains(&s), "jaccard out of range: {s}");
        // Same token set → exactly 1.0.
        assert_eq!(jaccard(&tokens("the the bird"), &tokens("bird the")), 1.0);
    }

    #[test]
    fn sidecar_is_one_safe_component_and_reads_the_legacy_name() {
        let root = std::env::temp_dir().join(format!("inkhaven-tm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A title with a slash and spaces yields one file under the memory dir.
        let p = TranslationMemory::sidecar_path(&root, "Old Avesha/Sea");
        assert_eq!(p, root.join(".inkhaven").join("translation-memory").join("old-avesha-sea.json"));
        assert_eq!(
            TranslationMemory::sidecar_path(&root, "Avesha"),
            root.join(".inkhaven").join("translation-memory").join("avesha.json")
        );
        // A memory saved under the pre-LB-11 name is still found, then migrates on save.
        let mut m = TranslationMemory::default();
        m.add("the bird flies", "kira");
        let legacy = root.join(".inkhaven").join("translation-memory").join("old avesha.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, serde_json::to_vec(&m).unwrap()).unwrap();
        let loaded = TranslationMemory::load(&root, "Old Avesha").unwrap();
        assert_eq!(loaded.len(), 1);
        loaded.save(&root, "Old Avesha").unwrap();
        assert!(root.join(".inkhaven").join("translation-memory").join("old-avesha.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exact_match_is_normalized() {
        let mut m = TranslationMemory::default();
        m.add("The bird sees the stone.", "kira nami pata");
        // Punctuation / case / articles normalize to the same token set.
        assert_eq!(
            m.best("the bird sees the stone", None),
            MemoryHit::Exact { conlang: "kira nami pata".into() }
        );
    }

    #[test]
    fn re_adding_supersedes() {
        let mut m = TranslationMemory::default();
        m.add("the bird flies", "kira aaa");
        m.add("the bird flies", "kira bbb"); // a correction
        assert_eq!(m.len(), 1);
        assert_eq!(m.best("the bird flies", None), MemoryHit::Exact { conlang: "kira bbb".into() });
    }

    #[test]
    fn near_match_is_fuzzy() {
        let mut m = TranslationMemory::default();
        m.add("the bird sees the stone", "kira nami pata");
        match m.best("the bird sees a stone", None) {
            MemoryHit::Fuzzy { conlang, score, .. } => {
                assert_eq!(conlang, "kira nami pata");
                assert!(score >= 0.5 && score < 1.0);
            }
            other => panic!("expected fuzzy, got {other:?}"),
        }
    }

    #[test]
    fn semantic_match_uses_cosine_when_lexical_fails() {
        let mut m = TranslationMemory::default();
        m.add("the warrior raises his sword", "AAA");
        m.add("the bird sees the stone", "BBB");
        // Crafted embeddings: the query is near the first pair, far from the second.
        m.set_embedding("the warrior raises his sword", vec![1.0, 0.0, 0.0]);
        m.set_embedding("the bird sees the stone", vec![0.0, 1.0, 0.0]);
        let q = [0.96, 0.1, 0.0];
        // "a soldier lifts a blade" shares no tokens with either — only the
        // semantic path can match it.
        match m.best("a soldier lifts a blade", Some(&q)) {
            MemoryHit::Fuzzy { conlang, score, .. } => {
                assert_eq!(conlang, "AAA");
                assert!(score >= 0.82);
            }
            other => panic!("expected a semantic match, got {other:?}"),
        }
        // Without the query vector it is a miss (no lexical overlap).
        assert_eq!(m.best("a soldier lifts a blade", None), MemoryHit::None);
    }

    #[test]
    fn the_index_agrees_with_the_linear_scan() {
        // LP-G: the bucketed Jaccard and the exact hash give what the old
        // linear scan gave, including for a memory loaded from disk (which
        // carries no index) and after a correction.
        let mut m = TranslationMemory::default();
        let sents = [
            "the bird sees the stone",
            "the man sees the bird",
            "the woman eats the fish",
            "the bird eats the fish",
            "the dog sees the bird",
        ];
        for (k, s) in sents.iter().enumerate() {
            m.add(s, &format!("T{k}"));
        }
        let loaded: TranslationMemory = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        for q in ["the bird sees a stone", "a dog sees birds", "the fish eats the woman", "nothing here", "the bird eats the fish"] {
            let qt = tokens(q);
            let linear = if let Some(p) = m.pairs.iter().find(|p| tokens(&p.english) == qt) {
                MemoryHit::Exact { conlang: p.conlang.clone() }
            } else {
                let mut best: Option<(&Pair, f32)> = None;
                for p in &m.pairs {
                    let s = jaccard(&qt, &tokens(&p.english));
                    if s >= FUZZY_THRESHOLD && best.map(|(_, b)| s > b).unwrap_or(true) {
                        best = Some((p, s));
                    }
                }
                best.map_or(MemoryHit::None, |(p, score)| MemoryHit::Fuzzy {
                    conlang: p.conlang.clone(),
                    score,
                    english: p.english.clone(),
                })
            };
            assert_eq!(m.best(q, None), linear, "{q}");
            assert_eq!(loaded.best(q, None), linear, "loaded: {q}");
        }
        let mut loaded = loaded;
        loaded.add("the dog sees the bird", "corrected");
        loaded.add("a new sentence entirely", "N");
        assert_eq!(loaded.len(), 6);
        assert_eq!(loaded.best("the dog sees the bird", None), MemoryHit::Exact { conlang: "corrected".into() });
        assert_eq!(loaded.best("a new sentence entirely", None), MemoryHit::Exact { conlang: "N".into() });
    }

    #[test]
    fn seeding_a_large_memory_is_not_quadratic() {
        // 20 000 distinct sentences: the old duplicate scan re-tokenized every
        // pair per insert (2·10⁸ tokenizations); the hash makes it linear.
        let mut m = TranslationMemory::default();
        let t = std::time::Instant::now();
        for i in 0..20_000 {
            m.add(&format!("the bird {i} sees the stone {}", i * 7), "x");
        }
        assert_eq!(m.len(), 20_000);
        assert!(t.elapsed() < std::time::Duration::from_secs(10), "{:?}", t.elapsed());
        assert!(matches!(m.best("the bird 19999 sees the stone 139993", None), MemoryHit::Exact { .. }));
    }

    #[test]
    fn unrelated_is_a_miss() {
        let mut m = TranslationMemory::default();
        m.add("the bird sees the stone", "kira nami pata");
        assert_eq!(m.best("a dragon burns the tower", None), MemoryHit::None);
    }
}
