//! App settings persisted to %APPDATA%\m3AMRS\settings.json.

use restore_core::{Params, Preset};
use restore_dsp::Advanced;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub params: Params,
    pub intensity: f32,
    pub bass: f32,
    pub max_on: bool,
    pub max_lufs: f32,
    pub device_id: Option<String>,
    /// Export format id (see `restore_io::OutFormat::id`).
    pub format: String,
    pub volume: f32,
    /// 0 = match source loudness, 1 = manual target, 2 = off.
    pub loudness_mode: u8,
    pub target_lufs: f32,
    pub adv: Advanced,
    pub ai_manifest: Option<String>,
    pub ai_provider: String,
    pub stem_manifest: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            params: Preset::NeutralRestore.params(),
            intensity: 2.0,
            bass: 90.0,
            max_on: false,
            max_lufs: -10.0,
            device_id: None,
            format: "wav-24".into(),
            volume: 0.8,
            loudness_mode: 0,
            target_lufs: -14.0,
            adv: Advanced::default(),
            ai_manifest: None,
            ai_provider: "auto".into(),
            stem_manifest: None,
        }
    }
}

impl AppSettings {
    pub fn path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("m3AMRS").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(p) = Self::path() else { return Self::default() };
        let Ok(s) = std::fs::read_to_string(p) else { return Self::default() };
        let mut a: AppSettings = serde_json::from_str(&s).unwrap_or_default();
        a.params = a.params.validated();
        a.intensity = a.intensity.clamp(0.0, 3.0);
        a.bass = a.bass.clamp(0.0, 200.0);
        a.max_lufs = a.max_lufs.clamp(-16.0, -6.0);
        a.volume = a.volume.clamp(0.0, 1.0);
        a.target_lufs = a.target_lufs.clamp(-24.0, -6.0);
        a
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }
}
