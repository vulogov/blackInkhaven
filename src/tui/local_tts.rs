//! 3.28 VL-A — the `local` TTS backend: Supertonic 3 in process
//! (`crate::speech`).
//!
//! * The model loads lazily on the first speak and is dropped after
//!   `editor.tts.local.idle_unload_secs` without use, so a session that never
//!   speaks never pays the ~600 MB.
//! * `speak` returns at once.  3.28 VL-C: the text is split into sentences; a
//!   generator thread synthesises them in order (the one being listened to
//!   first) while a player thread plays them through rodio, so the first
//!   sentence starts as soon as it is ready and the listener never waits
//!   again.  [`LocalEngine::skip`] moves by sentence, replaying audio already
//!   made.  An explicit `tts.play_command` keeps the old path: synthesise the
//!   whole text, write a WAV, run the command.
//! * With no audio output device, speech fails with a clear message instead
//!   of silence (`take_last_error`).
//! * `stop` cancels synthesis between flow steps and ends playback.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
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
    /// Sentence streaming state (None on the `play_command` path).
    stream: Option<Arc<Stream>>,
}

/// 3.28 VL-D — one unit of speech: a sentence, or the part of one in a
/// single language, with its voice.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Piece {
    pub(crate) text: String,
    pub(crate) lang: &'static str,
    pub(crate) voice: &'static str,
    /// A pause follows (the piece ends a sentence).
    pub(crate) gap: bool,
}

/// The pieces of `text`: cut at its language switches (3.28 VL-D; untagged
/// text is detected), then into sentences. `voice` is the explicit choice
/// ("" lets the text's language choose). One narrator reads the whole text:
/// the voice is the base language's (the first part's), and a foreign span
/// changes only the language.
pub(crate) fn pieces(text: &str, voice: &str, cfg: &LocalTtsConfig) -> Vec<Piece> {
    let default = speech::detect_lang(&speech::strip_lang_tags(text), &cfg.fallback_language);
    let model_lang = |l: &str| -> &'static str { speech::text::MODEL_LANGS.iter().copied().find(|m| *m == l).unwrap_or(default) };
    let parts = speech::split_lang(text, default);
    let base = parts.first().map_or(default, |(l, _)| model_lang(l));
    let voice = speech::voice_for(voice, base, &cfg.voices);
    let mut out = Vec::new();
    for (lang, part) in parts {
        let lang = model_lang(&lang);
        for sentence in speech::text::sentences(&part) {
            let ends = sentence.trim_end().trim_end_matches(['"', '\'', '»', '”', ')']).ends_with(['.', '!', '?', '…', ';', ':']);
            out.push(Piece { text: sentence, lang, voice, gap: ends });
        }
    }
    out
}

/// Synthesise `pieces` in order into one buffer, with the pause after each
/// sentence but the last.
fn synthesize_all(
    m: &mut model::Model,
    pieces: &[Piece],
    (dir, cfg): (&Path, &LocalTtsConfig),
    speed: f32,
    cancel: &AtomicBool,
) -> Result<Vec<f32>, String> {
    let gap = vec![0.0f32; model::pause_samples(cfg.pause_secs, m.sample_rate())];
    let mut all = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let text = for_model(dir, cfg, &p.text, p.lang);
        let req = model::Request { text: &text, lang: p.lang, voice: p.voice, speed, steps: cfg.steps, pause_secs: cfg.pause_secs };
        all.extend(m.synthesize(&req, cancel)?);
        if p.gap && i + 1 < pieces.len() {
            all.extend_from_slice(&gap);
        }
    }
    Ok(all)
}

/// 3.28 audit P1 — a whole text to one WAV file, runnable on any thread.
pub(crate) struct FileJob {
    slot: Arc<Mutex<Slot>>,
    dir: PathBuf,
    cfg: LocalTtsConfig,
    parts: Vec<Piece>,
    speed: f32,
}

