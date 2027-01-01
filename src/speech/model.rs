//! The Supertonic 3 pipeline on the ONNX Runtime Inkhaven already links:
//! duration predictor → text encoder → flow-matching vector estimator (N steps)
//! → vocoder.  Ported from Supertone's archived Rust example (MIT).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ndarray::{Array, Array2, Array3};
use ort::session::Session;
use ort::value::Value;
use serde::Deserialize;

use super::noise::{seed_from, Gaussian};
use super::text;

fn ort_err(what: &str) -> impl Fn(ort::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

#[derive(Debug, Clone, Deserialize)]
struct TtsJson {
    ae: AeCfg,
    ttl: TtlCfg,
}

#[derive(Debug, Clone, Deserialize)]
struct AeCfg {
    sample_rate: i32,
    base_chunk_size: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct TtlCfg {
    chunk_compress_factor: i32,
    latent_dim: i32,
}

#[derive(Deserialize)]
struct StyleJson {
    style_ttl: StyleComponent,
    style_dp: StyleComponent,
}

#[derive(Deserialize)]
struct StyleComponent {
    data: Vec<Vec<Vec<f32>>>,
    dims: Vec<usize>,
}

impl StyleComponent {
    fn into_array(self) -> Result<Array3<f32>, String> {
        if self.dims.len() != 3 {
            return Err(format!("voice style has {} dims, expected 3", self.dims.len()));
        }
        let flat: Vec<f32> = self.data.into_iter().flatten().flatten().collect();
        Array3::from_shape_vec((1, self.dims[1], self.dims[2]), flat)
            .map_err(|e| format!("voice style shape: {e}"))
    }
}

/// One preset voice (F1–F5, M1–M5).
pub struct Style {
    ttl: Array3<f32>,
    dp: Array3<f32>,
}

/// Parameters for one synthesis call.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub text: &'a str,
    pub lang: &'a str,
    pub voice: &'a str,
    /// 1.0 = the model's natural pace; larger is faster.
    pub speed: f32,
    /// Flow-matching steps (quality vs. time); upstream default 8.
    pub steps: usize,
    /// Silence between chunks, in seconds.
    pub pause_secs: f32,
}

/// The loaded model: four sessions, the indexer and the voices read so far.
pub struct Model {
    dir: PathBuf,
    cfg: TtsJson,
    indexer: Vec<i64>,
    dp: Session,
    enc: Session,
    est: Session,
    voc: Session,
    styles: HashMap<String, Style>,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model").field("dir", &self.dir).finish_non_exhaustive()
    }
}

/// 3.28 audit P3 — the most text ids one chunk sends to the model.
const MAX_IDS: usize = 2 * text::MAX_CHUNK_CHARS + 64;

/// 3.28 audit S2 — the longest pause between sentences a config may ask for.
pub const MAX_PAUSE_SECS: f32 = 5.0;

/// Samples of silence for `secs` at `sr`, clamped to [0, MAX_PAUSE_SECS];
/// NaN and infinity read as the 0.3 s default. A project can set the key,
/// so `1e6` must not ask for 176 GB.
pub fn pause_samples(secs: f32, sr: u32) -> usize {
    let secs = if secs.is_finite() { secs.clamp(0.0, MAX_PAUSE_SECS) } else { 0.3 };
    (secs * sr as f32) as usize
}

/// 3.28 audit S2 — ONNX threads per session: at least 1, at most the
/// machine's parallelism (a project can set the key).
pub fn clamp_threads(threads: usize) -> usize {
    let cap = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    threads.clamp(1, cap)
}

fn session(path: &Path, threads: usize) -> Result<Session, String> {
    let what = path.display().to_string();
    Session::builder()
        .map_err(ort_err(&what))?
        .with_intra_threads(clamp_threads(threads))
        .map_err(|e| format!("{what}: {e}"))?
        .commit_from_file(path)
        .map_err(|e| format!("{what}: {e}"))
}

