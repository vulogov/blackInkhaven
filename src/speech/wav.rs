//! A 16-bit PCM mono WAV writer (replaces `hound`).

use std::io::Write;
use std::path::Path;

pub use super::mp3::Tags;

/// Encode `samples` (−1.0…1.0, clamped) as a 16-bit mono WAV.
pub fn encode(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let v = if s.is_finite() { (s.clamp(-1.0, 1.0) * 32767.0) as i16 } else { 0 };
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Write a WAV file; returns the bytes written.
pub fn write(path: &Path, samples: &[f32], sample_rate: u32) -> std::io::Result<u64> {
    let bytes = encode(samples, sample_rate);
    let mut f = std::fs::File::create(path)?;
    f.write_all(&bytes)?;
    f.flush()?;
    Ok(bytes.len() as u64)
}

/// 3.28 audit S5 — [`write`], but only to a file that does not exist yet
/// (`O_EXCL`: a planted file or symlink in a shared temp directory is
/// refused, never followed or truncated).
pub fn write_new(path: &Path, samples: &[f32], sample_rate: u32) -> std::io::Result<u64> {
    let bytes = encode(samples, sample_rate);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(&bytes)?;
    f.flush()?;
    Ok(bytes.len() as u64)
}

/// 3.28 VL-J — a WAV written as it is synthesised, so a long book keeps
/// memory flat. The header's sizes are filled in by [`WavWriter::finish`].
pub struct WavWriter {
    file: std::io::BufWriter<std::fs::File>,
    samples: u64,
}

fn header(data_len: u32, sample_rate: u32) -> Vec<u8> {
    let mut h = encode(&[], sample_rate);
    h[4..8].copy_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

impl WavWriter {
    pub fn create(path: &Path, sample_rate: u32) -> std::io::Result<Self> {
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        file.write_all(&header(0, sample_rate))?;
        Ok(Self { file, samples: 0 })
    }

    pub fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        // 3.28 audit C9 — fail when the limit is reached, not after the
        // whole book has been synthesised (64 KiB kept for the tags).
        let bytes = (self.samples + samples.len() as u64) * 2;
        if 44 + bytes + MAX_INFO_BYTES > u64::from(u32::MAX) {
            return Err(std::io::Error::other(
                "audio longer than a WAV can hold (4 GiB, about 13 hours); use --format mp3 or one file per chapter",
            ));
        }
        for &s in samples {
            let v = if s.is_finite() { (s.clamp(-1.0, 1.0) * 32767.0) as i16 } else { 0 };
            self.file.write_all(&v.to_le_bytes())?;
        }
        self.samples += samples.len() as u64;
        Ok(())
    }

    /// Samples written so far.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Fill in the sizes and close; returns the file's length in bytes.
    /// A WAV holds at most 4 GiB of data (about 13 hours at 44.1 kHz).
    #[cfg(test)]
    pub fn finish(self, sample_rate: u32) -> std::io::Result<u64> {
        self.finish_tagged(sample_rate, &Tags::default())
    }

    /// [`finish`](Self::finish), with a `LIST INFO` chunk after the audio
    /// (title, album, artist, track, comment) that `tts encode` carries
    /// into the MP3's ID3 tag (3.28 VL-K).
    pub fn finish_tagged(mut self, sample_rate: u32, tags: &Tags) -> std::io::Result<u64> {
        use std::io::Seek;
        let data_len = u32::try_from(self.samples * 2)
            .map_err(|_| std::io::Error::other("audio longer than a WAV can hold (4 GiB); split it"))?;
        let info = info_chunk(tags);
        self.file.write_all(&info)?;
        self.file.flush()?;
        let mut f = self.file.into_inner().map_err(|e| e.into_error())?;
        let mut h = header(data_len, sample_rate);
        let riff = u32::try_from(36 + u64::from(data_len) + info.len() as u64)
            .map_err(|_| std::io::Error::other("audio longer than a WAV can hold (4 GiB); split it"))?;
        h[4..8].copy_from_slice(&riff.to_le_bytes());
        f.seek(std::io::SeekFrom::Start(0))?;
        f.write_all(&h)?;
        f.sync_all()?;
        Ok(44 + u64::from(data_len) + info.len() as u64)
    }
}

/// Room kept below the RIFF limit for the `LIST INFO` chunk.
const MAX_INFO_BYTES: u64 = 64 * 1024;

/// A `LIST INFO` chunk; empty when there are no tags.
fn info_chunk(tags: &Tags) -> Vec<u8> {
    let mut body = Vec::new();
    let track = tags.track_text();
    for (id, value) in [
        (b"INAM", tags.title.as_deref()),
        (b"IPRD", tags.album.as_deref()),
        (b"IART", tags.artist.as_deref()),
        (b"ITRK", track.as_deref()),
        (b"ICMT", tags.comment.as_deref()),
    ] {
        let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else { continue };
        let mut text = v.as_bytes().to_vec();
        text.push(0);
        body.extend_from_slice(id);
        body.extend_from_slice(&(text.len() as u32).to_le_bytes());
        let odd = text.len() % 2 == 1;
        body.extend(text);
        if odd {
            body.push(0);
        }
    }
    if body.is_empty() {
        return body;
    }
    let mut out = b"LIST".to_vec();
    out.extend_from_slice(&(4 + body.len() as u32).to_le_bytes());
    out.extend_from_slice(b"INFO");
    out.extend(body);
    out
}

/// 3.28 VL-K — a WAV read in pieces, for `tts encode`: PCM of 8, 16, 24
/// or 32 bits or 32-bit float, mono or stereo, and its `LIST INFO` tags.
pub struct Reader {
    file: std::io::BufReader<std::fs::File>,
    pub sample_rate: u32,
    pub channels: u16,
    format: SampleFormat,
    /// Bytes of audio left.
    left: u64,
    pub tags: Tags,
}

#[derive(Clone, Copy)]
enum SampleFormat {
    Int(u16),
    Float,
}

impl SampleFormat {
    fn bytes(self) -> usize {
        match self {
            Self::Int(bits) => usize::from(bits / 8),
            Self::Float => 4,
        }
    }
}

impl Reader {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let bad = |why: &str| std::io::Error::other(format!("{}: {why}", path.display()));
        let mut file = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut head = [0u8; 12];
        file.read_exact(&mut head).map_err(|_| bad("not a WAV file"))?;
        if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
            return Err(bad("not a WAV file"));
        }
        let len = file.get_ref().metadata()?.len();
        let (mut fmt, mut data, mut tags) = (None, None, Tags::default());
        let mut at = 12u64;
        while at + 8 <= len {
            file.seek(SeekFrom::Start(at))?;
            let mut ch = [0u8; 8];
            file.read_exact(&mut ch)?;
            let size = u64::from(u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]));
            let body_at = at + 8;
            match &ch[0..4] {
                b"fmt " => {
                    let mut b = vec![0u8; size.min(64) as usize];
                    file.read_exact(&mut b).map_err(|_| bad("a broken fmt chunk"))?;
                    if b.len() < 16 {
                        return Err(bad("a broken fmt chunk"));
                    }
                    let mut tag = u16::from_le_bytes([b[0], b[1]]);
                    if tag == 0xFFFE && b.len() >= 26 {
                        tag = u16::from_le_bytes([b[24], b[25]]);
                    }
                    let channels = u16::from_le_bytes([b[2], b[3]]);
                    let rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                    let bits = u16::from_le_bytes([b[14], b[15]]);
                    let format = match (tag, bits) {
                        (1, 8 | 16 | 24 | 32) => SampleFormat::Int(bits),
                        (3, 32) => SampleFormat::Float,
                        _ => return Err(bad(&format!("unsupported WAV encoding (format {tag}, {bits} bits)"))),
                    };
                    fmt = Some((channels, rate, format));
                }
                b"data" => {
                    // A writer that never filled the size in leaves 0 or ~0.
                    let size = if size == 0 || size == u64::from(u32::MAX) { len - body_at } else { size };
                    data = Some((body_at, size.min(len - body_at)));
                }
                b"LIST" if size >= 4 && size < 64 * 1024 => {
                    let mut b = vec![0u8; size as usize];
                    file.read_exact(&mut b).map_err(|_| bad("a broken LIST chunk"))?;
                    if &b[0..4] == b"INFO" {
                        read_info(&b[4..], &mut tags);
                    }
                }
                _ => {}
            }
            at = body_at + size + (size & 1);
        }
        let (channels, sample_rate, format) = fmt.ok_or_else(|| bad("no fmt chunk"))?;
        let (data_at, left) = data.ok_or_else(|| bad("no audio (data chunk)"))?;
        if channels == 0 {
            return Err(bad("no channels"));
        }
        file.seek(SeekFrom::Start(data_at))?;
        Ok(Self { file, sample_rate, channels, format, left, tags })
    }

    /// Up to `frames` samples per channel, interleaved, into `out`
    /// (cleared first); returns how many samples per channel were read.
    pub fn read(&mut self, out: &mut Vec<f32>, frames: usize) -> std::io::Result<usize> {
        use std::io::Read;
        out.clear();
        let width = self.format.bytes() * usize::from(self.channels);
        let want = (frames as u64 * width as u64).min(self.left - self.left % width as u64) as usize;
        if want == 0 {
            return Ok(0);
        }
        let mut bytes = vec![0u8; want];
        self.file.read_exact(&mut bytes)?;
        self.left -= want as u64;
        out.reserve(want / self.format.bytes());
        for b in bytes.chunks_exact(self.format.bytes()) {
            out.push(match (self.format, b) {
                (SampleFormat::Int(8), [v]) => (f32::from(*v) - 128.0) / 128.0,
                (SampleFormat::Int(16), [a, b]) => f32::from(i16::from_le_bytes([*a, *b])) / 32768.0,
                (SampleFormat::Int(24), [a, b, c]) => (i32::from_le_bytes([0, *a, *b, *c]) >> 8) as f32 / 8_388_608.0,
                (SampleFormat::Int(32), [a, b, c, d]) => i32::from_le_bytes([*a, *b, *c, *d]) as f32 / 2_147_483_648.0,
                (SampleFormat::Float, [a, b, c, d]) => f32::from_le_bytes([*a, *b, *c, *d]),
                _ => 0.0,
            });
        }
        Ok(want / width)
    }
}

