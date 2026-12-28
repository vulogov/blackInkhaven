//! 3.25 READ-D — the Zotero library, read directly.
//!
//! `/import zotero [path]` and `inkhaven research --zotero [path]` open the
//! author's `zotero.sqlite` **read-only and immutable**
//! (`file:…?mode=ro&immutable=1`), so a running Zotero's lock is no obstacle
//! and nothing is ever written back. Regular items become Sources entries
//! (deduplicated by DOI, then by cite key, against the whole Sources book);
//! their PDF attachments are read from disk through READ-B's page-aware
//! chunker and embedded as research sources with `origin: library`, so a fact
//! drawn from one of them records the paper and the page.
//!
//! One-way and idempotent: a re-run adds what is new and re-reads an
//! attachment only when its file's mtime changed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, anyhow};
use rusqlite::{Connection, OpenFlags};
use serde_json::json;

use crate::config::Config;
use crate::project::ProjectLayout;
use crate::sources::BibEntry;
use crate::store::Store;

use super::imports;

/// Item types that are not bibliographic records.
const SKIP_TYPES: &[&str] = &["attachment", "note", "annotation"];

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

/// `~/Zotero/zotero.sqlite`, Zotero's default data directory.
pub(super) fn default_db_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join("Zotero").join("zotero.sqlite"))
}

/// Resolve the `[path]` argument: a `zotero.sqlite` file, or the data
/// directory holding one; empty → the default.
pub(super) fn resolve_db_path(arg: Option<&str>) -> Result<PathBuf> {
    let p = match arg.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => PathBuf::from(shellexpand_home(s)),
        None => default_db_path().ok_or_else(|| anyhow!("no home directory; pass the zotero.sqlite path"))?,
    };
    let p = if p.is_dir() { p.join("zotero.sqlite") } else { p };
    if !p.is_file() {
        anyhow::bail!("Zotero database not found: {}", p.display());
    }
    Ok(p)
}

fn shellexpand_home(s: &str) -> String {
    match (s.strip_prefix("~/"), home_dir()) {
        (Some(rest), Some(h)) => h.join(rest).to_string_lossy().into_owned(),
        _ => s.to_string(),
    }
}

/// Open `zotero.sqlite` read-only and immutable (no lock taken, no journal
/// read, nothing written).
pub(super) fn open_readonly(path: &Path) -> Result<Connection> {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut enc = String::new();
    for c in abs.to_string_lossy().chars() {
        match c {
            '%' => enc.push_str("%25"),
            '?' => enc.push_str("%3F"),
            '#' => enc.push_str("%23"),
            c => enc.push(c),
        }
    }
    let uri = format!("file:{enc}?mode=ro&immutable=1");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(&uri, flags).with_context(|| format!("open {} read-only", path.display()))
}

/// One PDF attachment of an item.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Attachment {
    pub key: String,
    /// The raw `itemAttachments.path` (`storage:x.pdf`, an absolute path, …).
    pub raw_path: String,
    /// The file on disk, when the path form is one we can resolve.
    pub file: Option<PathBuf>,
}

/// One regular Zotero item.
#[derive(Debug, Clone, Default)]
pub(super) struct Item {
    pub key: String,
    pub item_type: String,
    pub fields: BTreeMap<String, String>,
    /// `(creator type, "Last, First")` in order.
    pub creators: Vec<(String, String)>,
    pub attachments: Vec<Attachment>,
    /// 3.27 RS-L — Zotero's `items.dateModified` (empty when the library
    /// has no such column).
    pub date_modified: String,
}

/// Whether `table` has a column `col`.
fn column_exists(conn: &Connection, table: &str, col: &str) -> bool {
    let Ok(mut st) = conn.prepare(&format!("PRAGMA table_info({table})")) else { return false };
    st.query_map([], |r| r.get::<_, String>(1))
        .map(|rows| rows.filter_map(|r| r.ok()).any(|c| c.eq_ignore_ascii_case(col)))
        .unwrap_or(false)
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row("SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND name = ?1", [name], |_| Ok(()))
        .is_ok()
}

/// Resolve an attachment path. `storage:<file>` lives under
/// `<data dir>/storage/<attachment key>/`; a linked file is an absolute path.
/// `attachments:<rel>` is relative to a base directory set in Zotero's
/// preferences, which the database does not hold — unresolved.
pub(super) fn resolve_attachment(data_dir: &Path, key: &str, link_mode: i64, raw: &str) -> Option<PathBuf> {
    if let Some(f) = raw.strip_prefix("storage:") {
        // A stored file is a bare name under its own folder; `..` or an
        // absolute path would read outside `storage/<key>/`.
        let rel = Path::new(f);
        let inside = rel.components().all(|c| matches!(c, std::path::Component::Normal(_)));
        return (!f.is_empty() && inside).then(|| data_dir.join("storage").join(key).join(f));
    }
    if link_mode == 2 && !raw.starts_with("attachments:") {
        let p = PathBuf::from(raw);
        return p.is_absolute().then_some(p);
    }
    None
}

/// Read every regular item (optionally scoped to a collection and its
/// sub-collections, by name, case-insensitive), with fields, creators and PDF
/// attachments. Trashed items are left out.
pub(super) fn read_library(conn: &Connection, data_dir: &Path, collection: Option<&str>) -> Result<Vec<Item>> {
    let fields_table = if table_exists(conn, "fieldsCombined") { "fieldsCombined" } else { "fields" };
    let trashed: BTreeSet<i64> = if table_exists(conn, "deletedItems") {
        let mut st = conn.prepare("SELECT itemID FROM deletedItems")?;
        st.query_map([], |r| r.get(0))?.filter_map(|r| r.ok()).collect()
    } else {
        BTreeSet::new()
    };
    // RSS feed entries live in `items` too (in libraries of type `feed`,
    // listed in `feedItems`); they are not the author's library.
    let feeds: BTreeSet<i64> = if table_exists(conn, "feedItems") {
        let mut st = conn.prepare("SELECT itemID FROM feedItems")?;
        st.query_map([], |r| r.get(0))?.filter_map(|r| r.ok()).collect()
    } else {
        BTreeSet::new()
    };
    let scope: Option<BTreeSet<i64>> = match collection.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(name) => Some(collection_items(conn, name)?),
    };

    let mut items: Vec<(i64, Item)> = Vec::new();
    {
        let mut st = conn.prepare(
            "SELECT items.itemID, items.key, itemTypes.typeName FROM items \
             JOIN itemTypes ON itemTypes.itemTypeID = items.itemTypeID ORDER BY items.itemID",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        for row in rows {
            let (id, key, ty) = row?;
            if SKIP_TYPES.contains(&ty.as_str()) || trashed.contains(&id) || feeds.contains(&id) {
                continue;
            }
            if scope.as_ref().is_some_and(|s| !s.contains(&id)) {
                continue;
            }
            items.push((id, Item { key, item_type: ty, ..Default::default() }));
        }
    }
    let index: HashMap<i64, usize> = items.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
    if column_exists(conn, "items", "dateModified") {
        let mut st = conn.prepare("SELECT itemID, dateModified FROM items")?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)))? {
            let (id, m) = row?;
            if let (Some(&i), Some(m)) = (index.get(&id), m) {
                items[i].1.date_modified = m.trim().to_string();
            }
        }
    }

    let sql = format!(
        "SELECT itemData.itemID, f.fieldName, v.value FROM itemData \
         JOIN {fields_table} f ON f.fieldID = itemData.fieldID \
         JOIN itemDataValues v ON v.valueID = itemData.valueID"
    );
    let mut st = conn.prepare(&sql)?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, value_text(r, 2)?)))? {
        let (id, name, value) = row?;
        if let Some(&i) = index.get(&id) {
            items[i].1.fields.insert(name, value);
        }
    }

    let has_types = table_exists(conn, "creatorTypes");
    let sql = if has_types {
        "SELECT ic.itemID, c.firstName, c.lastName, c.fieldMode, ct.creatorType FROM itemCreators ic \
         JOIN creators c ON c.creatorID = ic.creatorID \
         LEFT JOIN creatorTypes ct ON ct.creatorTypeID = ic.creatorTypeID ORDER BY ic.itemID, ic.orderIndex"
    } else {
        "SELECT ic.itemID, c.firstName, c.lastName, c.fieldMode, NULL FROM itemCreators ic \
         JOIN creators c ON c.creatorID = ic.creatorID ORDER BY ic.itemID, ic.orderIndex"
    };
    let mut st = conn.prepare(sql)?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            r.get::<_, Option<i64>>(3)?.unwrap_or(0),
            r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "author".into()),
        ))
    })?;
    for row in rows {
        let (id, first, last, mode, ty) = row?;
        let Some(&i) = index.get(&id) else { continue };
        let (first, last) = (first.trim(), last.trim());
        let name = if mode == 1 || first.is_empty() { last.to_string() } else { format!("{last}, {first}") };
        if !name.is_empty() {
            items[i].1.creators.push((ty, name));
        }
    }

    let mut st = conn.prepare(
        "SELECT ia.parentItemID, i.itemID, i.key, ia.linkMode, ia.contentType, ia.path FROM itemAttachments ia \
         JOIN items i ON i.itemID = ia.itemID WHERE ia.parentItemID IS NOT NULL ORDER BY ia.parentItemID, i.itemID",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<i64>>(3)?.unwrap_or(0),
            r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            r.get::<_, Option<String>>(5)?.unwrap_or_default(),
        ))
    })?;
    for row in rows {
        let (parent, aid, key, mode, ctype, raw) = row?;
        let Some(&i) = index.get(&parent) else { continue };
        if trashed.contains(&aid) || mode == 3 {
            continue; // trashed, or a linked URL (no file)
        }
        let is_pdf = ctype.eq_ignore_ascii_case("application/pdf") || raw.to_ascii_lowercase().ends_with(".pdf");
        if !is_pdf {
            continue;
        }
        let file = resolve_attachment(data_dir, &key, mode, &raw);
        items[i].1.attachments.push(Attachment { key, raw_path: raw, file });
    }
    Ok(items.into_iter().map(|(_, it)| it).collect())
}

