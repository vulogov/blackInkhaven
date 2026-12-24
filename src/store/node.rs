use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use uuid::Uuid;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Book,
    Chapter,
    Subchapter,
    Paragraph,
    /// Standalone graphic in the book tree — first-class hierarchy
    /// node alongside Paragraph. Image nodes have:
    /// * `file: Some("<NN-slug>.<ext>")` pointing at the bytes on disk
    ///   under `books/<...>/`.
    /// * `image_ext` carrying the file extension (`png`, `jpg`, …) so
    ///   `fs_name()` can reconstruct the filename.
    /// * Optional `image_caption` / `image_alt` for the wrap_image
    ///   functions emitted during Book assembly.
    Image,
    /// Bund script as a first-class hierarchy node. Lives anywhere
    /// in the tree (default home: the `Scripts` system book), is
    /// stored on disk as a `.bund` file under `books/<...>/`, and
    /// gets `bund.eval`'d into the Adam VM at project open. That's
    /// where user-authored hook lambdas (`hook.on_save`, etc.) come
    /// from in P5+ — the HJSON `scripting.bootstrap` field remains
    /// for tiny inline rules.
    Script,
}

impl NodeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeKind::Book => "book",
            NodeKind::Chapter => "chapter",
            NodeKind::Subchapter => "subchapter",
            NodeKind::Paragraph => "paragraph",
            NodeKind::Image => "image",
            NodeKind::Script => "script",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "book" => Some(NodeKind::Book),
            "chapter" => Some(NodeKind::Chapter),
            "subchapter" => Some(NodeKind::Subchapter),
            "paragraph" => Some(NodeKind::Paragraph),
            "image" => Some(NodeKind::Image),
            "script" => Some(NodeKind::Script),
            _ => None,
        }
    }

    /// Image / Paragraph / Script are leaves; chapters /
    /// subchapters / books can have children. Used in tree-
    /// rendering and the placement validator.
    pub fn is_leaf(&self) -> bool {
        matches!(
            self,
            NodeKind::Paragraph | NodeKind::Image | NodeKind::Script
        )
    }
}

