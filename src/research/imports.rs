//! RESRCH-2 (R2-B) — document import. Ingests a local Markdown / plain-text /
//! PDF file as a **research source**: read → chunk → (the app) embed each chunk
//! into the shared vector store tagged `kind: research_source`, so retrieval can
//! ground answers on it and `/fact` can cite it (provenance `origin=document`).
//!
//! This module is the pure half — reading + chunking + the sources sidecar
//! (`.inkhaven/research-sources.json`). Embedding (`add_document`) and removal
//! (`delete_document`) live in the app, which owns the store. PDF text needs the
//! one new runtime crate (`pdf-extract`); MD/text needs none.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::project::ProjectLayout;

/// Metadata `kind` tagging an embedded research-source chunk in the doc store.
pub(super) const SOURCE_KIND: &str = "research_source";

/// One imported source's record in the sidecar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ImportedSource {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub doc_ids: Vec<String>,
    #[serde(default)]
    pub thread: String,
    pub imported_at: String,
    #[serde(default)]
    pub chunks: usize,
    /// READ-D — the source file's mtime (seconds) when it was read, so a
    /// re-run of `/import zotero` re-reads only a changed attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<i64>,
    /// READ-D — the provenance identity (`doi:…`, `arxiv:…`, `zotero:…`) the
    /// chunks were tagged with; a change re-reads the source.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity: String,
}

/// The imported-sources sidecar: source name (slug) → record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Imports {
    #[serde(default)]
    pub sources: BTreeMap<String, ImportedSource>,
}

impl Imports {
    fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join(".inkhaven").join("research-sources.json")
    }

    pub(super) fn load(layout: &ProjectLayout) -> Imports {
        let path = Imports::path(layout);
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Imports::default();
        };
        match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                // Don't silently reset: the next save would overwrite the corrupt
                // file and orphan every imported source's vector-store chunks. Back
                // it up and start fresh.
                let backup = path.with_file_name("research-sources.json.corrupt");
                let _ = std::fs::rename(&path, &backup);
                tracing::warn!(
                    target: "inkhaven::research",
                    "research-sources.json unreadable ({e}); backed up to {}",
                    backup.display()
                );
                Imports::default()
            }
        }
    }

    pub(super) fn save(&self, layout: &ProjectLayout) -> Result<()> {
        let dir = layout.root.join(".inkhaven");
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        let json = serde_json::to_string_pretty(self).context("serialise imports")?;
        crate::io_atomic::write(&Imports::path(layout), json.as_bytes())
            .context("write research-sources.json")?;
        Ok(())
    }
}

/// The display name (slug) for a source path — the file stem (no extension).
pub(super) fn source_name(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("source");
    let s = slug::slugify(stem);
    if s.is_empty() { "source".to_string() } else { s }
}

/// 3.26 (audit C14) — the sidecar name for `abs`: [`source_name`] as before,
/// unless that name already belongs to a *different* file (`ch1/notes.md` vs
/// `ch2/notes.md`, `paper.md` vs `paper.pdf`), in which case a short hash of
/// the path is appended.  A file imported before keeps its old name.
pub(super) fn unique_source_name(imports: &Imports, path: &Path, abs: &str) -> String {
    let base = source_name(path);
    match imports.sources.get(&base) {
        Some(rec) if rec.path != abs => {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            abs.hash(&mut h);
            format!("{base}-{:08x}", h.finish() as u32)
        }
        _ => base,
    }
}

/// What [`import_file`] did with one file.
pub(super) struct FileImport {
    pub name: String,
    pub chunks: usize,
    /// The same file, unchanged since its last import: nothing re-embedded.
    pub unchanged: bool,
}

