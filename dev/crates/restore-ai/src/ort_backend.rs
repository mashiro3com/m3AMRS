//! ONNX Runtime inference (feature `onnx`). Providers are tried in the order the caller asks for;
//! if the requested accelerator cannot be used the CPU provider takes over and the reason is reported.

use crate::{pipeline::Model, separate::StemModel, AiError, Manifest, Result, StemManifest};
use ort::{ep::ExecutionProviderDispatch, environment::Environment, session::Session, value::Tensor};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// Best available: CUDA, then DirectML, then CPU (each GPU provider is test-run before it is trusted).
    Auto,
    Cpu,
    DirectMl,
    Cuda,
}

impl Provider {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Some(Provider::Auto),
            "cpu" => Some(Provider::Cpu),
            "directml" | "dml" => Some(Provider::DirectMl),
            "cuda" => Some(Provider::Cuda),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Auto => "自動",
            Provider::Cpu => "CPU",
            Provider::DirectMl => "DirectML",
            Provider::Cuda => "CUDA",
        }
    }
}

pub struct OrtModel {
    session: Session,
    _env: std::sync::Arc<Environment>,
    input: String,
    output: String,
    chunk: usize,
    /// Channels run as a batch `[2, N]` (mono-style models) instead of one `[1, 2, N]` tensor.
    batch: bool,
    ratio: usize,
    pub provider: Provider,
}

impl Provider {
    /// Providers to try, best first; the CPU is always the last resort.
    fn order(want: Provider) -> Vec<Provider> {
        match want {
            Provider::Auto => {
                let mut v = Vec::new();
                if cfg!(feature = "cuda") {
                    v.push(Provider::Cuda);
                }
                if cfg!(feature = "directml") {
                    v.push(Provider::DirectMl);
                }
                v.push(Provider::Cpu);
                v
            }
            Provider::Cpu => vec![Provider::Cpu],
            other => vec![other, Provider::Cpu],
        }
    }
}

/// A model/provider pair that failed its test run is remembered, so "Auto" does not repeat a 40 s failure.
fn marker(sha: &str, p: Provider) -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("m3AMRS").join("ai-cache").join(format!("gpu-failed-{}-{}.txt", &sha[..16.min(sha.len())], p.name())))
}

/// Try the providers in order; GPU providers must pass `probe` (a real inference on silence).
fn load_best<T>(
    sha: &str,
    want: Provider,
    try_one: impl Fn(Provider) -> Result<T>,
    probe: impl Fn(&mut T) -> Result<()>,
) -> Result<(T, Provider, Option<String>)> {
    let mut notes: Vec<String> = Vec::new();
    for p in Provider::order(want) {
        if p == Provider::Cpu {
            let s = try_one(Provider::Cpu)?;
            let note = if notes.is_empty() { None } else { Some(format!("{} → CPU で実行します", notes.join(" / "))) };
            return Ok((s, Provider::Cpu, note));
        }
        let mk = marker(sha, p);
        if want == Provider::Auto && mk.as_ref().is_some_and(|m| m.exists()) {
            notes.push(format!("{} は前回このモデルで失敗したため使いません", p.name()));
            continue;
        }
        match try_one(p).and_then(|mut s| probe(&mut s).map(|_| s)) {
            Ok(s) => {
                if let Some(m) = &mk {
                    let _ = std::fs::remove_file(m);
                }
                let note = if notes.is_empty() { None } else { Some(notes.join(" / ")) };
                return Ok((s, p, note));
            }
            Err(e) => {
                let first = e.to_string().lines().next().unwrap_or("").chars().take(120).collect::<String>();
                notes.push(format!("{} を使えません（{first}）", p.name()));
                if let Some(m) = &mk {
                    if let Some(d) = m.parent() {
                        let _ = std::fs::create_dir_all(d);
                    }
                    let _ = std::fs::write(m, e.to_string());
                }
            }
        }
    }
    unreachable!("the CPU provider always ends the list")
}

/// ONNX Runtime allows exactly one environment per process; create it once (providers are set per session).
fn shared_env() -> Result<std::sync::Arc<Environment>> {
    static ENV: std::sync::OnceLock<std::result::Result<std::sync::Arc<Environment>, String>> = std::sync::OnceLock::new();
    ENV.get_or_init(|| ort::init().build().map(std::sync::Arc::new).map_err(|e| e.to_string())).clone().map_err(AiError::Inference)
}

fn inf<E: std::fmt::Display>(e: E) -> AiError {
    AiError::Inference(e.to_string())
}