impl Model {
    /// Load from a model directory laid out as the Hugging Face repo:
    /// `onnx/{duration_predictor,text_encoder,vector_estimator,vocoder}.onnx`,
    /// `onnx/tts.json`, `onnx/unicode_indexer.json`, `voice_styles/*.json`.
    pub fn load(dir: &Path, threads: usize) -> Result<Self, String> {
        let onnx = dir.join("onnx");
        let read = |p: PathBuf| std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
        let cfg: TtsJson = serde_json::from_slice(&read(onnx.join("tts.json"))?)
            .map_err(|e| format!("tts.json: {e}"))?;
        let indexer: Vec<i64> = serde_json::from_slice(&read(onnx.join("unicode_indexer.json"))?)
            .map_err(|e| format!("unicode_indexer.json: {e}"))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            dp: session(&onnx.join("duration_predictor.onnx"), threads)?,
            enc: session(&onnx.join("text_encoder.onnx"), threads)?,
            est: session(&onnx.join("vector_estimator.onnx"), threads)?,
            voc: session(&onnx.join("vocoder.onnx"), threads)?,
            cfg,
            indexer,
            styles: HashMap::new(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.cfg.ae.sample_rate.max(1) as u32
    }

    fn style(&mut self, voice: &str) -> Result<&Style, String> {
        if !super::is_preset_voice(voice) {
            return Err(format!("no voice `{voice}` (presets: {})", super::PRESET_VOICES.join(", ")));
        }
        if !self.styles.contains_key(voice) {
            let p = self.dir.join("voice_styles").join(format!("{voice}.json"));
            let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let js: StyleJson = serde_json::from_slice(&bytes).map_err(|e| format!("{voice}.json: {e}"))?;
            let style = Style { ttl: js.style_ttl.into_array()?, dp: js.style_dp.into_array()? };
            self.styles.insert(voice.to_string(), style);
        }
        Ok(&self.styles[voice])
    }

    fn ids(&self, prepared: &str) -> Vec<i64> {
        prepared
            .chars()
            .map(|c| self.indexer.get(c as usize).copied().unwrap_or(-1))
            .collect()
    }

    /// Synthesise the whole request; chunks are joined with `pause_secs` of
    /// silence.  `cancel` is checked between chunks and flow steps.
    pub fn synthesize(&mut self, req: &Request<'_>, cancel: &AtomicBool) -> Result<Vec<f32>, String> {
        let mut out = Vec::new();
        self.synthesize_chunks(req, cancel, |samples| {
            out.extend_from_slice(samples);
            true
        })?;
        Ok(out)
    }

    /// Synthesise chunk by chunk, handing each chunk's samples (preceded by
    /// the inter-chunk pause) to `sink`; `sink` returning false stops early.
    pub fn synthesize_chunks(
        &mut self,
        req: &Request<'_>,
        cancel: &AtomicBool,
        mut sink: impl FnMut(&[f32]) -> bool,
    ) -> Result<(), String> {
        let chunks = text::chunk(req.text, text::MAX_CHUNK_CHARS);
        let pause = vec![0.0f32; pause_samples(req.pause_secs, self.sample_rate())];
        for (i, chunk) in chunks.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let mut wav = self.infer_chunk(chunk, req, cancel)?;
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            if i > 0 {
                let mut with_pause = pause.clone();
                with_pause.append(&mut wav);
                wav = with_pause;
            }
            if !sink(&wav) {
                return Ok(());
            }
        }
        Ok(())
    }