fn mtime_of(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    m.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

/// Read, chunk and embed one local file as a research source (`thread` empty =
/// thread-global).  3.26 (audit C6) — all or nothing through
/// [`ingest_chunks`]: a failed embed keeps the earlier copy and is an error,
/// never a silent zero.  With `skip_unchanged` (folder sync), a file whose
/// mtime matches its last import is not re-embedded (audit P5).
pub(super) fn import_file(
    layout: &ProjectLayout,
    store: &crate::store::Store,
    chunk_chars: usize,
    p: &Path,
    thread: &str,
    skip_unchanged: bool,
) -> Result<FileImport> {
    let abs = std::fs::canonicalize(p)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_else(|_| p.to_string_lossy().into_owned());
    let name = unique_source_name(&Imports::load(layout), p, &abs);
    let mtime = mtime_of(p);
    if skip_unchanged {
        if let Some(prev) = Imports::load(layout).sources.get(&name) {
            if prev.path == abs && prev.mtime.is_some() && prev.mtime == mtime && prev.chunks > 0 {
                return Ok(FileImport { name, chunks: prev.chunks, unchanged: true });
            }
        }
    }
    let text = read_source(p)?;
    let chunks = chunk_text(&text, chunk_chars.max(200));
    if chunks.is_empty() {
        return Err(anyhow!("no text extracted from {}", p.display()));
    }
    let now = chrono::Utc::now().to_rfc3339();
    let spec = IngestSpec { name: &name, source: &abs, thread, imported_at: &now };
    let (n, saved) = ingest_chunks(layout, store, &spec, serde_json::Value::Null, &chunks);
    saved?;
    set_source_stamp(layout, &name, mtime, "")?;
    Ok(FileImport { name, chunks: n, unchanged: false })
}

/// The importable files under `folder` (md / txt / pdf), **not following
/// symlinks** — 3.26 (audit S11): a project could ship `notes.txt ->
/// ~/.aws/credentials` in a synced folder.
pub(crate) fn importable_files(folder: &Path) -> Vec<std::path::PathBuf> {
    walkdir::WalkDir::new(folder)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter(|e| {
            let ext = e.path().extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            matches!(ext.as_str(), "md" | "markdown" | "txt" | "text" | "pdf")
        })
        .map(|e| e.into_path())
        .collect()
}

/// The largest PDF `read_source` accepts (and the READ-A download cap).
pub(super) const MAX_PDF_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB

/// Read a source file to plain text, dispatching on extension. Markdown / text
/// are read directly (no crate); PDF goes through `pdf-extract`.
pub(super) fn read_source(path: &Path) -> Result<String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" | "txt" | "text" | "" => {
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
        }
        "pdf" => {
            // Reject an oversized file up front — a crafted PDF can also drive
            // `pdf-extract` into a huge allocation / unbounded loop.
            if let Ok(meta) = std::fs::metadata(path) {
                if meta.len() > MAX_PDF_BYTES {
                    return Err(anyhow!(
                        "PDF too large to import ({} MiB > {} MiB cap): {}",
                        meta.len() / (1024 * 1024),
                        MAX_PDF_BYTES / (1024 * 1024),
                        path.display()
                    ));
                }
            }
            guarded_pdf(path, |p| pdf_extract::extract_text(p))
        }
        other => Err(anyhow!("unsupported source format: .{other} (md / txt / pdf)")),
    }
}

/// READ-A — where one ingest lands: the sidecar name, the source URL / path,
/// the owning thread (empty = thread-global) and the import timestamp.
pub(super) struct IngestSpec<'a> {
    pub name: &'a str,
    pub source: &'a str,
    pub thread: &'a str,
    pub imported_at: &'a str,
}

/// READ-A — the one embed path every remote adapter shares (Gutenberg, Internet
/// Archive, Wikisource, scripture, full text): embed each chunk as a
/// `research_source` document with the base metadata plus `extra` (an object —
/// `origin`, `title`, …), then record the source in the sidecar, removing the
/// chunks an earlier ingest under the same name left behind.
///
/// A failed chunk is skipped and the successes are still recorded (BUG-6), so a
/// mid-loop failure never orphans vectors. Returns the embedded chunk count and
/// the sidecar save result separately: the TUI reports the count either way,
/// the CLI fails on an unsaved sidecar.
pub(super) fn ingest_chunks(
    layout: &ProjectLayout,
    store: &crate::store::Store,
    spec: &IngestSpec<'_>,
    extra: serde_json::Value,
    chunks: &[String],
) -> (usize, Result<()>) {
    let with: Vec<(String, serde_json::Value)> =
        chunks.iter().map(|c| (c.clone(), serde_json::Value::Null)).collect();
    ingest_chunks_with(layout, store, spec, extra, &with)
}

