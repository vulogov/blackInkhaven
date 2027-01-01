//! 3.28 VL-J — `inkhaven tts convert`: a TXT or EPUB file read aloud into
//! WAV files by the local voice.
//!
//! Each chapter goes through the VL-F read-aloud builder (so markup,
//! footnotes and page furniture are not read out) in its language, then
//! sentence by sentence through the model, with the Russian stress and
//! phonetic passes; the audio streams to a `.part` file renamed when the
//! chapter is done, so memory stays flat and `--resume` can keep every
//! finished chapter.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{anyhow, bail, Result};

use crate::speech::convert::{self, Chapter};
use crate::speech::mp3::{Settings as Mp3Settings, Tags};

pub struct Args {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub lang: Option<String>,
    pub voice: Option<String>,
    pub format: String,
    pub single: bool,
    pub split: bool,
    pub split_regex: Option<String>,
    pub resume: bool,
    pub dry_run: bool,
    pub rate: Option<u16>,
    /// 3.28 VL-K — MP3 CBR bitrate.
    pub bitrate: Option<u32>,
    /// 3.28 VL-K — MP3 VBR quality 0–9.
    pub vbr: Option<u8>,
}

/// A chapter ready to synthesise.
struct Planned {
    title: String,
    lang: &'static str,
    /// The read-aloud text, with language tags.
    text: String,
    words: usize,
}

/// Silence between chapters in a `--single` file.
const CHAPTER_PAUSE_SECS: f32 = 1.5;