/// `itemDataValues.value` is untyped: text, or a number for a few fields.
fn value_text(r: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<String> {
    use rusqlite::types::ValueRef;
    Ok(match r.get_ref(i)? {
        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(f) => f.to_string(),
        _ => String::new(),
    })
}

/// The item ids in the named collection(s) and every sub-collection.
fn collection_items(conn: &Connection, name: &str) -> Result<BTreeSet<i64>> {
    let mut st = conn.prepare("SELECT collectionID, collectionName, parentCollectionID FROM collections")?;
    let all: Vec<(i64, String, Option<i64>)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .filter_map(|r| r.ok())
        .collect();
    let mut wanted: BTreeSet<i64> =
        all.iter().filter(|(_, n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(id, _, _)| *id).collect();
    if wanted.is_empty() {
        anyhow::bail!("no Zotero collection named `{name}`");
    }
    loop {
        let before = wanted.len();
        for (id, _, parent) in &all {
            if parent.is_some_and(|p| wanted.contains(&p)) {
                wanted.insert(*id);
            }
        }
        if wanted.len() == before {
            break;
        }
    }
    let mut out = BTreeSet::new();
    let mut st = conn.prepare("SELECT collectionID, itemID FROM collectionItems")?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
        let (c, i) = row?;
        if wanted.contains(&c) {
            out.insert(i);
        }
    }
    Ok(out)
}

static YEAR: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\b(\d{4})\b").unwrap());

impl Item {
    fn field(&self, name: &str) -> Option<String> {
        self.fields.get(name).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub(super) fn title(&self) -> String {
        self.field("title").unwrap_or_default()
    }

    /// The DOI, bare (a `https://doi.org/` or `doi:` prefix removed).
    pub(super) fn doi(&self) -> Option<String> {
        let raw = self.field("DOI")?;
        let mut d = raw.trim();
        // `https://doi.org/…`, `http://dx.doi.org/…`, `DOI: …` — any case.
        for prefix in ["https://doi.org/", "http://doi.org/", "https://dx.doi.org/", "http://dx.doi.org/", "doi:"] {
            if d.len() >= prefix.len() && d.is_char_boundary(prefix.len()) && d[..prefix.len()].eq_ignore_ascii_case(prefix) {
                d = d[prefix.len()..].trim();
            }
        }
        (!d.is_empty()).then(|| d.to_string())
    }

    pub(super) fn year(&self) -> String {
        self.field("date").and_then(|d| YEAR.captures(&d).map(|c| c[1].to_string())).unwrap_or_default()
    }

    /// An explicit cite key: Zotero 7's `citationKey` field, else a
    /// `Citation Key: …` line in Extra (Better BibTeX's convention).
    /// A key that is not a valid Sources key (`smith.2020`, `2020x`) is
    /// ignored — the Sources book could not hold it — and a key is generated.
    pub(super) fn explicit_key(&self) -> Option<String> {
        let k = match self.field("citationKey") {
            Some(k) => Some(k.trim().to_string()),
            None => self.field("extra")?.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim().eq_ignore_ascii_case("citation key") && !v.trim().is_empty()).then(|| v.trim().to_string())
            }),
        };
        k.filter(|k| crate::sources::is_valid_key(k))
    }

    /// `surname` + `year`, lowercase alphanumerics (as `Paper::cite_key`).
    fn generated_key(&self) -> String {
        let surname = self
            .creators
            .iter()
            .find(|(t, _)| t == "author")
            .or_else(|| self.creators.first())
            .map(|(_, n)| n.split(',').next().unwrap_or("").to_string())
            .unwrap_or_default();
        let base: String = format!("{surname}{}", self.year())
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        // A key must start with a letter: no surname (or a non-Latin one,
        // filtered to nothing) leaves the year alone, which is not a key.
        if crate::sources::is_valid_key(&base) { base } else { format!("zotero-{}", self.key.to_lowercase()) }
    }

    /// The provenance detail a fact from this item records: `doi:…`, else
    /// `zotero:<item key>` (matched through the entry's `note`).
    pub(super) fn detail(&self) -> String {
        match self.doi() {
            Some(d) => format!("doi:{d}"),
            None => format!("zotero:{}", self.key),
        }
    }

    /// The Sources entry, under `key`.
    pub(super) fn to_bibentry(&self, key: &str) -> BibEntry {
        let names = |want: &str| {
            self.creators.iter().filter(|(t, _)| t == want).map(|(_, n)| n.clone()).collect::<Vec<_>>().join(" and ")
        };
        let mut author = names("author");
        if author.is_empty() {
            // Editors-only books, or a library without creatorTypes.
            author = self.creators.iter().filter(|(t, _)| t != "editor").map(|(_, n)| n.clone()).collect::<Vec<_>>().join(" and ");
        }
        let entry_type = match self.item_type.as_str() {
            "journalArticle" | "magazineArticle" | "newspaperArticle" | "preprint" => "article",
            "book" => "book",
            "bookSection" => "incollection",
            "conferencePaper" => "inproceedings",
            "thesis" => "phdthesis",
            "report" => "techreport",
            "webpage" | "blogPost" => "online",
            _ => "misc",
        };
        let booktitle = self.field("bookTitle").or_else(|| self.field("proceedingsTitle"));
        let journal = match entry_type {
            "incollection" | "inproceedings" => None,
            _ => self.field("publicationTitle"),
        };
        let editor = names("editor");
        BibEntry {
            key: key.to_string(),
            entry_type: entry_type.to_string(),
            author,
            title: self.title(),
            year: self.year(),
            journal,
            volume: self.field("volume"),
            number: self.field("issue"),
            pages: self.field("pages"),
            publisher: self.field("publisher"),
            booktitle,
            editor: (!editor.is_empty()).then_some(editor),
            edition: self.field("edition"),
            url: self.field("url"),
            doi: self.doi(),
            isbn: self.field("ISBN"),
            note: Some(format!("zotero {}", self.key)),
            abstract_: self.field("abstractNote").map(|a| a.chars().take(2000).collect()),
            ..Default::default()
        }
        .with_supplied()
    }
}

