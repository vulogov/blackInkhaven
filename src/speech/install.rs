//! 3.28 VL-B — install, check and remove the Supertonic 3 model.
//!
//! Every file is pinned: the Hugging Face revision is fixed in the URL and
//! each file's size and SHA-256 are compiled in, so a moved or altered archive
//! fails the check instead of being loaded.  Downloads go through the
//! research layer's netguard (public addresses only, checked redirects), are
//! streamed to `<file>.part` with a running hash, and are renamed into place
//! only once the hash matches, so an interrupted install resumes by skipping
//! the files already verified.  Removal deletes only the files in the
//! manifest, never the directory's other contents.
//!
//! 3.28 VL-E — the manifest also carries the Russian stress dictionary from
//! RUAccent (MIT), pinned the same way and installed under `stress/ru/`.

use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{MODEL_REPO, MODEL_REVISION};

/// The RUAccent repository the Russian stress dictionary comes from (MIT).
pub const STRESS_REPO: &str = "ruaccent/accentuator";
/// Its pinned revision, verified 2026-12-29.
pub const STRESS_REVISION: &str = "b78ae5ea1e62beaf138bed1865cd8c3b0b5ca855";

/// Where a manifest file is downloaded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The Supertonic 3 model: the local path is the repository path.
    Supertonic,
    /// The RUAccent dictionary, from this repository path.
    RuAccent(&'static str),
}

/// One pinned file of the model.
#[derive(Debug, Clone, Copy)]
pub struct ModelFile {
    /// Path under the model directory.
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub source: Source,
}

const fn f(path: &'static str, size: u64, sha256: &'static str) -> ModelFile {
    ModelFile { path, size, sha256, source: Source::Supertonic }
}

const fn ru(path: &'static str, remote: &'static str, size: u64, sha256: &'static str) -> ModelFile {
    ModelFile { path, size, sha256, source: Source::RuAccent(remote) }
}

/// The files of revision [`MODEL_REVISION`], verified 2026-12-28 against the
/// repository tree (LFS SHA-256 for the ONNX files, git blob SHA-1 for the
/// rest) before the SHA-256s below were taken.
pub const MANIFEST: &[ModelFile] = &[
    f("LICENSE", 15_007, "0d944a9110fed9a9602d60e0423a272903e7bd21ab060490774efc77c2275e9f"),
    f("onnx/tts.json", 8_253, "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09"),
    f("onnx/unicode_indexer.json", 277_676, "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f"),
    f("onnx/duration_predictor.onnx", 3_700_147, "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db"),
    f("onnx/text_encoder.onnx", 36_416_150, "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff"),
    f("onnx/vector_estimator.onnx", 256_534_781, "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c"),
    f("onnx/vocoder.onnx", 101_424_195, "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba"),
    f("voice_styles/F1.json", 292_046, "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2"),
    f("voice_styles/F2.json", 292_423, "7c722c6a72707b1a77f035d67f0d1351ba187738e06f7683e8c72b1df3477fc6"),
    f("voice_styles/F3.json", 290_794, "12f6ef2573baa2defa1128069cb59f203e3ab67c92af77b42df8a0e3a2f7c6ab"),
    f("voice_styles/F4.json", 291_808, "c2fa764c1225a76dfc3e2c73e8aa4f70d9ee48793860eb34c295fff01c2e032b"),
    f("voice_styles/F5.json", 291_479, "45966e73316415626cf41a7d1c6f3b4c70dbc1ba2bee5c1978ef0ce33244fc8d"),
    f("voice_styles/M1.json", 291_748, "e35604687f5d23694b8e91593a93eec0e4eca6c0b02bb8ed69139ab2ea6b0a5b"),
    f("voice_styles/M2.json", 292_055, "b76cbf62bac707c710cf0ae5aba5e31eea1a6339a9734bfae33ab98499534a50"),
    f("voice_styles/M3.json", 290_198, "ea1ac35ccb91b0d7ecad533a2fbd0eec10c91513d8951e3b25fbba99954e159b"),
    f("voice_styles/M4.json", 291_522, "ca8eefad4fcd989c9379032ff3e50738adc547eeb5e221b82593a6d7b3bac303"),
    f("voice_styles/M5.json", 291_469, "dd22b92740314321f8ae11c5e87f8dd60d060f15dd3a632b5adf77f471f77af2"),
    // 3.28 VL-E — RUAccent at STRESS_REVISION; the SHA-256s equal the LFS
    // object ids of the repository (2026-12-29). README.md carries the MIT
    // licence statement.
    ru("stress/ru/README.md", "README.md", 2_660, "13de1b452c87d69d255e0c6b9e7dc6686e672d15746578ea3b20a7d0f4490d7e"),
    ru("stress/ru/accents.json.gz", "dictionary/accents.json.gz", 20_954_156, "aa460ebba90de00fbbf3d41d121961f605b98667e45efb7920f127473b15515e"),
    ru("stress/ru/omographs.json.gz", "dictionary/omographs.json.gz", 219_047, "04a9e81c68d65f65ba493fe0110f99e79087548c2beeec3032e2b66e28706f36"),
    ru("stress/ru/yo_words.json.gz", "dictionary/yo_words.json.gz", 548_914, "a19fa89a964a0691d9fe4ee384783e3934904891843d8f59a1c480d67947a82a"),
];