pub fn run(project: &Path, a: &Args) -> Result<()> {
    let cfg = super::tts::load_config(project);
    let local = &cfg.editor.tts.local;
    let (ext, mp3) = match a.format.trim().to_lowercase().as_str() {
        "wav" => {
            if a.bitrate.is_some() || a.vbr.is_some() {
                bail!("--bitrate and --vbr are for --format mp3");
            }
            ("wav", None)
        }
        "mp3" => ("mp3", Some(Mp3Settings::parse(a.bitrate, a.vbr).map_err(|e| anyhow!(e))?)),
        f => bail!("unknown --format {f:?}: use wav or mp3"),
    };
    let forced = match a.lang.as_deref().map(|l| l.trim().to_lowercase()) {
        None => None,
        Some(l) => Some(
            crate::speech::BOOK_LANGS
                .iter()
                .copied()
                .find(|b| *b == l)
                .ok_or_else(|| anyhow!("--lang {l:?}: use one of {}", crate::speech::BOOK_LANGS.join(", ")))?,
        ),
    };
    let voice = match a.voice.as_deref() {
        None => String::new(),
        Some(v) => crate::speech::preset(v)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("--voice {v:?}: use a preset ({})", crate::speech::PRESET_VOICES.join(", ")))?,
    };

    // 1. The chapters.
    let in_ext = a.input.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let stem = a.input.file_stem().and_then(|s| s.to_str()).unwrap_or("audio").to_string();
    let (book_title, author, chapters, many) = match in_ext.as_str() {
        "epub" => {
            if a.split || a.split_regex.is_some() {
                bail!("--split is for TXT files; an EPUB is split by its chapters");
            }
            let book = convert::epub_chapters(&a.input)?;
            let title = if book.title.trim().is_empty() { stem.clone() } else { book.title };
            (title, book.author, book.chapters, !a.single)
        }
        "txt" | "text" | "md" => {
            if a.single {
                bail!("--single is for EPUB files; a TXT file is one file unless --split");
            }
            // 3.28 audit P5 — a text file is read whole; refuse a huge one.
            let len = std::fs::metadata(&a.input).map_err(|e| anyhow!("{}: {e}", a.input.display()))?.len();
            if len > MAX_TXT_BYTES {
                bail!("{}: {} is larger than the {} MiB a text file may be", a.input.display(), mb(len), MAX_TXT_BYTES >> 20);
            }
            let bytes = std::fs::read(&a.input).map_err(|e| anyhow!("{}: {e}", a.input.display()))?;
            let (text, encoding) = convert::decode_text(&bytes);
            drop(bytes);
            if encoding != "UTF-8" {
                println!("encoding: {encoding}");
            }
            let split = (a.split || a.split_regex.is_some())
                .then(|| convert::split_regex(a.split_regex.as_deref()))
                .transpose()?;
            let many = split.is_some();
            (stem.clone(), None, convert::text_chapters(&text, &stem, split.as_ref()), many)
        }
        _ => bail!("{}: give a .txt or .epub file", a.input.display()),
    };

    // 2. Their language and read-aloud text. A chapter too short to tell
    //    takes the book's language.
    let sample: String = chapters.iter().flat_map(|c| c.body.chars().take(4_000)).take(40_000).collect();
    let book_lang = match forced {
        Some(l) => l,
        None => match convert::detect(&sample) {
            Ok(Some(l)) => l,
            Ok(None) => crate::speech::BOOK_LANGS
                .iter()
                .copied()
                .find(|b| *b == local.fallback_language)
                .unwrap_or("en"),
            Err(other) => bail!(
                "the text looks like {other}, which the voice does not read; give --lang (en, ru, de, fr, es) to read it anyway"
            ),
        },
    };
    let mut planned: Vec<Planned> = Vec::new();
    let mut skipped = 0usize;
    for Chapter { title, body } in chapters {
        if convert::is_front_matter(&title) {
            skipped += 1;
            continue;
        }
        let lang = match forced {
            Some(l) => l,
            None => match convert::detect(&body) {
                Ok(Some(l)) => l,
                Ok(None) => book_lang,
                Err(other) => bail!(
                    "chapter {title:?} looks like {other}, which the voice does not read; give --lang (en, ru, de, fr, es)"
                ),
            },
        };
        let opts = crate::speech::aloud::Options {
            lang: Some(lang),
            fallback_lang: lang,
            citations: crate::speech::aloud::Citations::Silent,
            expand: true,
            segments: true,
            say: None,
        };
        let text = crate::speech::aloud::build(&body, &opts, None).text;
        let words = convert::word_count(&text);
        if words == 0 {
            skipped += 1;
            continue;
        }
        planned.push(Planned { title, lang, text, words });
    }
    if planned.is_empty() {
        bail!("{}: nothing to read", a.input.display());
    }

    // 3. Where the audio goes.
    let total = planned.len();
    let targets: Vec<PathBuf> = if many {
        let dir = a.output.clone().unwrap_or_else(|| a.input.with_file_name(&stem));
        if dir.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("mp3")) {
            bail!("{}: one file per chapter needs a directory for -o (or use --single)", dir.display());
        }
        planned.iter().enumerate().map(|(i, p)| dir.join(convert::file_name(i + 1, total, &p.title, ext))).collect()
    } else {
        let file = a.output.clone().unwrap_or_else(|| a.input.with_extension(ext));
        let file = if file.is_dir() { file.join(format!("{stem}.{ext}")) } else { file };
        vec![file]
    };
    // 3.28 audit C13 — never write over the input.
    if targets.iter().any(|t| same_file(t, &a.input)) {
        bail!("{}: the output would replace the input; give another -o", a.input.display());
    }
    // 3.28 audit C14 — --resume keeps finished chapter files; one file has
    // nothing to keep.
    if a.resume && !many {
        bail!("--resume keeps finished chapter files, so it needs one file per chapter (an EPUB without --single, or a TXT with --split)");
    }
    let speed = crate::speech::speed_from_wpm(a.rate);
    let voice_of = |lang: &str| crate::speech::voice_for(&voice, lang, &local.voices).to_string();

    // 4. The plan.
    let words: usize = planned.iter().map(|p| p.words).sum();
    println!("book:     {book_title}");
    println!(
        "chapters: {total}{}",
        if skipped > 0 { format!(" ({skipped} without text skipped)") } else { String::new() }
    );
    for (i, p) in planned.iter().enumerate() {
        let to = if many { targets[i].file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default() } else { String::new() };
        println!(
            "  {:>3}. [{} · {}] {} — {} words, ~{:.0} min{}",
            i + 1,
            p.lang,
            voice_of(p.lang),
            p.title,
            p.words,
            convert::estimated_minutes(p.words, speed).max(1.0),
            if to.is_empty() { String::new() } else { format!(" → {to}") }
        );
    }
    println!("total:    {words} words, ~{}", hours(convert::estimated_minutes(words, speed)));
    if let Some(m) = mp3 {
        println!("format:   MP3, {}", m.label());
    }
    // 3.28 audit C9 — a single WAV holds about 13 hours; say so before
    // hours of synthesis, not after.
    if !many && mp3.is_none() && convert::estimated_minutes(words, speed) > WAV_MAX_MINUTES {
        let msg = format!(
            "~{} is more than one WAV file can hold (about 13 hours); use --format mp3, or drop --single for one file per chapter",
            hours(convert::estimated_minutes(words, speed))
        );
        if !a.dry_run {
            bail!(msg);
        }
        println!("warning:  {msg}");
    }
    if a.dry_run {
        if !many {
            println!("output:   {}", targets[0].display());
        }
        return Ok(());
    }

    // 5. Synthesis.
    let dir = crate::speech::model_dir(local.model_dir.as_deref())
        .ok_or_else(|| anyhow!("no per-user data directory for the speech model"))?;
    let missing = crate::speech::missing_files(&dir);
    if !missing.is_empty() {
        bail!(
            "the {} voice model is not installed in {} (missing {}); run `inkhaven tts model install`",
            crate::speech::MODEL_NAME,
            dir.display(),
            missing.join(", ")
        );
    }
    if many {
        let d = targets[0].parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(d).map_err(|e| anyhow!("{}: {e}", d.display()))?;
    } else if let Some(d) = targets[0].parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).map_err(|e| anyhow!("{}: {e}", d.display()))?;
    }
    crate::speech::stress::remember_dir(&dir);
    let started = Instant::now();
    eprint!("loading the voice model ... ");
    let mut model = crate::speech::model::Model::load(&dir, local.threads).map_err(|e| anyhow!(e))?;
    eprintln!("{:.1}s", started.elapsed().as_secs_f32());
    let sr = model.sample_rate();
    let cancel = AtomicBool::new(false);
    let gap = vec![0.0f32; crate::speech::model::pause_samples(local.pause_secs, sr)];
    let chapter_gap = vec![0.0f32; (CHAPTER_PAUSE_SECS * sr as f32) as usize];

    let mut progress = Progress::new(planned.iter().map(|p| p.text.chars().count()).sum());
    let mut written: Vec<(PathBuf, u64, f64)> = Vec::new();
    let mut kept = 0usize;
    let mut single: Option<(Sink, PathBuf)> = None;
    // 3.28 audit C14 — an error leaves no `.part` behind.
    let mut single_guard = PartGuard(None);
    let voices: std::collections::BTreeSet<String> = planned.iter().map(|p| voice_of(p.lang)).collect();
    let credit = crate::speech::mp3::voice_credit(&voices.iter().cloned().collect::<Vec<_>>().join(", "));
    let tags_for = |i: usize, p: &Planned| Tags {
        title: Some(if many { p.title.clone() } else { book_title.clone() }),
        album: Some(book_title.clone()),
        artist: author.clone(),
        track: many.then_some((i as u32 + 1, total as u32)),
        comment: Some(if many { crate::speech::mp3::voice_credit(&voice_of(p.lang)) } else { credit.clone() }),
    };
    for (i, p) in planned.iter().enumerate() {
        let target = &targets[if many { i } else { 0 }];
        if many && a.resume && target.is_file() {
            kept += 1;
            progress.skip(p.text.chars().count());
            continue;
        }
        let part = part_path(target);
        let mut writer = match (many, single.take()) {
            (false, Some((w, path))) => {
                single = None;
                let mut w = w;
                w.write(&chapter_gap).map_err(|e| anyhow!("{}: {e}", path.display()))?;
                w
            }
            _ => Sink::create(&part, sr, mp3, &tags_for(i, p)).map_err(|e| anyhow!("{}: {e}", part.display()))?,
        };
        // One guard per chapter file; the single file's lives across the loop.
        let mut guard = PartGuard(many.then(|| part.clone()));
        if !many && single_guard.0.is_none() {
            single_guard.0 = Some(part.clone());
        }
        let pieces = crate::tui::local_tts::pieces(&p.text, &voice, local);
        let n = pieces.len();
        for (k, piece) in pieces.iter().enumerate() {
            progress.show(i + 1, total, &p.title, k + 1, n);
            let text = crate::tui::local_tts::for_model(&dir, local, &piece.text, piece.lang);
            let req = crate::speech::model::Request {
                text: &text,
                lang: piece.lang,
                voice: piece.voice,
                speed,
                steps: local.steps,
                pause_secs: local.pause_secs,
            };
            let audio = model.synthesize(&req, &cancel).map_err(|e| anyhow!("{}: {e}", p.title))?;
            writer.write(&audio).map_err(|e| anyhow!("{}: {e}", part.display()))?;
            if piece.gap && k + 1 < n {
                writer.write(&gap).map_err(|e| anyhow!("{}: {e}", part.display()))?;
            }
            progress.done(piece.text.chars().count());
        }
        if many {
            let secs = writer.samples() as f64 / f64::from(sr);
            let bytes = writer.finish(sr, &tags_for(i, p)).map_err(|e| anyhow!("{}: {e}", part.display()))?;
            std::fs::rename(&part, target).map_err(|e| anyhow!("{}: {e}", target.display()))?;
            guard.0 = None;
            written.push((target.clone(), bytes, secs));
        } else {
            single = Some((writer, part));
        }
    }
    if let Some((w, part)) = single {
        let secs = w.samples() as f64 / f64::from(sr);
        let bytes = w.finish(sr, &tags_for(0, &planned[0])).map_err(|e| anyhow!("{}: {e}", part.display()))?;
        std::fs::rename(&part, &targets[0]).map_err(|e| anyhow!("{}: {e}", targets[0].display()))?;
        single_guard.0 = None;
        written.push((targets[0].clone(), bytes, secs));
    }
    progress.clear();

    // 6. The summary names the synthetic voice (D9).
    let audio: f64 = written.iter().map(|w| w.2).sum();
    for (path, bytes, secs) in &written {
        println!("wrote:    {} ({}, {})", path.display(), mb(*bytes), clock(*secs));
    }
    if kept > 0 {
        println!("kept:     {kept} chapter file(s) already written (--resume)");
    }
    println!(
        "voice:    {}, voice {} — synthetic speech",
        crate::speech::MODEL_NAME,
        voices.into_iter().collect::<Vec<_>>().join(", ")
    );
    println!("audio:    {} in {}", clock(audio), clock(started.elapsed().as_secs_f64()));
    Ok(())
}