impl OrtModel {
    pub(crate) fn providers(want: Provider) -> Result<Vec<ExecutionProviderDispatch>> {
        match want {
            Provider::Cpu => Ok(vec![]),
            #[cfg(feature = "directml")]
            Provider::DirectMl => Ok(vec![
                // Prefer the discrete GPU: the default adapter may be a small integrated one.
                ort::ep::DirectML::default()
                    .with_performance_preference(ort::ep::directml::PerformancePreference::HighPerformance)
                    .build()
                    .error_on_failure(),
            ]),
            #[cfg(feature = "cuda")]
            Provider::Cuda => Ok(vec![ort::ep::CUDA::default().build().error_on_failure()]),
            Provider::Auto => Ok(vec![]),
            #[allow(unreachable_patterns)]
            other => Err(AiError::Inference(format!("{} support was not compiled into this build", other.name()))),
        }
    }

    fn try_load(model: &Path, m: &Manifest, want: Provider) -> Result<Self> {
        let eps = Self::providers(want)?;
        let env = shared_env()?;
        let mut builder = Session::builder(&env).map_err(inf)?;
        if !eps.is_empty() {
            builder = builder.with_execution_providers(eps).map_err(inf)?;
        }
        if want == Provider::DirectMl {
            // Recommended by ONNX Runtime for DirectML: no memory-pattern planning, sequential execution.
            builder = builder.with_memory_pattern(false).map_err(inf)?.with_parallel_execution(false).map_err(inf)?;
            if std::env::var_os("M3AMRS_DML_OPT1").is_some() {
                builder = builder.with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level1).map_err(inf)?;
            }
        }
        let session = builder.commit_from_file(model).map_err(inf)?;
        if !session.inputs().iter().any(|o| o.name() == m.input_name) {
            return Err(AiError::Manifest(format!("model has no input named '{}'", m.input_name)));
        }
        if !session.outputs().iter().any(|o| o.name() == m.output_name) {
            return Err(AiError::Manifest(format!("model has no output named '{}'", m.output_name)));
        }
        Ok(OrtModel { session, _env: env, input: m.input_name.clone(), output: m.output_name.clone(), chunk: m.chunk_samples(), batch: m.layout == "batch_bt", ratio: m.ratio(), provider: want })
    }

    /// Verifies the file hash, then loads the model on the best working provider. The note explains a fallback.
    pub fn load(model: &Path, m: &Manifest, want: Provider) -> Result<(Self, Option<String>)> {
        m.verify_file(model)?;
        let zeros = vec![vec![0.0f32; m.chunk_samples()]; 2];
        let (mut s, used, note) = load_best(&m.sha256, want, |p| Self::try_load(model, m, p), |s: &mut Self| s.run(&zeros).map(|_| ()))?;
        s.provider = used;
        Ok((s, note))
    }
}

impl Model for OrtModel {
    fn run(&mut self, chunk: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
        let n = self.chunk;
        if chunk.len() != 2 || chunk.iter().any(|c| c.len() != n) {
            return Err(AiError::BadOutput("input chunk has the wrong shape".into()));
        }
        let mut data = Vec::with_capacity(2 * n);
        data.extend_from_slice(&chunk[0]);
        data.extend_from_slice(&chunk[1]);
        if self.batch {
            // One `[1, N]` run per channel (some exports fail with batch > 1).
            let m = n * self.ratio;
            let mut res = Vec::with_capacity(2);
            for c in 0..2 {
                let t = Tensor::from_array(([1usize, n], chunk[c].clone().into_boxed_slice())).map_err(inf)?;
                let o = self.session.run(ort::inputs![self.input.as_str() => t]).map_err(inf)?;
                let (_, d) = o[self.output.as_str()].try_extract_tensor::<f32>().map_err(inf)?;
                if d.len() != m {
                    return Err(AiError::BadOutput(format!("expected {m} samples, got {}", d.len())));
                }
                res.push(d.to_vec());
            }
            return Ok(res);
        }
        let shape_in: Vec<usize> = vec![1, 2, n];
        let tensor = Tensor::from_array((shape_in, data.into_boxed_slice())).map_err(inf)?;
        let outputs = self.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(inf)?;
        let (shape, out) = outputs[self.output.as_str()].try_extract_tensor::<f32>().map_err(inf)?;
        let dims: Vec<i64> = shape.iter().copied().collect();
        let ok = out.len() == 2 * n && (dims == [1, 2, n as i64] || dims == [2, n as i64]);
        if !ok {
            return Err(AiError::BadOutput(format!("unexpected output shape {dims:?}, expected [1, 2, {n}]")));
        }
        Ok(vec![out[..n].to_vec(), out[n..].to_vec()])
    }
}

