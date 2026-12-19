//! Known public ONNX models and an explicit, hash-checked download (never automatic).
//!
//! Files go to `%LOCALAPPDATA%\m3AMRS\models\<id>\`. The download uses the `curl.exe` that ships with
//! Windows 10/11 (hidden window); the file is verified against the pinned SHA-256 before it is used.

use crate::manifest::sha256_hex;
use crate::{AiError, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub struct CatalogEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size_bytes: u64,
    pub note: &'static str,
}

pub const LICENSE_NOTE: &str = "コードは MIT。重みは Meta の HT-Demucs で、配布元は「非商用（CC BY-NC 4.0）」の条件が付くと説明しています。商用利用・再配布の前に、上流の条件を確認してください";

pub static CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        id: "htdemucs",
        label: "HT-Demucs（標準・fp32）",
        file: "htdemucs.onnx",
        url: "https://huggingface.co/HRSadeghi/demucs-onnx/resolve/main/htdemucs.onnx",
        sha256: "abaac48bc8fd55fa672268c8f13228b9b00f52f0c4cd10945048982eca4643bc",
        size_bytes: 168_683_222,
        note: "fp32、168 MB",
    },
    CatalogEntry {
        id: "htdemucs_fp16",
        label: "HT-Demucs（fp16・軽量）",
        file: "htdemucs_fp16.onnx",
        url: "https://huggingface.co/HRSadeghi/demucs-onnx/resolve/main/htdemucs_fp16.onnx",
        sha256: "96642ae30dd64e1c464765973090c3ea380f49b850b5a1f2f7c63308f306155c",
        size_bytes: 91_312_383,
        note: "半精度の重み、91 MB",
    },
];

pub fn models_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("m3AMRS").join("models"))
}

impl CatalogEntry {
    pub fn dir(&self) -> Option<PathBuf> {
        models_dir().map(|d| d.join("htdemucs-core"))
    }

    pub fn manifest_path(&self) -> Option<PathBuf> {
        self.dir().map(|d| d.join(format!("{}.manifest.json", self.id)))
    }

    pub fn is_installed(&self) -> bool {
        self.manifest_path().is_some_and(|m| m.exists()) && self.dir().is_some_and(|d| d.join(self.file).exists())
    }

