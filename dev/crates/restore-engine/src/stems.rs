//! Per-stem editing on top of separated stems (spec extension: "edit by instrument").
//!
//! The result is formulated as a *correction of the original mix*:
//!
//! `out = mix + sum_i ( gain_i * fx_i(stem_i) - stem_i )`
//!
//! so with untouched controls (0 dB, no mute/solo, no effects) the output is exactly the original,
//! including whatever the separation model did not capture (the residual stays in the mix).

use restore_core::{audio::db_to_amp, AudioBuffer, Params};
use restore_dsp::{run_stages_with, Advanced, Context, StageReport};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StemControl {
    pub gain_db: f32,
    pub mute: bool,
    pub solo: bool,
    /// Multiplier on the global effect strength for this stem (0 = effects off, 1 = as the master, up to 2).
    pub fx_scale: f32,
}

impl Default for StemControl {
    fn default() -> Self {
        StemControl { gain_db: 0.0, mute: false, solo: false, fx_scale: 1.0 }
    }
}

/// Stems plus their controls, borrowed for one render.
pub struct StemMix<'a> {
    pub stems: &'a [AudioBuffer],
    pub controls: &'a [StemControl],
}

/// Linear gain of stem `i` after mute / solo rules (solo wins over mute of other stems).
pub fn effective_gain(controls: &[StemControl], i: usize) -> f32 {
    let any_solo = controls.iter().any(|c| c.solo);
    let c = controls[i];
    if (any_solo && !c.solo) || (!any_solo && c.mute) {
        0.0
    } else {
        db_to_amp(c.gain_db.clamp(-60.0, 12.0) as f64) as f32
    }
}

/// Turns `buf` (the mix) into the stem-edited mix. `stems` and `buf` must have the same shape.
pub fn apply_stems(
    buf: &mut AudioBuffer,
    stems: &[AudioBuffer],
    controls: &[StemControl],
    p: &Params,
    adv: &Advanced,
    ctx: &Context,
    cancelled: &dyn Fn() -> bool,
) -> StageReport {
    let mut report = StageReport::default();
    // The AI delta belongs to the full mix; it is not applied to individual stems.
    let stem_ctx = Context { cutoff_hz: ctx.cutoff_hz, ai_delta: None };
    for (i, stem) in stems.iter().enumerate() {
        if cancelled() {
            break;
        }
        let ctl = controls.get(i).copied().unwrap_or_default();
        if stem.num_channels() != buf.num_channels() || stem.frames() != buf.frames() {
            report.warnings.push(format!("stem {i} has a different length and was skipped"));
            continue;
        }
        let g = effective_gain(controls, i);
        let wants_fx = ctl.fx_scale > 0.0 && g > 0.0 && !p.is_bypass();
        if !wants_fx && (g - 1.0).abs() < 1e-6 {
            continue; // untouched: contributes nothing to the correction
        }
        let mut proc = stem.clone();
        if wants_fx {
            let mut a = *adv;
            a.intensity = (adv.intensity * ctl.fx_scale).clamp(0.0, 3.0);
            let r = run_stages_with(&mut proc, p, &a, &stem_ctx, cancelled);
            for w in r.warnings {
                if !report.warnings.contains(&w) {
                    report.warnings.push(w);
                }
            }
        }
        for c in 0..buf.num_channels() {
            for (k, out) in buf.channels[c].iter_mut().enumerate() {
                *out += g * proc.channels[c][k] - stem.channels[c][k];
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use restore_core::Preset;
    use std::f64::consts::PI;

    fn tone(f: f64, amp: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * PI * f * i as f64 / 48000.0).sin()) as f32).collect()
    }

    fn fixture() -> (AudioBuffer, Vec<AudioBuffer>) {
        let n = 48000 * 3;
        let (a, b) = (tone(110.0, 0.3, n), tone(1500.0, 0.2, n));
        let resid = tone(7000.0, 0.01, n);
        let mix: Vec<f32> = (0..n).map(|i| a[i] + b[i] + resid[i]).collect();
        (
            AudioBuffer::new(48000, vec![mix.clone(), mix]),
            vec![AudioBuffer::new(48000, vec![a.clone(), a]), AudioBuffer::new(48000, vec![b.clone(), b])],
        )
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn untouched_controls_return_the_original_mix_exactly() {
        let (mix, stems) = fixture();
        let mut out = mix.clone();
        let ctl = [StemControl { fx_scale: 0.0, ..Default::default() }; 2];
        apply_stems(&mut out, &stems, &ctl, &Preset::NeutralRestore.params(), &Advanced::default(), &Context::default(), &|| false);
        assert_eq!(out.channels, mix.channels);
    }

    #[test]
    fn mute_solo_and_gain_edit_only_their_stem_and_keep_the_residual() {
        let (mix, stems) = fixture();
        let none = Preset::Bypass.params();
        let run = |ctl: [StemControl; 2]| {
            let mut out = mix.clone();
            apply_stems(&mut out, &stems, &ctl, &none, &Advanced::default(), &Context::default(), &|| false);
            out
        };
        let rel = |o: &AudioBuffer, s: &AudioBuffer| rms(&o.channels[0]) / rms(&s.channels[0]);
        // Mute stem 0 (110 Hz): the 1.5 kHz stem and the residual remain.
        let muted = run([StemControl { mute: true, ..Default::default() }, StemControl::default()]);
        let expect: Vec<f32> = (0..mix.frames()).map(|i| mix.channels[0][i] - stems[0].channels[0][i]).collect();
        assert!((0..mix.frames()).step_by(97).all(|i| (muted.channels[0][i] - expect[i]).abs() < 1e-6));
        // Solo stem 1: everything but stem 1 is removed from the stems; only the residual stays with it.
        let solo = run([StemControl::default(), StemControl { solo: true, ..Default::default() }]);
        let want: Vec<f32> = (0..mix.frames()).map(|i| mix.channels[0][i] - stems[0].channels[0][i]).collect();
        assert!((0..mix.frames()).step_by(101).all(|i| (solo.channels[0][i] - want[i]).abs() < 1e-6));
        // +6 dB on stem 1 raises the mix by roughly the stem's own share.
        let louder = run([StemControl::default(), StemControl { gain_db: 6.0, ..Default::default() }]);
        assert!(rel(&louder, &mix) > 1.1);
        assert!(effective_gain(&[StemControl { solo: true, ..Default::default() }, StemControl::default()], 1) == 0.0);
    }

    #[test]
    fn per_stem_effects_scale_with_fx_scale() {
        let (mix, stems) = fixture();
        let p = Preset::NeutralRestore.params();
        let diff = |s: f32| {
            let mut out = mix.clone();
            let ctl = [StemControl { fx_scale: s, ..Default::default() }, StemControl { fx_scale: 0.0, ..Default::default() }];
            apply_stems(&mut out, &stems, &ctl, &p, &Advanced::default(), &Context::default(), &|| false);
            let d: Vec<f32> = out.channels[0].iter().zip(&mix.channels[0]).map(|(a, b)| a - b).collect();
            rms(&d)
        };
        let (d0, d1, d2) = (diff(0.0), diff(1.0), diff(2.0));
        assert!(d0 < 1e-9 && d1 > 1e-5 && d2 > d1, "{d0} {d1} {d2}");
    }
}