/// READ-B — [`ingest_chunks`] with per-chunk metadata (pages, section), merged
/// over the shared `extra`.
pub(super) fn ingest_chunks_with(
    layout: &ProjectLayout,
    store: &crate::store::Store,
    spec: &IngestSpec<'_>,
    extra: serde_json::Value,
    chunks: &[(String, serde_json::Value)],
) -> (usize, Result<()>) {
    let mut doc_ids = Vec::new();
    for (i, (chunk, own)) in chunks.iter().enumerate() {
        let mut meta = serde_json::json!({
            "kind": SOURCE_KIND, "source": spec.source, "name": spec.name,
            "thread": spec.thread, "chunk": i, "imported_at": spec.imported_at,
        });
        if let Some(m) = meta.as_object_mut() {
            for x in [&extra, own].into_iter().filter_map(|v| v.as_object()) {
                for (k, v) in x {
                    m.insert(k.clone(), v.clone());
                }
            }
        }
        match store.raw().add_document(meta, chunk.as_bytes()) {
            Ok(id) => doc_ids.push(id.to_string()),
            Err(e) => {
                // All or nothing: a failed embed (the model missing, the store
                // full) must not replace a good earlier copy with a partial or
                // empty one. Drop what this run added and keep the old record.
                for id in &doc_ids {
                    if let Ok(u) = uuid::Uuid::parse_str(id) {
                        let _ = store.raw().delete_document(u);
                    }
                }
                return (0, Err(anyhow::anyhow!("embedding chunk {} of `{}` failed: {e}", i + 1, spec.name)));
            }
        }
    }
    let mut imports_store = Imports::load(layout);
    if let Some(old) = imports_store.sources.get(spec.name) {
        for id in &old.doc_ids {
            if let Ok(u) = uuid::Uuid::parse_str(id) {
                let _ = store.raw().delete_document(u);
            }
        }
    }
    let chunks_n = doc_ids.len();
    imports_store.sources.insert(
        spec.name.to_string(),
        ImportedSource {
            name: spec.name.to_string(),
            path: spec.source.to_string(),
            doc_ids,
            thread: spec.thread.to_string(),
            imported_at: spec.imported_at.to_string(),
            chunks: chunks_n,
            mtime: None,
            identity: String::new(),
        },
    );
    (chunks_n, imports_store.save(layout))
}

/// Drop sources from the sidecar and their chunks from the vector store
/// (a Zotero item renamed or with fewer PDFs since the last import).
/// Returns how many were dropped.
pub(super) fn retire_sources(layout: &ProjectLayout, store: &crate::store::Store, names: &[String]) -> Result<usize> {
    if names.is_empty() {
        return Ok(0);
    }
    let mut s = Imports::load(layout);
    let mut n = 0;
    for name in names {
        if let Some(old) = s.sources.remove(name) {
            for id in &old.doc_ids {
                if let Ok(u) = uuid::Uuid::parse_str(id) {
                    let _ = store.raw().delete_document(u);
                }
            }
            n += 1;
        }
    }
    if n > 0 {
        s.save(layout)?;
    }
    Ok(n)
}

/// READ-D — record the file mtime and provenance identity a source was read at.
pub(super) fn set_source_stamp(layout: &ProjectLayout, name: &str, mtime: Option<i64>, identity: &str) -> Result<()> {
    let mut s = Imports::load(layout);
    if let Some(rec) = s.sources.get_mut(name) {
        rec.mtime = mtime;
        rec.identity = identity.to_string();
        s.save(layout)?;
    }
    Ok(())
}