impl FileJob {
    /// Synthesise and write `dest` (its directory is created); the bytes
    /// written. `cancel` stops between sentences.
    pub(crate) fn run(self, dest: &Path, cancel: &AtomicBool) -> Result<u64, String> {
        let FileJob { slot, dir, cfg, parts, speed } = self;
        let (samples, sr) = LocalEngine::with_model(&slot, &dir, &cfg, |m| {
            Ok((synthesize_all(m, &parts, (&dir, &cfg), speed, cancel)?, m.sample_rate()))
        })?;
        if cancel.load(Ordering::Relaxed) {
            return Err("speech synthesis was cancelled".into());
        }
        // 3.28 audit C4 — `audio/` does not exist on a fresh project.
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        speech::wav::write(dest, &samples, sr).map_err(|e| format!("{}: {e}", dest.display()))
    }
}

/// Shared between the generator and the player of one `speak`.
#[derive(Debug)]
struct Stream {
    sentences: Vec<Piece>,
    audio: Mutex<Vec<Option<Arc<Vec<f32>>>>>,
    ready: Condvar,
    /// The sentence being played (the generator works from here first).
    current: AtomicUsize,
    /// Pending skip, in sentences (+ forward, − back).
    skip: AtomicI64,
    sample_rate: AtomicU32,
    /// The generator has stopped (finished, failed or cancelled).
    gen_done: AtomicBool,
}

impl Stream {
    fn new(sentences: Vec<Piece>) -> Self {
        let n = sentences.len();
        Self {
            sentences,
            audio: Mutex::new(vec![None; n]),
            ready: Condvar::new(),
            current: AtomicUsize::new(0),
            skip: AtomicI64::new(0),
            sample_rate: AtomicU32::new(0),
            gen_done: AtomicBool::new(false),
        }
    }

    /// The next sentence to synthesise: the first missing one from the
    /// current position, then any earlier one (for skipping back).
    fn next_missing(&self) -> Option<usize> {
        let a = lock(&self.audio);
        let cur = self.current.load(Ordering::Relaxed).min(a.len());
        (cur..a.len()).chain(0..cur).find(|&i| a[i].is_none())
    }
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
        speech::stress::remember_dir(&dir);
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
        if self.play_command.is_some() {
            return self.speak_via_command(text, voice, rate_wpm);
        }
        let speed = speech::speed_from_wpm(rate_wpm);
        let (steps, pause) = (self.cfg.steps, self.cfg.pause_secs);
        let stream = Arc::new(Stream::new(pieces(text, voice, &self.cfg)));
        let cancel = Arc::new(AtomicBool::new(false));