/// Hierarchy node metadata as stored in bdslib's JsonStorage layer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: Uuid,
    pub kind: NodeKind,
    pub title: String,
    pub slug: String,
    /// Slug path from the books root down to (but not including) this node.
    pub path: Vec<String>,
    pub parent_id: Option<Uuid>,
    pub order: u32,
    /// Path of the `.typ` file relative to project root. Set for paragraphs;
    /// branches leave it `None`.
    pub file: Option<String>,
    #[serde(default)]
    pub word_count: u64,
    pub modified_at: chrono::DateTime<chrono::Utc>,
    /// True for nodes the user is not allowed to delete or rename. Set by
    /// `Store::ensure_system_books` and persisted via the metadata JSON. Old
    /// projects (which don't have the field) round-trip as `false`.
    #[serde(default)]
    pub protected: bool,
    /// Stable identifier for system-created books (e.g. `"places"`,
    /// `"help"`). Lets callers find Places/Characters/Help by tag rather than
    /// by display title, so the lexicon highlighting and read-only behaviour
    /// survive a hypothetical future rename.
    #[serde(default)]
    pub system_tag: Option<String>,

    /// For Image nodes: the file extension (`png`, `jpg`, `webp`, …)
    /// without the leading dot. Used by `fs_name()` to reconstruct the
    /// on-disk filename, and by `wrap_image_*` calls in the assembled
    /// typst tree to pick the right relative path. None on every
    /// other kind.
    #[serde(default)]
    pub image_ext: Option<String>,

    /// For Image nodes: optional caption rendered by the matching
    /// `wrap_image_*` function in the assembled output. None → no
    /// caption is emitted.
    #[serde(default)]
    pub image_caption: Option<String>,

    /// For Image nodes: alt-text for accessibility; flows into typst
    /// `image(..., alt: ...)` when set.
    #[serde(default)]
    pub image_alt: Option<String>,

    /// For Paragraph nodes: the editor / highlighter language. None
    /// or `"typst"` (the default) treats the file as a Typst document
    /// and picks the tree-sitter-typst highlighter. `"hjson"` switches
    /// to inkhaven's hand-rolled HJSON highlighter and gives the file
    /// the `.hjson` extension on disk. Future values (`"json"`,
    /// `"yaml"`) can land without breaking persisted projects because
    /// the field is serde-optional with the typst default.
    #[serde(default)]
    pub content_type: Option<String>,

    /// Document-status workflow tag — Ctrl+B R in the editor cycles
    /// through Napkin → First → Second → Third → Final → Ready (and
    /// back to None) so the writer can mark progress without leaving
    /// the buffer. None / empty = no badge. Stored as a string so
    /// future projects can extend the workflow without a migration.
    #[serde(default)]
    pub status: Option<String>,

    /// Per-paragraph word-count goal (1.2.4+). When set, the tree
    /// pane shows a 4-char Unicode gauge + percent beside the
    /// paragraph; on save, the auto-promote machinery checks
    /// whether `word_count >= target_words` and bumps `status` one
    /// ladder step if `goals.auto_promote_on_target` is true. None
    /// = no goal. Stored as `i32` so the field round-trips cleanly
    /// through JSON / DuckDB without unsigned-conversion surprises;
    /// negative values are clamped to None at load time.
    #[serde(default)]
    pub target_words: Option<i32>,

    /// Bookkeeping for "promote once per `(paragraph, status)`"
    /// (1.2.4+). Holds the status the paragraph held immediately
    /// after the most recent auto-promotion (i.e. the new status,
    /// not the pre-promotion one). Subsequent saves that stay at
    /// or above `target_words` won't re-promote while this matches
    /// the current status. A manual `Ctrl+B R` cycle clears /
    /// changes the status field; the next save will re-fire
    /// auto-promote if the goal is still met.
    #[serde(default)]
    pub target_hit_at_status: Option<String>,

    /// Outgoing paragraph links to other paragraphs (1.2.4+). Stored as
    /// metadata only — the link does NOT appear in the typst
    /// source, so it travels safely through export pipelines. The
    /// status-bar widget surfaces the count; the AI inference
    /// path inlines each linked paragraph's body into the prompt
    /// when scope=Paragraph; the Ctrl+V L modal lets the user
    /// inspect / delete them. Circular references are rejected at
    /// `add_link` time.
    #[serde(default)]
    pub linked_paragraphs: Vec<Uuid>,

    /// User-toggled bookmark flag (1.2.4+). `Ctrl+V B` flips it;
    /// `Ctrl+V M` opens a picker over every bookmarked
    /// paragraph in the project.
    #[serde(default)]
    pub bookmark: bool,

    /// User-defined tags (1.2.5+). Free-form strings; case is
    /// preserved on save but the picker dedups case-sensitively.
    /// `Ctrl+B ]` (editor) or `g` (tree) add/remove tags;
    /// `Ctrl+B }` searches by tag. Project-wide tag deletion
    /// removes the tag from every node that carries it.
    #[serde(default)]
    pub tags: Vec<String>,

    /// 1.2.6+ — per-paragraph AI memory: bounded rolling
    /// buffer of recent `(user, assistant)` turns scoped to
    /// this paragraph. Enabled by HJSON
    /// `ai.per_paragraph_memory = true`; capped at
    /// `ai.per_paragraph_memory_max_turns` (oldest evicted
    /// first). Prepended to the chat-history payload when the
    /// next AI prompt fires with scope=Paragraph and this
    /// paragraph is open, giving the model continuity across
    /// sessions without polluting the project-wide chat
    /// history. Stored as alternating `user` / `assistant`
    /// entries in the JSON metadata blob (see `AiMemoryTurn`).
    #[serde(default)]
    pub ai_memory: Vec<AiMemoryTurn>,

    /// 1.2.6+ — when set, this paragraph is also a story
    /// event. Carries start/end ticks (integers from the
    /// project's calendar epoch), a precision hint for fuzzy
    /// dates, plus links to characters / places. The
    /// paragraph body stays free-form prose; the event
    /// metadata sits alongside, never embedded in body
    /// markup. Lives under a book's Timeline chapter (see
    /// `Store::ensure_timeline_chapter`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<EventData>,
}