/// What the Sources book already holds: DOI → key, key → title, and key →
/// the entry's `(doi, note)` (what `source_matchers` resolves a detail by).
#[derive(Debug, Default)]
pub(super) struct SourcesIndex {
    by_doi: HashMap<String, String>,
    by_key: HashMap<String, String>,
    ids: HashMap<String, (Option<String>, Option<String>)>,
    /// `zotero <item key>` (lowercase) → cite key: the entry an earlier
    /// import made from this item, whatever its title or key became since.
    by_zotero: HashMap<String, String>,
    /// 3.27 RS-L — cite key (lowercase) → the entry's paragraph and the entry
    /// as it stands, for `--update`.
    entries: HashMap<String, (uuid::Uuid, BibEntry)>,
}

impl SourcesIndex {
    pub(super) fn load(store: &Store) -> SourcesIndex {
        use crate::store::NodeKind;
        let mut ix = SourcesIndex::default();
        let Ok(h) = crate::store::hierarchy::Hierarchy::load(store) else { return ix };
        let Some(book) = h
            .iter()
            .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_SOURCES))
        else {
            return ix;
        };
        for id in h.collect_subtree(book.id) {
            if h.get(id).is_none_or(|n| n.kind != NodeKind::Paragraph) {
                continue;
            }
            let Ok(Some(bytes)) = store.get_content(id) else { continue };
            let text = String::from_utf8_lossy(&bytes);
            let body = if text.trim_start().starts_with("= ") { text.splitn(2, '\n').nth(1).unwrap_or("") } else { &text };
            if let Some(e) = BibEntry::from_hjson(body).filter(|e| e.is_valid()) {
                ix.insert(&e);
                ix.entries.insert(e.key.trim().to_lowercase(), (id, e));
            }
        }
        ix
    }

    /// 3.26 (audit C16) — is a work with this DOI already in the Sources book?
    pub(super) fn has_doi(&self, doi: &str) -> bool {
        self.by_doi.contains_key(&doi.trim().to_lowercase())
    }

    /// The (lowercased) title of the entry holding this cite key, if any.
    pub(super) fn title_of_key(&self, key: &str) -> Option<&str> {
        self.by_key.get(&key.trim().to_lowercase()).map(String::as_str)
    }

    pub(super) fn insert(&mut self, e: &BibEntry) {
        if let Some(d) = e.doi.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            self.by_doi.insert(d.to_lowercase(), e.key.clone());
        }
        self.by_key.insert(e.key.trim().to_lowercase(), e.title.trim().to_lowercase());
        let clean = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        self.ids.insert(e.key.trim().to_lowercase(), (clean(&e.doi), clean(&e.note)));
        if let Some(n) = clean(&e.note).map(|n| n.to_lowercase()).filter(|n| n.starts_with("zotero ")) {
            self.by_zotero.entry(n).or_insert_with(|| e.key.clone());
        }
    }
}

/// The provenance detail an item's library chunks record, chosen so that
/// `manuscript::source_key_for_detail` finds the Sources entry the item
/// landed on: the item's own DOI; else, for an item merged into an existing
/// entry by cite key, that entry's DOI or its `arxiv` / `openalex` note
/// (`arxiv 1706.03762` → `arxiv:1706.03762`); else `zotero:<item key>`,
/// which the new entry's `note` carries.
pub(super) fn detail_for(item: &Item, placement: &Placement, ix: &SourcesIndex) -> String {
    // Merged into an existing entry: record an identifier *that entry*
    // carries — its DOI, else its arXiv / OpenAlex / Zotero note — so the fact
    // resolves to it. (A DOI added in Zotero after the first import is not on
    // the entry yet; the item's `zotero` note still is.)
    if let Placement::DuplicateKey(k) = placement {
        if let Some((doi, note)) = ix.ids.get(&k.to_lowercase()) {
            if let Some(d) = doi {
                return format!("doi:{d}");
            }
            if let Some((src, id)) = note.as_deref().and_then(|n| n.split_once(' ')) {
                if matches!(src, "arxiv" | "openalex" | "zotero") && !id.trim().is_empty() {
                    return format!("{src}:{}", id.trim());
                }
            }
        }
    }
    item.detail()
}

/// The chunk-metadata identity fields for a detail (what `rag::SourceHit`
/// reads back into the same detail).
fn identity_meta(detail: &str, item: &Item) -> serde_json::Value {
    let (src, id) = detail.split_once(':').unwrap_or(("zotero", &item.key));
    let mut m = json!({ "doi": "", "arxiv": "", "openalex": "", "zotero": item.key });
    match src {
        "doi" | "arxiv" | "openalex" => m[src] = json!(id),
        _ => {}
    }
    m
}

/// How one item lands in the Sources book.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Placement {
    /// A new entry under this key.
    New(String),
    /// Already there by DOI, under this key.
    DuplicateDoi(String),
    /// Already there by cite key.
    DuplicateKey(String),
}

impl Placement {
    pub(super) fn key(&self) -> &str {
        match self {
            Placement::New(k) | Placement::DuplicateDoi(k) | Placement::DuplicateKey(k) => k,
        }
    }
}

/// Dedup by DOI, then by cite key. An explicit key (citationKey / Extra)
/// already present is the same work; a generated `surname+year` key already
/// present is the same work only when the title matches too — otherwise the
/// key takes a suffix (`smith2020b`). Placements are added to `ix`, so items
/// within one import deduplicate against each other.
pub(super) fn place(item: &Item, ix: &mut SourcesIndex) -> Placement {
    if let Some(d) = item.doi() {
        if let Some(k) = ix.by_doi.get(&d.to_lowercase()) {
            return Placement::DuplicateDoi(k.clone());
        }
    }
    // The entry an earlier import made from this very item: the same work
    // even if its title, cite key or DOI changed in Zotero since.
    if let Some(k) = ix.by_zotero.get(&format!("zotero {}", item.key.to_lowercase())) {
        return Placement::DuplicateKey(k.clone());
    }
    let title_lc = item.title().to_lowercase();
    let key = match item.explicit_key() {
        Some(k) if ix.by_key.contains_key(&k.to_lowercase()) => return Placement::DuplicateKey(k),
        Some(k) => k,
        None => {
            let base = item.generated_key();
            let mut key = base.clone();
            let mut suffix = b'b';
            loop {
                match ix.by_key.get(&key.to_lowercase()) {
                    None => break,
                    Some(t) if *t == title_lc => return Placement::DuplicateKey(key),
                    Some(_) if suffix <= b'z' => {
                        key = format!("{base}{}", suffix as char);
                        suffix += 1;
                    }
                    // Past `z`: the item key makes it unique.
                    Some(_) => {
                        key = format!("{base}-{}", item.key.to_lowercase());
                        break;
                    }
                }
            }
            key
        }
    };
    ix.insert(&item.to_bibentry(&key));
    Placement::New(key)
}

