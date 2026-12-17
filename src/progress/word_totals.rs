//! 3.23 (audit P1) — per-book word totals with a per-paragraph cache.
//!
//! The progress widget needs the live word total of every user book after
//! each save. Until 3.23 that meant re-reading every paragraph file in the
//! project on every Ctrl+S — O(project) disk reads for a one-paragraph
//! change, a visible stall past a few hundred paragraphs.
//!
//! [`WordTotalsCache`] keeps the last count per paragraph, keyed on the
//! file's `(mtime, len)` and the store's `(modified_at, word_count)` for the
//! node. A pass over the hierarchy still visits every paragraph, but it only
//! `stat`s each file and re-reads the ones whose key changed — after a save,
//! exactly one. The count itself is [`count_words`], the same rule as before,
//! so the totals are bit-for-bit what the uncached walk produced.
//!
//! The editor save path bumps `modified_at` and `word_count` in the store,
//! so an edit that keeps the byte length and lands inside a coarse-mtime
//! filesystem's tick is still caught. The user-facing views (progress modal,
//! streak heatmap) clear the cache before refreshing, so what the user looks
//! at is always a full recount.

use std::collections::HashMap;
use std::path::Path;
use std::time::SystemTime;

use uuid::Uuid;

use crate::store::hierarchy::Hierarchy;
use crate::store::node::NodeKind;

use super::count_words;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    mtime: Option<SystemTime>,
    len: u64,
    modified_at: i64,
    stored_words: u64,
}

#[derive(Debug, Clone)]
struct Cached {
    key: Key,
    words: i64,
}

/// See the module docs. One per `App`; cleared by the user-facing views.
#[derive(Debug, Default)]
pub struct WordTotalsCache {
    entries: HashMap<Uuid, Cached>,
    /// Paragraph files read on the last [`totals`](Self::totals) pass.
    last_reads: usize,
}

