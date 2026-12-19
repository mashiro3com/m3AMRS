//! Model manifest (spec 16.2): everything we need to know about a model is declared in a JSON file
//! next to it, and the model file's SHA-256 must match before it is loaded.

use crate::{AiError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_MODEL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Normalization {
    /// Feed the signal as is.
    None,
    /// Scale each chunk so its peak is `target_peak` before inference, and undo it afterwards.
    PeakPerChunk { target_peak: f32 },
}

impl Default for Normalization {
    fn default() -> Self {
        Normalization::None
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub model_id: String,
    pub version: String,
    /// Model file, relative to the manifest (or absolute).
    pub file: String,
    /// Lower-case hex SHA-256 of the model file.
    pub sha256: String,
    pub license: String,
    /// Sample rate the model expects and produces.
    pub sample_rate: u32,
    /// Number of audio channels in the tensor (stereo models only: 2).
    #[serde(default = "two")]
    pub channels: u16,
    pub input_name: String,
    pub output_name: String,
    /// Samples per inference chunk = `chunk_secs * sample_rate`.
    #[serde(default = "five")]
    pub chunk_secs: f32,
    #[serde(default = "one")]
    pub overlap_secs: f32,
    #[serde(default)]
    pub normalization: Normalization,
    /// Default lower edge (Hz) of the part of the model output that is used.
    #[serde(default = "default_fc")]
    pub default_fc_hz: f32,
    /// Output sample rate when the model upsamples (e.g. 16 kHz in, 48 kHz out). Must be a whole multiple of `sample_rate`.
    #[serde(default)]
    pub output_rate: Option<u32>,
    /// "stereo_bct": one `[1, 2, N]` tensor. "batch_bt": channels run as a batch, `[2, N]` in and `[2, N * ratio]` out.
    #[serde(default = "layout_default")]
    pub layout: String,
    /// "difference": delta = HP(model - original) (the model keeps what it should keep).
    /// "supplement": delta = HP(model output) (a generator of high-band content; the DSP caps and gates it).
    #[serde(default = "mode_default")]
    pub delta_mode: String,
    #[serde(default)]
    pub tested_providers: Vec<String>,
    #[serde(default)]
    pub notes: String,
}

fn layout_default() -> String {
    "stereo_bct".into()
}
fn mode_default() -> String {
    "difference".into()
}
fn two() -> u16 {
    2
}
fn five() -> f32 {
    5.0
}
fn one() -> f32 {
    1.0
}
fn default_fc() -> f32 {
    10_000.0
}

impl Manifest {
    pub fn chunk_samples(&self) -> usize {
        (self.chunk_secs * self.sample_rate as f32).round() as usize
    }

    pub fn overlap_samples(&self) -> usize {
        (self.overlap_secs * self.sample_rate as f32).round() as usize
    }

    pub fn out_rate(&self) -> u32 {
        self.output_rate.unwrap_or(self.sample_rate)
    }

    /// Output samples per input sample (1 for models that keep the rate).
    pub fn ratio(&self) -> usize {
        (self.out_rate() / self.sample_rate.max(1)) as usize
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |m: &str| Err(AiError::Manifest(m.to_string()));
        if self.channels != 2 {
            return bad("only stereo (2-channel) models are supported");
        }
        if !(8_000..=192_000).contains(&self.sample_rate) {
            return bad("sample_rate must be within 8000..=192000");
        }
        if !(0.5..=60.0).contains(&self.chunk_secs) {
            return bad("chunk_secs must be within 0.5..=60");
        }
        if self.overlap_secs < 0.0 || self.overlap_secs * 2.0 >= self.chunk_secs {
            return bad("overlap_secs must be >= 0 and less than half of chunk_secs");
        }
        if self.layout != "stereo_bct" && self.layout != "batch_bt" {
            return bad("layout must be 'stereo_bct' or 'batch_bt'");
        }
        if self.delta_mode != "difference" && self.delta_mode != "supplement" {
            return bad("delta_mode must be 'difference' or 'supplement'");
        }
        if self.out_rate() % self.sample_rate != 0 || self.out_rate() > 192_000 {
            return bad("output_rate must be a whole multiple of sample_rate");
        }
        if self.ratio() > 1 && self.delta_mode == "difference" {
            return bad("an upsampling model needs delta_mode 'supplement'");
        }
        if self.sha256.len() != 64 || !self.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return bad("sha256 must be 64 hex characters");
        }
        if self.input_name.is_empty() || self.output_name.is_empty() {
            return bad("input_name and output_name are required");
        }
        if let Normalization::PeakPerChunk { target_peak } = self.normalization {
            if !(0.01..=1.0).contains(&target_peak) {
                return bad("target_peak must be within 0.01..=1");
            }
        }
        Ok(())
    }

    /// Read and validate a manifest; returns it with the resolved model path.
    pub fn load(path: &Path) -> Result<(Manifest, PathBuf)> {
        let text = std::fs::read_to_string(path).map_err(|e| AiError::Manifest(format!("{}: {e}", path.display())))?;
        let m: Manifest = serde_json::from_str(&text).map_err(|e| AiError::Manifest(e.to_string()))?;
        m.validate()?;
        let model = {
            let f = PathBuf::from(&m.file);
            if f.is_absolute() { f } else { path.parent().unwrap_or(Path::new(".")).join(f) }
        };
        Ok((m, model))
    }

    /// Check the model file's size and SHA-256 against the manifest.
    pub fn verify_file(&self, model: &Path) -> Result<()> {
        let meta = std::fs::metadata(model).map_err(|e| AiError::ModelFile(format!("{}: {e}", model.display())))?;
        if meta.len() > MAX_MODEL_BYTES {
            return Err(AiError::ModelFile("model file is larger than 2 GiB".into()));
        }
        let actual = sha256_hex(model)?;
        if !actual.eq_ignore_ascii_case(&self.sha256) {
            return Err(AiError::HashMismatch { expected: self.sha256.to_lowercase(), actual });
        }
        Ok(())
    }
}

pub fn sha256_hex(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path).map_err(|e| AiError::ModelFile(format!("{}: {e}", path.display())))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| AiError::ModelFile(e.to_string()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample(file: &str, sha: &str) -> String {
        format!(
            r#"{{"model_id":"test","version":"1","file":"{file}","sha256":"{sha}","license":"MIT","sample_rate":48000,
               "input_name":"input","output_name":"output","chunk_secs":2.0,"overlap_secs":0.5}}"#
        )
    }

    #[test]
    fn validates_and_verifies_hash() {
        let d = std::env::temp_dir().join(format!("restore-ai-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("m.onnx"), b"not a real model").unwrap();
        let sha = sha256_hex(&d.join("m.onnx")).unwrap();
        assert_eq!(sha.len(), 64);
        std::fs::write(d.join("ok.json"), sample("m.onnx", &sha)).unwrap();
        let (m, p) = Manifest::load(&d.join("ok.json")).unwrap();
        assert_eq!(m.chunk_samples(), 96000);
        assert_eq!(m.overlap_samples(), 24000);
        m.verify_file(&p).unwrap();
        // Tampered file => hash mismatch.
        std::fs::write(d.join("m.onnx"), b"tampered").unwrap();
        assert!(matches!(m.verify_file(&p), Err(AiError::HashMismatch { .. })));
        // Invalid manifests are rejected.
        std::fs::write(d.join("bad.json"), sample("m.onnx", "xyz")).unwrap();
        assert!(Manifest::load(&d.join("bad.json")).is_err());
        let overlap = sample("m.onnx", &sha).replace("\"overlap_secs\":0.5", "\"overlap_secs\":1.5");
        std::fs::write(d.join("ov.json"), overlap).unwrap();
        assert!(Manifest::load(&d.join("ov.json")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}

// ---------------------------------------------------------------------------------------------
// Source-separation (stem) models

/// Manifest of a model that splits a stereo mix into several stems, e.g. HT-Demucs:
/// input `[1, 2, segment_samples]`, output `[1, stems, 2, segment_samples]`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StemManifest {
    pub model_id: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub license: String,
    pub sample_rate: u32,
    pub input_name: String,
    pub output_name: String,
    pub segment_samples: usize,
    #[serde(default = "quarter")]
    pub overlap_fraction: f32,
    /// Output order, e.g. ["drums", "bass", "other", "vocals"].
    pub stems: Vec<String>,
    /// "end_to_end" (STFT inside the graph) or "demucs_core" (STFT done by the host, see `demucs_core`).
    #[serde(default = "e2e")]
    pub arch: String,
    #[serde(default = "nfft_default")]
    pub nfft: usize,
    #[serde(default = "hop_default")]
    pub hop: usize,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub notes: String,
}

fn quarter() -> f32 {
    0.25
}
fn e2e() -> String {
    "end_to_end".into()
}
fn nfft_default() -> usize {
    4096
}
fn hop_default() -> usize {
    1024
}

impl StemManifest {
    pub fn validate(&self) -> Result<()> {
        let bad = |m: &str| Err(AiError::Manifest(m.to_string()));
        if !(8_000..=192_000).contains(&self.sample_rate) {
            return bad("sample_rate must be within 8000..=192000");
        }
        if !(4_096..=4_000_000).contains(&self.segment_samples) {
            return bad("segment_samples must be within 4096..=4000000");
        }
        if !(0.0..0.5).contains(&self.overlap_fraction) {
            return bad("overlap_fraction must be in 0..0.5");
        }
        if self.arch != "end_to_end" && self.arch != "demucs_core" {
            return bad("arch must be 'end_to_end' or 'demucs_core'");
        }
        if self.arch == "demucs_core" && (self.hop == 0 || self.nfft % self.hop != 0 || self.segment_samples < self.nfft) {
            return bad("invalid nfft / hop for a demucs_core model");
        }
        if self.stems.is_empty() || self.stems.len() > 16 {
            return bad("stems must list 1..=16 names");
        }
        if self.sha256.len() != 64 || !self.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return bad("sha256 must be 64 hex characters");
        }
        if self.input_name.is_empty() || self.output_name.is_empty() {
            return bad("input_name and output_name are required");
        }
        Ok(())
    }

    pub fn overlap_samples(&self) -> usize {
        (self.segment_samples as f32 * self.overlap_fraction) as usize
    }

    pub fn load(path: &Path) -> Result<(StemManifest, PathBuf)> {
        let text = std::fs::read_to_string(path).map_err(|e| AiError::Manifest(format!("{}: {e}", path.display())))?;
        let m: StemManifest = serde_json::from_str(&text).map_err(|e| AiError::Manifest(e.to_string()))?;
        m.validate()?;
        let model = {
            let f = PathBuf::from(&m.file);
            if f.is_absolute() { f } else { path.parent().unwrap_or(Path::new(".")).join(f) }
        };
        Ok((m, model))
    }

    pub fn verify_file(&self, model: &Path) -> Result<()> {
        let meta = std::fs::metadata(model).map_err(|e| AiError::ModelFile(format!("{}: {e}", model.display())))?;
        if meta.len() > MAX_MODEL_BYTES {
            return Err(AiError::ModelFile("model file is larger than 2 GiB".into()));
        }
        let actual = sha256_hex(model)?;
        if !actual.eq_ignore_ascii_case(&self.sha256) {
            return Err(AiError::HashMismatch { expected: self.sha256.to_lowercase(), actual });
        }
        Ok(())
    }
}
