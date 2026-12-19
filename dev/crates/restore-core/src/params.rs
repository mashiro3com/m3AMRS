use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};

pub const PRESET_SCHEMA_VERSION: u32 = 1;

/// Per-module Amount, 0..=100.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Amounts {
    pub clarity: f32,
    pub density: f32,
    pub air: f32,
    pub depth: f32,
    pub punch: f32,
    pub texture: f32,
}

impl Amounts {
    pub const ZERO: Amounts = Amounts {
        clarity: 0.0,
        density: 0.0,
        air: 0.0,
        depth: 0.0,
        punch: 0.0,
        texture: 0.0,
    };

    pub fn clamped(self) -> Self {
        let c = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 100.0)
            } else {
                0.0
            }
        };
        Amounts {
            clarity: c(self.clarity),
            density: c(self.density),
            air: c(self.air),
            depth: c(self.depth),
            punch: c(self.punch),
            texture: c(self.texture),
        }
    }
}

impl Default for Amounts {
    fn default() -> Self {
        Preset::NeutralRestore.amounts()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Enabled {
    pub clarity: bool,
    pub density: bool,
    pub air: bool,
    pub depth: bool,
    pub punch: bool,
    pub texture: bool,
}

impl Default for Enabled {
    fn default() -> Self {
        Enabled {
            clarity: true,
            density: true,
            air: true,
            depth: true,
            punch: true,
            texture: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputSettings {
    /// True-peak ceiling in dBTP (-3.0..=-0.3).
    pub ceiling_dbtp: f32,
    /// None = match source integrated loudness. Some(x) = manual LUFS target.
    pub target_lufs: Option<f32>,
    /// Disable loudness matching entirely.
    pub loudness_match: bool,
    /// Maximizer: raise integrated loudness to this LUFS (true-peak limited). None = off.
    #[serde(default)]
    pub maximizer_lufs: Option<f32>,
}

impl Default for OutputSettings {
    fn default() -> Self {
        OutputSettings {
            ceiling_dbtp: -1.0,
            target_lufs: None,
            loudness_match: true,
            maximizer_lufs: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Params {
    pub amounts: Amounts,
    pub enabled: Enabled,
    pub output: OutputSettings,
    #[serde(default)]
    pub fx: crate::fx::FxSettings,
}

impl Params {
    pub fn validated(mut self) -> Self {
        self.amounts = self.amounts.clamped();
        self.fx = self.fx.validated();
        let c = self.output.ceiling_dbtp;
        self.output.ceiling_dbtp = if c.is_finite() {
            c.clamp(-3.0, -0.3)
        } else {
            -1.0
        };
        if let Some(m) = self.output.maximizer_lufs {
            self.output.maximizer_lufs = if m.is_finite() { Some(m.clamp(-16.0, -5.0)) } else { None };
        }
        if let Some(t) = self.output.target_lufs {
            self.output.target_lufs = if t.is_finite() {
                Some(t.clamp(-40.0, -5.0))
            } else {
                None
            };
        }
        self
    }

    /// Effective 0..1 strength for a module (0 when disabled).
    pub fn strength(amount: f32, enabled: bool) -> f32 {
        if enabled {
            (amount / 100.0).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn is_bypass(&self) -> bool {
        let a = &self.amounts;
        let e = &self.enabled;
        let z = |v: f32, on: bool| !on || v <= 0.0;
        z(a.clarity, e.clarity)
            && z(a.density, e.density)
            && z(a.air, e.air)
            && z(a.depth, e.depth)
            && z(a.punch, e.punch)
            && z(a.texture, e.texture)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    NeutralRestore,
    AiryElectronic,
    WarmAndFull,
    VocalFocus,
    Transparent,
    Bypass,
}

impl Preset {
    pub const ALL: [Preset; 6] = [
        Preset::NeutralRestore,
        Preset::AiryElectronic,
        Preset::WarmAndFull,
        Preset::VocalFocus,
        Preset::Transparent,
        Preset::Bypass,
    ];

    pub fn amounts(self) -> Amounts {
        let (clarity, density, air, depth, punch, texture) = match self {
            Preset::NeutralRestore => (40., 30., 35., 20., 60., 55.),
            Preset::AiryElectronic => (35., 20., 55., 25., 60., 55.),
            Preset::WarmAndFull => (30., 40., 20., 15., 20., 25.),
            Preset::VocalFocus => (45., 20., 30., 10., 15., 30.),
            Preset::Transparent => (20., 10., 15., 0., 10., 10.),
            Preset::Bypass => (0., 0., 0., 0., 0., 0.),
        };
        Amounts {
            clarity,
            density,
            air,
            depth,
            punch,
            texture,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Preset::NeutralRestore => "Neutral Restore",
            Preset::AiryElectronic => "Airy Electronic",
            Preset::WarmAndFull => "Warm & Full",
            Preset::VocalFocus => "Vocal Focus",
            Preset::Transparent => "Transparent",
            Preset::Bypass => "Bypass",
        }
    }

    /// Accepts "neutral", "neutral-restore", "Neutral Restore", "airy", ...
    pub fn parse(s: &str) -> Option<Preset> {
        let k: String = s
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        Some(match k.as_str() {
            "neutral" | "neutralrestore" | "default" => Preset::NeutralRestore,
            "airy" | "airyelectronic" => Preset::AiryElectronic,
            "warm" | "warmfull" | "warmandfull" => Preset::WarmAndFull,
            "vocal" | "vocalfocus" => Preset::VocalFocus,
            "transparent" => Preset::Transparent,
            "bypass" => Preset::Bypass,
            _ => return None,
        })
    }

    pub fn params(self) -> Params {
        Params {
            amounts: self.amounts(),
            ..Params::default_with(self.amounts())
        }
    }
}

impl Params {
    fn default_with(amounts: Amounts) -> Params {
        Params {
            amounts,
            enabled: Enabled::default(),
            output: OutputSettings::default(),
            fx: Default::default(),
        }
    }
}

/// On-disk preset (JSON).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PresetFile {
    pub schema_version: u32,
    pub name: String,
    pub amounts: Amounts,
    #[serde(default)]
    pub enabled: Enabled,
    #[serde(default)]
    pub output: OutputSettings,
    #[serde(default)]
    pub fx: crate::fx::FxSettings,
}

impl PresetFile {
    pub fn from_params(name: &str, p: &Params) -> Self {
        PresetFile {
            schema_version: PRESET_SCHEMA_VERSION,
            name: name.to_string(),
            amounts: p.amounts,
            enabled: p.enabled,
            output: p.output,
            fx: p.fx,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("preset serializes")
    }

    pub fn from_json(s: &str) -> Result<Params> {
        let f: PresetFile =
            serde_json::from_str(s).map_err(|e| CoreError::Preset(e.to_string()))?;
        if f.schema_version > PRESET_SCHEMA_VERSION {
            return Err(CoreError::Preset(format!(
                "preset schema_version {} is newer than supported {}",
                f.schema_version, PRESET_SCHEMA_VERSION
            )));
        }
        Ok(Params {
            amounts: f.amounts,
            enabled: f.enabled,
            output: f.output,
            fx: f.fx,
        }
        .validated())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypass_preset_is_bypass() {
        assert!(Preset::Bypass.params().is_bypass());
        assert!(!Preset::NeutralRestore.params().is_bypass());
    }

    #[test]
    fn preset_roundtrip_and_future_version() {
        let p = Preset::AiryElectronic.params();
        let j = PresetFile::from_params("x", &p).to_json();
        assert_eq!(PresetFile::from_json(&j).unwrap(), p);
        let future = j.replace("\"schema_version\": 1", "\"schema_version\": 99");
        assert!(PresetFile::from_json(&future).is_err());
    }

    #[test]
    fn validated_clamps() {
        let mut p = Params::default();
        p.amounts.air = f32::NAN;
        p.amounts.clarity = 500.0;
        p.output.ceiling_dbtp = 3.0;
        let v = p.validated();
        assert_eq!(v.amounts.air, 0.0);
        assert_eq!(v.amounts.clarity, 100.0);
        assert_eq!(v.output.ceiling_dbtp, -0.3);
    }
}
