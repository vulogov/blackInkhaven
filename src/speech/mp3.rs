//! 3.28 VL-K — MP3 in process, with `rusty_mp3` (pure Rust, Apache-2.0):
//! no `ffmpeg`, no LAME, no external encoder on any platform.
//!
//! [`Mp3Writer`] streams: PCM goes in sentence by sentence and frames go
//! to disk as the encoder releases them, so a long chapter keeps memory
//! flat. The file starts with a small ID3v2.3 tag written here (title,
//! album, artist, track, comment); the encoder's Info/Xing frame follows
//! it and is completed in place at [`Mp3Writer::finish`], so players get
//! the exact length and can seek.

use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use rusty_mp3::{Mp3Encoder, Mp3EncoderConfig};

/// The Layer III bitrates of MPEG-1 (32, 44.1 and 48 kHz).
pub const BITRATES: [u32; 14] = [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];

/// Plenty for one voice.
pub const DEFAULT_KBPS: u32 = 64;

/// How the audio is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// CBR bitrate in kbps (ignored with `vbr`).
    pub kbps: u32,
    /// LAME-style VBR quality, 0 (best) … 9 (smallest).
    pub vbr: Option<u8>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { kbps: DEFAULT_KBPS, vbr: None }
    }
}

impl Settings {
    /// From `--bitrate` and `--vbr`: one or the other.
    pub fn parse(kbps: Option<u32>, vbr: Option<u8>) -> Result<Self, String> {
        match (kbps, vbr) {
            (Some(_), Some(_)) => Err("give --bitrate or --vbr, not both".into()),
            (_, Some(q)) if q > 9 => Err(format!("--vbr {q}: use 0 (best) to 9 (smallest)")),
            (_, Some(q)) => Ok(Self { kbps: DEFAULT_KBPS, vbr: Some(q) }),
            (Some(k), None) if !BITRATES.contains(&k) => Err(format!(
                "--bitrate {k}: use one of {}",
                BITRATES.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            )),
            (Some(k), None) => Ok(Self { kbps: k, vbr: None }),
            (None, None) => Ok(Self::default()),
        }
    }

    /// `64 kbps CBR`, `VBR quality 4`.
    pub fn label(&self) -> String {
        match self.vbr {
            Some(q) => format!("VBR quality {q}"),
            None => format!("{} kbps CBR", self.kbps),
        }
    }

    fn config(&self) -> Mp3EncoderConfig {
        Mp3EncoderConfig {
            bitrate_kbps: self.kbps,
            vbr_quality: self.vbr.map(|q| rusty_mp3::vbr_quality_index(f32::from(q))),
        }
    }
}

/// What a file says about itself: the ID3 tag of an MP3, the `LIST INFO`
/// chunk of a WAV.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: Option<String>,
    /// The book's title.
    pub album: Option<String>,
    /// The book's author.
    pub artist: Option<String>,
    /// Track number and total.
    pub track: Option<(u32, u32)>,
    /// The voice credit (D9): "Supertonic 3, voice M1 — synthetic speech".
    pub comment: Option<String>,
}

impl Tags {
    /// `3/12`, or `3` when the total is unknown.
    pub fn track_text(&self) -> Option<String> {
        self.track.map(|(n, t)| if t > 0 { format!("{n}/{t}") } else { n.to_string() })
    }

    /// Fill what is missing from `other`.
    pub fn or(mut self, other: Tags) -> Tags {
        self.title = self.title.or(other.title);
        self.album = self.album.or(other.album);
        self.artist = self.artist.or(other.artist);
        self.track = self.track.or(other.track);
        self.comment = self.comment.or(other.comment);
        self
    }
}