/// 3.28 VL-K — `inkhaven tts encode`: WAV files into MP3, in process.
/// A file's own `LIST INFO` tags (as `tts convert` writes them) come
/// first; a name like `03 - Title.wav` gives the title and track, and the
/// directory the album.
pub fn encode(input: &Path, output: Option<&Path>, bitrate: Option<u32>, vbr: Option<u8>) -> Result<()> {
    let settings = Mp3Settings::parse(bitrate, vbr).map_err(|e| anyhow!(e))?;
    let is_wav = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    let (sources, dir_input) = if input.is_dir() {
        let mut v: Vec<PathBuf> = std::fs::read_dir(input)
            .map_err(|e| anyhow!("{}: {e}", input.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && is_wav(p))
            .collect();
        v.sort();
        if v.is_empty() {
            bail!("{}: no .wav files", input.display());
        }
        (v, true)
    } else if input.is_file() {
        (vec![input.to_path_buf()], false)
    } else {
        bail!("{}: no such file or directory", input.display());
    };
    let targets: Vec<PathBuf> = match output {
        Some(o) if dir_input || o.is_dir() || o.extension().is_none() => {
            std::fs::create_dir_all(o).map_err(|e| anyhow!("{}: {e}", o.display()))?;
            sources.iter().map(|s| o.join(s.with_extension("mp3").file_name().unwrap_or_default())).collect()
        }
        Some(o) => vec![o.to_path_buf()],
        None => sources.iter().map(|s| s.with_extension("mp3")).collect(),
    };
    // 3.28 audit C13 — an MP3 must not replace its own WAV.
    if let Some((src, _)) = sources.iter().zip(&targets).find(|(s, t)| same_file(t, s)) {
        bail!("{}: the output would replace the input; give another -o", src.display());
    }
    let album = if dir_input {
        std::fs::canonicalize(input).ok().and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
    } else {
        None
    };
    println!("format:   MP3, {}", settings.label());
    let started = Instant::now();
    let (mut audio, mut bytes_all) = (0f64, 0u64);
    for (src, dest) in sources.iter().zip(&targets) {
        let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let (track, title) = numbered(&stem);
        let fallback = Tags {
            title: Some(title),
            album: album.clone(),
            artist: None,
            track: track.map(|n| (n, if dir_input { sources.len() as u32 } else { 0 })),
            comment: None,
        };
        let part = part_path(dest);
        let (bytes, secs) = crate::speech::mp3::encode_wav(src, &part, settings, fallback)
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                anyhow!("{}: {e}", src.display())
            })?;
        std::fs::rename(&part, dest).map_err(|e| anyhow!("{}: {e}", dest.display()))?;
        println!("wrote:    {} ({}, {})", dest.display(), mb(bytes), clock(secs));
        audio += secs;
        bytes_all += bytes;
    }
    if sources.len() > 1 {
        println!("total:    {} file(s), {}, {}", sources.len(), mb(bytes_all), clock(audio));
    }
    eprintln!("encoded in {:.1}s", started.elapsed().as_secs_f32());
    Ok(())
}

