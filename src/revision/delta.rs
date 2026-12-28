//! 3.27 RS-C — delta runs: report only what a change set touches.
//!
//! A [`DeltaScope`] is a change set turned into the slice of the book a
//! reader's findings are measured against: the paragraphs that changed, every
//! node in the chapters they sit in, and the characters and places the changed
//! prose names (or the changed event paragraphs cast). It generalises
//! SENTINEL's on-save `dirty_scope` from one paragraph to a whole revision.
//!
//! The deterministic readers still read the whole book (D3): a change in
//! chapter 3 can break chapter 9, and the readers are cheap. They then keep a
//! finding when [`DeltaView::keeps`] says it touches the scope: its anchor
//! changed or sits in a changed chapter, its chapter changed, or it is about an
//! entity the changed prose names. The LLM passes go further and send only the
//! changed chapters (see [`DeltaView::chapters`]).
//!
//! Readers number chapters two ways — SENTINEL and LECTOR by position in
//! `Hierarchy::user_book_chapters`, KEN, BONDS and CHORUS by position among a
//! book's top-level chapters — so a scope keeps chapter ids and each reader
//! gets a [`DeltaView`] over its own numbering.

use std::collections::{BTreeSet, HashSet};

use uuid::Uuid;

use super::ChangeSet;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

/// The part of the book a change set touches.
#[derive(Debug, Clone, Default)]
pub struct DeltaScope {
    /// Human description of the baseline (from the change set).
    pub since: String,
    /// False when the baseline only knows edits (a date or a git ref).
    pub exact: bool,
    /// Paragraphs added, edited or moved.
    pub paragraphs: HashSet<Uuid>,
    /// Chapters (at every level) holding a changed paragraph, or one removed
    /// from them.
    pub chapters: HashSet<Uuid>,
    /// Every node inside those chapters, the chapters included.
    pub near: HashSet<Uuid>,
    /// Characters and places the changed paragraphs involve, lower-cased.
    pub entities_lc: BTreeSet<String>,
    /// Paragraph changes counted (removed ones included).
    pub changes: usize,
}

/// Every chapter above `node` (nearest first), `node` itself if it is one.
fn chapter_ancestors(h: &Hierarchy, node: &Node) -> Vec<Uuid> {
    let mut out = Vec::new();
    let mut cur = Some(node);
    while let Some(n) = cur {
        if n.kind == NodeKind::Chapter {
            out.push(n.id);
        }
        cur = n.parent_id.and_then(|p| h.get(p));
    }
    out
}

impl DeltaScope {
    /// Build the scope for `set`. Reads the changed paragraphs' files to find
    /// the entities they name.
    pub fn build(layout: &ProjectLayout, h: &Hierarchy, set: &ChangeSet) -> Self {
        let mut scope = DeltaScope {
            since: set.since.clone(),
            exact: set.exact,
            paragraphs: set.touched(),
            changes: set.added.len() + set.edited.len() + set.removed.len() + set.moved.len(),
            ..Default::default()
        };
        // One roster for every changed paragraph (audit 3.27 P12).
        let roster = crate::continuity_intel::watch::roster_of(h);
        for id in &scope.paragraphs {
            let Some(node) = h.get(*id) else { continue };
            scope.chapters.extend(chapter_ancestors(h, node));
            scope.entities_lc.extend(crate::continuity_intel::watch::dirty_entities(layout, &roster, node));
        }
        // A removed paragraph (or the chapter a moved one left) is known only by
        // its chapter's title: the chapter still feels the loss.
        let titles: HashSet<&str> = set
            .removed
            .iter()
            .map(|c| c.chapter.as_str())
            .chain(set.moved.iter().filter_map(|c| c.from_chapter.as_deref()))
            .collect();
        if !titles.is_empty() {
            for (id, title) in h.user_book_chapters() {
                if titles.contains(title.as_str()) {
                    scope.chapters.insert(id);
                }
            }
        }
        for c in &scope.chapters {
            scope.near.extend(h.collect_subtree(*c));
            scope.near.insert(*c);
        }
        scope
    }

    /// Nothing changed.
    pub fn is_empty(&self) -> bool {
        self.changes == 0
    }