/// READ-B — a PDF's text, one string per page, under the same guard as
/// [`read_source`] (size cap, worker thread, deadline, panic isolation).
pub(super) fn read_pdf_pages(path: &Path) -> Result<Vec<String>> {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > MAX_PDF_BYTES {
            return Err(anyhow!(
                "PDF too large to import ({} MiB > {} MiB cap): {}",
                meta.len() / (1024 * 1024),
                MAX_PDF_BYTES / (1024 * 1024),
                path.display()
            ));
        }
    }
    guarded_pdf(path, |p| pdf_extract::extract_text_by_pages(p))
}

/// Run a `pdf-extract` call on a worker thread with a deadline.
///
/// `pdf-extract` byte-slices and can `panic!`/`unwrap`/index out of bounds on
/// malformed PDFs (corrupt xref, broken font encodings), and has no internal
/// time/allocation bound — a pathological file can hang or OOM, which
/// `catch_unwind` cannot catch (abort / loop). A panic is isolated (as the RTF
/// importer does), and a runaway is abandoned so the single-threaded research
/// TUI stays responsive.
fn guarded_pdf<T, E, F>(path: &Path, extract: F) -> Result<T>
where
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
    F: FnOnce(&Path) -> std::result::Result<T, E> + Send + 'static,
{
    const PDF_EXTRACT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
    let owned = path.to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let guarded = crate::crash::suppress_panic_report(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| extract(&owned)))
        });
        let _ = tx.send(guarded);
    });
    match rx.recv_timeout(PDF_EXTRACT_TIMEOUT) {
        Ok(Ok(Ok(v))) => Ok(v),
        Ok(Ok(Err(e))) => Err(anyhow!("PDF text extraction failed for {}: {e}", path.display())),
        Ok(Err(_)) => Err(anyhow!(
            "PDF text extraction failed for {} (malformed or unsupported PDF)",
            path.display()
        )),
        Err(_) => Err(anyhow!(
            "PDF text extraction timed out for {} (> {}s — malformed or pathological PDF)",
            path.display(),
            PDF_EXTRACT_TIMEOUT.as_secs()
        )),
    }
}

/// Greedily pack blank-line-separated paragraphs into chunks of at most
/// `max_chars`, hard-splitting any single oversize paragraph. Empty input → no
/// chunks. Line endings are normalised first (`\r\n` / lone `\r` → `\n`), and a
/// "blank" separator line may carry whitespace — so a CRLF Gutenberg `.txt`
/// splits on its paragraphs instead of being hard-cut mid-word every `max` chars.
pub(super) fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    let max = max_chars.max(200);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for para in paragraphs(&text).iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        if para.chars().count() > max {
            // Flush, then hard-split the long paragraph.
            if !cur.is_empty() {
                chunks.push(std::mem::take(&mut cur));
            }
            let chars: Vec<char> = para.chars().collect();
            for piece in chars.chunks(max) {
                chunks.push(piece.iter().collect());
            }
            continue;
        }
        let need = if cur.is_empty() { para.chars().count() } else { cur.chars().count() + 2 + para.chars().count() };
        if need > max && !cur.is_empty() {
            chunks.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(para);
    }
    if !cur.trim().is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// Split `\n`-normalised text into paragraphs on blank lines (lines that are
