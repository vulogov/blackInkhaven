//! 3.28 VL-A — the `local` TTS backend: Supertonic 3 in process
//! (`crate::speech`).
//!
//! * The model loads lazily on the first speak and is dropped after
//!   `editor.tts.local.idle_unload_secs` without use, so a session that never
//!   speaks never pays the ~600 MB.
//! * `speak` returns at once; synthesis runs on a worker thread, then the
//!   result plays.  Until VL-C moves playback to rodio, playback goes through
//!   the same player Piper uses (`tts.play_command` or the platform default).
//! * `stop` cancels synthesis between flow steps and kills playback.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::config::{LocalTtsConfig, TtsConfig};
use crate::speech::{self, model};

/// The lazily loaded model plus its idle clock.
#[derive(Debug, Default)]
struct Slot {
    model: Option<model::Model>,
    last_used: Option<Instant>,
    janitor: bool,
}

#[derive(Debug)]
struct Job {
    cancel: Arc<AtomicBool>,
    player: Arc<Mutex<Option<Child>>>,
    handle: JoinHandle<()>,
}

#[derive(Debug)]
pub(crate) struct LocalEngine {
    cfg: LocalTtsConfig,
    play_command: Option<String>,
    model_dir: PathBuf,
    slot: Arc<Mutex<Slot>>,
    job: Option<Job>,
    last_error: Arc<Mutex<Option<String>>>,
}