/// A stem-separation model (e.g. HT-Demucs): `[1, 2, seg]` in, `[1, stems, 2, seg]` out.
pub struct OrtStemModel {
    session: Session,
    _env: std::sync::Arc<Environment>,
    input: String,
    output: String,
    segment: usize,
    stems: usize,
    pub provider: Provider,
}

impl OrtStemModel {
    fn try_load(model: &Path, m: &StemManifest, want: Provider) -> Result<Self> {
        let eps = OrtModel::providers(want)?;
        let env = shared_env()?;
        let mut builder = Session::builder(&env).map_err(inf)?;
        if !eps.is_empty() {
            builder = builder.with_execution_providers(eps).map_err(inf)?;
        }
        if want == Provider::DirectMl {
            // Recommended by ONNX Runtime for DirectML: no memory-pattern planning, sequential execution.
            builder = builder.with_memory_pattern(false).map_err(inf)?.with_parallel_execution(false).map_err(inf)?;
            if std::env::var_os("M3AMRS_DML_OPT1").is_some() {
                builder = builder.with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level1).map_err(inf)?;
            }
        }
        let session = builder.commit_from_file(model).map_err(inf)?;
        if !session.inputs().iter().any(|o| o.name() == m.input_name) {
            return Err(AiError::Manifest(format!("model has no input named '{}'", m.input_name)));
        }
        if !session.outputs().iter().any(|o| o.name() == m.output_name) {
            return Err(AiError::Manifest(format!("model has no output named '{}'", m.output_name)));
        }
        Ok(OrtStemModel { session, _env: env, input: m.input_name.clone(), output: m.output_name.clone(), segment: m.segment_samples, stems: m.stems.len(), provider: want })
    }

    /// Verifies the file hash and loads the model on the best working provider (GPU providers are test-run first).
    pub fn load(model: &Path, m: &StemManifest, want: Provider) -> Result<(Self, Option<String>)> {
        m.verify_file(model)?;
        let zeros = vec![vec![0.0f32; m.segment_samples]; 2];
        let (mut s, used, note) = load_best(&m.sha256, want, |p| Self::try_load(model, m, p), |s: &mut Self| s.run(&zeros).map(|_| ()))?;
        s.provider = used;
        Ok((s, note))
    }
}