    /// A view over a reader's chapter numbering: `numbering[i]` is the chapter
    /// the reader calls `i + 1`.
    pub fn view(&self, numbering: &[Uuid]) -> DeltaView<'_> {
        let ordinals = numbering
            .iter()
            .enumerate()
            .filter(|(_, id)| self.chapters.contains(id))
            .map(|(i, _)| (i + 1) as u32)
            .collect();
        DeltaView { scope: self, ordinals }
    }

    /// The view for SENTINEL and LECTOR (`user_book_chapters` order).
    pub fn view_global(&self, h: &Hierarchy) -> DeltaView<'_> {
        let ids: Vec<Uuid> = h.user_book_chapters().into_iter().map(|(id, _)| id).collect();
        self.view(&ids)
    }

    /// The view for KEN, BONDS and CHORUS (a book's top-level chapters).
    pub fn view_book(&self, h: &Hierarchy, book: &Node) -> DeltaView<'_> {
        let ids: Vec<Uuid> = h
            .children_of(Some(book.id))
            .into_iter()
            .filter(|n| n.kind == NodeKind::Chapter)
            .map(|n| n.id)
            .collect();
        self.view(&ids)
    }

    /// Does a free-text subject (an editorial finding's `subject`) name one of
    /// the scope's entities?
    fn names_entity(&self, text: &str) -> bool {
        let lc = text.to_lowercase();
        self.entities_lc.iter().any(|e| crate::drift::mentions(&lc, e))
    }

    /// Whether an Editorial Pass finding touches the scope: its paragraph is in
    /// a changed chapter, its chapter label names a changed chapter, or its
    /// subject names a changed entity.
    pub fn keeps_editorial(&self, f: &crate::editorial::EditorialFinding, h: &Hierarchy) -> bool {
        if let Some(p) = f.location.paragraph {
            if self.paragraphs.contains(&p) || self.near.contains(&p) {
                return true;
            }
        }
        if let Some(label) = f.location.chapter.as_deref() {
            let hit = self.chapters.iter().filter_map(|c| h.get(*c)).any(|n| {
                n.title.eq_ignore_ascii_case(label.trim()) || n.slug.eq_ignore_ascii_case(label.trim())
            });
            if hit {
                return true;
            }
        }
        f.id.subject.as_deref().map(|s| self.names_entity(s)).unwrap_or(false)
    }

    /// One line for the top of a delta run.
    pub fn header(&self, reader: &str) -> String {
        if self.is_empty() {
            return format!("{reader}: nothing changed since {} — no findings to report", self.since);
        }
        let mut s = format!(
            "{reader}: since {} — {} paragraph change(s) in {} chapter(s); showing findings that touch them",
            self.since,
            self.changes,
            self.chapters.len()
        );
        if !self.exact {
            s.push_str(" (by edit time: removed paragraphs may not show)");
        }
        s
    }
}

/// A scope seen through one reader's chapter numbering.
#[derive(Debug, Clone)]
pub struct DeltaView<'a> {
    pub scope: &'a DeltaScope,
    /// The reader's 1-based ordinals of the changed chapters.
    pub ordinals: BTreeSet<u32>,
}