/// The voice credit every converted file carries (D9).
pub fn voice_credit(voices: &str) -> String {
    format!("{}, voice {voices} — synthetic speech", super::MODEL_NAME)
}

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// An ID3v2.3 tag (text as UTF-16 with a byte-order mark, which every
/// player reads); empty when there is nothing to say.
pub fn id3v2(tags: &Tags) -> Vec<u8> {
    fn utf16(s: &str) -> Vec<u8> {
        let mut v = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }
    fn frame(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(id);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(body);
    }
    fn text(out: &mut Vec<u8>, id: &[u8; 4], s: &str) {
        let mut body = vec![1u8];
        body.extend(utf16(s));
        frame(out, id, &body);
    }
    let mut frames = Vec::new();
    for (id, value) in [(b"TIT2", non_empty(&tags.title)), (b"TALB", non_empty(&tags.album)), (b"TPE1", non_empty(&tags.artist))] {
        if let Some(v) = value {
            text(&mut frames, id, v);
        }
    }
    if let Some(t) = tags.track_text() {
        text(&mut frames, b"TRCK", &t);
    }
    if let Some(c) = non_empty(&tags.comment) {
        // Encoding, language, an empty description, the text.
        let mut body = vec![1u8];
        body.extend_from_slice(b"XXX");
        body.extend(utf16(""));
        body.extend_from_slice(&[0, 0]);
        body.extend(utf16(c));
        frame(&mut frames, b"COMM", &body);
    }
    if frames.is_empty() {
        return Vec::new();
    }
    text(&mut frames, b"TSSE", &format!("Inkhaven {} (rusty_mp3)", env!("CARGO_PKG_VERSION")));
    let n = frames.len() as u32;
    let mut out = Vec::with_capacity(10 + frames.len());
    out.extend_from_slice(b"ID3\x03\x00\x00");
    // The size is "synchsafe": seven bits a byte.
    out.extend_from_slice(&[(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]);
    out.extend(frames);
    out
}

/// An MP3 written as the audio arrives.
pub struct Mp3Writer {
    file: std::io::BufWriter<std::fs::File>,
    enc: Mp3Encoder,
    sample_rate: u32,
    channels: u16,
    /// Samples per channel pushed.
    samples: u64,
    /// Where the first frame (the Info/Xing tag) starts.
    first_frame_at: u64,
    bytes: u64,
}

impl Mp3Writer {
    pub fn create(path: &Path, sample_rate: u32, channels: u16, settings: Settings, tags: &Tags) -> std::io::Result<Self> {
        if !matches!(sample_rate, 8_000 | 11_025 | 12_000 | 16_000 | 22_050 | 24_000 | 32_000 | 44_100 | 48_000) {
            return Err(std::io::Error::other(format!("{sample_rate} Hz audio cannot be MP3 (use 44.1 or 48 kHz)")));
        }
        if !(1..=2).contains(&channels) {
            return Err(std::io::Error::other(format!("{channels}-channel audio: MP3 holds mono or stereo")));
        }
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let tag = id3v2(tags);
        file.write_all(&tag)?;
        let first_frame_at = tag.len() as u64;
        Ok(Self {
            file,
            enc: Mp3Encoder::new(settings.config()),
            sample_rate,
            channels,
            samples: 0,
            first_frame_at,
            bytes: first_frame_at,
        })
    }

    /// Interleaved samples, −1.0 … 1.0.
    pub fn write(&mut self, interleaved: &[f32]) -> std::io::Result<()> {
        if interleaved.is_empty() {
            return Ok(());
        }
        self.enc
            .push_pcm_f32(interleaved, self.channels, self.sample_rate)
            .map_err(|e| std::io::Error::other(format!("MP3 encoder: {e}")))?;
        self.samples += (interleaved.len() / usize::from(self.channels)) as u64;
        self.drain()
    }

    fn drain(&mut self) -> std::io::Result<()> {
        while let Ok(p) = self.enc.next_packet() {
            self.file.write_all(&p)?;
            self.bytes += p.len() as u64;
        }
        Ok(())
    }

    /// Samples per channel written so far.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Flush the encoder, complete the Info/Xing frame and close; returns
    /// the file's length in bytes.
    pub fn finish(mut self) -> std::io::Result<u64> {
        if self.samples == 0 {
            // One frame of silence, so the file is a valid stream.
            self.enc
                .push_pcm_f32(&vec![0.0; usize::from(self.channels)], self.channels, self.sample_rate)
                .map_err(|e| std::io::Error::other(format!("MP3 encoder: {e}")))?;
        }
        self.enc.finish();
        self.drain()?;
        self.file.flush()?;
        let mut f = self.file.into_inner().map_err(|e| e.into_error())?;
        if let Some(tag) = self.enc.lame_tag_frame() {
            f.seek(SeekFrom::Start(self.first_frame_at))?;
            f.write_all(tag)?;
        }
        f.sync_all()?;
        Ok(self.bytes)
    }
}

/// Encode a WAV file into an MP3, streaming; the WAV's own `LIST INFO`
/// tags come first, then `fallback`. Returns (bytes, seconds).
pub fn encode_wav(src: &Path, dest: &Path, settings: Settings, fallback: Tags) -> std::io::Result<(u64, f64)> {
    let mut r = super::wav::Reader::open(src)?;
    let tags = r.tags.clone().or(fallback);
    let mut w = Mp3Writer::create(dest, r.sample_rate, r.channels, settings, &tags)?;
    let mut buf = Vec::new();
    while r.read(&mut buf, 44_100)? > 0 {
        w.write(&buf)?;
    }
    let secs = w.samples() as f64 / f64::from(r.sample_rate);
    Ok((w.finish()?, secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, sr: u32) -> Vec<f32> {
        (0..(secs * sr as f32) as usize).map(|i| 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / sr as f32).sin()).collect()
    }

    fn decoded_samples(bytes: &[u8]) -> usize {
        let mut d = rusty_mp3::Mp3Decoder::new();
        d.push(bytes);
        let mut n = 0;
        while let Ok(f) = d.next_frame() {
            n += f.samples.len() / usize::from(f.channels.max(1));
        }
        n
    }

    #[test]
    fn settings_take_a_bitrate_or_a_quality() {
        assert_eq!(Settings::parse(None, None).unwrap(), Settings { kbps: 64, vbr: None });
        assert_eq!(Settings::parse(Some(128), None).unwrap().label(), "128 kbps CBR");
        assert_eq!(Settings::parse(None, Some(4)).unwrap().label(), "VBR quality 4");
        assert!(Settings::parse(Some(100), None).unwrap_err().contains("96, 112"));
        assert!(Settings::parse(None, Some(10)).is_err());
        assert!(Settings::parse(Some(64), Some(2)).is_err());
    }

    #[test]
    fn the_id3_tag_carries_title_album_artist_track_and_the_voice() {
        assert!(id3v2(&Tags::default()).is_empty());
        let tags = Tags {
            title: Some("Глава 1".into()),
            album: Some("Река".into()),
            artist: Some("A. Writer".into()),
            track: Some((3, 12)),
            comment: Some(voice_credit("M1")),
        };
        let t = id3v2(&tags);
        assert_eq!(&t[..5], b"ID3\x03\x00");
        let size = t[6..10].iter().fold(0usize, |a, b| (a << 7) | usize::from(*b));
        assert_eq!(size + 10, t.len());
        let u16le = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let has = |needle: &[u8]| t.windows(needle.len()).any(|w| w == needle);
        for id in [b"TIT2", b"TALB", b"TPE1", b"TRCK", b"COMM", b"TSSE"] {
            assert!(has(id), "{}", String::from_utf8_lossy(id));
        }
        assert!(has(&u16le("Глава 1")));
        assert!(has(&u16le("3/12")));
        assert!(has(&u16le("Supertonic 3, voice M1 — synthetic speech")));
    }

    #[test]
    fn a_streamed_mp3_decodes_to_the_audio_length() {
        let d = tempfile::tempdir().unwrap();
        for settings in [Settings::default(), Settings { kbps: 64, vbr: Some(6) }] {
            let p = d.path().join("a.mp3");
            let tags = Tags { title: Some("T".into()), ..Tags::default() };
            let mut w = Mp3Writer::create(&p, 44_100, 1, settings, &tags).unwrap();
            let audio = tone(2.0, 44_100);
            for chunk in audio.chunks(10_000) {
                w.write(chunk).unwrap();
            }
            assert_eq!(w.samples(), 88_200);
            let bytes = w.finish().unwrap();
            let file = std::fs::read(&p).unwrap();
            assert_eq!(bytes, file.len() as u64);
            assert_eq!(&file[..3], b"ID3");
            // The decoder keeps the codec delay; the length is within a frame
            // or two of the input either way.
            let n = decoded_samples(&file[id3v2(&tags).len()..]);
            assert!((88_200..88_200 + 3 * 1152 + 600).contains(&n), "{n} samples ({settings:?})");
            // About the bitrate asked for, for the CBR file.
            if settings.vbr.is_none() {
                let kbps = file.len() as f64 * 8.0 / 2.0 / 1000.0;
                assert!((60.0..72.0).contains(&kbps), "{kbps}");
            }
        }
    }

    #[test]
    fn a_wav_encodes_with_its_own_tags() {
        let d = tempfile::tempdir().unwrap();
        let wav = d.path().join("01 - One.wav");
        let mut w = super::super::wav::WavWriter::create(&wav, 44_100).unwrap();
        w.write(&tone(1.0, 44_100)).unwrap();
        let tags = Tags { title: Some("One".into()), comment: Some(voice_credit("F1")), ..Tags::default() };
        w.finish_tagged(44_100, &tags).unwrap();
        let mp3 = d.path().join("01 - One.mp3");
        let fallback = Tags { title: Some("ignored".into()), album: Some("Book".into()), ..Tags::default() };
        let (bytes, secs) = encode_wav(&wav, &mp3, Settings::default(), fallback).unwrap();
        assert!(bytes > 4_000);
        assert!((secs - 1.0).abs() < 1e-6);
        let file = std::fs::read(&mp3).unwrap();
        let u16le = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let has = |needle: &[u8]| file.windows(needle.len()).any(|w| w == needle);
        assert!(has(&u16le("One")) && !has(&u16le("ignored")) && has(&u16le("Book")));
        assert!(has(&u16le("voice F1 — synthetic speech")));
    }

    #[test]
    fn odd_audio_is_refused() {
        let d = tempfile::tempdir().unwrap();
        assert!(Mp3Writer::create(&d.path().join("a.mp3"), 96_000, 1, Settings::default(), &Tags::default()).is_err());
        assert!(Mp3Writer::create(&d.path().join("a.mp3"), 44_100, 6, Settings::default(), &Tags::default()).is_err());
    }
}