impl StemModel for OrtStemModel {
    fn run(&mut self, chunk: &[Vec<f32>]) -> Result<Vec<Vec<Vec<f32>>>> {
        let n = self.segment;
        if chunk.len() != 2 || chunk.iter().any(|c| c.len() != n) {
            return Err(AiError::BadOutput("input chunk has the wrong shape".into()));
        }
        let mut data = Vec::with_capacity(2 * n);
        data.extend_from_slice(&chunk[0]);
        data.extend_from_slice(&chunk[1]);
        let tensor = Tensor::from_array(([1usize, 2, n], data.into_boxed_slice())).map_err(inf)?;
        let outputs = self.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(inf)?;
        let (shape, out) = outputs[self.output.as_str()].try_extract_tensor::<f32>().map_err(inf)?;
        let dims: Vec<i64> = shape.iter().copied().collect();
        let s = self.stems;
        if out.len() != s * 2 * n || !(dims == [1, s as i64, 2, n as i64] || dims == [s as i64, 2, n as i64]) {
            return Err(AiError::BadOutput(format!("unexpected output shape {dims:?}, expected [1, {s}, 2, {n}]")));
        }
        Ok((0..s).map(|k| (0..2).map(|c| out[(k * 2 + c) * n..(k * 2 + c + 1) * n].to_vec()).collect()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::sha256_hex;
    use crate::pipeline::generate_delta;
    use restore_core::AudioBuffer;
    use std::sync::atomic::AtomicBool;

    fn setup(name: &str, gain: f32) -> (std::path::PathBuf, Manifest) {
        let d = std::env::temp_dir().join(format!("restore-ai-ort-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let onnx = d.join("gain.onnx");
        std::fs::write(&onnx, crate::testing::gain_model(48000, gain)).unwrap();
        let sha = sha256_hex(&onnx).unwrap();
        let m: Manifest = serde_json::from_str(&format!(
            r#"{{"model_id":"gain","version":"1","file":"gain.onnx","sha256":"{sha}","license":"MIT","sample_rate":48000,
                "input_name":"input","output_name":"output","chunk_secs":1.0,"overlap_secs":0.25}}"#
        ))
        .unwrap();
        (onnx, m)
    }

    #[test]
    fn real_onnx_runtime_end_to_end_with_a_gain_model() {
        let (onnx, m) = setup("e2e", 1.5);
        let (mut model, note) = OrtModel::load(&onnx, &m, Provider::Cpu).expect("load");
        assert!(note.is_none());
        // Direct run: y = 1.5 x.
        let x: Vec<Vec<f32>> = (0..2).map(|c| (0..48000).map(|i| 0.1 * ((i + c * 7) as f32 * 0.05).sin()).collect()).collect();
        let y = model.run(&x).unwrap();
        for c in 0..2 {
            for i in (0..48000).step_by(997) {
                assert!((y[c][i] - 1.5 * x[c][i]).abs() < 1e-6);
            }
        }
        // Full pipeline: delta = HP(0.5 x). A 12 kHz component must come through, 300 Hz must not.
        let n = 48000 * 3;
        let mk = |ph: f64| -> Vec<f32> {
            (0..n)
                .map(|i| {
                    let t = i as f64 / 48000.0;
                    (0.2 * (2.0 * std::f64::consts::PI * 300.0 * t + ph).sin() + 0.1 * (2.0 * std::f64::consts::PI * 12000.0 * t + ph).sin()) as f32
                })
                .collect()
        };
        let src = AudioBuffer::new(48000, vec![mk(0.0), mk(0.4)]);
        let (d, st) = generate_delta(&src, &mut model, &m, None, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(d.frames(), n);
        assert!(st.chunks >= 3);
        // The model adds 0.5 x, so the delta must equal HP(0.5 x) at the 10 kHz default edge.
        let half: Vec<f32> = src.channels[0].iter().map(|v| 0.5 * v).collect();
        let want = crate::pipeline::hp_zero_phase(&half, 48000.0, 10000.0);
        let (a, b) = (24000, n - 24000);
        let err: f64 = (a..b).map(|i| ((d.channels[0][i] - want[i]) as f64).powi(2)).sum::<f64>().sqrt();
        let refe: f64 = (a..b).map(|i| (want[i] as f64).powi(2)).sum::<f64>().sqrt();
        assert!(20.0 * (err / refe).log10() < -35.0, "delta mismatch {:.1} dB", 20.0 * (err / refe).log10());
        // ... and it carries the 12 kHz tone but practically nothing of the 300 Hz one.
        let low = restore_dsp::filters::lr4_lowpass(&d.channels[0][a..b], 48000.0, 1000.0);
        let rms = |v: &[f32]| (v.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
        assert!(rms(&low) < 0.002 * 0.5 + 1e-4 && rms(&d.channels[0][a..b]) > 0.01);
        let _ = std::fs::remove_dir_all(onnx.parent().unwrap());
    }

    #[test]
    fn hash_mismatch_missing_names_and_provider_fallback() {
        let (onnx, mut m) = setup("neg", 2.0);
        // Provider that is not compiled in: falls back to CPU and says why.
        let (_, note) = OrtModel::load(&onnx, &m, Provider::Cuda).expect("falls back to CPU");
        if !cfg!(feature = "cuda") {
            assert!(note.is_some_and(|n| n.contains("CPU")));
        }
        // Wrong tensor name.
        let mut bad = m.clone();
        bad.input_name = "nope".into();
        assert!(OrtModel::load(&onnx, &bad, Provider::Cpu).is_err());
        // Tampered model.
        std::fs::write(&onnx, b"garbage").unwrap();
        assert!(matches!(OrtModel::load(&onnx, &m, Provider::Cpu), Err(AiError::HashMismatch { .. })));
        // Hash matches but the bytes are not an ONNX model.
        m.sha256 = sha256_hex(&onnx).unwrap();
        assert!(OrtModel::load(&onnx, &m, Provider::Cpu).is_err());
        let _ = std::fs::remove_dir_all(onnx.parent().unwrap());
    }
}

// ---------------------------------------------------------------------------------------------
// HT-Demucs "core" graphs (STFT on the host) and the architecture-agnostic loader

/// The network half of HT-Demucs: inputs `(mix [1,2,seg], mag [1,4,freq,frames])`,
/// outputs `(spec [1,stems,4,freq,frames], wav [1,stems,2,seg])`.
pub struct OrtCoreNet {
    session: Session,
    _env: std::sync::Arc<Environment>,
    inputs: [String; 2],
    outputs: [String; 2],
    seg: usize,
    freq: usize,
    frames: usize,
    stems: usize,
}

impl OrtCoreNet {
    fn try_load(model: &Path, m: &StemManifest, want: Provider) -> Result<Self> {
        let eps = OrtModel::providers(want)?;
        let env = shared_env()?;
        let mut builder = Session::builder(&env).map_err(inf)?;
        if !eps.is_empty() {
            builder = builder.with_execution_providers(eps).map_err(inf)?;
        }
        if want == Provider::DirectMl {
            builder = builder.with_memory_pattern(false).map_err(inf)?.with_parallel_execution(false).map_err(inf)?;
        }
        let session = builder.commit_from_file(model).map_err(inf)?;
        if session.inputs().len() != 2 || session.outputs().len() != 2 {
            return Err(AiError::Manifest(format!("expected a 2-in/2-out graph, got {}/{}", session.inputs().len(), session.outputs().len())));
        }
        let inputs = [session.inputs()[0].name().to_string(), session.inputs()[1].name().to_string()];
        let outputs = [session.outputs()[0].name().to_string(), session.outputs()[1].name().to_string()];
        let freq = m.nfft / 2;
        let frames = m.segment_samples.div_ceil(m.hop);
        Ok(OrtCoreNet { session, _env: env, inputs, outputs, seg: m.segment_samples, freq, frames, stems: m.stems.len() })
    }
}

impl crate::demucs_core::CoreNet for OrtCoreNet {
    fn run(&mut self, mix: &[f32], mag: &[f32]) -> Result<(Vec<f32>, Vec<f32>)> {
        let mix_t = Tensor::from_array(([1usize, 2, self.seg], mix.to_vec().into_boxed_slice())).map_err(inf)?;
        let mag_t = Tensor::from_array(([1usize, 4, self.freq, self.frames], mag.to_vec().into_boxed_slice())).map_err(inf)?;
        let outputs = self.session.run(ort::inputs![self.inputs[0].as_str() => mix_t, self.inputs[1].as_str() => mag_t]).map_err(inf)?;
        let (s_shape, spec) = outputs[self.outputs[0].as_str()].try_extract_tensor::<f32>().map_err(inf)?;
        let (w_shape, wav) = outputs[self.outputs[1].as_str()].try_extract_tensor::<f32>().map_err(inf)?;
        let (want_spec, want_wav) = (self.stems * 4 * self.freq * self.frames, self.stems * 2 * self.seg);
        if spec.len() != want_spec || wav.len() != want_wav {
            let (a, b): (Vec<i64>, Vec<i64>) = (s_shape.iter().copied().collect(), w_shape.iter().copied().collect());
            return Err(AiError::BadOutput(format!("unexpected output shapes {a:?} / {b:?}")));
        }
        Ok((spec.to_vec(), wav.to_vec()))
    }
}

/// Either architecture behind one type, so callers do not care which model file they were given.
pub struct AnyStem {
    inner: Box<dyn StemModel>,
    pub provider: Provider,
}

impl StemModel for AnyStem {
    fn prepare(&mut self, mix: &[Vec<f32>]) {
        self.inner.prepare(mix)
    }
    fn run(&mut self, chunk: &[Vec<f32>]) -> Result<Vec<Vec<Vec<f32>>>> {
        self.inner.run(chunk)
    }
}

impl AnyStem {
    fn build(model: &Path, m: &StemManifest, p: Provider) -> Result<Box<dyn StemModel>> {
        if m.arch == "demucs_core" {
            let net = OrtCoreNet::try_load(model, m, p)?;
            Ok(Box::new(crate::demucs_core::DemucsCore::new(Box::new(net), m.nfft, m.hop, m.segment_samples, m.stems.len())?))
        } else {
            Ok(Box::new(OrtStemModel::try_load(model, m, p)?))
        }
    }

    /// Verify the hash, then load on the best working provider (GPU providers are test-run first).
    pub fn load(model: &Path, m: &StemManifest, want: Provider) -> Result<(Self, Option<String>)> {
        m.verify_file(model)?;
        let zeros = vec![vec![0.0f32; m.segment_samples]; 2];
        let (inner, used, note) = load_best(&m.sha256, want, |p| Self::build(model, m, p), |s: &mut Box<dyn StemModel>| {
            s.prepare(&zeros);
            s.run(&zeros).map(|_| ())
        })?;
        Ok((AnyStem { inner, provider: used }, note))
    }
}