/// Total download size in bytes.
pub fn total_bytes() -> u64 {
    MANIFEST.iter().map(|m| m.size).sum()
}

/// The pinned download URL of a manifest file.
pub fn url_for(m: &ModelFile) -> String {
    match m.source {
        Source::Supertonic => format!("https://huggingface.co/{MODEL_REPO}/resolve/{MODEL_REVISION}/{}", m.path),
        Source::RuAccent(remote) => format!("https://huggingface.co/{STRESS_REPO}/resolve/{STRESS_REVISION}/{remote}"),
    }
}

/// The licence summary `install` prints and `status` points to.  The full
/// text is installed beside the weights as `LICENSE`.
pub const LICENSE_NOTICE: &str = "\
The Supertonic 3 weights are licensed under the BigScience Open RAIL-M
licence (the inference code Inkhaven carries is MIT).  Use is free,
including commercial use, and redistribution is allowed, but the licence's
use restrictions (Attachment A) bind you and anyone you pass the model or
its output to.  Among them: audio you publish must say clearly that it is
machine generated (restriction e); no impersonating a person without their
consent; no use that breaks the law, harms minors, defames or harasses,
spreads verifiably false information to harm others, or discriminates.
The full text is saved as LICENSE in the model directory.

The Russian stress dictionary (about 3.2 million word forms) is RUAccent by
Den4ikAI, MIT licence; its statement is saved as stress/ru/README.md.";

/// State of one file on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Missing,
    /// Present with the wrong size (a truncated or foreign file).
    WrongSize,
    /// Present with the right size; content not hashed.
    SizeOk,
    /// Hashed and matching.
    Verified,
    /// Hashed and not matching.
    Corrupt,
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    std::io::copy(&mut file, &mut h)?;
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Check one manifest file; `deep` hashes it.
pub fn check(dir: &Path, m: &ModelFile, deep: bool) -> FileState {
    let p = dir.join(m.path);
    match std::fs::metadata(&p) {
        Err(_) => FileState::Missing,
        Ok(md) if !md.is_file() => FileState::Missing,
        Ok(md) if md.len() != m.size => FileState::WrongSize,
        Ok(_) if !deep => FileState::SizeOk,
        Ok(_) => match sha256_file(&p) {
            Ok(h) if h == m.sha256 => FileState::Verified,
            _ => FileState::Corrupt,
        },
    }
}