/// The research-source name of an item's `n`-th PDF (1-based). Keyed on the
/// Zotero item key, which never changes, so a DOI added in Zotero later
/// re-tags the same source instead of leaving the old chunks behind.
pub(super) fn source_name(item: &Item, n: usize) -> String {
    let t = item.title();
    let title: String = t.chars().take(80).collect();
    let title = if t.chars().count() > 80 { format!("{}…", title.trim_end()) } else { title };
    let title = if title.trim().is_empty() { "Untitled".to_string() } else { title.trim().to_string() };
    let base = format!("{title} (zotero:{})", item.key);
    if n > 1 { format!("{base} #{n}") } else { base }
}

/// The sidecar sources an earlier import made from this item that its
/// current PDFs no longer name: the title changed (the name carries it), or
/// the item has fewer PDFs now. Their chunks would otherwise stay beside the
/// new ones and every passage be retrieved twice.
pub(super) fn stale_source_names<'a>(item: &Item, names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let tag = format!("(zotero:{})", item.key);
    let current: BTreeSet<String> = (1..=item.attachments.len()).map(|n| source_name(item, n)).collect();
    names
        .filter(|name| {
            let ours = name.ends_with(&tag)
                || name.rsplit_once(" #").is_some_and(|(head, n)| head.ends_with(&tag) && n.chars().all(|c| c.is_ascii_digit()));
            ours && !current.contains(*name)
        })
        .cloned()
        .collect()
}

/// 3.27 RS-L — the fields `--update` refreshes, with how to read each from
/// an entry. The key, the `note` (the entry's identity) and Inkhaven's own
/// fields (`scheme`, `status`, …) are never touched.
fn updatable(e: &BibEntry) -> Vec<(&'static str, String)> {
    let o = |v: &Option<String>| v.clone().unwrap_or_default();
    vec![
        ("entry_type", e.entry_type.clone()),
        ("author", e.author.clone()),
        ("title", e.title.clone()),
        ("year", e.year.clone()),
        ("journal", o(&e.journal)),
        ("volume", o(&e.volume)),
        ("number", o(&e.number)),
        ("pages", o(&e.pages)),
        ("publisher", o(&e.publisher)),
        ("booktitle", o(&e.booktitle)),
        ("editor", o(&e.editor)),
        ("edition", o(&e.edition)),
        ("url", o(&e.url)),
        ("doi", o(&e.doi)),
        ("isbn", o(&e.isbn)),
        ("abstract", o(&e.abstract_)),
    ]
}

trait Supplied {
    fn with_supplied(self) -> Self;
}

impl Supplied for BibEntry {
    /// Record what Zotero supplies, so a later `--update` can tell an author's
    /// edit from a stale Zotero value.
    fn with_supplied(mut self) -> Self {
        self.zotero_supplied = Some(supplied_fp(&self));
        self
    }
}

fn fp(v: &str) -> String {
    format!("{:x}", crate::editorial::text_fp(v.trim()))
}

/// `field=hash;…` over the fields `--update` may change (non-empty ones).
fn supplied_fp(e: &BibEntry) -> String {
    updatable(e)
        .into_iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(n, v)| format!("{n}={}", fp(&v)))
        .collect::<Vec<_>>()
        .join(";")
}

/// The fields Zotero's copy changes: `(field, old, new)`. A field Zotero
/// leaves empty is kept as the entry has it, and so is one the author changed
/// after Zotero last supplied it (audit 3.27 C21: their fixed title or year was
/// overwritten). An entry from before the record is compared as before. Pure.
pub(super) fn field_diff(old: &BibEntry, zotero: &BibEntry) -> Vec<(&'static str, String, String)> {
    let last: Option<std::collections::HashMap<&str, &str>> = old
        .zotero_supplied
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.split(';').filter_map(|p| p.split_once('=')).collect());
    updatable(old)
        .into_iter()
        .zip(updatable(zotero))
        .filter_map(|((name, a), (_, b))| {
            let (a, b) = (a.trim().to_string(), b.trim().to_string());
            let authors = match &last {
                Some(m) => match m.get(name) {
                    Some(h) => fp(&a) != *h,
                    None => !a.is_empty(),
                },
                None => false,
            };
            (!b.is_empty() && a != b && !authors).then_some((name, a, b))
        })
        .collect()
}