    pub fn manifest_json(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({
            "model_id": format!("{} (core)", self.id),
            "version": "HRSadeghi/demucs-onnx, STFT on the host",
            "file": self.file,
            "sha256": self.sha256,
            "license": LICENSE_NOTE,
            "sample_rate": 44100,
            "arch": "demucs_core",
            "nfft": 4096,
            "hop": 1024,
            "input_name": "mix",
            "output_name": "spec",
            "segment_samples": 343980,
            "overlap_fraction": 0.25,
            "stems": ["drums", "bass", "other", "vocals"],
            "source_url": "https://huggingface.co/HRSadeghi/demucs-onnx",
            "notes": self.note,
        }))
        .expect("manifest serialises")
    }

    /// Download (explicit user action), verify the hash, write the manifest. Returns the manifest path.
    pub fn download(&self, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<PathBuf> {
        let dir = self.dir().ok_or_else(|| AiError::ModelFile("LOCALAPPDATA is not set".into()))?;
        self.download_to(&dir, progress, cancel)?;
        let mp = self.manifest_path().expect("dir exists");
        std::fs::write(&mp, self.manifest_json()).map_err(|e| AiError::ModelFile(e.to_string()))?;
        Ok(mp)
    }

    /// Download + verify into `dir` (no manifest).
    pub fn download_to(&self, dir: &std::path::Path, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<()> {
        std::fs::create_dir_all(&dir).map_err(|e| AiError::ModelFile(e.to_string()))?;
        let (dest, part) = (dir.join(self.file), dir.join(format!("{}.part", self.file)));
        let _ = std::fs::remove_file(&part);
        let mut cmd = std::process::Command::new("curl.exe");
        cmd.args(["-L", "--fail", "-sS", "-o"]).arg(&part).arg(self.url);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| AiError::ModelFile(format!("curl.exe could not be started: {e}")))?;
        loop {
            if cancel.load(Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&part);
                return Err(AiError::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let _ = std::fs::remove_file(&part);
                        return Err(AiError::ModelFile(format!("download failed ({status})")));
                    }
                    break;
                }
                Ok(None) => {
                    let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                    progress((got as f32 / self.size_bytes.max(1) as f32).min(0.99));
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => return Err(AiError::ModelFile(e.to_string())),
            }
        }
        let actual = sha256_hex(&part)?;
        if !actual.eq_ignore_ascii_case(self.sha256) {
            let _ = std::fs::remove_file(&part);
            return Err(AiError::HashMismatch { expected: self.sha256.to_string(), actual });
        }
        let _ = std::fs::remove_file(&dest);
        std::fs::rename(&part, &dest).map_err(|e| AiError::ModelFile(e.to_string()))?;
        progress(1.0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StemManifest;

    #[test]
    fn manifests_are_valid_and_pinned() {
        for e in CATALOG {
            let m: StemManifest = serde_json::from_str(&e.manifest_json()).unwrap();
            m.validate().unwrap();
            assert_eq!(m.sha256, e.sha256);
            assert_eq!(m.arch, "demucs_core");
            assert!(e.url.starts_with("https://huggingface.co/"));
        }
    }

    #[test]
    fn download_verifies_the_hash_and_cancels() {
        let d = std::env::temp_dir().join(format!("m3catalog-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let src = d.join("src.bin");
        std::fs::write(&src, vec![7u8; 100_000]).unwrap();
        let sha: &'static str = Box::leak(sha256_hex(&src).unwrap().into_boxed_str());
        let url: &'static str = Box::leak(format!("file:///{}", src.display().to_string().replace('\\', "/")).into_boxed_str());
        let entry = CatalogEntry { id: "test", label: "t", file: "t.onnx", url, sha256: sha, size_bytes: 100_000, note: "" };
        let _g = crate::cache::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("LOCALAPPDATA", d.join("local"));
        let mp = entry.download(&|_| {}, &AtomicBool::new(false)).expect("download");
        assert!(mp.exists() && entry.is_installed());
        let bad = CatalogEntry { sha256: "0000000000000000000000000000000000000000000000000000000000000000", ..entry };
        assert!(matches!(bad.download(&|_| {}, &AtomicBool::new(false)), Err(AiError::HashMismatch { .. })));
        assert!(matches!(bad.download(&|_| {}, &AtomicBool::new(true)), Err(AiError::Cancelled | AiError::HashMismatch { .. })));
        let _ = std::fs::remove_dir_all(&d);
    }
}

// ---------------------------------------------------------------------------------------------
// High-frequency regeneration model(s)

pub struct BweEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size_bytes: u64,
    pub note: &'static str,
}

pub const BWE_NOTE: &str = "音声（16 kHz→48 kHz）向けに学習された軽量モデルです。音楽での音質は未検証で、実験的です。Apache-2.0";

pub static BWE_CATALOG: &[BweEntry] = &[BweEntry {
    id: "flashsr",
    label: "FlashSR（高域補完・実験的）",
    file: "flashsr.onnx",
    url: "https://huggingface.co/YatharthS/FlashSR/resolve/main/onnx/model.onnx",
    sha256: "e255c76b227f16f7f392cc43677c38bd2c5aa129f042a2ba3eb03fb29e470c7a",
    size_bytes: 498_624,
    note: "500 KB、Apache-2.0",
}];

impl BweEntry {
    pub fn dir(&self) -> Option<PathBuf> {
        models_dir().map(|d| d.join(self.id))
    }

    pub fn manifest_path(&self) -> Option<PathBuf> {
        self.dir().map(|d| d.join(format!("{}.manifest.json", self.id)))
    }

    pub fn is_installed(&self) -> bool {
        self.manifest_path().is_some_and(|m| m.exists()) && self.dir().is_some_and(|d| d.join(self.file).exists())
    }

    pub fn manifest_json(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({
            "model_id": self.id,
            "version": "YatharthS/FlashSR onnx/model.onnx (HierSpeech++ upsampler)",
            "file": self.file,
            "sha256": self.sha256,
            "license": "Apache-2.0",
            "sample_rate": 16000,
            "output_rate": 48000,
            "channels": 2,
            "layout": "batch_bt",
            "delta_mode": "supplement",
            "input_name": "audio_values",
            "output_name": "reconstruction",
            "chunk_secs": 5.0,
            "overlap_secs": 0.5,
            "normalization": { "kind": "none" },
            "default_fc_hz": 10000.0,
            "tested_providers": ["CPU"],
            "notes": "Speech-trained 16 kHz -> 48 kHz upsampler. The generated band above the source cutoff is added as a capped supplement.",
        }))
        .expect("manifest serialises")
    }

    pub fn download(&self, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<PathBuf> {
        let e = CatalogEntry { id: self.id, label: self.label, file: self.file, url: self.url, sha256: self.sha256, size_bytes: self.size_bytes, note: self.note };
        let dir = self.dir().ok_or_else(|| AiError::ModelFile("LOCALAPPDATA is not set".into()))?;
        e.download_to(&dir, progress, cancel)?;
        let mp = self.manifest_path().expect("dir exists");
        std::fs::write(&mp, self.manifest_json()).map_err(|e| AiError::ModelFile(e.to_string()))?;
        Ok(mp)
    }
}

#[cfg(test)]
mod bwe_tests {
    use super::*;
    use crate::Manifest;

    #[test]
    fn bwe_manifest_is_valid() {
        for e in BWE_CATALOG {
            let m: Manifest = serde_json::from_str(&e.manifest_json()).unwrap();
            m.validate().unwrap();
            assert_eq!((m.ratio(), m.layout.as_str(), m.delta_mode.as_str()), (3, "batch_bt", "supplement"));
        }
    }
}
