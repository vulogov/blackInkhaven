//! A 16-bit PCM mono WAV writer (replaces `hound`).

use std::io::Write;
use std::path::Path;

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
    pub fn finish(mut self, sample_rate: u32) -> std::io::Result<u64> {
        use std::io::Seek;
        let data_len = u32::try_from(self.samples * 2)
            .map_err(|_| std::io::Error::other("audio longer than a WAV can hold (4 GiB); split it"))?;
        self.file.flush()?;
        let mut f = self.file.into_inner().map_err(|e| e.into_error())?;
        f.seek(std::io::SeekFrom::Start(0))?;
        f.write_all(&header(data_len, sample_rate))?;
        f.sync_all()?;
        Ok(44 + u64::from(data_len))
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