impl WordTotalsCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget every cached count: the next pass re-reads every paragraph.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// How many paragraph files the last pass had to read.
    #[cfg_attr(not(test), allow(dead_code))] // read by the tests and the save-cost probe
    pub fn last_reads(&self) -> usize {
        self.last_reads
    }

    /// Paragraphs currently cached.
    #[cfg_attr(not(test), allow(dead_code))] // read by the tests and the save-cost probe
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg_attr(not(test), allow(dead_code))] // read by the tests and the save-cost probe
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Per-book and project-wide word totals over every paragraph that sits
    /// under a user (non-system) book. Paragraphs without a file, or whose
    /// file cannot be read, count as zero — as the uncached walk did.
    pub fn totals(&mut self, hierarchy: &Hierarchy, root: &Path) -> (Vec<(Uuid, i64)>, i64) {
        let mut per_book: HashMap<Uuid, i64> = HashMap::new();
        let mut seen: Vec<Uuid> = Vec::with_capacity(self.entries.len());
        let mut reads = 0usize;
        for (node, _) in hierarchy.flatten() {
            if node.kind != NodeKind::Paragraph {
                continue;
            }
            // Skip protected (system / Help) books — they're not user
            // manuscript content.
            let in_user_book = hierarchy
                .ancestors(node)
                .into_iter()
                .find(|a| a.kind == NodeKind::Book)
                .filter(|b| b.system_tag.is_none());
            let Some(book) = in_user_book else { continue };
            let Some(rel) = node.file.as_ref() else { continue };
            let abs = root.join(rel);
            let (mtime, len) = match std::fs::metadata(&abs) {
                Ok(m) => (m.modified().ok(), m.len()),
                Err(_) => (None, 0),
            };
            let key = Key {
                mtime,
                len,
                modified_at: node.modified_at.timestamp_micros(),
                stored_words: node.word_count,
            };
            let words = match self.entries.get(&node.id) {
                Some(c) if c.key == key => c.words,
                _ => {
                    reads += 1;
                    let body = std::fs::read_to_string(&abs).unwrap_or_default();
                    let n = count_words(&body);
                    self.entries.insert(node.id, Cached { key, words: n });
                    n
                }
            };
            seen.push(node.id);
            *per_book.entry(book.id).or_insert(0) += words;
        }
        // Drop paragraphs that left the tree (deleted, or moved under a
        // system book) so the map cannot grow without bound.
        if seen.len() != self.entries.len() {
            let keep: std::collections::HashSet<Uuid> = seen.into_iter().collect();
            self.entries.retain(|id, _| keep.contains(id));
        }
        self.last_reads = reads;
        let project_total: i64 = per_book.values().sum();
        (per_book.into_iter().collect(), project_total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::node::Node;

    fn node(id: Uuid, kind: &str, title: &str, parent: Option<Uuid>, file: Option<&str>, system_tag: Option<&str>) -> Node {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "kind": kind,
            "title": title,
            "slug": title.to_lowercase().replace(' ', "-"),
            "path": [],
            "parent_id": parent,
            "order": 1,
            "file": file,
            "system_tag": system_tag,
            "modified_at": "2026-01-01T00:00:00Z",
        }))
        .expect("test node deserialises")
    }

    /// A user book with two paragraphs and a Places book with one.
    fn fixture() -> (tempfile::TempDir, Hierarchy, Uuid, Uuid, Uuid) {
        let tmp = tempfile::tempdir().unwrap();
        let (book, ch, p1, p2, places, pl1) = (
            Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(),
        );
        std::fs::write(tmp.path().join("p1.typ"), "one two three\n").unwrap();
        std::fs::write(tmp.path().join("p2.typ"), "= Heading\n\nfour five\n// a comment\n").unwrap();
        std::fs::write(tmp.path().join("pl1.typ"), "a place with many many words\n").unwrap();
        let h = Hierarchy::from_nodes_for_test(vec![
            node(book, "book", "Book", None, None, None),
            node(ch, "chapter", "Ch", Some(book), None, None),
            node(p1, "paragraph", "P1", Some(ch), Some("p1.typ"), None),
            node(p2, "paragraph", "P2", Some(ch), Some("p2.typ"), None),
            node(places, "book", "Places", None, None, Some("places")),
            node(pl1, "paragraph", "Pl1", Some(places), Some("pl1.typ"), None),
        ]);
        (tmp, h, book, p1, p2)
    }

    #[test]
    fn totals_match_the_word_counter_and_skip_system_books() {
        let (tmp, h, book, _, _) = fixture();
        let mut cache = WordTotalsCache::new();
        let (per_book, total) = cache.totals(&h, tmp.path());
        // "one two three" + "Heading four five" (the comment line is skipped).
        assert_eq!(total, 6);
        assert_eq!(per_book, vec![(book, 6)]);
        assert_eq!(cache.last_reads(), 2, "only the two user paragraphs are read");
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn a_second_pass_reads_nothing_and_a_changed_file_reads_only_itself() {
        let (tmp, h, _, p1, _) = fixture();
        let mut cache = WordTotalsCache::new();
        let (_, first) = cache.totals(&h, tmp.path());
        let (_, again) = cache.totals(&h, tmp.path());
        assert_eq!(first, again);
        assert_eq!(cache.last_reads(), 0, "unchanged files are not re-read");

        // Edit one paragraph on disk (length changes, so the key changes
        // even on a coarse-mtime filesystem).
        std::fs::write(tmp.path().join("p1.typ"), "one two three four five six seven\n").unwrap();
        let (_, after) = cache.totals(&h, tmp.path());
        assert_eq!(after, 10);
        assert_eq!(cache.last_reads(), 1, "only the edited paragraph is re-read");
        let _ = p1;
    }

    #[test]
    fn a_store_side_change_invalidates_without_touching_the_file() {
        let (tmp, mut h, _, p1, _) = fixture();
        let mut cache = WordTotalsCache::new();
        cache.totals(&h, tmp.path());
        // The editor save bumps `modified_at` / `word_count` in the store:
        // that alone must force a re-read of that paragraph.
        let mut n = h.get(p1).cloned().unwrap();
        n.word_count = 99;
        h.insert(n);
        cache.totals(&h, tmp.path());
        assert_eq!(cache.last_reads(), 1);
    }

    #[test]
    fn deleted_paragraphs_leave_the_cache_and_a_missing_file_counts_zero() {
        let (tmp, h, book, _, p2) = fixture();
        let mut cache = WordTotalsCache::new();
        cache.totals(&h, tmp.path());
        assert_eq!(cache.len(), 2);
        // Drop P2 from the tree.
        let rest: Vec<Node> = h.iter().filter(|n| n.id != p2).cloned().collect();
        let h2 = Hierarchy::from_nodes_for_test(rest);
        let (per_book, total) = cache.totals(&h2, tmp.path());
        assert_eq!(total, 3);
        assert_eq!(per_book, vec![(book, 3)]);
        assert_eq!(cache.len(), 1);
        // A paragraph whose file vanished counts zero, like the old walk.
        std::fs::remove_file(tmp.path().join("p1.typ")).unwrap();
        let (_, total) = cache.totals(&h2, tmp.path());
        assert_eq!(total, 0);
        // And clear() forces a full re-read.
        std::fs::write(tmp.path().join("p1.typ"), "one two three\n").unwrap();
        cache.clear();
        let (_, total) = cache.totals(&h2, tmp.path());
        assert_eq!((total, cache.last_reads()), (3, 1));
    }
}