        // Generator: holds the model while it works through the sentences.
        let (slot, dir, cfg, errors) =
            (self.slot.clone(), self.model_dir.clone(), self.cfg.clone(), self.last_error.clone());
        let (gs, gc) = (stream.clone(), cancel.clone());
        std::thread::Builder::new()
            .name("inkhaven-speech-gen".into())
            .spawn(move || {
                // 3.28 audit C5 — a panic here must still end the session
                // (gen_done + cancel below), or the player waits forever.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Self::with_model(&slot, &dir, &cfg, |m| {
                    gs.sample_rate.store(m.sample_rate(), Ordering::Relaxed);
                    let gap = vec![0.0f32; model::pause_samples(pause, m.sample_rate())];
                    while let Some(i) = gs.next_missing() {
                        if gc.load(Ordering::Relaxed) {
                            break;
                        }
                        let piece = &gs.sentences[i];
                        let text = for_model(&dir, &cfg, &piece.text, piece.lang);
                        let req = model::Request {
                            text: &text,
                            lang: piece.lang,
                            voice: piece.voice,
                            speed,
                            steps,
                            pause_secs: pause,
                        };
                        let mut samples = m.synthesize(&req, &gc)?;
                        if gc.load(Ordering::Relaxed) {
                            break;
                        }
                        if piece.gap && i + 1 < gs.sentences.len() {
                            samples.extend_from_slice(&gap);
                        }
                        lock(&gs.audio)[i] = Some(Arc::new(samples));
                        gs.ready.notify_all();
                    }
                    Ok(())
                })))
                .unwrap_or_else(|p| Err(format!("speech synthesis panicked: {}", panic_text(&*p))));
                if let Err(e) = r {
                    tracing::warn!(target: "inkhaven::tts", "local speech failed: {e}");
                    *lock(&errors) = Some(e);
                    gc.store(true, Ordering::Relaxed);
                }
                gs.gen_done.store(true, Ordering::Relaxed);
                gs.ready.notify_all();
            })
            .map_err(|e| format!("cannot start the speech thread: {e}"))?;

        // Player: owns the (non-Send) rodio output stream.
        let (ps, pc, errors) = (stream.clone(), cancel.clone(), self.last_error.clone());
        let handle = std::thread::Builder::new()
            .name("inkhaven-speech-play".into())
            .spawn(move || {
                if let Err(e) = play_stream(&ps, &pc) {
                    tracing::warn!(target: "inkhaven::tts", "local speech playback failed: {e}");
                    lock(&errors).get_or_insert(e);
                }
                // Whatever ended playback ends synthesis too.
                pc.store(true, Ordering::Relaxed);
            })
            .map_err(|e| format!("cannot start the playback thread: {e}"))?;
        self.job = Some(Job { cancel, player: Arc::new(Mutex::new(None)), handle, stream: Some(stream) });
        Ok(())
    }

    /// Skip `delta` sentences (+1 next, −1 previous) in the current
    /// read-aloud.  Returns false when nothing skippable is playing.
    pub(crate) fn skip(&mut self, delta: i64) -> bool {
        match self.job.as_ref().and_then(|j| j.stream.as_ref()) {
            Some(st) if !self.job.as_ref().is_some_and(|j| j.handle.is_finished()) => {
                st.skip.fetch_add(delta, Ordering::Relaxed);
                st.ready.notify_all();
                true
            }
            _ => false,
        }
    }

    /// `(sentence being read, 1-based; total)` while streaming.
    pub(crate) fn progress(&self) -> Option<(usize, usize)> {
        let st = self.job.as_ref()?.stream.as_ref()?;
        let n = st.sentences.len();
        (n > 0).then(|| ((st.current.load(Ordering::Relaxed) + 1).min(n), n))
    }

    /// The `tts.play_command` path: whole text → WAV → external player.
    fn speak_via_command(&mut self, text: &str, voice: &str, rate_wpm: Option<u16>) -> Result<(), String> {
        let speed = speech::speed_from_wpm(rate_wpm);
        let parts = pieces(text, voice, &self.cfg);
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
                    let (samples, sr) = Self::with_model(&slot, &dir, &cfg, |m| {
                        Ok((synthesize_all(m, &parts, (&dir, &cfg), speed, &c2)?, m.sample_rate()))
                    })?;
                    if c2.load(Ordering::Relaxed) || samples.is_empty() {
                        return Ok(());
                    }
                    // 3.28 audit S5 — a name nobody else holds (create_new).
                    let mut attempt = 0;
                    let wav = loop {
                        let wav = std::env::temp_dir().join(format!(
                            "inkhaven-speech-{}-{}.wav",
                            std::process::id(),
                            NONCE.fetch_add(1, Ordering::Relaxed)
                        ));
                        match speech::wav::write_new(&wav, &samples, sr) {
                            Ok(_) => break wav,
                            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 16 => attempt += 1,
                            Err(e) => return Err(format!("{}: {e}", wav.display())),
                        }
                    };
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
        self.job = Some(Job { cancel, player, handle, stream: None });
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
        let parts = pieces(text, voice, &self.cfg);
        let speed = speech::speed_from_wpm(rate_wpm);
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
        let job = FileJob { slot: self.slot.clone(), dir: self.model_dir.clone(), cfg: self.cfg.clone(), parts, speed };
        let r = job.run(dest, &cancel);
        done.store(true, Ordering::Relaxed);
        if cancel.load(Ordering::Relaxed) {
            return Err(format!("speech synthesis timed out after {}s", timeout.as_secs()));
        }
        r
    }

    /// 3.28 audit P1 — the same file synthesis, packed up to run on another
    /// thread (the editor's save-as-audio), with no timeout of its own.
    pub(crate) fn file_job(&self, text: &str, voice: &str, rate_wpm: Option<u16>) -> FileJob {
        FileJob {
            slot: self.slot.clone(),
            dir: self.model_dir.clone(),
            cfg: self.cfg.clone(),
            parts: pieces(text, voice, &self.cfg),
            speed: speech::speed_from_wpm(rate_wpm),
        }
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

/// The rodio player loop for one streamed read-aloud.
fn play_stream(st: &Stream, cancel: &AtomicBool) -> Result<(), String> {
    use rodio::{buffer::SamplesBuffer, OutputStream, Sink};
    let n = st.sentences.len();
    if n == 0 {
        return Ok(());
    }
    let (_out, handle) = OutputStream::try_default().map_err(|e| {
        format!(
            "no audio output device ({e}). Speech cannot play here; set \
             `editor.tts.play_command`, or write a file with `inkhaven tts test -o out.wav`"
        )
    })?;
    let sink = Sink::try_new(&handle).map_err(|e| format!("audio output: {e}"))?;
    let mut i: usize = 0;
    'sentences: while i < n {
        st.current.store(i, Ordering::Relaxed);
        // Wait for sentence i (the generator is told to make it next).
        let samples = {
            let mut a = lock(&st.audio);
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let d = st.skip.swap(0, Ordering::Relaxed);
                if d != 0 {
                    drop(a);
                    match step(i, d, n) {
                        Some(j) => {
                            i = j;
                            continue 'sentences;
                        }
                        None => return Ok(()),
                    }
                }
                if let Some(s) = a[i].clone() {
                    break s;
                }
                if st.gen_done.load(Ordering::Relaxed) {
                    return Ok(()); // the generator stopped (its error is recorded)
                }
                a = st.ready.wait_timeout(a, Duration::from_millis(50)).map(|(g, _)| g).unwrap_or_else(|p| p.into_inner().0);
            }
        };
        let sr = st.sample_rate.load(Ordering::Relaxed).max(1);
        sink.append(SamplesBuffer::new(1, sr, (*samples).clone()));
        sink.play();
        loop {
            if cancel.load(Ordering::Relaxed) {
                sink.stop();
                return Ok(());
            }
            let d = st.skip.swap(0, Ordering::Relaxed);
            if d != 0 {
                sink.skip_one();
                match step(i, d, n) {
                    Some(j) => {
                        i = j;
                        continue 'sentences;
                    }
                    None => {
                        sink.stop();
                        return Ok(());
                    }
                }
            }
            if sink.empty() {
                i += 1;
                continue 'sentences;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

/// Sentence `i` moved by `d` among `n`: before the first clamps to the first,
/// past the last ends the read-aloud (`None`).
fn step(i: usize, d: i64, n: usize) -> Option<usize> {
    let j = i as i64 + d;
    if j >= n as i64 {
        None
    } else {
        Some(j.max(0) as usize)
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

/// 3.28 VL-E — the text as the model should read it: Russian gets its stress
/// marks from the dictionary installed beside the model (when there is one
/// and `editor.tts.local.russian_stress` is on). Runs on the synthesis
/// thread, since the first use may compile the dictionary.
pub(crate) fn for_model<'a>(dir: &Path, cfg: &LocalTtsConfig, text: &'a str, lang: &str) -> std::borrow::Cow<'a, str> {
    if lang != "ru" || !cfg.russian_stress {
        return std::borrow::Cow::Borrowed(text);
    }
    match speech::stress::shared(dir) {
        Some(s) => std::borrow::Cow::Owned(speech::phonetic::prepare_ru(&s, text, cfg.russian_phonetic)),
        None => std::borrow::Cow::Borrowed(text),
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


/// The message of a caught panic.
fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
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
    fn skipping_clamps_at_the_start_and_ends_past_the_last() {
        assert_eq!(step(0, -1, 3), Some(0));
        assert_eq!(step(1, -5, 3), Some(0));
        assert_eq!(step(1, 1, 3), Some(2));
        assert_eq!(step(2, 1, 3), None);
    }

    #[test]
    fn the_generator_works_from_the_listening_position_first() {
        let p = |t: &str| Piece { text: t.into(), lang: "en", voice: "F1", gap: true };
        let st = Stream::new(vec![p("a"), p("b"), p("c"), p("d")]);
        assert_eq!(st.next_missing(), Some(0));
        st.current.store(2, Ordering::Relaxed);
        assert_eq!(st.next_missing(), Some(2));
        lock(&st.audio)[2] = Some(Arc::new(vec![]));
        lock(&st.audio)[3] = Some(Arc::new(vec![]));
        assert_eq!(st.next_missing(), Some(0), "then the skipped-over ones, for going back");
        for a in lock(&st.audio).iter_mut() {
            *a = Some(Arc::new(vec![]));
        }
        assert_eq!(st.next_missing(), None);
    }

    #[test]
    fn pieces_follow_the_language_switches_and_pick_a_voice_per_language() {
        let cfg = LocalTtsConfig::default();
        let t = format!(
            "{}Он сказал {}Guten Tag{} и ушёл. Потом пошёл дождь.",
            speech::lang_tag("ru"),
            speech::lang_tag("de"),
            speech::lang_tag("ru")
        );
        let got: Vec<(String, &str, &str, bool)> =
            pieces(&t, "", &cfg).into_iter().map(|p| (p.text, p.lang, p.voice, p.gap)).collect();
        assert_eq!(
            got,
            vec![
                ("Он сказал".to_string(), "ru", "M1", false),
                ("Guten Tag".to_string(), "de", "M1", false),
                ("и ушёл.".to_string(), "ru", "M1", true),
                ("Потом пошёл дождь.".to_string(), "ru", "M1", true),
            ]
        );
        // An explicit preset is used for every language.
        assert!(pieces(&t, "m3", &cfg).iter().all(|p| p.voice == "M3"));
        // English prose: F1 reads it, a Russian span included.
        let t = format!("{}He said {}Добрый день{} and left.", speech::lang_tag("en"), speech::lang_tag("ru"), speech::lang_tag("en"));
        assert!(pieces(&t, "", &cfg).iter().all(|p| p.voice == "F1"));
        // Untagged text is detected.
        let p = pieces("The river ran low all summer long.", "", &cfg);
        assert_eq!((p[0].lang, p[0].voice), ("en", "F1"));
    }

    #[test]
    fn janitor_unloads_after_idle_and_exits_with_the_engine() {
        let slot = Arc::new(Mutex::new(Slot { model: None, last_used: Some(Instant::now()), janitor: true }));
        spawn_janitor(Arc::downgrade(&slot), Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(400));
        let g = lock(&slot);
        assert!(g.last_used.is_none() && !g.janitor);
    }

    /// Plays through the default output device (audible).
    /// `INKHAVEN_SPEECH_MODEL_DIR=… cargo test --bin inkhaven real_model_streams -- --ignored`
    #[test]
    #[ignore]
    fn real_model_streams_and_skips_by_sentence() {
        let dir = std::env::var("INKHAVEN_SPEECH_MODEL_DIR").expect("set INKHAVEN_SPEECH_MODEL_DIR");
        let mut cfg = TtsConfig::default();
        cfg.local.model_dir = Some(dir);
        let mut e = LocalEngine::new(&cfg).unwrap();
        let t0 = Instant::now();
        e.speak("First sentence. Second sentence. Third sentence. Fourth sentence.", "F1", Some(180)).unwrap();
        assert_eq!(e.progress(), Some((1, 4)));
        // Wait until the first sentence is audible (generator produced it).
        while e.job.as_ref().unwrap().stream.as_ref().unwrap().audio.lock().unwrap()[0].is_none() {
            assert!(t0.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(10));
        }
        let first_audio = t0.elapsed();
        assert!(e.skip(1));
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(e.progress(), Some((2, 4)));
        assert!(e.skip(-1));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(e.progress(), Some((1, 4)));
        assert!(e.skip(10), "past the end finishes");
        let t1 = Instant::now();
        while e.is_speaking() {
            assert!(t1.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(e.take_last_error().is_none(), "{:?}", e.take_last_error());
        eprintln!("first sentence ready after {first_audio:?}");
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
