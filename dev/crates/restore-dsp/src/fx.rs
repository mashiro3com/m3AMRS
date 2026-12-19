//! Manual effects: parametric EQ, compressor, saturator, enhancer, stereo / space.
//! Applied to the finished mix after the restoration modules (offline, whole buffer).

use crate::filters::{apply, bandpass, lr4_highpass, lr4_lowpass, Biquad};
use crate::oversample::Oversampler4;
use crate::util::{map_channels, shape_delta};
use restore_core::{audio::db_to_amp, BandKind, CompFx, EnhFx, EqBand, EqFx, FxSettings, SatFx, SatKind, SpaceFx};

#[derive(Clone, Copy, Debug, Default)]
pub struct FxReport {
    /// Largest gain reduction of the compressor (dB, positive).
    pub comp_max_gr_db: f32,
}

fn band_filter(b: &EqBand, fs: f64) -> Biquad {
    let (f, g, q) = (b.freq as f64, b.gain_db as f64, b.q as f64);
    match b.kind {
        BandKind::Bell => Biquad::peaking(fs, f, q, g),
        BandKind::LowShelf => Biquad::low_shelf_q(fs, f, g, q),
        BandKind::HighShelf => Biquad::high_shelf_q(fs, f, g, q),
        BandKind::HighPass => Biquad::highpass(fs, f, q),
        BandKind::LowPass => Biquad::lowpass(fs, f, q),
        BandKind::Notch => Biquad::notch(fs, f, q),
    }
}

/// Combined magnitude response (dB) of the enabled bands at `f` — for the EQ curve in the UI.
pub fn eq_response_db(eq: &EqFx, fs: f64, f: f64) -> f64 {
    eq.bands.iter().filter(|b| b.on).map(|b| band_filter(b, fs).response_db(fs, f)).sum()
}

fn eq(chs: &mut [Vec<f32>], fs: f64, e: &EqFx) {
    let bands: Vec<Biquad> = e.bands.iter().filter(|b| b.on).map(|b| band_filter(b, fs)).collect();
    if bands.is_empty() {
        return;
    }
    let out = map_channels(chs, |_, x| {
        let mut f = bands.clone();
        x.iter().map(|&v| f.iter_mut().fold(v, |s, b| b.process(s))).collect()
    });
    for (c, y) in chs.iter_mut().zip(out) {
        *c = y;
    }
}

/// Stereo-linked feed-forward compressor with a soft knee (gain computer in the dB domain).
fn compressor(chs: &mut [Vec<f32>], fs: f64, c: &CompFx) -> f32 {
    let len = chs[0].len();
    let (thr, ratio, knee) = (c.threshold_db as f64, c.ratio as f64, c.knee_db as f64);
    let a_att = (-1.0 / (c.attack_ms as f64 * 1e-3 * fs)).exp();
    let a_rel = (-1.0 / (c.release_ms as f64 * 1e-3 * fs)).exp();
    let makeup = c.makeup_db as f64;
    let mix = c.mix as f64;
    let (mut gs, mut max_gr) = (0.0f64, 0.0f64);
    for i in 0..len {
        let peak = chs.iter().map(|ch| ch[i].abs()).fold(0.0f32, f32::max) as f64;
        let x = 20.0 * peak.max(1e-9).log10();
        let over = x - thr;
        let gc = if 2.0 * over < -knee {
            x
        } else if 2.0 * over.abs() <= knee {
            x + (1.0 / ratio - 1.0) * (over + knee / 2.0).powi(2) / (2.0 * knee)
        } else {
            thr + over / ratio
        };
        let g = gc - x; // <= 0
        gs = if g < gs { a_att * gs + (1.0 - a_att) * g } else { a_rel * gs + (1.0 - a_rel) * g };
        max_gr = max_gr.max(-gs);
        let lin = 10f64.powf((gs + makeup) / 20.0);
        for ch in chs.iter_mut() {
            let dry = ch[i] as f64;
            ch[i] = (dry * (1.0 - mix) + dry * lin * mix) as f32;
        }
    }
    max_gr as f32
}

