//! Manual effects (EQ, compressor, saturator, enhancer, stereo/space): plain data, all `Copy` and
//! serialisable so they travel with presets and settings. The processing lives in `restore-dsp::fx`.

use serde::{Deserialize, Serialize};

pub const EQ_BANDS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BandKind {
    Bell,
    LowShelf,
    HighShelf,
    HighPass,
    LowPass,
    Notch,
}

impl BandKind {
    pub const ALL: [BandKind; 6] = [BandKind::Bell, BandKind::LowShelf, BandKind::HighShelf, BandKind::HighPass, BandKind::LowPass, BandKind::Notch];

    pub fn label(self) -> &'static str {
        match self {
            BandKind::Bell => "ベル（ピーク）",
            BandKind::LowShelf => "ローシェルフ",
            BandKind::HighShelf => "ハイシェルフ",
            BandKind::HighPass => "ローカット（ハイパス）",
            BandKind::LowPass => "ハイカット（ローパス）",
            BandKind::Notch => "ノッチ",
        }
    }

    /// Whether the band's gain control has any effect.
    pub fn uses_gain(self) -> bool {
        matches!(self, BandKind::Bell | BandKind::LowShelf | BandKind::HighShelf)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqBand {
    pub on: bool,
    pub kind: BandKind,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        EqBand { on: false, kind: BandKind::Bell, freq: 1000.0, gain_db: 0.0, q: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqFx {
    pub on: bool,
    pub bands: [EqBand; EQ_BANDS],
}

impl Default for EqFx {
    fn default() -> Self {
        let mk = |kind, freq, q| EqBand { on: false, kind, freq, gain_db: 0.0, q };
        EqFx {
            on: false,
            bands: [
                mk(BandKind::HighPass, 30.0, 0.71),
                mk(BandKind::LowShelf, 100.0, 0.71),
                mk(BandKind::Bell, 250.0, 1.0),
                mk(BandKind::Bell, 800.0, 1.0),
                mk(BandKind::Bell, 2500.0, 1.0),
                mk(BandKind::Bell, 6000.0, 1.0),
                mk(BandKind::HighShelf, 10000.0, 0.71),
                mk(BandKind::LowPass, 18000.0, 0.71),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompFx {
    pub on: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub knee_db: f32,
    pub makeup_db: f32,
    /// Wet amount (1.0 = fully compressed, lower = parallel compression).
    pub mix: f32,
}

impl Default for CompFx {
    fn default() -> Self {
        CompFx { on: false, threshold_db: -18.0, ratio: 3.0, attack_ms: 10.0, release_ms: 120.0, knee_db: 6.0, makeup_db: 0.0, mix: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SatKind {
    Soft,
    Tube,
    Tape,
}

impl SatKind {
    pub const ALL: [SatKind; 3] = [SatKind::Soft, SatKind::Tube, SatKind::Tape];
    pub fn label(self) -> &'static str {
        match self {
            SatKind::Soft => "ソフト（tanh）",
            SatKind::Tube => "真空管（偶数倍音）",
            SatKind::Tape => "テープ（やわらかい圧縮）",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SatFx {
    pub on: bool,
    pub kind: SatKind,
    pub drive_db: f32,
    pub mix: f32,
    pub out_db: f32,
}

impl Default for SatFx {
    fn default() -> Self {
        SatFx { on: false, kind: SatKind::Soft, drive_db: 6.0, mix: 1.0, out_db: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnhFx {
    pub on: bool,
    /// High-frequency exciter amount (0..1) above `hf_freq`.
    pub hf_amount: f32,
    pub hf_freq: f32,
    /// Bass enhancer amount (0..1): adds harmonics of the content below `bass_freq`.
    pub bass_amount: f32,
    pub bass_freq: f32,
}

impl Default for EnhFx {
    fn default() -> Self {
        EnhFx { on: false, hf_amount: 0.3, hf_freq: 5000.0, bass_amount: 0.0, bass_freq: 90.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpaceFx {
    pub on: bool,
    /// Side scale: 0 = mono, 1 = unchanged, 2 = double width.
    pub width: f32,
    pub mid_db: f32,
    pub side_db: f32,
    /// -1 (left) .. 1 (right) balance.
    pub balance: f32,
}

impl Default for SpaceFx {
    fn default() -> Self {
        SpaceFx { on: false, width: 1.0, mid_db: 0.0, side_db: 0.0, balance: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FxSettings {
    pub eq: EqFx,
    pub comp: CompFx,
    pub sat: SatFx,
    pub enh: EnhFx,
    pub space: SpaceFx,
}

impl FxSettings {
    /// True when no effect is switched on (the chain is skipped entirely).
    pub fn is_neutral(&self) -> bool {
        !(self.eq.on || self.comp.on || self.sat.on || self.enh.on || self.space.on)
    }

    pub fn validated(mut self) -> Self {
        let c = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        for b in self.eq.bands.iter_mut() {
            b.freq = c(b.freq, 20.0, 20_000.0, 1000.0);
            b.gain_db = c(b.gain_db, -24.0, 24.0, 0.0);
            b.q = c(b.q, 0.1, 18.0, 1.0);
        }
        let k = &mut self.comp;
        k.threshold_db = c(k.threshold_db, -60.0, 0.0, -18.0);
        k.ratio = c(k.ratio, 1.0, 20.0, 3.0);
        k.attack_ms = c(k.attack_ms, 0.1, 200.0, 10.0);
        k.release_ms = c(k.release_ms, 5.0, 2000.0, 120.0);
        k.knee_db = c(k.knee_db, 0.0, 24.0, 6.0);
        k.makeup_db = c(k.makeup_db, -12.0, 24.0, 0.0);
        k.mix = c(k.mix, 0.0, 1.0, 1.0);
        let s = &mut self.sat;
        s.drive_db = c(s.drive_db, 0.0, 30.0, 6.0);
        s.mix = c(s.mix, 0.0, 1.0, 1.0);
        s.out_db = c(s.out_db, -24.0, 12.0, 0.0);
        let e = &mut self.enh;
        e.hf_amount = c(e.hf_amount, 0.0, 1.0, 0.3);
        e.hf_freq = c(e.hf_freq, 2000.0, 12_000.0, 5000.0);
        e.bass_amount = c(e.bass_amount, 0.0, 1.0, 0.0);
        e.bass_freq = c(e.bass_freq, 40.0, 200.0, 90.0);
        let p = &mut self.space;
        p.width = c(p.width, 0.0, 2.0, 1.0);
        p.mid_db = c(p.mid_db, -12.0, 12.0, 0.0);
        p.side_db = c(p.side_db, -12.0, 12.0, 0.0);
        p.balance = c(p.balance, -1.0, 1.0, 0.0);
        self
    }
}