/// Write `--update`'s changes into the entry's paragraph, field by field, in
/// place (the author's layout and comments stay).
fn write_update(
    store: &Store,
    h: &crate::store::hierarchy::Hierarchy,
    node: uuid::Uuid,
    diff: &[(&'static str, String, String)],
    modified: &str,
    supplied: Option<&str>,
) -> Result<()> {
    let n = h.get(node).ok_or_else(|| anyhow!("source paragraph {node} not found"))?.clone();
    let text = store.get_content(node).map_err(|e| anyhow!("{e}"))?.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let (head, body) = if text.trim_start().starts_with("= ") {
        match text.find('\n') {
            Some(i) => (text[..=i].to_string(), text[i + 1..].to_string()),
            None => (text.clone(), String::new()),
        }
    } else {
        (String::new(), text.clone())
    };
    // Audit 3.27 C3: refuse an edit that would leave the entry unparseable
    // (it would drop out of Sources); the entry keeps its old body.
    let mut body = body;
    for (name, _, new) in diff {
        body = crate::sources::set_hjson_field_checked(&body, name, new).map_err(|e| anyhow!("{e}"))?;
    }
    if !modified.is_empty() {
        body = crate::sources::set_hjson_field_checked(&body, "zotero_modified", modified).map_err(|e| anyhow!("{e}"))?;
    }
    if let Some(s) = supplied.filter(|s| !s.is_empty()) {
        body = crate::sources::set_hjson_field_checked(&body, "zotero_supplied", s).map_err(|e| anyhow!("{e}"))?;
    }
    let new = format!("{head}{body}");
    if let Some(rel) = &n.file {
        crate::io_atomic::write(&store.project_root().join(rel), new.as_bytes())?;
    }
    let mut node_mut = n;
    store.update_paragraph_content(&mut node_mut, new.as_bytes()).map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

/// Quote a diff value for the report, shortened.
fn short(v: &str) -> String {
    let t: String = v.chars().take(60).collect();
    if v.chars().count() > 60 { format!("“{t}…”") } else if v.is_empty() { "—".into() } else { format!("“{t}”") }
}

/// What a run did (or, with `--dry-run`, would do).
#[derive(Debug, Default)]
pub(super) struct Report {
    pub db: String,
    pub collection: Option<String>,
    pub dry_run: bool,
    pub items: usize,
    pub added: Vec<String>,
    pub duplicate_doi: usize,
    pub duplicate_key: usize,
    /// Sources of an earlier import that the item no longer names (renamed,
    /// or fewer PDFs) — dropped with their chunks.
    pub retired: usize,
    /// Attachments read and embedded (or, dry run, that would be).
    pub read: Vec<String>,
    pub unchanged: usize,
    /// `(source name, why)` — not on disk, or a path form Zotero alone resolves.
    pub missing: Vec<(String, String)>,
    pub failed: Vec<(String, String)>,
    pub chunks: usize,
    pub items_without_pdf: usize,
    /// 3.27 RS-L — with `--update`: entries whose metadata Zotero changed,
    /// each with its field diff (`title: "old" → "new"`).
    pub updated: Vec<(String, Vec<String>)>,
    /// With `--update`: matched entries Zotero has not changed since.
    pub up_to_date: usize,
}

fn mtime_secs(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    m.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

/// Run the import: read the library, place every item in the Sources book and
/// read every new or changed PDF. `dry_run` reads Zotero and the project and
/// writes nothing.
pub(super) fn import(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    db: &Path,
    collection: Option<&str>,
    dry_run: bool,
    update: bool,
) -> Result<Report> {
    let conn = open_readonly(db)?;
    let data_dir = db.parent().unwrap_or(Path::new("."));
    let items = read_library(&conn, data_dir, collection)?;
    drop(conn);
    let mut ix = SourcesIndex::load(store);
    let mut rep = Report {
        db: db.display().to_string(),
        collection: collection.map(str::to_string),
        dry_run,
        items: items.len(),
        ..Default::default()
    };
    let sidecar = imports::Imports::load(layout);
    let max = cfg.research.import_chunk_chars.max(200);
    let mut update_h: Option<crate::store::hierarchy::Hierarchy> = None;
    for item in &items {
        let stale = stale_source_names(item, sidecar.sources.keys());
        if !stale.is_empty() {
            if dry_run {
                rep.retired += stale.len();
            } else {
                rep.retired += imports::retire_sources(layout, store, &stale)?;
            }
        }
        let placement = place(item, &mut ix);
        let detail = detail_for(item, &placement, &ix);
        match placement {
            Placement::New(key) => {
                // `add_bibentry` declines an entry it cannot or need not write
                // (a key already in the Research chapter): not an addition.
                if dry_run || super::app::add_bibentry(store, cfg, &item.to_bibentry(&key))? {
                    rep.added.push(key);
                } else {
                    rep.duplicate_key += 1;
                }
            }
            Placement::DuplicateDoi(ref k) | Placement::DuplicateKey(ref k) => {
                if matches!(placement, Placement::DuplicateDoi(_)) {
                    rep.duplicate_doi += 1;
                } else {
                    rep.duplicate_key += 1;
                }
                // 3.27 RS-L — `--update`: Zotero's metadata into the matched
                // entry. Still one-way: Zotero is only read.
                if update {
                    if let Some((node, existing)) = ix.entries.get(&k.to_lowercase()).cloned() {
                        let seen = existing.zotero_modified.as_deref().map(str::trim).unwrap_or("");
                        if !item.date_modified.is_empty() && seen == item.date_modified {
                            rep.up_to_date += 1;
                        } else {
                            let zcopy = item.to_bibentry(&existing.key);
                            let diff = field_diff(&existing, &zcopy);
                            if diff.is_empty() {
                                rep.up_to_date += 1;
                            } else {
                                rep.updated.push((
                                    existing.key.clone(),
                                    diff.iter().map(|(f, a, b)| format!("{f}: {} → {}", short(a), short(b))).collect(),
                                ));
                            }
                            if !dry_run && (!diff.is_empty() || seen != item.date_modified) {
                                // One hierarchy for the whole run (audit 3.27
                                // P6); a refused edit is reported, not fatal.
                                if update_h.is_none() {
                                    update_h = Some(crate::store::hierarchy::Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?);
                                }
                                let h = update_h.as_ref().expect("loaded above");
                                if let Err(e) = write_update(store, h, node, &diff, &item.date_modified, zcopy.zotero_supplied.as_deref()) {
                                    if !diff.is_empty() {
                                        rep.updated.pop();
                                    }
                                    rep.failed.push((format!("@{}", existing.key), format!("not updated: {e}")));
                                }
                            }
                        }
                    }
                }
            }
        }
        if item.attachments.is_empty() {
            rep.items_without_pdf += 1;
        }
        for (n, att) in item.attachments.iter().enumerate() {
            let name = source_name(item, n + 1);
            let Some(file) = att.file.as_ref() else {
                rep.missing.push((name, format!("path `{}` is resolved by Zotero only", att.raw_path)));
                continue;
            };
            if !file.is_file() {
                rep.missing.push((name, format!("not on disk: {}", file.display())));
                continue;
            }
            let mtime = mtime_secs(file);
            let path_str = file.to_string_lossy().into_owned();
            if let Some(prev) = sidecar.sources.get(&name) {
                if prev.path == path_str
                    && prev.mtime.is_some()
                    && prev.mtime == mtime
                    && prev.identity == detail
                    && !prev.doc_ids.is_empty()
                {
                    rep.unchanged += 1;
                    continue;
                }
            }
            if dry_run {
                rep.read.push(name);
                continue;
            }
            match ingest_attachment(layout, store, item, att, file, &name, &detail, max) {
                Ok(n) => {
                    imports::set_source_stamp(layout, &name, mtime, &detail)?;
                    rep.chunks += n;
                    rep.read.push(name);
                }
                Err(e) => rep.failed.push((name, e.to_string())),
            }
        }
    }
    Ok(rep)
}

/// Read one PDF by page and section and embed it (`origin: library`).
fn ingest_attachment(
    layout: &ProjectLayout,
    store: &Store,
    item: &Item,
    att: &Attachment,
    file: &Path,
    name: &str,
    detail: &str,
    max: usize,
) -> Result<usize> {
    let pages = imports::read_pdf_pages(file)?;
    let (pcs, _dropped) = super::pages::chunk_pages(&pages, max);
    if pcs.is_empty() {
        anyhow::bail!("no text extracted (a scanned PDF needs OCR first)");
    }
    let chunks: Vec<(String, serde_json::Value)> = pcs
        .into_iter()
        .map(|c| {
            let meta = json!({ "page_start": c.page_start, "page_end": c.page_end, "section": c.section });
            (c.text, meta)
        })
        .collect();
    let now = chrono::Utc::now().to_rfc3339();
    let path = file.to_string_lossy().into_owned();
    let mut extra = identity_meta(detail, item);
    for (k, v) in [("origin", json!("library")), ("title", json!(item.title())), ("attachment", json!(att.key)),
        ("format", json!("pdf")), ("file", json!(path))]
    {
        extra[k] = v;
    }
    let (n, saved) = imports::ingest_chunks_with(
        layout,
        store,
        &imports::IngestSpec { name, source: &path, thread: "", imported_at: &now },
        extra,
        &chunks,
    );
    saved?;
    if n == 0 {
        anyhow::bail!("no chunk could be embedded");
    }
    Ok(n)
}

/// The human report.
pub(super) fn render(r: &Report) -> String {
    let mut out = format!(
        "Zotero{} — {}{}\n",
        if r.dry_run { " (dry run, nothing written)" } else { "" },
        r.db,
        r.collection.as_deref().map(|c| format!(" · collection `{c}`")).unwrap_or_default()
    );
    let verb = if r.dry_run { "would add" } else { "added" };
    out.push_str(&format!(
        "  {} item(s): {verb} {} to Sources, {} already there by DOI, {} by cite key\n",
        r.items,
        r.added.len(),
        r.duplicate_doi,
        r.duplicate_key
    ));
    let verb = if r.dry_run { "would read" } else { "read" };
    out.push_str(&format!(
        "  PDFs: {verb} {}{}, {} unchanged, {} missing, {} failed; {} item(s) without a PDF\n",
        r.read.len(),
        if r.dry_run { String::new() } else { format!(" ({} chunks)", r.chunks) },
        r.unchanged,
        r.missing.len(),
        r.failed.len(),
        r.items_without_pdf
    ));
    if r.retired > 0 {
        out.push_str(&format!(
            "  {} earlier source(s) {} (the item was renamed or has fewer PDFs)\n",
            r.retired,
            if r.dry_run { "would be replaced" } else { "replaced" }
        ));
    }
    // 3.27 RS-L — `--update`.
    if !r.updated.is_empty() || r.up_to_date > 0 {
        let verb = if r.dry_run { "would update" } else { "updated" };
        out.push_str(&format!("  --update: {verb} {} entr(ies) from Zotero, {} up to date\n", r.updated.len(), r.up_to_date));
        for (key, diff) in &r.updated {
            out.push_str(&format!("    @{key}\n"));
            for d in diff {
                out.push_str(&format!("      {d}\n"));
            }
        }
    }
    for (n, why) in &r.missing {
        out.push_str(&format!("  missing  {n} — {why}\n"));
    }
    for (n, why) in &r.failed {
        out.push_str(&format!("  failed   {n} — {why}\n"));
    }
    out.trim_end().to_string()
}

/// One status line for the TUI.
pub(super) fn status_line(r: &Report) -> String {
    let mut s = format!(
        "{}Zotero: {} item(s), +{} source(s), {} PDF(s) {}",
        if r.dry_run { "dry run · " } else { "✓ " },
        r.items,
        r.added.len(),
        r.read.len(),
        if r.dry_run { "to read" } else { "read" }
    );
    if r.unchanged > 0 {
        s.push_str(&format!(", {} unchanged", r.unchanged));
    }
    if !r.updated.is_empty() {
        s.push_str(&format!(", {} entr(ies) {}", r.updated.len(), if r.dry_run { "to update" } else { "updated" }));
    }
    if !r.missing.is_empty() {
        s.push_str(&format!(", {} missing", r.missing.len()));
    }
    if !r.failed.is_empty() {
        s.push_str(&format!(", {} failed ({})", r.failed.len(), r.failed[0].1));
    }
    s
}

pub(super) fn json_report(r: &Report) -> serde_json::Value {
    let pairs = |v: &[(String, String)]| v.iter().map(|(n, w)| json!({ "name": n, "reason": w })).collect::<Vec<_>>();
    json!({
        "db": r.db, "collection": r.collection, "dry_run": r.dry_run, "items": r.items,
        "added": r.added, "duplicate_doi": r.duplicate_doi, "duplicate_key": r.duplicate_key,
        "read": r.read, "unchanged": r.unchanged, "missing": pairs(&r.missing), "failed": pairs(&r.failed),
        "chunks": r.chunks, "items_without_pdf": r.items_without_pdf, "retired": r.retired,
        "updated": r.updated.iter().map(|(k, d)| json!({ "key": k, "changes": d })).collect::<Vec<_>>(),
        "up_to_date": r.up_to_date,
    })
}

/// Parse `/import zotero` arguments: `[path] [--collection NAME] [--dry-run]`.
/// A collection name runs to the next ` --` flag, so it may hold spaces.
#[cfg(test)]
pub(super) fn parse_args(rest: &str) -> (Option<String>, Option<String>, bool) {
    let (path, coll, dry, _) = parse_args_update(rest);
    (path, coll, dry)
}

/// [`parse_args`] plus 3.27 RS-L's `--update`.
pub(super) fn parse_args_update(rest: &str) -> (Option<String>, Option<String>, bool, bool) {
    let mut path: Vec<&str> = Vec::new();
    let mut coll: Vec<&str> = Vec::new();
    let (mut dry, mut in_coll, mut update) = (false, false, false);
    for tok in rest.split_whitespace() {
        match tok {
            "--dry-run" => {
                dry = true;
                in_coll = false;
            }
            "--update" => {
                update = true;
                in_coll = false;
            }
            "--collection" => in_coll = true,
            t if in_coll => coll.push(t),
            t => path.push(t),
        }
    }
    let join = |v: Vec<&str>| (!v.is_empty()).then(|| v.join(" "));
    (join(path), join(coll), dry, update)
}

/// `inkhaven research --zotero [path] [--collection NAME] [--dry-run] [--json]`.
pub(crate) fn zotero_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    path: &str,
    collection: Option<&str>,
    dry_run: bool,
    update: bool,
    as_json: bool,
) -> Result<()> {
    let db = resolve_db_path(Some(path))?;
    let rep = import(layout, cfg, store, &db, collection, dry_run, update)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&json_report(&rep))?);
    } else {
        println!("{}", render(&rep));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal `zotero.sqlite` with Zotero's real table and column names.
    pub(crate) fn fixture(dir: &Path) -> PathBuf {
        let db = dir.join("zotero.sqlite");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            r#"
            CREATE TABLE itemTypes (itemTypeID INTEGER PRIMARY KEY, typeName TEXT);
            CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INT, key TEXT, libraryID INT DEFAULT 1);
            CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
            CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value);
            CREATE TABLE itemData (itemID INT, fieldID INT, valueID INT);
            CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT, fieldMode INT);
            CREATE TABLE creatorTypes (creatorTypeID INTEGER PRIMARY KEY, creatorType TEXT);
            CREATE TABLE itemCreators (itemID INT, creatorID INT, creatorTypeID INT, orderIndex INT);
            CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INT, linkMode INT, contentType TEXT, path TEXT);
            CREATE TABLE collections (collectionID INTEGER PRIMARY KEY, collectionName TEXT, parentCollectionID INT, key TEXT);
            CREATE TABLE collectionItems (collectionID INT, itemID INT, orderIndex INT);
            CREATE TABLE deletedItems (itemID INTEGER PRIMARY KEY);
            INSERT INTO itemTypes VALUES (1,'journalArticle'),(2,'book'),(3,'attachment'),(4,'note');
            INSERT INTO fields VALUES (1,'title'),(2,'date'),(3,'DOI'),(4,'publicationTitle'),(5,'extra'),(6,'volume');
            INSERT INTO creatorTypes VALUES (1,'author'),(2,'editor');
            -- 1: an article with a DOI and a stored PDF
            INSERT INTO items VALUES (1,1,'AAAA1111',1),(2,3,'PDF00001',1);
            INSERT INTO itemDataValues VALUES (1,'Roman Harbours'),(2,'2012-00-00 2012'),(3,'10.1000/Harbor'),(4,'Journal of Ports'),(5,7);
            INSERT INTO itemData VALUES (1,1,1),(1,2,2),(1,3,3),(1,4,4),(1,6,5);
            INSERT INTO creators VALUES (1,'Ada','Smith',0),(2,'','Roman Society',1);
            INSERT INTO itemCreators VALUES (1,1,1,0);
            INSERT INTO itemAttachments VALUES (2,1,0,'application/pdf','storage:harbours.pdf');
            -- 3: a book with no DOI, a Better BibTeX key, and a missing linked PDF
            INSERT INTO items VALUES (3,2,'BBBB2222',1),(4,3,'PDF00002',1);
            INSERT INTO itemDataValues VALUES (6,'Aqueducts of the Empire'),(7,'March 1999'),(8,'Citation Key: hodge1999');
            INSERT INTO itemData VALUES (3,1,6),(3,2,7),(3,5,8);
            INSERT INTO itemCreators VALUES (3,2,1,0);
            INSERT INTO itemAttachments VALUES (4,3,2,'application/pdf','/nonexistent/aqueducts.pdf');
            -- 5: a note and 6: a trashed article — both skipped
            INSERT INTO items VALUES (5,4,'NOTE0001',1),(6,1,'CCCC3333',1);
            INSERT INTO itemDataValues VALUES (9,'Trashed');
            INSERT INTO itemData VALUES (6,1,9);
            INSERT INTO deletedItems VALUES (6);
            -- collections: Thesis > Chapter 2 holds item 3
            INSERT INTO collections VALUES (1,'Thesis',NULL,'COL1'),(2,'Chapter 2',1,'COL2');
            INSERT INTO collectionItems VALUES (2,3,0);
            "#,
        )
        .unwrap();
        db
    }

    #[test]
    fn reads_items_fields_creators_and_attachments_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture(tmp.path());
        let conn = open_readonly(&db).unwrap();
        // Immutable and read-only: a write is refused.
        assert!(conn.execute("DELETE FROM items", []).is_err());
        let items = read_library(&conn, tmp.path(), None).unwrap();
        assert_eq!(items.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), vec!["AAAA1111", "BBBB2222"]);
        let a = &items[0];
        assert_eq!(a.title(), "Roman Harbours");
        assert_eq!(a.year(), "2012");
        assert_eq!(a.doi().as_deref(), Some("10.1000/Harbor"));
        assert_eq!(a.fields.get("volume").map(String::as_str), Some("7"), "numeric values read as text");
        assert_eq!(a.creators, vec![("author".to_string(), "Smith, Ada".to_string())]);
        assert_eq!(a.attachments[0].file, Some(tmp.path().join("storage/PDF00001/harbours.pdf")));
        let b = &items[1];
        assert_eq!(b.explicit_key().as_deref(), Some("hodge1999"));
        assert_eq!(b.year(), "1999");
        assert_eq!(b.creators[0].1, "Roman Society", "single-field creator");
        assert_eq!(b.detail(), "zotero:BBBB2222");
        assert_eq!(a.detail(), "doi:10.1000/Harbor");
    }

    #[test]
    fn collection_scope_includes_subcollections() {
        let tmp = tempfile::tempdir().unwrap();
        let conn = open_readonly(&fixture(tmp.path())).unwrap();
        let items = read_library(&conn, tmp.path(), Some("thesis")).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "BBBB2222");
        assert!(read_library(&conn, tmp.path(), Some("Nope")).is_err());
    }

    #[test]
    fn bibentry_mapping() {
        let tmp = tempfile::tempdir().unwrap();
        let conn = open_readonly(&fixture(tmp.path())).unwrap();
        let items = read_library(&conn, tmp.path(), None).unwrap();
        let e = items[0].to_bibentry("smith2012");
        assert_eq!(e.entry_type, "article");
        assert_eq!(e.author, "Smith, Ada");
        assert_eq!(e.journal.as_deref(), Some("Journal of Ports"));
        assert_eq!(e.note.as_deref(), Some("zotero AAAA1111"));
        assert!(e.is_valid());
        let b = items[1].to_bibentry("hodge1999");
        assert_eq!(b.entry_type, "book");
        // The note is what `source_matchers("zotero:BBBB2222")` looks up.
        assert_eq!(
            crate::research::manuscript::source_matchers(&items[1].detail()),
            Some((None, Some(b.note.clone().unwrap().to_lowercase())))
        );
    }

    #[test]
    fn dedup_by_doi_then_key() {
        let tmp = tempfile::tempdir().unwrap();
        let conn = open_readonly(&fixture(tmp.path())).unwrap();
        let items = read_library(&conn, tmp.path(), None).unwrap();
        let mut ix = SourcesIndex::default();
        ix.insert(&BibEntry {
            key: "vaswani-like".into(),
            title: "Other".into(),
            author: "X".into(),
            year: "2000".into(),
            doi: Some("10.1000/harbor".into()),
            ..Default::default()
        });
        assert_eq!(place(&items[0], &mut ix), Placement::DuplicateDoi("vaswani-like".into()), "DOI case-insensitive");
        assert_eq!(place(&items[1], &mut ix), Placement::New("hodge1999".into()));
        assert_eq!(place(&items[1], &mut ix), Placement::DuplicateKey("hodge1999".into()), "within one run");
        // A generated key colliding with a different work takes a suffix.
        let mut other = items[0].clone();
        other.fields.remove("DOI");
        let mut ix = SourcesIndex::default();
        ix.insert(&BibEntry { key: "smith2012".into(), title: "Different".into(), ..Default::default() });
        assert_eq!(place(&other, &mut ix), Placement::New("smith2012b".into()));
        let mut ix = SourcesIndex::default();
        ix.insert(&BibEntry { key: "smith2012".into(), title: "Roman Harbours".into(), ..Default::default() });
        assert_eq!(place(&other, &mut ix), Placement::DuplicateKey("smith2012".into()));
    }

    /// An item without a DOI merged into an existing entry by cite key takes
    /// that entry's identity, so the export resolves the existing key.
    #[test]
    fn merged_items_take_the_existing_entry_identity() {
        let it = Item {
            key: "ATTN0001".into(),
            fields: [("title".to_string(), "Attention".to_string()), ("date".to_string(), "2017".to_string())].into(),
            creators: vec![("author".into(), "Vaswani, Ashish".into())],
            ..Default::default()
        };
        let mut ix = SourcesIndex::default();
        ix.insert(&BibEntry { key: "vaswani2017".into(), title: "Attention".into(), note: Some("arxiv 1706.03762v7".into()), ..Default::default() });
        let p = place(&it, &mut ix);
        assert_eq!(p, Placement::DuplicateKey("vaswani2017".into()));
        let d = detail_for(&it, &p, &ix);
        assert_eq!(d, "arxiv:1706.03762v7");
        assert_eq!(identity_meta(&d, &it)["arxiv"], "1706.03762v7");
        // An existing entry with a DOI lends the DOI.
        let mut ix = SourcesIndex::default();
        ix.insert(&BibEntry { key: "vaswani2017".into(), title: "Attention".into(), doi: Some("10.1/a".into()), ..Default::default() });
        let p = place(&it, &mut ix);
        assert_eq!(detail_for(&it, &p, &ix), "doi:10.1/a");
        // A new entry keeps `zotero:<key>`.
        let mut ix = SourcesIndex::default();
        let p = place(&it, &mut ix);
        assert_eq!(detail_for(&it, &p, &ix), "zotero:ATTN0001");
        assert_eq!(identity_meta("zotero:ATTN0001", &it)["zotero"], "ATTN0001");
    }

    /// Stability pass — keys the Sources book can hold, the item's own note
    /// beats a renamed title or a new DOI, feeds are not the library, DOI
    /// prefixes in any case, no `storage:` escape, renamed sources retired.
    #[test]
    fn keys_identity_feeds_and_renames() {
        let item = |key: &str, fields: &[(&str, &str)], creators: &[&str]| Item {
            key: key.into(),
            fields: fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            creators: creators.iter().map(|c| ("author".to_string(), c.to_string())).collect(),
            ..Default::default()
        };
        // A year alone, or a non-Latin surname filtered to nothing, is no key.
        let mut ix = SourcesIndex::default();
        assert_eq!(place(&item("Q1W2E3R4", &[("date", "2020")], &[]), &mut ix), Placement::New("zotero-q1w2e3r4".into()));
        assert_eq!(place(&item("Z9", &[("date", "2020")], &["李, 明"]), &mut ix), Placement::New("zotero-z9".into()));
        // An explicit key the Sources book cannot hold falls back to a generated one.
        let dotted = item("D1", &[("citationKey", "smith.2020"), ("date", "2020")], &["Smith, Ada"]);
        assert_eq!(dotted.explicit_key(), None);
        assert_eq!(place(&dotted, &mut ix), Placement::New("smith2020".into()));
        // Re-import after the title changed and a DOI was added: the entry the
        // first import made (note `zotero AAAA1111`) is the same work, and the
        // fact records the identifier that entry carries.
        let mut ix = SourcesIndex::default();
        ix.insert(&BibEntry { key: "smith2012".into(), title: "Roman harbors".into(), note: Some("zotero AAAA1111".into()), ..Default::default() });
        let renamed = item("AAAA1111", &[("title", "Roman Harbours, revised"), ("date", "2012"), ("DOI", "10.1/new")], &["Smith, Ada"]);
        let p = place(&renamed, &mut ix);
        assert_eq!(p, Placement::DuplicateKey("smith2012".into()));
        assert_eq!(detail_for(&renamed, &p, &ix), "zotero:AAAA1111");
        assert_eq!(
            crate::research::manuscript::source_matchers(&detail_for(&renamed, &p, &ix)),
            Some((None, Some("zotero aaaa1111".into())))
        );
        // DOI prefixes, any case.
        for raw in ["https://doi.org/10.1/X", "HTTP://DX.DOI.ORG/10.1/X", "DOI: 10.1/X", "http://doi.org/10.1/X", "10.1/X"] {
            assert_eq!(item("K", &[("DOI", raw)], &[]).doi().as_deref(), Some("10.1/X"), "{raw}");
        }
        // `storage:` never leaves its folder.
        let d = Path::new("/data");
        assert_eq!(resolve_attachment(d, "K", 0, "storage:../../etc/x.pdf"), None);
        assert_eq!(resolve_attachment(d, "K", 0, "storage:/etc/x.pdf"), None);
        // Renamed, or fewer PDFs: the earlier names are retired; others' stay.
        let mut it = item("K1", &[("title", "New title")], &[]);
        it.attachments = vec![Attachment::default()];
        let names: Vec<String> = ["Old title (zotero:K1)", "Old title (zotero:K1) #2", "New title (zotero:K1)", "Other (zotero:K10)", "Else (zotero:K2)"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(stale_source_names(&it, names.iter()), vec!["Old title (zotero:K1)", "Old title (zotero:K1) #2"]);
    }

    #[test]
    fn feed_items_are_not_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture(tmp.path());
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE feedItems (itemID INTEGER PRIMARY KEY, guid TEXT);
                 INSERT INTO items VALUES (7,1,'FEED0001',2);
                 INSERT INTO itemDataValues VALUES (20,'Unread feed entry');
                 INSERT INTO itemData VALUES (7,1,20);
                 INSERT INTO feedItems VALUES (7,'urn:x');",
            )
            .unwrap();
        }
        let conn = open_readonly(&db).unwrap();
        let keys: Vec<String> = read_library(&conn, tmp.path(), None).unwrap().into_iter().map(|i| i.key).collect();
        assert_eq!(keys, vec!["AAAA1111", "BBBB2222"]);
    }

    #[test]
    fn attachment_paths() {
        let d = Path::new("/data");
        assert_eq!(resolve_attachment(d, "K", 0, "storage:a.pdf"), Some(PathBuf::from("/data/storage/K/a.pdf")));
        assert_eq!(resolve_attachment(d, "K", 2, "/abs/b.pdf"), Some(PathBuf::from("/abs/b.pdf")));
        assert_eq!(resolve_attachment(d, "K", 2, "attachments:rel/b.pdf"), None);
        assert_eq!(resolve_attachment(d, "K", 2, "relative.pdf"), None);
    }

    #[test]
    fn update_diffs_only_what_zotero_changed() {
        let old = BibEntry { key: "smith2020".into(), title: "A study".into(), year: "2020".into(), pages: Some("1-9".into()), ..Default::default() };
        let new = BibEntry { key: "smith2020".into(), title: "A study, revised".into(), year: "2020".into(), ..Default::default() };
        let d = field_diff(&old, &new);
        assert_eq!(d, vec![("title", "A study".to_string(), "A study, revised".to_string())]);
        // Audit 3.27 C21: a title the author fixed after Zotero supplied it stays.
        let supplied = BibEntry { title: "A stdy".into(), year: "2020".into(), ..Default::default() }.with_supplied();
        let fixed = BibEntry { title: "A study".into(), year: "2020".into(), zotero_supplied: supplied.zotero_supplied.clone(), ..Default::default() };
        let zot = BibEntry { title: "A stdy".into(), year: "2021".into(), ..Default::default() };
        assert_eq!(field_diff(&fixed, &zot), vec![("year", "2020".to_string(), "2021".to_string())]);
        assert_eq!(parse_args_update("~/Zotero --update --dry-run"), (Some("~/Zotero".into()), None, true, true));
    }

    #[test]
    fn args_parse() {
        assert_eq!(parse_args(""), (None, None, false));
        assert_eq!(parse_args("~/Zotero --dry-run"), (Some("~/Zotero".into()), None, true));
        assert_eq!(
            parse_args("--collection Chapter 2 --dry-run"),
            (None, Some("Chapter 2".into()), true)
        );
    }

    #[test]
    fn source_names_number_extra_pdfs() {
        let it = Item { key: "K1".into(), fields: [("title".to_string(), "T".to_string())].into(), ..Default::default() };
        assert_eq!(source_name(&it, 1), "T (zotero:K1)");
        assert_eq!(source_name(&it, 2), "T (zotero:K1) #2");
    }

    /// End to end over a real project store: `--dry-run` writes nothing; a run
    /// adds the entries, reads the stored PDF by page (`origin: library`) and
    /// reports the missing linked one without failing; a re-run changes
    /// nothing; a touched PDF is read again.
    #[test]
    fn import_is_dry_runnable_idempotent_and_refreshes_by_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        let zdir = tmp.path().join("Zotero");
        std::fs::create_dir_all(zdir.join("storage/PDF00001")).unwrap();
        let db = fixture(&zdir);
        let pdf = zdir.join("storage/PDF00001/harbours.pdf");
        crate::research::fulltext::tests::write_pdf(&pdf, &[
            &["1 Introduction", "The harbour froze in 1847 for six weeks."],
            &["2 Results", "Forty ships wintered in the harbour."],
        ]);
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        let layout = ProjectLayout::new(tmp.path().join("proj"));
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let library_chunks = |store: &Store| {
            store.raw().list_metadata().unwrap().into_iter().filter(|(_, m)| m["origin"] == "library").collect::<Vec<_>>()
        };

        let dry = import(&layout, &cfg, &store, &db, None, true, false).unwrap();
        assert_eq!((dry.items, dry.added.len(), dry.read.len(), dry.missing.len()), (2, 2, 1, 1), "{dry:?}");
        assert!(SourcesIndex::load(&store).by_doi.is_empty(), "dry run adds no entry");
        assert!(imports::Imports::load(&layout).sources.is_empty(), "dry run embeds nothing");
        assert!(library_chunks(&store).is_empty());

        let run = import(&layout, &cfg, &store, &db, None, false, false).unwrap();
        assert_eq!(run.added, vec!["smith2012".to_string(), "hodge1999".to_string()]);
        assert_eq!(run.read, vec!["Roman Harbours (zotero:AAAA1111)".to_string()]);
        assert!(run.missing[0].1.contains("not on disk"), "{run:?}");
        assert!(run.failed.is_empty(), "{run:?}");
        let ix = SourcesIndex::load(&store);
        assert_eq!(ix.by_doi.get("10.1000/harbor").map(String::as_str), Some("smith2012"));
        let chunks = library_chunks(&store);
        assert!(!chunks.is_empty());
        let froze = chunks
            .iter()
            .find(|(id, _)| String::from_utf8_lossy(&store.raw().get_content(*id).unwrap().unwrap()).contains("froze"))
            .expect("intro chunk");
        assert_eq!(froze.1["zotero"], "AAAA1111");
        assert_eq!(froze.1["doi"], "10.1000/Harbor");
        assert_eq!(froze.1["page_start"].as_u64(), Some(1));
        let before = imports::Imports::load(&layout).sources["Roman Harbours (zotero:AAAA1111)"].clone();
        assert!(before.mtime.is_some());
        assert_eq!(before.identity, "doi:10.1000/Harbor");

        let again = import(&layout, &cfg, &store, &db, None, false, false).unwrap();
        assert_eq!((again.added.len(), again.duplicate_doi, again.duplicate_key), (0, 1, 1), "{again:?}");
        assert_eq!((again.read.len(), again.unchanged), (0, 1));
        assert_eq!(imports::Imports::load(&layout).sources[&before.name].doc_ids, before.doc_ids);

        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&pdf).unwrap().set_modified(later).unwrap();
        let touched = import(&layout, &cfg, &store, &db, None, false, false).unwrap();
        assert_eq!((touched.read.len(), touched.unchanged), (1, 0));
        assert_eq!(library_chunks(&store).len(), chunks.len(), "old chunks replaced, not added");
    }
}