fn shape(kind: SatKind, g: f32, v: f32) -> f32 {
    match kind {
        SatKind::Soft => (g * v).tanh() / g,
        SatKind::Tube => {
            let b = 0.25f32;
            ((g * (v + b)).tanh() - (g * b).tanh()) / g
        }
        SatKind::Tape => {
            let u = (g * v).clamp(-1.0, 1.0);
            (1.5 * u - 0.5 * u * u * u) / g
        }
    }
}

fn saturator(chs: &mut [Vec<f32>], fs: f64, s: &SatFx) {
    let g = db_to_amp(s.drive_db as f64) as f32;
    let (mix, out) = (s.mix, db_to_amp(s.out_db as f64) as f32);
    let os = Oversampler4::new();
    let wet = map_channels(chs, |_, x| {
        let mut y = os.process_with(x, |v| shape(s.kind, g, v));
        if s.kind == SatKind::Tube {
            y = apply(&y, Biquad::highpass(fs, 15.0, std::f64::consts::FRAC_1_SQRT_2)); // remove the DC of the asymmetric curve
        }
        y
    });
    for (ch, w) in chs.iter_mut().zip(wet) {
        for (d, wv) in ch.iter_mut().zip(w) {
            *d = (*d * (1.0 - mix) + wv * mix) * out;
        }
    }
}

fn enhancer(chs: &mut [Vec<f32>], fs: f64, e: &EnhFx) {
    let os = Oversampler4::new();
    let add = map_channels(chs, |_, x| {
        let mut sum = vec![0.0f32; x.len()];
        if e.hf_amount > 0.0 {
            let hp = lr4_highpass(x, fs, e.hf_freq as f64);
            // Level-normalised saturation: the harmonic fraction no longer vanishes on quiet material.
            let ea = crate::util::alpha(0.01, fs * 4.0);
            let mut env = 0.0f64;
            let z = os.process_with(&hp, |v| {
                env = ea * env + (1.0 - ea) * (v as f64).abs();
                let e = (env * 1.5708).max(1e-5);
                ((e * (3.0 * (v as f64 / e)).tanh() / 3.0) - v as f64) as f32
            });
            let ex = lr4_highpass(&z, fs, e.hf_freq as f64);
            let cap = -30.0 + 22.0 * e.hf_amount as f64;
            for (s, v) in sum.iter_mut().zip(shape_delta(&ex, &hp, fs, cap, 30.0)) {
                *s += v;
            }
        }
        if e.bass_amount > 0.0 {
            let lp = lr4_lowpass(x, fs, e.bass_freq as f64);
            let mut dc = 0.0f64;
            let k = (-1.0 / (0.05 * fs)).exp();
            let rect: Vec<f32> = lp
                .iter()
                .map(|&v| {
                    let r = v.abs() as f64;
                    dc = k * dc + (1.0 - k) * r;
                    (r - dc) as f32
                })
                .collect();
            let h = bandpass(&rect, fs, e.bass_freq as f64 * 1.2, e.bass_freq as f64 * 4.0);
            let cap = -28.0 + 22.0 * e.bass_amount as f64;
            for (s, v) in sum.iter_mut().zip(shape_delta(&h, &lp, fs, cap, 30.0)) {
                *s += v;
            }
        }
        sum
    });
    for (ch, a) in chs.iter_mut().zip(add) {
        for (d, v) in ch.iter_mut().zip(a) {
            *d += v;
        }
    }
}

fn space(chs: &mut [Vec<f32>], p: &SpaceFx) {
    if chs.len() != 2 {
        return;
    }
    let (wm, ws) = (db_to_amp(p.mid_db as f64) as f32, db_to_amp(p.side_db as f64) as f32 * p.width);
    let (gl, gr) = ((1.0 - p.balance).min(1.0), (1.0 + p.balance).min(1.0));
    let (left, right) = chs.split_at_mut(1);
    for (l, r) in left[0].iter_mut().zip(right[0].iter_mut()) {
        let (m, s) = (0.5 * (*l + *r) * wm, 0.5 * (*l - *r) * ws);
        *l = (m + s) * gl;
        *r = (m - s) * gr;
    }
}