/// empty or whitespace-only). Lines inside a paragraph are re-joined with `\n`.
fn paragraphs(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.trim().is_empty() {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        } else {
            if !cur.is_empty() {
                cur.push('\n');
            }
            cur.push_str(line);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_file_with_the_same_stem_gets_its_own_name() {
        // 3.26 (audit C14)
        let mut imports = Imports::default();
        let a = Path::new("/v/ch1/notes.md");
        assert_eq!(unique_source_name(&imports, a, "/v/ch1/notes.md"), "notes");
        imports.sources.insert(
            "notes".into(),
            ImportedSource {
                name: "notes".into(),
                path: "/v/ch1/notes.md".into(),
                doc_ids: vec![],
                thread: String::new(),
                imported_at: String::new(),
                chunks: 1,
                mtime: None,
                identity: String::new(),
            },
        );
        // The same file keeps its name; another file with that stem does not take it.
        assert_eq!(unique_source_name(&imports, a, "/v/ch1/notes.md"), "notes");
        let b = unique_source_name(&imports, Path::new("/v/ch2/notes.md"), "/v/ch2/notes.md");
        assert!(b.starts_with("notes-") && b.len() == "notes-".len() + 8, "{b}");
        assert_eq!(b, unique_source_name(&imports, Path::new("/v/ch2/notes.md"), "/v/ch2/notes.md"));
    }

    #[cfg(unix)]
    #[test]
    fn folder_walk_does_not_follow_symlinks() {
        // 3.26 (audit S11)
        let tmp = tempfile::tempdir().unwrap();
        let secret = tmp.path().join("secret.txt");
        std::fs::write(&secret, "key").unwrap();
        let folder = tmp.path().join("research");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("real.md"), "x").unwrap();
        std::os::unix::fs::symlink(&secret, folder.join("notes.txt")).unwrap();
        std::os::unix::fs::symlink(tmp.path(), folder.join("sub/up")).unwrap();
        let files = importable_files(&folder);
        assert_eq!(files, vec![folder.join("real.md")]);
    }

    #[test]
    fn chunk_packs_and_splits() {
        // Three short paragraphs pack into one chunk under a generous budget.
        let text = "Alpha para.\n\nBeta para.\n\nGamma para.";
        let c = chunk_text(text, 1000);
        assert_eq!(c.len(), 1);
        assert!(c[0].contains("Alpha") && c[0].contains("Gamma"));

        // Paragraphs whose combined size exceeds the (≥200) budget split. Three
        // ~150-char paragraphs at budget 200 → at least 2 chunks.
        let para = "w".repeat(150);
        let big_text = format!("{para}\n\n{para}\n\n{para}");
        let c2 = chunk_text(&big_text, 200);
        assert!(c2.len() >= 2, "got {} chunks", c2.len());

        // An oversize single paragraph is hard-split.
        let big = "x".repeat(900);
        let c3 = chunk_text(&big, 200);
        assert!(c3.len() >= 4);

        // Empty input → nothing.
        assert!(chunk_text("   \n\n  ", 500).is_empty());
    }

    #[test]
    fn chunk_splits_crlf_paragraphs() {
        // CRLF text (every Gutenberg .txt) with a whitespace-bearing blank line.
        let text = "Alpha para.\r\nstill alpha.\r\n\r\nBeta para.\r\n   \r\nGamma para.";
        let c = chunk_text(text, 1000);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0], "Alpha para.\nstill alpha.\n\nBeta para.\n\nGamma para.");

        // Three 150-char CRLF paragraphs at budget 200 → three whole paragraphs,
        // none hard-cut mid-"word".
        let para = "w".repeat(150);
        let big = format!("{para}\r\n\r\n{para}\r\n\r\n{para}");
        let c2 = chunk_text(&big, 200);
        assert_eq!(c2.len(), 3, "got {:?}", c2.iter().map(|c| c.len()).collect::<Vec<_>>());
        assert!(c2.iter().all(|c| c.chars().count() == 150));

        // Lone CR (classic Mac) is a line ending too.
        let mac = format!("{para}\r\r{para}");
        assert_eq!(chunk_text(&mac, 200).len(), 2);

        // Paragraph lines are joined with `\n`, not `\r\n`.
        assert!(!chunk_text("a\r\nb", 500)[0].contains('\r'));
    }

    #[test]
    fn names_and_unsupported() {
        // The slug drops the extension.
        assert_eq!(source_name(Path::new("/a/Roman Aqueducts.md")), "roman-aqueducts");
        assert!(read_source(Path::new("/x/notes.docx")).is_err());
    }
}