static NONCE: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl LocalEngine {
    /// Succeeds when the model directory holds every required file.  No
    /// loading happens here.
    pub(crate) fn new(cfg: &TtsConfig) -> Result<Self, String> {
        let dir = speech::model_dir(cfg.local.model_dir.as_deref())
            .ok_or_else(|| "no per-user data directory for the speech model".to_string())?;
        let missing = speech::missing_files(&dir);
        if !missing.is_empty() {
            return Err(format!(
                "the {} voice model is not installed in {} (missing {}); run `inkhaven tts model install`",
                speech::MODEL_NAME,
                dir.display(),
                missing.join(", "),
            ));
        }
        Ok(Self {
            cfg: cfg.local.clone(),
            play_command: cfg.play_command.clone(),
            model_dir: dir,
            slot: Arc::new(Mutex::new(Slot::default())),
            job: None,
            last_error: Arc::new(Mutex::new(None)),
        })
    }

    /// The last background synthesis or playback error, taken.
    pub(crate) fn take_last_error(&self) -> Option<String> {
        lock(&self.last_error).take()
    }

    #[cfg(test)]
    pub(crate) fn is_loaded(&self) -> bool {
        lock(&self.slot).model.is_some()
    }

    fn request<'a>(&'a self, text: &'a str, voice: &'a str, rate_wpm: Option<u16>) -> model::Request<'a> {
        model::Request {
            text,
            lang: speech::detect_lang(text, &self.cfg.fallback_language),
            voice: speech::resolve_voice(voice),
            speed: speech::speed_from_wpm(rate_wpm),
            steps: self.cfg.steps,
            pause_secs: self.cfg.pause_secs,
        }
    }

    /// Run `f` with the loaded model, loading it first if needed.
    fn with_model<R>(
        slot: &Arc<Mutex<Slot>>,
        dir: &Path,
        cfg: &LocalTtsConfig,
        f: impl FnOnce(&mut model::Model) -> Result<R, String>,
    ) -> Result<R, String> {
        let mut g = lock(slot);
        if g.model.is_none() {
            g.model = Some(model::Model::load(dir, cfg.threads)?);
            if cfg.idle_unload_secs > 0 && !g.janitor {
                g.janitor = true;
                spawn_janitor(Arc::downgrade(slot), Duration::from_secs(cfg.idle_unload_secs));
            }
        }
        let r = f(g.model.as_mut().expect("loaded above"));
        g.last_used = Some(Instant::now());
        r
    }

    pub(crate) fn speak(&mut self, text: &str, voice: &str, rate_wpm: Option<u16>) -> Result<(), String> {
        self.stop();
        if text.trim().is_empty() {
            return Ok(());
        }
        let lang: &'static str = speech::detect_lang(text, &self.cfg.fallback_language);
        let voice: &'static str = speech::resolve_voice(voice);
        let speed = speech::speed_from_wpm(rate_wpm);
        let (steps, pause) = (self.cfg.steps, self.cfg.pause_secs);
        let text = text.to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let player: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let (slot, dir, cfg, play_cmd, errors) = (
            self.slot.clone(),
            self.model_dir.clone(),
            self.cfg.clone(),
            self.play_command.clone(),
            self.last_error.clone(),
        );
        let (c2, p2) = (cancel.clone(), player.clone());
        let handle = std::thread::Builder::new()
            .name("inkhaven-speech".into())
            .spawn(move || {
                let run = || -> Result<(), String> {
                    let req = model::Request { text: &text, lang, voice, speed, steps, pause_secs: pause };
                    let (samples, sr) = Self::with_model(&slot, &dir, &cfg, |m| {
                        Ok((m.synthesize(&req, &c2)?, m.sample_rate()))
                    })?;
                    if c2.load(Ordering::Relaxed) || samples.is_empty() {
                        return Ok(());
                    }
                    let wav = std::env::temp_dir().join(format!(
                        "inkhaven-speech-{}-{}.wav",
                        std::process::id(),
                        NONCE.fetch_add(1, Ordering::Relaxed)
                    ));
                    speech::wav::write(&wav, &samples, sr).map_err(|e| format!("{}: {e}", wav.display()))?;
                    let played = play(&wav, play_cmd.as_deref(), &c2, &p2);
                    let _ = std::fs::remove_file(&wav);
                    played
                };
                if let Err(e) = run() {
                    tracing::warn!(target: "inkhaven::tts", "local speech failed: {e}");
                    *lock(&errors) = Some(e);
                }
            })
            .map_err(|e| format!("cannot start the speech thread: {e}"))?;
        self.job = Some(Job { cancel, player, handle });
        Ok(())
    }

    pub(crate) fn speak_to_file_blocking(
        &mut self,
        text: &str,
        voice: &str,
        rate_wpm: Option<u16>,
        dest: &Path,
        timeout: Duration,
    ) -> Result<u64, String> {
        let req = self.request(text, voice, rate_wpm);
        let cancel = Arc::new(AtomicBool::new(false));
        // The timeout bounds synthesis: a watchdog raises the cancel flag.
        let (done, c2) = (Arc::new(AtomicBool::new(false)), cancel.clone());
        let d2 = done.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            while !d2.load(Ordering::Relaxed) {
                if start.elapsed() >= timeout {
                    c2.store(true, Ordering::Relaxed);
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let r = Self::with_model(&self.slot, &self.model_dir, &self.cfg, |m| {
            Ok((m.synthesize(&req, &cancel)?, m.sample_rate()))
        });
        done.store(true, Ordering::Relaxed);
        let (samples, sr) = r?;
        if cancel.load(Ordering::Relaxed) {
            return Err(format!("speech synthesis timed out after {}s", timeout.as_secs()));
        }
        speech::wav::write(dest, &samples, sr).map_err(|e| format!("{}: {e}", dest.display()))
    }

    pub(crate) fn is_speaking(&mut self) -> bool {
        match &self.job {
            Some(j) if !j.handle.is_finished() => true,
            Some(_) => {
                if let Some(j) = self.job.take() {
                    let _ = j.handle.join();
                }
                false
            }
            None => false,
        }
    }

    pub(crate) fn stop(&mut self) {
        if let Some(j) = self.job.take() {
            j.cancel.store(true, Ordering::Relaxed);
            if let Some(mut child) = lock(&j.player).take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            // The worker notices the flag between flow steps; it is not
            // joined here so stop never blocks the editor.
        }
    }
}

impl Drop for LocalEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Play `wav` with the platform player; returns when playback ends or
/// `cancel` is raised.
fn play(wav: &Path, custom: Option<&str>, cancel: &AtomicBool, slot: &Mutex<Option<Child>>) -> Result<(), String> {
    let platform = super::piper::binary::Platform::detect().map_err(|e| e.to_user_message())?;
    let child = super::piper::synth::spawn_playback(custom, wav, platform).map_err(|e| e.to_user_message())?;
    *lock(slot) = Some(child);
    loop {
        if cancel.load(Ordering::Relaxed) {
            if let Some(mut c) = lock(slot).take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Ok(());
        }
        {
            let mut g = lock(slot);
            match g.as_mut().map(|c| c.try_wait()) {
                Some(Ok(None)) => {}
                Some(Ok(Some(_))) | Some(Err(_)) | None => {
                    g.take();
                    return Ok(());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Unload the model once it has been idle for `idle`; exits with the engine.
fn spawn_janitor(slot: Weak<Mutex<Slot>>, idle: Duration) {
    let tick = (idle / 4).clamp(Duration::from_millis(50), Duration::from_secs(15));
    let _ = std::thread::Builder::new().name("inkhaven-speech-idle".into()).spawn(move || loop {
        std::thread::sleep(tick);
        let Some(slot) = slot.upgrade() else { return };
        // try_lock: a speaking worker holds the lock, which means "in use".
        let Ok(mut g) = slot.try_lock() else { continue };
        if g.last_used.is_some_and(|t| t.elapsed() >= idle) {
            g.model = None;
            g.last_used = None;
            g.janitor = false;
            tracing::debug!(target: "inkhaven::tts", "local speech model unloaded after {}s idle", idle.as_secs());
            return;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_reports_the_missing_model_and_the_install_command() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = TtsConfig::default();
        cfg.local.model_dir = Some(d.path().to_string_lossy().into_owned());
        let err = LocalEngine::new(&cfg).unwrap_err();
        assert!(err.contains("tts model install"), "{err}");
        assert!(err.contains("vocoder.onnx"), "{err}");
    }

    #[test]
    fn janitor_unloads_after_idle_and_exits_with_the_engine() {
        let slot = Arc::new(Mutex::new(Slot { model: None, last_used: Some(Instant::now()), janitor: true }));
        spawn_janitor(Arc::downgrade(&slot), Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(400));
        let g = lock(&slot);
        assert!(g.last_used.is_none() && !g.janitor);
    }

    /// `INKHAVEN_SPEECH_MODEL_DIR=… cargo test --bin inkhaven local_tts -- --ignored`
    #[test]
    #[ignore]
    fn real_model_writes_a_wav_and_unloads_when_idle() {
        let dir = std::env::var("INKHAVEN_SPEECH_MODEL_DIR").expect("set INKHAVEN_SPEECH_MODEL_DIR");
        let mut cfg = TtsConfig::default();
        cfg.local.model_dir = Some(dir);
        cfg.local.idle_unload_secs = 1;
        let mut e = LocalEngine::new(&cfg).unwrap();
        assert!(!e.is_loaded());
        let out = tempfile::tempdir().unwrap();
        let dest = out.path().join("a.wav");
        let n = e
            .speak_to_file_blocking("Река течёт медленно.", "M1", Some(180), &dest, Duration::from_secs(60))
            .unwrap();
        assert!(n > 44_100, "{n} bytes");
        assert!(e.is_loaded());
        std::thread::sleep(Duration::from_millis(2_500));
        assert!(!e.is_loaded(), "model should unload after the idle period");
    }
}