/// `03 - The Ferry` → (3, "The Ferry"); anything else is its own title.
fn numbered(stem: &str) -> (Option<u32>, String) {
    if let Some((n, rest)) = stem.split_once(" - ")
        && let Ok(n) = n.trim().parse::<u32>()
        && !rest.trim().is_empty()
    {
        return (Some(n), rest.trim().to_string());
    }
    (None, stem.to_string())
}

/// Where a chapter's audio goes: a WAV or (VL-K) an MP3.
enum Sink {
    Wav(crate::speech::wav::WavWriter),
    Mp3(crate::speech::mp3::Mp3Writer),
}

impl Sink {
    fn create(path: &Path, sr: u32, mp3: Option<Mp3Settings>, tags: &Tags) -> std::io::Result<Self> {
        Ok(match mp3 {
            Some(m) => Self::Mp3(crate::speech::mp3::Mp3Writer::create(path, sr, 1, m, tags)?),
            None => Self::Wav(crate::speech::wav::WavWriter::create(path, sr)?),
        })
    }

    fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        match self {
            Self::Wav(w) => w.write(samples),
            Self::Mp3(w) => w.write(samples),
        }
    }

    fn samples(&self) -> u64 {
        match self {
            Self::Wav(w) => w.samples(),
            Self::Mp3(w) => w.samples(),
        }
    }

    /// The WAV gets the same tags as a `LIST INFO` chunk, so a later
    /// `tts encode` carries them into the MP3.
    fn finish(self, sr: u32, tags: &Tags) -> std::io::Result<u64> {
        match self {
            Self::Wav(w) => w.finish_tagged(sr, tags),
            Self::Mp3(w) => w.finish(),
        }
    }
}