fn read_info(mut b: &[u8], tags: &mut Tags) {
    while b.len() >= 8 {
        let size = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        let Some(text) = b.get(8..8 + size) else { break };
        let value = String::from_utf8_lossy(text).trim_end_matches('\0').trim().to_string();
        if !value.is_empty() {
            match &b[0..4] {
                b"INAM" => tags.title = Some(value),
                b"IPRD" => tags.album = Some(value),
                b"IART" => tags.artist = Some(value),
                b"ICMT" => tags.comment = Some(value),
                b"ITRK" => {
                    let mut it = value.split('/').map(|s| s.trim().parse::<u32>().ok());
                    if let Some(Some(n)) = it.next() {
                        tags.track = Some((n, it.next().flatten().unwrap_or(0)));
                    }
                }
                _ => {}
            }
        }
        let step = 8 + size + (size & 1);
        b = b.get(step..).unwrap_or(&[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_streaming_writer_matches_the_one_shot_encoder() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.wav");
        let mut w = WavWriter::create(&p, 44_100).unwrap();
        w.write(&[0.0, 1.0]).unwrap();
        w.write(&[-1.0, 2.0, f32::NAN]).unwrap();
        assert_eq!(w.samples(), 5);
        assert_eq!(w.finish(44_100).unwrap(), 54);
        assert_eq!(std::fs::read(&p).unwrap(), encode(&[0.0, 1.0, -1.0, 2.0, f32::NAN], 44_100));
    }

    #[test]
    fn a_tagged_wav_reads_back_with_its_tags_and_samples() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.wav");
        let mut w = WavWriter::create(&p, 44_100).unwrap();
        w.write(&[0.0, 0.5, -0.5]).unwrap();
        let tags = Tags {
            title: Some("Глава 1".into()),
            album: Some("Book".into()),
            artist: None,
            track: Some((2, 7)),
            comment: Some("odd".into()),
        };
        let n = w.finish_tagged(44_100, &tags).unwrap();
        assert_eq!(n, std::fs::metadata(&p).unwrap().len());
        let b = std::fs::read(&p).unwrap();
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize, b.len() - 8);
        let mut r = Reader::open(&p).unwrap();
        assert_eq!((r.sample_rate, r.channels), (44_100, 1));
        assert_eq!(r.tags, tags);
        let mut out = Vec::new();
        assert_eq!(r.read(&mut out, 2).unwrap(), 2);
        assert_eq!(out.len(), 2);
        assert!((out[1] - 0.5).abs() < 1e-3);
        assert_eq!(r.read(&mut out, 10).unwrap(), 1);
        assert_eq!(r.read(&mut out, 10).unwrap(), 0);
    }

    #[test]
    fn the_reader_takes_stereo_24_bit_and_float() {
        let d = tempfile::tempdir().unwrap();
        let wav = |tag: u16, ch: u16, bits: u16, data: &[u8]| {
            let mut v = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
            v.extend_from_slice(&16u32.to_le_bytes());
            v.extend_from_slice(&tag.to_le_bytes());
            v.extend_from_slice(&ch.to_le_bytes());
            v.extend_from_slice(&48_000u32.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&(ch * bits / 8).to_le_bytes());
            v.extend_from_slice(&bits.to_le_bytes());
            v.extend_from_slice(b"data");
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let p = d.path().join("s24.wav");
        // Stereo 24-bit: (+half, −half).
        std::fs::write(&p, wav(1, 2, 24, &[0, 0, 0x40, 0, 0, 0xC0])).unwrap();
        let mut r = Reader::open(&p).unwrap();
        let mut out = Vec::new();
        assert_eq!((r.channels, r.sample_rate), (2, 48_000));
        assert_eq!(r.read(&mut out, 8).unwrap(), 1);
        assert_eq!(out, vec![0.5, -0.5]);
        let p = d.path().join("f.wav");
        std::fs::write(&p, wav(3, 1, 32, &0.25f32.to_le_bytes())).unwrap();
        let mut r = Reader::open(&p).unwrap();
        r.read(&mut out, 8).unwrap();
        assert_eq!(out, vec![0.25]);
        let p = d.path().join("x.wav");
        std::fs::write(&p, wav(2, 1, 4, &[0])).unwrap();
        assert!(Reader::open(&p).is_err());
        std::fs::write(&p, b"not a wav at all").unwrap();
        assert!(Reader::open(&p).is_err());
    }

    #[test]
    fn header_is_canonical_pcm16_mono() {
        let b = encode(&[0.0, 1.0, -1.0, 2.0, f32::NAN], 44_100);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 36 + 10);
        assert_eq!(&b[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 44_100);
        assert_eq!(u32::from_le_bytes(b[28..32].try_into().unwrap()), 88_200);
        assert_eq!(&b[36..40], b"data");
        let s: Vec<i16> = b[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(s, vec![0, 32767, -32767, 32767, 0]);
    }
}
