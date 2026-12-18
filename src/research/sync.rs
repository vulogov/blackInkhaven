//! RESRCH-3 (R3-D) — folder-watch / sync. A designated research folder is
//! re-imported when its contents change: `inkhaven research --sync <folder>`
//! registers it (and imports it now), and every subsequent `inkhaven research`
//! launch re-imports any registered folder whose newest file is newer than the
//! last sync. A `.inkhaven/research-sync.json` manifest (the established sidecar
//! pattern); no file-watcher crate — mtime-gated re-import on launch.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::project::ProjectLayout;

/// The sync manifest: absolute folder path → last-sync unix timestamp (seconds).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct SyncManifest {
    #[serde(default)]
    pub folders: BTreeMap<String, i64>,
}

impl SyncManifest {
    fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join(".inkhaven").join("research-sync.json")
    }

    /// Load the manifest. A present-but-unparsable file is backed up (as
    /// `research-sync.json.corrupt-<ts>`) rather than silently reset — the next
    /// `register` would otherwise overwrite every registered folder with one.
    pub(crate) fn load(layout: &ProjectLayout) -> SyncManifest {
        super::load_sidecar(&SyncManifest::path(layout), "research-sync manifest")
    }

    fn save(&self, layout: &ProjectLayout) -> Result<()> {
        let dir = layout.root.join(".inkhaven");
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        let json = serde_json::to_string_pretty(self).context("serialise sync manifest")?;
        crate::io_atomic::write(&SyncManifest::path(layout), json.as_bytes())
            .context("write research-sync.json")?;
        Ok(())
    }

    /// Register a folder (canonicalized) and record `ts` as its last sync.
    pub(crate) fn register(layout: &ProjectLayout, folder: &str, ts: i64) -> Result<String> {
        let abs = canonical_folder(folder);
        let mut m = SyncManifest::load(layout);
        m.folders.insert(abs.clone(), ts);
        m.save(layout)?;
        Ok(abs)
    }

    /// Update a folder's last-sync timestamp (no-op if not registered).
    pub(crate) fn mark_synced(layout: &ProjectLayout, abs: &str, ts: i64) {
        let mut m = SyncManifest::load(layout);
        if m.folders.contains_key(abs) {
            m.folders.insert(abs.to_string(), ts);
            let _ = m.save(layout);
        }
    }
}

/// 3.23 (audit S4) — whether a synced folder lies inside the project tree
/// (compared on real paths, so a symlink out of the project does not count as
/// inside). `root` should already be canonical.
pub(crate) fn folder_is_inside(folder: &Path, root: &Path) -> bool {
    folder.canonicalize().map(|f| f.starts_with(root)).unwrap_or(false)
}

/// The manifest key for a folder: its canonical absolute path (the folder as
/// given when it cannot be canonicalized).
pub(crate) fn canonical_folder(folder: &str) -> String {
    std::fs::canonicalize(folder)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_else(|_| folder.to_string())
}

/// The newest modification time (unix seconds) among the importable files under
/// `folder`, or `0` when the folder is empty / unreadable. Drives the "changed
/// since last sync?" check.
pub(crate) fn newest_mtime(folder: &Path) -> i64 {
    let mut newest = 0i64;
    for entry in walkdir::WalkDir::new(folder).into_iter().filter_map(|e| e.ok()) {
        let fp = entry.path();
        let ext = fp.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !fp.is_file() || !matches!(ext.as_str(), "md" | "markdown" | "txt" | "text" | "pdf") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) {
                    newest = newest.max(dur.as_secs() as i64);
                }
            }
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_layout(tag: &str) -> ProjectLayout {
        let dir = std::env::temp_dir().join(format!("resrch-sync-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        ProjectLayout::new(dir)
    }

    #[test]
    fn register_and_reload_roundtrip() {
        let layout = tmp_layout("roundtrip");
        let folder = std::env::temp_dir().join(format!("resrch-sync-src-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let abs = SyncManifest::register(&layout, folder.to_str().unwrap(), 100).unwrap();
        let m = SyncManifest::load(&layout);
        assert_eq!(m.folders.get(&abs), Some(&100));
        SyncManifest::mark_synced(&layout, &abs, 200);
        assert_eq!(SyncManifest::load(&layout).folders.get(&abs), Some(&200));
    }

    #[test]
    fn corrupt_manifest_is_backed_up_not_overwritten() {
        let layout = tmp_layout("corrupt");
        let dir = layout.root.join(".inkhaven");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(SyncManifest::path(&layout), b"{ not json").unwrap();
        assert!(SyncManifest::load(&layout).folders.is_empty());
        let folder = std::env::temp_dir().join(format!("resrch-sync-corrupt-src-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        SyncManifest::register(&layout, folder.to_str().unwrap(), 7).unwrap();
        let backups: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("research-sync.json.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "{backups:?}");
        assert_eq!(std::fs::read(dir.join(&backups[0])).unwrap(), b"{ not json");
        assert_eq!(SyncManifest::load(&layout).folders.len(), 1);
    }

    #[test]
    fn folder_is_inside_compares_real_paths() {
        let layout = tmp_layout("inside");
        let root = layout.root.canonicalize().unwrap();
        let inside = root.join("notes");
        std::fs::create_dir_all(&inside).unwrap();
        assert!(folder_is_inside(&inside, &root));
        let outside = std::env::temp_dir().join(format!("resrch-sync-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        assert!(!folder_is_inside(&outside, &root));
        assert!(!folder_is_inside(&root.join("missing"), &root), "a missing folder is not inside");
        #[cfg(unix)]
        {
            let link = root.join("escape");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(!folder_is_inside(&link, &root), "a symlink out of the project is outside");
        }
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn newest_mtime_sees_supported_files() {
        let folder = std::env::temp_dir().join(format!("resrch-mtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("note.md"), b"hello").unwrap();
        assert!(newest_mtime(&folder) > 0);
        // An empty folder (no supported files) → 0.
        let empty = std::env::temp_dir().join(format!("resrch-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(newest_mtime(&empty), 0);
    }
}