/// `03 - Title.wav` → `03 - Title.wav.part`.
/// A text file larger than this is refused (it is read whole).
const MAX_TXT_BYTES: u64 = 256 << 20;
/// A little under the 13 hours a 16-bit mono WAV at 44.1 kHz can hold.
const WAV_MAX_MINUTES: f64 = 12.0 * 60.0;

/// Removes its `.part` file when dropped, unless disarmed (`.0 = None`).
struct PartGuard(Option<PathBuf>);

impl Drop for PartGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// True when `a` and `b` name the same file (or would: `a` may not exist).
fn same_file(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| {
        p.canonicalize().ok().or_else(|| {
            let parent = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
            Some(parent.canonicalize().ok()?.join(p.file_name()?))
        })
    };
    match (canon(a), canon(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn part_path(target: &Path) -> PathBuf {
    let mut s = target.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn hours(minutes: f64) -> String {
    let m = minutes.max(1.0).round() as u64;
    if m >= 60 { format!("{} h {:02} min", m / 60, m % 60) } else { format!("{m} min") }
}

/// The progress line: chapter, sentence and time left (from the pace so far).
struct Progress {
    total_chars: usize,
    done_chars: usize,
    /// Characters skipped by --resume (not part of the pace).
    skipped_chars: usize,
    started: Instant,
    tty: bool,
}

impl Progress {
    fn new(total_chars: usize) -> Self {
        use std::io::IsTerminal;
        Self { total_chars, done_chars: 0, skipped_chars: 0, started: Instant::now(), tty: std::io::stderr().is_terminal() }
    }

    fn skip(&mut self, chars: usize) {
        self.skipped_chars += chars;
    }

    fn done(&mut self, chars: usize) {
        self.done_chars += chars;
    }

    fn show(&self, ch: usize, chapters: usize, title: &str, s: usize, sentences: usize) {
        let left = self.total_chars.saturating_sub(self.done_chars + self.skipped_chars);
        let eta = if self.done_chars > 200 {
            let per = self.started.elapsed().as_secs_f64() / self.done_chars as f64;
            format!(" · {} left", clock(per * left as f64))
        } else {
            String::new()
        };
        let title: String = title.chars().take(40).collect();
        if self.tty {
            eprint!("\r\x1b[2Kchapter {ch}/{chapters} {title} · sentence {s}/{sentences}{eta}");
            let _ = std::io::stderr().flush();
        } else if s == 1 {
            eprintln!("chapter {ch}/{chapters} {title} · {sentences} sentences{eta}");
        }
    }

    fn clear(&self) {
        if self.tty {
            eprint!("\r\x1b[2K");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_clocks() {
        assert_eq!(clock(59.6), "1:00");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(hours(30.0), "30 min");
        assert_eq!(hours(130.0), "2 h 10 min");
        assert_eq!(part_path(Path::new("d/01 - A.wav")), PathBuf::from("d/01 - A.wav.part"));
    }

    #[test]
    fn a_numbered_file_name_gives_the_track_and_title() {
        assert_eq!(numbered("03 - The Ferry"), (Some(3), "The Ferry".into()));
        assert_eq!(numbered("kniga"), (None, "kniga".into()));
        assert_eq!(numbered("Act - One"), (None, "Act - One".into()));
    }

    #[test]
    fn encode_turns_a_directory_of_wavs_into_tagged_mp3s() {
        let d = tempfile::tempdir().unwrap();
        let book = d.path().join("River");
        std::fs::create_dir(&book).unwrap();
        for name in ["01 - One.wav", "02 - Two.wav"] {
            let mut w = crate::speech::wav::WavWriter::create(&book.join(name), 44_100).unwrap();
            w.write(&vec![0.1; 44_100]).unwrap();
            w.finish(44_100).unwrap();
        }
        std::fs::write(book.join("notes.txt"), "x").unwrap();
        encode(&book, None, Some(96), None).unwrap();
        let mp3 = std::fs::read(book.join("02 - Two.mp3")).unwrap();
        assert_eq!(&mp3[..3], b"ID3");
        let u16le = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let has = |needle: &[u8]| mp3.windows(needle.len()).any(|w| w == needle);
        assert!(has(&u16le("Two")) && has(&u16le("2/2")) && has(&u16le("River")));
        assert!(book.join("01 - One.mp3").is_file());
        assert!(!book.join("notes.mp3").exists());
        let out = d.path().join("out");
        encode(&book.join("01 - One.wav"), Some(&out), None, Some(5)).unwrap();
        assert!(out.join("01 - One.mp3").is_file());
        assert!(encode(&book, None, Some(100), None).is_err());
        // 3.28 audit C13 — not over its own input.
        let one = book.join("01 - One.wav");
        assert!(encode(&one, Some(&one), None, None).is_err());
        assert!(one.is_file());
    }

    #[test]
    fn same_file_sees_a_path_that_does_not_exist_yet() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.epub");
        std::fs::write(&a, b"x").unwrap();
        assert!(same_file(&a, &d.path().join(".").join("a.epub")));
        assert!(!same_file(&d.path().join("b.wav"), &a));
    }
}