impl DeltaView<'_> {
    /// Keep a finding anchored at `anchor`, in the reader's chapter `chapter`
    /// (0 = book-level), about `entities`?
    pub fn keeps<'e>(&self, anchor: Option<Uuid>, chapter: u32, entities: impl IntoIterator<Item = &'e str>) -> bool {
        if let Some(a) = anchor {
            if self.scope.paragraphs.contains(&a) || self.scope.near.contains(&a) {
                return true;
            }
        }
        if chapter != 0 && self.ordinals.contains(&chapter) {
            return true;
        }
        entities.into_iter().any(|e| self.scope.entities_lc.contains(&e.trim().to_lowercase()))
    }

    /// Is the reader's chapter `chapter` one that changed? (The LLM passes send
    /// only these.)
    pub fn chapter_changed(&self, chapter: u32) -> bool {
        self.ordinals.contains(&chapter)
    }

    /// The changed chapters, for a cost line: `2 of 12 chapters (3, 7)`.
    pub fn chapters(&self, total: usize) -> String {
        let list: Vec<String> = self.ordinals.iter().map(|o| o.to_string()).collect();
        if list.is_empty() {
            format!("0 of {total} chapters")
        } else {
            format!("{} of {total} chapters ({})", list.len(), list.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> DeltaScope {
        let mut s = DeltaScope { since: "milestone \"d1\"".into(), exact: true, changes: 1, ..Default::default() };
        s.paragraphs.insert(Uuid::from_u128(10));
        s.chapters.insert(Uuid::from_u128(2));
        s.near.extend([Uuid::from_u128(2), Uuid::from_u128(10), Uuid::from_u128(11)]);
        s.entities_lc.insert("mara".into());
        s
    }

    #[test]
    fn a_view_numbers_changed_chapters_in_the_readers_order() {
        let s = scope();
        let v = s.view(&[Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3)]);
        assert_eq!(v.ordinals.iter().copied().collect::<Vec<_>>(), vec![2]);
        assert_eq!(v.chapters(3), "1 of 3 chapters (2)");
        assert!(v.chapter_changed(2) && !v.chapter_changed(3));
    }

    #[test]
    fn keeps_by_anchor_chapter_or_entity_and_drops_the_rest() {
        let s = scope();
        let v = s.view(&[Uuid::from_u128(1), Uuid::from_u128(2)]);
        // The changed paragraph, and a sibling in the changed chapter.
        assert!(v.keeps(Some(Uuid::from_u128(10)), 0, []));
        assert!(v.keeps(Some(Uuid::from_u128(11)), 0, []));
        // A chapter-level finding in the changed chapter.
        assert!(v.keeps(None, 2, []));
        // Chapter 9 untouched, but about a character the change names.
        assert!(v.keeps(Some(Uuid::from_u128(99)), 9, ["Mara"]));
        // Unrelated.
        assert!(!v.keeps(Some(Uuid::from_u128(99)), 1, ["Tobin"]));
        assert!(!v.keeps(None, 0, []));
    }

    #[test]
    fn the_header_says_when_nothing_changed() {
        let s = DeltaScope { since: "3d".into(), exact: false, ..Default::default() };
        assert!(s.header("knowledge").contains("nothing changed since 3d"));
        let s = scope();
        let h = s.header("bonds");
        assert!(h.contains("1 paragraph change(s) in 1 chapter(s)"), "{h}");
    }

    #[test]
    fn build_reads_chapters_entities_and_removed_paragraphs_from_a_change_set() {
        use crate::revision::Changed;
        fn node(v: serde_json::Value) -> Node {
            serde_json::from_value(v).expect("test node")
        }
        fn base(id: Uuid, kind: &str, title: &str, parent: Option<Uuid>) -> serde_json::Value {
            serde_json::json!({
                "id": id, "kind": kind, "title": title, "slug": title,
                "path": [], "parent_id": parent, "order": 1, "file": null,
                "modified_at": "2026-01-01T00:00:00Z",
            })
        }
        fn ordered(mut v: serde_json::Value, order: u32) -> serde_json::Value {
            v["order"] = serde_json::json!(order);
            v
        }
        let (chars_book, mara, book, ch1, ch2, ch3, p1, scene) = (
            Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3), Uuid::from_u128(4),
            Uuid::from_u128(5), Uuid::from_u128(6), Uuid::from_u128(7), Uuid::from_u128(8),
        );
        let mut chars = base(chars_book, "book", "Characters", None);
        chars["system_tag"] = serde_json::json!("characters");
        let mut scene_v = base(scene, "paragraph", "Scene", Some(ch2));
        scene_v["event"] = serde_json::json!({ "start_ticks": 0, "characters": [mara], "places": [] });
        let h = Hierarchy::from_nodes_for_test(vec![
            node(base(book, "book", "Velmaron", None)),
            node(ordered(base(ch1, "chapter", "Chapter One", Some(book)), 1)),
            node(base(p1, "paragraph", "Opening", Some(ch1))),
            node(ordered(base(ch2, "chapter", "Chapter Two", Some(book)), 2)),
            node(scene_v),
            node(ordered(base(ch3, "chapter", "Chapter Three", Some(book)), 3)),
            node(chars),
            node(base(mara, "paragraph", "Mara", Some(chars_book))),
        ]);
        let edited = Changed {
            id: Some(scene), title: "Scene".into(), chapter: "Chapter Two".into(),
            from_chapter: None, words_before: Some(3), words_after: Some(5),
        };
        let removed = Changed {
            id: None, title: "Gone".into(), chapter: "Chapter One".into(),
            from_chapter: None, words_before: Some(4), words_after: None,
        };
        let set = ChangeSet {
            since: "milestone \"d1\"".into(), basis: "milestone".into(), exact: true,
            edited: vec![edited], removed: vec![removed], ..Default::default()
        };
        let layout = ProjectLayout::new(std::path::Path::new("/nonexistent"));
        let scope = DeltaScope::build(&layout, &h, &set);
        assert_eq!(scope.changes, 2);
        assert!(scope.paragraphs.contains(&scene));
        assert!(scope.chapters.contains(&ch1) && scope.chapters.contains(&ch2) && !scope.chapters.contains(&ch3));
        assert!(scope.near.contains(&p1), "a paragraph beside a removed one is near the change");
        assert!(scope.entities_lc.contains("mara"), "the edited event's cast is in scope");
        let book_node = h.get(book).unwrap();
        assert_eq!(scope.view_book(&h, book_node).ordinals.into_iter().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(scope.view_global(&h).ordinals.into_iter().collect::<Vec<_>>(), vec![1, 2]);

        // The Editorial Pass filter: by paragraph, chapter label, or subject.
        let mk = |paragraph: Option<Uuid>, chapter: Option<&str>, subject: Option<&str>| {
            let mut f = crate::editorial::EditorialFinding {
                category: "x".into(),
                severity: crate::editorial::Severity::Warn,
                location: crate::editorial::Location {
                    paragraph,
                    chapter: chapter.map(String::from),
                    ..Default::default()
                },
                message: "m".into(),
                hint: None,
                source: "test",
                autofixable: false,
                id: Default::default(),
            };
            f.id.subject = subject.map(String::from);
            f
        };
        assert!(scope.keeps_editorial(&mk(Some(p1), None, None), &h));
        assert!(scope.keeps_editorial(&mk(None, Some("chapter two"), None), &h));
        assert!(scope.keeps_editorial(&mk(None, None, Some("knows~mara~the map")), &h));
        assert!(!scope.keeps_editorial(&mk(None, Some("Chapter Three"), Some("tobin")), &h));
    }
}