/// EQ -> compressor -> saturator -> enhancer -> stereo/space. Disabled sections are skipped.
pub fn apply_fx(chs: &mut [Vec<f32>], rate: u32, fx: &FxSettings) -> FxReport {
    let mut rep = FxReport::default();
    if chs.is_empty() || chs[0].is_empty() || fx.is_neutral() {
        return rep;
    }
    let fs = rate as f64;
    if fx.eq.on {
        eq(chs, fs, &fx.eq);
    }
    if fx.comp.on {
        rep.comp_max_gr_db = compressor(chs, fs, &fx.comp);
    }
    if fx.sat.on {
        saturator(chs, fs, &fx.sat);
    }
    if fx.enh.on {
        enhancer(chs, fs, &fx.enh);
    }
    if fx.space.on {
        space(chs, &fx.space);
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn tone(f: f64, amp: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * PI * f * i as f64 / 48000.0).sin()) as f32).collect()
    }
    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }
    fn db(a: f64) -> f64 {
        20.0 * a.log10()
    }

    #[test]
    fn neutral_settings_are_the_identity() {
        let x = tone(440.0, 0.5, 4800);
        let mut chs = vec![x.clone(), x.clone()];
        apply_fx(&mut chs, 48000, &FxSettings::default());
        assert_eq!(chs[0], x);
    }

    #[test]
    fn eq_bell_boosts_where_asked_and_matches_the_curve() {
        let mut fx = FxSettings::default();
        fx.eq.on = true;
        fx.eq.bands[3] = EqBand { on: true, kind: BandKind::Bell, freq: 1000.0, gain_db: 6.0, q: 1.0 };
        let curve = eq_response_db(&fx.eq, 48000.0, 1000.0);
        assert!((curve - 6.0).abs() < 0.05);
        let x = tone(1000.0, 0.1, 48000);
        let mut chs = vec![x.clone()];
        apply_fx(&mut chs, 48000, &fx);
        assert!((db(rms(&chs[0][12000..]) / rms(&x[12000..])) - 6.0).abs() < 0.2);
        // Far from the band: untouched. High-pass band removes a 20 Hz tone.
        let far = tone(8000.0, 0.1, 48000);
        let mut c2 = vec![far.clone()];
        apply_fx(&mut c2, 48000, &fx);
        assert!(db(rms(&c2[0][12000..]) / rms(&far[12000..])).abs() < 0.3);
        fx.eq.bands[0].on = true;
        let low = tone(20.0, 0.3, 48000);
        let mut c3 = vec![low.clone()];
        apply_fx(&mut c3, 48000, &fx);
        assert!(rms(&c3[0][24000..]) < 0.5 * rms(&low[24000..]));
    }

    #[test]
    fn compressor_follows_the_static_curve_and_reports_gain_reduction() {
        let mut fx = FxSettings::default();
        fx.comp = CompFx { on: true, threshold_db: -20.0, ratio: 4.0, attack_ms: 1.0, release_ms: 50.0, knee_db: 0.0, makeup_db: 0.0, mix: 1.0 };
        // 0 dBFS peak sine: 20 dB over, output should sit at -20 + 20/4 = -15 dBFS peak.
        let x = tone(500.0, 1.0, 48000);
        let mut chs = vec![x];
        let rep = apply_fx(&mut chs, 48000, &fx);
        let peak = chs[0][24000..].iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
        assert!((db(peak) + 15.0).abs() < 0.6, "peak {} dBFS", db(peak));
        assert!(rep.comp_max_gr_db > 12.0);
        // Below threshold: unchanged.
        let quiet = tone(500.0, 0.05, 24000);
        let mut q = vec![quiet.clone()];
        apply_fx(&mut q, 48000, &fx);
        assert!(db(rms(&q[0][4000..]) / rms(&quiet[4000..])).abs() < 0.1);
    }

    #[test]
    fn saturator_adds_harmonics_and_enhancer_adds_high_band() {
        let x = tone(1000.0, 0.5, 48000);
        for kind in SatKind::ALL {
            let mut fx = FxSettings::default();
            fx.sat = SatFx { on: true, kind, drive_db: 12.0, mix: 1.0, out_db: 0.0 };
            let mut chs = vec![x.clone()];
            apply_fx(&mut chs, 48000, &fx);
            let h3 = rms(&bandpass(&chs[0][12000..], 48000.0, 2700.0, 3300.0));
            assert!(h3 > 0.01, "{kind:?}: no 3rd harmonic ({h3})");
            assert!(chs[0].iter().all(|v| v.is_finite()));
        }
        // Enhancer: noise with little HF gains HF.
        let mut seed = 5u32;
        let noise: Vec<f32> = (0..48000).map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.3 }).collect();
        let lp = lr4_lowpass(&noise, 48000.0, 3000.0);
        let mut fx = FxSettings::default();
        fx.enh = EnhFx { on: true, hf_amount: 0.0, hf_freq: 5000.0, bass_amount: 0.0, bass_freq: 90.0 };
        let mut base = vec![lp.clone()];
        apply_fx(&mut base, 48000, &fx);
        assert_eq!(base[0], lp, "zero amounts must not change anything");
        fx.enh.hf_amount = 1.0;
        let src = (0..48000).map(|i| lp[i] + 0.05 * (2.0 * PI * 6000.0 * i as f64 / 48000.0).sin() as f32).collect::<Vec<f32>>();
        let mut e = vec![src.clone()];
        apply_fx(&mut e, 48000, &fx);
        let hf = |v: &[f32]| rms(&bandpass(&v[12000..], 48000.0, 15000.0, 21000.0));
        assert!(hf(&e[0]) > 2.0 * hf(&src).max(1e-7), "{} vs {}", hf(&e[0]), hf(&src));
    }

    #[test]
    fn space_controls_width_mid_side_and_balance() {
        let l = tone(440.0, 0.4, 4800);
        let r = tone(440.0, 0.1, 4800);
        let mut fx = FxSettings::default();
        fx.space = SpaceFx { on: true, width: 0.0, mid_db: 0.0, side_db: 0.0, balance: 0.0 };
        let mut chs = vec![l.clone(), r.clone()];
        apply_fx(&mut chs, 48000, &fx);
        assert!(chs[0].iter().zip(&chs[1]).all(|(a, b)| (a - b).abs() < 1e-6), "width 0 = mono");
        fx.space.width = 2.0;
        let mut w = vec![l.clone(), r.clone()];
        apply_fx(&mut w, 48000, &fx);
        let side = |c: &[Vec<f32>]| rms(&c[0].iter().zip(&c[1]).map(|(a, b)| 0.5 * (a - b)).collect::<Vec<f32>>());
        assert!((side(&w) / side(&[l.clone(), r.clone()]) - 2.0).abs() < 1e-3);
        fx.space = SpaceFx { on: true, width: 1.0, mid_db: 0.0, side_db: 0.0, balance: 1.0 };
        let mut b = vec![l.clone(), r.clone()];
        apply_fx(&mut b, 48000, &fx);
        assert!(rms(&b[0]) < 1e-6 && (rms(&b[1]) - rms(&r)).abs() < 1e-6, "full right balance mutes the left channel");
    }
}

#[cfg(test)]
mod hp_lp_tests {
    use super::*;
    use restore_core::EqBand;

    #[test]
    fn high_pass_cuts_lows_and_low_pass_cuts_highs() {
        let mut eq = EqFx::default();
        for b in eq.bands.iter_mut() {
            b.on = false;
        }
        eq.bands[0] = EqBand { on: true, kind: BandKind::HighPass, freq: 1000.0, gain_db: 0.0, q: 0.71 };
        assert!(eq_response_db(&eq, 48000.0, 50.0) < -30.0 && eq_response_db(&eq, 48000.0, 10000.0).abs() < 0.5);
        eq.bands[0].kind = BandKind::LowPass;
        assert!(eq_response_db(&eq, 48000.0, 10000.0) < -30.0 && eq_response_db(&eq, 48000.0, 50.0).abs() < 0.5);
    }
}