    fn infer_chunk(&mut self, chunk: &str, req: &Request<'_>, cancel: &AtomicBool) -> Result<Vec<f32>, String> {
        let prepared = text::prepare(chunk, req.lang)?;
        let mut ids = self.ids(&prepared);
        // 3.28 audit P3 — NFKD can lengthen a chunk (U+FDFA is 18 code
        // points); the encoder's cost grows with n², so cap what it gets.
        ids.truncate(MAX_IDS);
        let n = ids.len();
        if n == 0 {
            return Ok(Vec::new());
        }
        let sr = self.sample_rate() as f32;
        let (ttl, dp_style) = {
            let s = self.style(req.voice)?;
            (s.ttl.clone(), s.dp.clone())
        };
        let ids_v = Value::from_array(Array2::from_shape_vec((1, n), ids).map_err(|e| e.to_string())?)
            .map_err(ort_err("text ids"))?;
        let text_mask = Array3::<f32>::ones((1, 1, n));
        let mask_v = Value::from_array(text_mask.clone()).map_err(ort_err("text mask"))?;
        let dp_v = Value::from_array(dp_style).map_err(ort_err("style dp"))?;
        let ttl_v = Value::from_array(ttl).map_err(ort_err("style ttl"))?;

        let duration = {
            let out = self
                .dp
                .run(ort::inputs! {"text_ids" => &ids_v, "style_dp" => &dp_v, "text_mask" => &mask_v})
                .map_err(ort_err("duration predictor"))?;
            let (_, d) = out["duration"].try_extract_tensor::<f32>().map_err(ort_err("duration"))?;
            d.first().copied().unwrap_or(0.0) / req.speed.clamp(0.25, 4.0)
        };
        if !duration.is_finite() || duration <= 0.0 {
            return Ok(Vec::new());
        }

        let text_emb = {
            let out = self
                .enc
                .run(ort::inputs! {"text_ids" => &ids_v, "style_ttl" => &ttl_v, "text_mask" => &mask_v})
                .map_err(ort_err("text encoder"))?;
            let (shape, d) = out["text_emb"].try_extract_tensor::<f32>().map_err(ort_err("text_emb"))?;
            Array3::from_shape_vec((shape[0] as usize, shape[1] as usize, shape[2] as usize), d.to_vec())
                .map_err(|e| e.to_string())?
        };

        // Start latent: seeded noise (D6), masked to the predicted length.
        let wav_len = (duration * sr) as usize;
        let chunk_size = (self.cfg.ae.base_chunk_size * self.cfg.ttl.chunk_compress_factor).max(1) as usize;
        let latent_len = wav_len.div_ceil(chunk_size).max(1);
        let latent_dim = (self.cfg.ttl.latent_dim * self.cfg.ttl.chunk_compress_factor).max(1) as usize;
        let seed = seed_from(&[
            req.lang.as_bytes(),
            req.voice.as_bytes(),
            prepared.as_bytes(),
            &req.speed.to_le_bytes(),
            &(req.steps as u64).to_le_bytes(),
        ]);
        let mut g = Gaussian::new(seed);
        let mut xt = Array3::<f32>::zeros((1, latent_dim, latent_len));
        xt.iter_mut().for_each(|v| *v = g.sample());
        let latent_mask = Array3::<f32>::ones((1, 1, latent_len));

        let steps = req.steps.clamp(1, 64);
        let total_v = Value::from_array(Array::from_elem(1, steps as f32)).map_err(ort_err("total step"))?;
        let emb_v = Value::from_array(text_emb).map_err(ort_err("text emb"))?;
        let lmask_v = Value::from_array(latent_mask).map_err(ort_err("latent mask"))?;
        for step in 0..steps {
            if cancel.load(Ordering::Relaxed) {
                return Ok(Vec::new());
            }
            let xt_v = Value::from_array(xt).map_err(ort_err("latent"))?;
            let cur_v = Value::from_array(Array::from_elem(1, step as f32)).map_err(ort_err("step"))?;
            let out = self
                .est
                .run(ort::inputs! {
                    "noisy_latent" => &xt_v,
                    "text_emb" => &emb_v,
                    "style_ttl" => &ttl_v,
                    "latent_mask" => &lmask_v,
                    "text_mask" => &mask_v,
                    "current_step" => &cur_v,
                    "total_step" => &total_v
                })
                .map_err(ort_err("vector estimator"))?;
            let (shape, d) =
                out["denoised_latent"].try_extract_tensor::<f32>().map_err(ort_err("denoised latent"))?;
            xt = Array3::from_shape_vec((shape[0] as usize, shape[1] as usize, shape[2] as usize), d.to_vec())
                .map_err(|e| e.to_string())?;
        }

        let latent_v = Value::from_array(xt).map_err(ort_err("final latent"))?;
        let out = self.voc.run(ort::inputs! {"latent" => &latent_v}).map_err(ort_err("vocoder"))?;
        let (_, wav) = out["wav_tts"].try_extract_tensor::<f32>().map_err(ort_err("wav"))?;
        Ok(wav[..wav_len.min(wav.len())].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3.28 audit S2 — a project's config cannot ask for 176 GB of silence
    /// or a 100 000-thread pool.
    #[test]
    fn pause_and_threads_are_clamped() {
        assert_eq!(pause_samples(0.3, 1000), 300);
        assert_eq!(pause_samples(1e6, 1000), 5000);
        assert_eq!(pause_samples(f32::INFINITY, 1000), 300);
        assert_eq!(pause_samples(f32::NAN, 1000), 300);
        assert_eq!(pause_samples(-1.0, 1000), 0);
        assert_eq!(clamp_threads(0), 1);
        assert!(clamp_threads(100_000) <= std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4));
    }
}