/// 1.2.6+ — story-timeline metadata attached to a paragraph
/// that doubles as an event marker. None means "not an event"
/// (the default for every regular paragraph).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct EventData {
    /// Tick at which the event starts. `i64` so prequels
    /// (negative values) work directly.
    pub start_ticks: i64,
    /// Tick at which the event ends. None = instant event;
    /// Some(end) = duration `[start, end)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ticks: Option<i64>,
    /// Coarsest unit the start_ticks is "real" at — drives
    /// fuzz windows for AI critique and display truncation.
    #[serde(default)]
    pub precision: crate::timeline::Precision,
    /// Character UUIDs (entries under the Characters system
    /// book) linked to this event.
    #[serde(default)]
    pub characters: Vec<uuid::Uuid>,
    /// Place UUIDs (entries under the Places system book)
    /// linked to this event.
    #[serde(default)]
    pub places: Vec<uuid::Uuid>,
    /// Story track / POV / parallel storyline label. None
    /// resolves to `cfg.timeline.default_track` at display
    /// time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
}

impl EventData {
    /// True when this event has no outbound links of any
    /// kind. The Timeline UI marks such events as `orphan`.
    pub fn is_orphan(&self, linked_paragraphs: &[uuid::Uuid]) -> bool {
        linked_paragraphs.is_empty()
            && self.characters.is_empty()
            && self.places.is_empty()
    }
}

/// 1.2.6+ — one turn in `Node.ai_memory`. `role` is either
/// `"user"` or `"assistant"`; `text` is the prompt or response
/// verbatim.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct AiMemoryTurn {
    pub role: String,
    pub text: String,
}

/// 3.23 (audit S3) — a node's `slug` is a path segment (`fs_name`) and its
/// `file` is joined straight onto the project root by the store, the research
/// assistant and the exporters. Both come back from the DB unvalidated, so a
/// crafted row (`slug: "../../etc"`, `file: "/etc/passwd"`) would have made
/// every rename, write and delete land outside the project. `from_json` is the
/// only place a stored node becomes a `Node`; reject the bad shapes here.
fn slug_is_fs_safe(slug: &str) -> bool {
    !slug.is_empty()
        && slug != "."
        && slug != ".."
        && !slug.contains(['/', '\\', '\0'])
}

fn sanitise_slug(id: Uuid, raw: &str) -> String {
    if slug_is_fs_safe(raw) {
        return raw.to_string();
    }
    let fallback = {
        let s = slug::slugify(raw);
        if s.is_empty() { id.simple().to_string() } else { s }
    };
    tracing::warn!(
        target: "inkhaven::security",
        "node {id}: slug {raw:?} is not a plain path segment — using {fallback:?}"
    );
    fallback
}

fn sanitise_file(id: Uuid, raw: &str) -> Option<String> {
    if crate::path_safety::is_confined_relative(std::path::Path::new(raw)) {
        return Some(raw.to_string());
    }
    tracing::warn!(
        target: "inkhaven::security",
        "node {id}: stored file path {raw:?} escapes the project root — ignored, \
         the path is derived from the hierarchy instead"
    );
    None
}

impl Node {
    pub fn to_json(&self) -> JsonValue {
        json!({
            "kind":          self.kind.as_str(),
            "title":         self.title,
            "slug":          self.slug,
            "path":          self.path,
            "parent_id":     self.parent_id.map(|u| u.to_string()),
            "order":         self.order,
            "file":          self.file,
            "word_count":    self.word_count,
            "modified_at":   self.modified_at.to_rfc3339(),
            "protected":     self.protected,
            "system_tag":    self.system_tag,
            "image_ext":     self.image_ext,
            "image_caption": self.image_caption,
            "image_alt":     self.image_alt,
            "content_type":  self.content_type,
            "status":        self.status,
            "target_words":         self.target_words,
            "target_hit_at_status": self.target_hit_at_status,
            "linked_paragraphs":    self.linked_paragraphs
                .iter()
                .map(|u| u.to_string())
                .collect::<Vec<_>>(),
            "bookmark":             self.bookmark,
            "tags":                 self.tags,
            "ai_memory":            self.ai_memory,
            "event":                self.event,
        })
    }

