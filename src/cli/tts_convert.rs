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
    match a.format.trim().to_lowercase().as_str() {
        "wav" => {}
        "mp3" => bail!("MP3 output is not built yet (VL-K); use --format wav"),
        f => bail!("unknown --format {f:?}: use wav"),
    }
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
    let ext = a.input.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let stem = a.input.file_stem().and_then(|s| s.to_str()).unwrap_or("audio").to_string();
    let (book_title, chapters, many) = match ext.as_str() {
        "epub" => {
            if a.split || a.split_regex.is_some() {
                bail!("--split is for TXT files; an EPUB is split by its chapters");
            }
            let (title, ch) = convert::epub_chapters(&a.input)?;
            (if title.trim().is_empty() { stem.clone() } else { title }, ch, !a.single)
        }
        "txt" | "text" | "md" => {
            if a.single {
                bail!("--single is for EPUB files; a TXT file is one file unless --split");
            }
            let bytes = std::fs::read(&a.input).map_err(|e| anyhow!("{}: {e}", a.input.display()))?;
            let (text, encoding) = convert::decode_text(&bytes);
            if encoding != "UTF-8" {
                println!("encoding: {encoding}");
            }
            let split = (a.split || a.split_regex.is_some())
                .then(|| convert::split_regex(a.split_regex.as_deref()))
                .transpose()?;
            let many = split.is_some();
            (stem.clone(), convert::text_chapters(&text, &stem, split.as_ref()), many)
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
        if dir.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
            bail!("{}: one file per chapter needs a directory for -o (or use --single)", dir.display());
        }
        planned.iter().enumerate().map(|(i, p)| dir.join(convert::file_name(i + 1, total, &p.title, "wav"))).collect()
    } else {
        let file = a.output.clone().unwrap_or_else(|| a.input.with_extension("wav"));
        let file = if file.is_dir() { file.join(format!("{stem}.wav")) } else { file };
        vec![file]
    };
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
    let gap = vec![0.0f32; (local.pause_secs.max(0.0) * sr as f32) as usize];
    let chapter_gap = vec![0.0f32; (CHAPTER_PAUSE_SECS * sr as f32) as usize];

    let mut progress = Progress::new(planned.iter().map(|p| p.text.chars().count()).sum());
    let mut written: Vec<(PathBuf, u64, f64)> = Vec::new();
    let mut kept = 0usize;
    let mut single: Option<(crate::speech::wav::WavWriter, PathBuf)> = None;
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
            _ => crate::speech::wav::WavWriter::create(&part, sr).map_err(|e| anyhow!("{}: {e}", part.display()))?,
        };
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
            let bytes = writer.finish(sr).map_err(|e| anyhow!("{}: {e}", part.display()))?;
            std::fs::rename(&part, target).map_err(|e| anyhow!("{}: {e}", target.display()))?;
            written.push((target.clone(), bytes, secs));
        } else {
            single = Some((writer, part));
        }
    }
    if let Some((w, part)) = single {
        let secs = w.samples() as f64 / f64::from(sr);
        let bytes = w.finish(sr).map_err(|e| anyhow!("{}: {e}", part.display()))?;
        std::fs::rename(&part, &targets[0]).map_err(|e| anyhow!("{}: {e}", targets[0].display()))?;
        written.push((targets[0].clone(), bytes, secs));
    }
    progress.clear();

    // 6. The summary names the synthetic voice (D9).
    let voices: std::collections::BTreeSet<String> = planned.iter().map(|p| voice_of(p.lang)).collect();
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

/// `03 - Title.wav` → `03 - Title.wav.part`.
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
}