/// Progress events for the caller to render.
#[derive(Debug)]
pub enum Progress<'a> {
    /// Already present and verified.
    Skipped(&'a ModelFile),
    Started(&'a ModelFile),
    Bytes { file: &'a ModelFile, done: u64 },
    Finished(&'a ModelFile),
}

/// Fetches `url` into `dest`, calling `on_bytes(total_so_far)`; must stop
/// with an error past `max_bytes`.  Injected so tests run offline.
pub trait Fetch {
    fn fetch(
        &mut self,
        url: &str,
        dest: &mut dyn Write,
        max_bytes: u64,
        on_bytes: &mut dyn FnMut(u64),
    ) -> impl std::future::Future<Output = Result<(), String>>;
}

/// A `Write` that hashes and counts what passes through.
struct HashingWriter<W: Write> {
    inner: W,
    hash: Sha256,
    written: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// The pre-audit temp name, still removed by [`remove`].
fn part_path(dir: &Path, m: &ModelFile) -> PathBuf {
    dir.join(format!("{}.part", m.path))
}

fn unique_part_path(dir: &Path, m: &ModelFile) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dir.join(format!("{}.{}-{n}.part", m.path, std::process::id()))
}

/// 3.28 audit S6 — `remove` deletes by name, so it first makes sure `dir`
/// is a model directory: the default name, or one of the small manifest
/// files present and matching its pinned hash.
fn is_model_dir(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n == "supertonic-3")
        || MANIFEST.iter().filter(|m| m.size < 1_000_000).any(|m| check(dir, m, true) == FileState::Verified)
}

/// Install every missing or damaged manifest file into `dir`.
pub async fn install<F: Fetch>(
    dir: &Path,
    fetcher: &mut F,
    mut progress: impl FnMut(Progress<'_>),
) -> Result<(), String> {
    for m in MANIFEST {
        if check(dir, m, true) == FileState::Verified {
            progress(Progress::Skipped(m));
            continue;
        }
        let dest = dir.join(m.path);
        let parent = dest.parent().unwrap_or(dir);
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        // 3.28 audit C6 — a temp file of this installer's own: a second
        // installer (the CLI while the TUI downloads) cannot truncate it or
        // write into it, so the hash checked is the file renamed.
        let part = unique_part_path(dir, m);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .map_err(|e| format!("{}: {e}", part.display()))?;
        let mut w = HashingWriter { inner: std::io::BufWriter::new(file), hash: Sha256::new(), written: 0 };
        progress(Progress::Started(m));
        let result = fetcher
            .fetch(&url_for(m), &mut w, m.size, &mut |done| progress(Progress::Bytes { file: m, done }))
            .await
            .and_then(|()| w.flush().map_err(|e| format!("{}: {e}", part.display())))
            // 3.28 audit C22 — on disk before the rename makes it visible.
            .and_then(|()| w.inner.get_ref().sync_all().map_err(|e| format!("{}: {e}", part.display())));
        let digest = hex(&w.hash.clone().finalize());
        let written = w.written;
        drop(w);
        let verdict = match result {
            Err(e) => Err(format!("{}: {e}", m.path)),
            Ok(()) if written != m.size => {
                Err(format!("{}: got {written} bytes, expected {}", m.path, m.size))
            }
            Ok(()) if digest != m.sha256 => Err(format!(
                "{}: SHA-256 mismatch (got {digest}, expected {}); the archive may have changed — nothing was installed for this file",
                m.path, m.sha256
            )),
            Ok(()) => Ok(()),
        };
        if let Err(e) = verdict {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        std::fs::rename(&part, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        // The rename itself (not possible on every platform; best effort).
        if let Ok(d) = std::fs::File::open(parent) {
            let _ = d.sync_all();
        }
        progress(Progress::Finished(m));
    }
    Ok(())
}

/// Remove the manifest files (and leftover `.part` files) from `dir`, then
/// the `onnx/`, `voice_styles/` and `dir` itself if they are left empty.
/// Returns the bytes freed.  Anything else in `dir` stays.
pub fn remove(dir: &Path) -> Result<u64, String> {
    if !is_model_dir(dir) {
        return Err(format!(
            "{} does not look like a Supertonic model directory (no verified manifest file); nothing was removed",
            dir.display()
        ));
    }
    let mut freed = 0;
    for m in MANIFEST {
        let dest = dir.join(m.path);
        let mut temps = vec![part_path(dir, m)];
        // This build's temp files: `<name>.<pid>-<n>.part` beside it.
        if let (Some(parent), Some(name)) = (dest.parent(), dest.file_name().and_then(|n| n.to_str())) {
            if let Ok(rd) = std::fs::read_dir(parent) {
                temps.extend(rd.flatten().map(|e| e.path()).filter(|p| {
                    p.file_name().and_then(|f| f.to_str()).is_some_and(|f| {
                        f.len() > name.len() + 1 && f.starts_with(name) && f[name.len()..].starts_with('.') && f.ends_with(".part")
                    })
                }));
            }
        }
        temps.sort();
        temps.dedup();
        for p in std::iter::once(dest).chain(temps) {
            if let Ok(md) = std::fs::symlink_metadata(&p) {
                if md.is_file() || md.file_type().is_symlink() {
                    std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    freed += md.len();
                }
            }
        }
    }
    let _ = std::fs::remove_file(dir.join(super::stress::COMPILED));
    for sub in ["onnx", "voice_styles", "stress/ru", "stress", ""] {
        let _ = std::fs::remove_dir(dir.join(sub)); // only succeeds when empty
    }
    Ok(freed)
}

/// The real fetcher: reqwest through netguard, size-capped, streamed.
pub struct HttpFetch {
    client: reqwest::Client,
}

impl HttpFetch {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("inkhaven/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(30))
            .read_timeout(std::time::Duration::from_secs(120))
            .dns_resolver(crate::research::netguard::public_resolver())
            .redirect(crate::research::netguard::redirect_policy(8))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self { client })
    }
}

impl Fetch for HttpFetch {
    async fn fetch(
        &mut self,
        url: &str,
        dest: &mut dyn Write,
        max_bytes: u64,
        on_bytes: &mut dyn FnMut(u64),
    ) -> Result<(), String> {
        use futures_util::StreamExt;
        crate::research::netguard::check_public_url(url).await?;
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("download: {e}"))?;
        if resp.content_length().is_some_and(|n| n > max_bytes) {
            return Err(format!("the server offers {} bytes, expected {max_bytes}", resp.content_length().unwrap_or(0)));
        }
        let mut stream = resp.bytes_stream();
        let mut done = 0u64;
        let mut last_report = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("read: {e}"))?;
            done += chunk.len() as u64;
            if done > max_bytes {
                return Err(format!("more than the expected {max_bytes} bytes"));
            }
            dest.write_all(&chunk).map_err(|e| format!("write: {e}"))?;
            if done - last_report >= 1 << 20 || done == max_bytes {
                on_bytes(done);
                last_report = done;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn manifest_covers_the_required_files_and_every_voice() {
        for r in super::super::REQUIRED_FILES {
            assert!(MANIFEST.iter().any(|m| m.path == *r), "{r} missing from the manifest");
        }
        for v in super::super::PRESET_VOICES {
            let p = format!("voice_styles/{v}.json");
            assert!(MANIFEST.iter().any(|m| m.path == p), "{p}");
        }
        assert!(MANIFEST.iter().all(|m| m.sha256.len() == 64 && m.sha256.bytes().all(|b| b.is_ascii_hexdigit())));
        // 401 291 751 model bytes + 21 724 777 for the Russian stress dictionary.
        assert_eq!(total_bytes(), 423_016_528);
    }

    #[test]
    fn urls_are_pinned_to_the_revision() {
        let by = |p: &str| MANIFEST.iter().find(|m| m.path == p).unwrap();
        let u = url_for(by("onnx/vocoder.onnx"));
        assert!(u.starts_with("https://huggingface.co/supertone-oss-archive/supertonic-3/resolve/aafc6e32"));
        assert!(u.ends_with("/onnx/vocoder.onnx"));
        let u = url_for(by("stress/ru/accents.json.gz"));
        assert_eq!(u, "https://huggingface.co/ruaccent/accentuator/resolve/b78ae5ea1e62beaf138bed1865cd8c3b0b5ca855/dictionary/accents.json.gz");
    }

    /// Serves fixed bodies by URL; records which URLs were asked for.
    struct FakeFetch {
        bodies: HashMap<String, Vec<u8>>,
        asked: Vec<String>,
    }

    impl Fetch for FakeFetch {
        async fn fetch(
            &mut self,
            url: &str,
            dest: &mut dyn Write,
            max: u64,
            on_bytes: &mut dyn FnMut(u64),
        ) -> Result<(), String> {
            self.asked.push(url.to_string());
            let body = self.bodies.get(url).ok_or("404")?;
            if body.len() as u64 > max {
                return Err("too big".into());
            }
            dest.write_all(body).map_err(|e| e.to_string())?;
            on_bytes(body.len() as u64);
            Ok(())
        }
    }

    fn block_on<T>(fut: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(fut)
    }

    #[test]
    fn a_hash_mismatch_installs_nothing_for_that_file_and_leaves_no_part() {
        let d = tempfile::tempdir().unwrap();
        let first = &MANIFEST[0]; // LICENSE
        let mut fake = FakeFetch {
            bodies: HashMap::from([(url_for(first), vec![b'x'; first.size as usize])]),
            asked: vec![],
        };
        let err = block_on(install(d.path(), &mut fake, |_| {})).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "{err}");
        assert!(!d.path().join(first.path).exists());
        assert!(!part_path(d.path(), first).exists());
        let left: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(left.iter().all(|f| !f.to_string_lossy().ends_with(".part")), "{left:?}");
    }

    #[test]
    fn a_short_body_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let first = &MANIFEST[0];
        let mut fake = FakeFetch { bodies: HashMap::from([(url_for(first), b"short".to_vec())]), asked: vec![] };
        let err = block_on(install(d.path(), &mut fake, |_| {})).unwrap_err();
        assert!(err.contains("expected 15007"), "{err}");
    }

    #[test]
    fn check_and_remove_touch_only_manifest_files() {
        let parent = tempfile::tempdir().unwrap();
        let dir = parent.path().join("supertonic-3");
        std::fs::create_dir(&dir).unwrap();
        struct D(PathBuf);
        impl D {
            fn path(&self) -> &Path {
                &self.0
            }
        }
        let d = D(dir);
        let m = MANIFEST.iter().find(|m| m.path == "onnx/tts.json").unwrap();
        assert_eq!(check(d.path(), m, false), FileState::Missing);
        std::fs::create_dir_all(d.path().join("onnx")).unwrap();
        std::fs::write(d.path().join(m.path), vec![0u8; m.size as usize]).unwrap();
        assert_eq!(check(d.path(), m, false), FileState::SizeOk);
        assert_eq!(check(d.path(), m, true), FileState::Corrupt);
        std::fs::write(d.path().join(m.path), b"tiny").unwrap();
        assert_eq!(check(d.path(), m, false), FileState::WrongSize);
        std::fs::write(d.path().join("notes.txt"), b"mine").unwrap();
        std::fs::write(d.path().join("onnx/other.bin"), b"mine").unwrap();
        let freed = remove(d.path()).unwrap();
        assert_eq!(freed, 4);
        assert!(!d.path().join(m.path).exists());
        assert!(d.path().join("notes.txt").exists(), "foreign files stay");
        assert!(d.path().join("onnx/other.bin").exists());
    }

    /// 3.28 audit S6 — a directory that is not a model directory is left
    /// alone, even when names match.
    #[test]
    fn remove_refuses_a_directory_that_is_not_a_model_directory() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("LICENSE"), b"the author's own licence").unwrap();
        assert!(remove(d.path()).unwrap_err().contains("does not look like"));
        assert!(d.path().join("LICENSE").exists());
    }

    #[test]
    fn remove_drops_empty_directories() {
        let parent = tempfile::tempdir().unwrap();
        let d = parent.path().join("supertonic-3");
        let m = MANIFEST.iter().find(|m| m.path == "voice_styles/F1.json").unwrap();
        std::fs::create_dir_all(d.join("voice_styles")).unwrap();
        std::fs::write(d.join(m.path), b"{}").unwrap();
        remove(&d).unwrap();
        assert!(!d.exists());
    }

    /// `INKHAVEN_SPEECH_MODEL_DIR=… cargo test --bin inkhaven speech::install -- --ignored`
    #[test]
    #[ignore]
    fn real_model_dir_verifies_against_the_manifest() {
        let dir = PathBuf::from(std::env::var("INKHAVEN_SPEECH_MODEL_DIR").expect("set INKHAVEN_SPEECH_MODEL_DIR"));
        for m in MANIFEST {
            assert_eq!(check(&dir, m, true), FileState::Verified, "{}", m.path);
        }
    }
}