    pub fn from_json(id: Uuid, value: &JsonValue) -> Result<Self> {
        let obj = value
            .as_object()
            .ok_or_else(|| Error::Store(format!("node {id}: metadata is not an object")))?;

        let kind_str = obj
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::Store(format!("node {id}: missing `kind`")))?;
        let kind = NodeKind::from_str(kind_str)
            .ok_or_else(|| Error::Store(format!("node {id}: unknown kind `{kind_str}`")))?;

        let title = obj
            .get("title")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::Store(format!("node {id}: missing `title`")))?
            .to_string();

        let slug = obj
            .get("slug")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::Store(format!("node {id}: missing `slug`")))?;
        let slug = sanitise_slug(id, slug);

        let path = obj
            .get("path")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        let parent_id = match obj.get("parent_id") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::String(s)) => Some(
                Uuid::parse_str(s)
                    .map_err(|e| Error::Store(format!("node {id}: bad parent_id: {e}")))?,
            ),
            Some(_) => return Err(Error::Store(format!("node {id}: parent_id not a string"))),
        };

        let order = obj
            .get("order")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;

        let file = obj
            .get("file")
            .and_then(|v| v.as_str())
            .and_then(|f| sanitise_file(id, f));

        let word_count = obj
            .get("word_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let modified_at = obj
            .get("modified_at")
            .and_then(|v| v.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&chrono::Utc))
            .unwrap_or_else(chrono::Utc::now);

        let protected = obj
            .get("protected")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let system_tag = obj
            .get("system_tag")
            .and_then(|v| v.as_str())
            .map(str::to_owned);

        // 3.26 (audit S8) — the extension goes into `fs_name()` and so into
        // assemble's copy, moves and renames: a crafted `metadata.db` value
        // like `png/../../x` must not climb out.  Short alphanumerics only.
        let image_ext = obj
            .get("image_ext")
            .and_then(|v| v.as_str())
            .filter(|e| !e.is_empty() && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(str::to_owned);
        let image_caption = obj
            .get("image_caption")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let image_alt = obj
            .get("image_alt")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let content_type = obj
            .get("content_type")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let status = obj
            .get("status")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        // Per-paragraph goal — accept any integer JSON shape.
        // Negative values are nonsense; clamp to None.
        let target_words = obj
            .get("target_words")
            .and_then(|v| v.as_i64())
            .filter(|n| *n > 0)
            .map(|n| n.clamp(0, i32::MAX as i64) as i32);
        let target_hit_at_status = obj
            .get("target_hit_at_status")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        // Outgoing paragraph links — array of UUID strings. Silently
        // drops malformed entries (a renamed/deleted target whose
        // UUID went away survives a round-trip as missing here).
        let linked_paragraphs = obj
            .get("linked_paragraphs")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .filter_map(|s| Uuid::parse_str(s).ok())
                    .collect::<Vec<Uuid>>()
            })
            .unwrap_or_default();

        Ok(Self {
            id,
            kind,
            title,
            slug,
            path,
            parent_id,
            order,
            file,
            word_count,
            modified_at,
            protected,
            system_tag,
            image_ext,
            image_caption,
            image_alt,
            content_type,
            status,
            target_words,
            target_hit_at_status,
            linked_paragraphs,
            bookmark: obj
                .get("bookmark")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            tags: obj
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .filter(|s| !s.trim().is_empty())
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default(),
            ai_memory: obj
                .get("ai_memory")
                .and_then(|v| serde_json::from_value::<Vec<AiMemoryTurn>>(v.clone()).ok())
                .unwrap_or_default(),
            event: obj
                .get("event")
                .filter(|v| !v.is_null())
                .and_then(|v| serde_json::from_value::<EventData>(v.clone()).ok()),
        })
    }

    /// Filesystem segment name for this node. Books use bare slugs; everything
    /// else gets a zero-padded numeric prefix so directory listings sort
    /// correctly (`01-preface.typ`, `02-chapter-one/`, …).
    pub fn fs_name(&self) -> String {
        match self.kind {
            NodeKind::Book => self.slug.clone(),
            NodeKind::Paragraph => {
                // content_type drives the extension. Default / None /
                // `"typst"` → `.typ`; `"hjson"` → `.hjson`;
                // `"jinja"` → `.jinja` (STRUCT-1, rendered to `.typ` at
                // assembly time). Future values gain their own arms.
                let ext = match self.content_type.as_deref() {
                    Some("hjson") => "hjson",
                    Some("jinja") => "jinja",
                    _ => "typ",
                };
                format!("{:02}-{}.{}", self.order, self.slug, ext)
            }
            NodeKind::Image => {
                // Default to .png when an Image was somehow constructed
                // without an extension (test data, older project that
                // pre-dates the feature). Image bytes on disk would be
                // wrong, but the filename still sorts correctly.
                let ext = self.image_ext.as_deref().unwrap_or("png");
                format!("{:02}-{}.{}", self.order, self.slug, ext)
            }
            NodeKind::Script => format!("{:02}-{}.bund", self.order, self.slug),
            _ => format!("{:02}-{}", self.order, self.slug),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(slug: &str, file: Option<&str>) -> JsonValue {
        let mut v = json!({ "kind": "paragraph", "title": "T", "slug": slug, "order": 1 });
        if let Some(f) = file {
            v["file"] = json!(f);
        }
        v
    }

    #[test]
    fn plain_slug_and_confined_file_pass_through() {
        let id = Uuid::new_v4();
        let n = Node::from_json(id, &raw("morning-light", Some("books/a/01-morning-light.typ"))).unwrap();
        assert_eq!(n.slug, "morning-light");
        assert_eq!(n.file.as_deref(), Some("books/a/01-morning-light.typ"));
        // Slugs the store itself produces (digits, dots) are left alone.
        let n = Node::from_json(id, &raw("2024.review", None)).unwrap();
        assert_eq!(n.slug, "2024.review");
    }

    #[test]
    fn slug_with_a_separator_or_dot_segment_is_replaced() {
        let id = Uuid::new_v4();
        for bad in ["../etc", "a/b", "a\\b", "..", ".", ""] {
            let n = Node::from_json(id, &raw(bad, None)).unwrap();
            assert!(slug_is_fs_safe(&n.slug), "{bad:?} → {:?}", n.slug);
            assert!(!n.slug.contains('/') && !n.slug.contains('\\'), "{bad:?} → {:?}", n.slug);
        }
        // Nothing slug-able left → the node id, so the name is still unique.
        let n = Node::from_json(id, &raw("..", None)).unwrap();
        assert_eq!(n.slug, id.simple().to_string());
        let n = Node::from_json(id, &raw("../etc", None)).unwrap();
        assert_eq!(n.slug, "etc");
        assert_eq!(n.fs_name(), "01-etc.typ");
    }

    #[test]
    fn escaping_file_path_is_dropped() {
        let id = Uuid::new_v4();
        for bad in ["/etc/passwd", "../../outside.typ", "books/../../x.typ"] {
            let n = Node::from_json(id, &raw("ok", Some(bad))).unwrap();
            assert_eq!(n.file, None, "{bad:?} must not survive the load");
        }
        // A `..` that stays under the root is a clumsy but confined path.
        let n = Node::from_json(id, &raw("ok", Some("books/a/../b/01-ok.typ"))).unwrap();
        assert_eq!(n.file.as_deref(), Some("books/a/../b/01-ok.typ"));
    }
}
