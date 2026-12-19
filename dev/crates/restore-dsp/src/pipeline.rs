//! Fixed processing order: Clarity -> Punch -> Density -> Texture -> Air -> Depth.
//! Loudness trim and the limiter are applied by the engine afterwards.

use crate::{air, clarity, density, depth, punch, texture};
use restore_core::{AudioBuffer, Params};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Advanced {
    pub clarity: clarity::ClarityOpts,
    pub density: density::DensityOpts,
    pub air: air::AirOpts,
    pub depth: depth::DepthOpts,
    pub punch: punch::PunchOpts,
    pub texture: texture::TextureOpts,
    /// Remove Side below this frequency (Hz); 0 = off.
    pub bass_mono_hz: f32,
    /// Global multiplier on every module strength (1.0 = spec behaviour).
    pub intensity: f32,
}

impl Default for Advanced {
    fn default() -> Self {
        Advanced {
            clarity: Default::default(),
            density: Default::default(),
            air: Default::default(),
            depth: Default::default(),
            punch: Default::default(),
            texture: Default::default(),
            bass_mono_hz: 90.0,
            intensity: 2.0,
        }
    }
}

/// Analysis-derived information handed to the DSP.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub cutoff_hz: Option<f32>,
    /// High-band delta from an AI model (same rate and length as the buffer), replacing the Air synthesis.
    pub ai_delta: Option<std::sync::Arc<AudioBuffer>>,
}

#[derive(Clone, Debug, Default)]
pub struct StageReport {
    pub clarity: Option<clarity::ClarityStats>,
    pub punch: Option<punch::PunchStats>,
    pub air: Option<air::AirStats>,
    pub depth: Option<depth::DepthStats>,
    pub warnings: Vec<String>,
}

pub fn run_stages(buf: &mut AudioBuffer, p: &Params, adv: &Advanced, ctx: &Context) -> StageReport {
    run_stages_with(buf, p, adv, ctx, &|| false)
}

/// Like [`run_stages`], but polls `cancelled` before each stage; stages after a cancel are skipped
/// (the buffer is then only partially processed and must be discarded by the caller).
pub fn run_stages_with(buf: &mut AudioBuffer, p: &Params, adv: &Advanced, ctx: &Context, cancelled: &dyn Fn() -> bool) -> StageReport {
    let mut rep = StageReport::default();
    let rate = buf.sample_rate;
    let a = &p.amounts;
    let e = &p.enabled;
    let k = adv.intensity.clamp(0.0, 3.0);
    let s = |amt: f32, on: bool| (Params::strength(amt, on) * k).min(2.5);

    let (sc, sp, sn, st, sa, sd) = (
        s(a.clarity, e.clarity),
        s(a.punch, e.punch),
        s(a.density, e.density),
        s(a.texture, e.texture),
        s(a.air, e.air),
        s(a.depth, e.depth),
    );

    if sc > 0.0 && !cancelled() {
        rep.clarity = Some(clarity::process(&mut buf.channels, rate, sc, &adv.clarity));
    }
    if sp > 0.0 && !cancelled() {
        rep.punch = Some(punch::process(&mut buf.channels, rate, sp, &adv.punch));
    }
    if sn > 0.0 && !cancelled() {
        density::process(&mut buf.channels, rate, sn, &adv.density);
    }
    if st > 0.0 && !cancelled() {
        texture::process(&mut buf.channels, rate, st, &adv.texture);
    }
    if sa > 0.0 && !cancelled() {
        let mut o = adv.air;
        if o.cutoff_hz.is_none() {
            o.cutoff_hz = ctx.cutoff_hz;
        }
        let ext = ctx.ai_delta.as_ref().filter(|d| d.sample_rate == rate && d.frames() == buf.frames());
        let stats = air::process_ext(&mut buf.channels, rate, sa, &o, ext.map(|d| d.channels.as_slice()));
        if stats.protection_max_db > 3.0 {
            rep.warnings.push(format!(
                "Air: HF protection reduced supplements by up to {:.1} dB (harsh high band suspected)",
                stats.protection_max_db
            ));
        }
        rep.air = Some(stats);
    }
    if sd > 0.0 && !cancelled() {
        let stats = depth::process(&mut buf.channels, rate, sd, &adv.depth);
        if let Some(r) = stats.skipped_reason {
            rep.warnings.push(format!("Depth: {r}"));
        }
        if stats.reduced {
            rep.warnings
                .push("Depth: correlation worsened, width/ambience halved".into());
        }
        rep.depth = Some(stats);
    }
    if adv.bass_mono_hz > 0.0 {
        depth::bass_mono(&mut buf.channels, rate, adv.bass_mono_hz);
    }
    rep.warnings.retain(|w| !w.is_empty());
    rep
}
