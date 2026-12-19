//! Offline render orchestration: sanitize -> stages -> loudness trim -> true-peak
//! limiter -> verification. Real-time playback (CPAL) will live here later.

pub mod stems;
pub use stems::{apply_stems, effective_gain, StemControl, StemMix};

use restore_analysis::{analyze, measure_loudness};
use restore_core::{audio::db_to_amp, AudioBuffer, Params};
use restore_dsp::{limiter, Advanced, Context, StageReport};

#[derive(Clone, Debug, Default)]
pub struct RenderReport {
    pub bypass: bool,
    pub nan_replaced: usize,
    pub source_lufs: Option<f64>,
    pub pre_limiter_lufs: Option<f64>,
    pub output_lufs: Option<f64>,
    pub trim_db: f64,
    pub limiter: limiter::LimiterStats,
    pub true_peak_dbtp: f64,
    pub cutoff_hz: Option<f32>,
    /// An AI high-band delta replaced the synthesised Air harmonics.
    pub ai_used: bool,
    /// Largest compressor gain reduction (dB) of the manual effects chain.
    pub comp_max_gr_db: f32,
    pub stages: StageReport,
    pub warnings: Vec<String>,
}

const MAX_GAIN_DB: f64 = 18.0;

/// Files longer than this are processed in segments to bound memory (spec 18.4, long-form handling).
const LONG_FILE_SECS: usize = 480;
const SEGMENT_SECS: usize = 60;

fn db(v: f64) -> f64 {
    20.0 * v.max(1e-9).log10()
}

/// Measured true peak: the larger of our 4x estimate and ebur128's.
pub fn measure_true_peak_dbtp(buf: &AudioBuffer) -> f64 {
    let own = db(limiter::true_peak(&buf.channels) as f64);
    own.max(measure_loudness(buf).true_peak_dbtp)
}

/// At most 4 minutes from the middle of the file: enough for cutoff detection, and bounded memory.
fn analysis_excerpt(buf: &AudioBuffer) -> AudioBuffer {
    let max = 240 * buf.sample_rate as usize;
    if buf.frames() <= max {
        return buf.clone();
    }
    let a = (buf.frames() - max) / 2;
    AudioBuffer::new(buf.sample_rate, buf.channels.iter().map(|c| c[a..a + max].to_vec()).collect())
}

/// `ctx = None` lets the engine estimate the source cutoff itself (only when Air is active).
pub fn render(src: &AudioBuffer, params: &Params, adv: &Advanced, ctx: Option<Context>) -> (AudioBuffer, RenderReport) {
    render_cancellable(src, params, adv, ctx, &std::sync::atomic::AtomicBool::new(false)).expect("never cancelled")
}

/// Like [`render`]; returns `None` when `cancel` was set (checked between stages and measurements).
pub fn render_cancellable(
    src: &AudioBuffer,
    params: &Params,
    adv: &Advanced,
    ctx: Option<Context>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<(AudioBuffer, RenderReport)> {
    render_impl(src, params, adv, ctx, cancel, None)
}

/// Render with per-stem editing (`StemMix`): `mix + sum(gain * fx(stem) - stem)`, then the usual loudness trim / limiter.
pub fn render_stems_cancellable(
    src: &AudioBuffer,
    stems: &StemMix,
    params: &Params,
    adv: &Advanced,
    ctx: Option<Context>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<(AudioBuffer, RenderReport)> {
    render_impl(src, params, adv, ctx, cancel, Some(stems))
}

fn render_impl(
    src: &AudioBuffer,
    params: &Params,
    adv: &Advanced,
    ctx: Option<Context>,
    cancel: &std::sync::atomic::AtomicBool,
    stems: Option<&StemMix>,
) -> Option<(AudioBuffer, RenderReport)> {
    let stop = || cancel.load(std::sync::atomic::Ordering::Relaxed);
    let params = params.validated();
    let mut rep = RenderReport::default();
    let mut buf = src.clone();
    rep.nan_replaced = buf.sanitize();
    if rep.nan_replaced > 0 {
        rep.warnings.push(format!(
            "{} NaN/Inf samples replaced with 0",
            rep.nan_replaced
        ));
    }

    if params.is_bypass() && stems.is_none() && params.fx.is_neutral() {
        rep.bypass = true;
        let l = measure_loudness(&buf);
        rep.source_lufs = l.integrated_lufs;
        rep.output_lufs = l.integrated_lufs;
        rep.true_peak_dbtp = l.true_peak_dbtp;
        return Some((buf, rep));
    }

    let src_loud = measure_loudness(&buf);
    rep.source_lufs = src_loud.integrated_lufs;

    let air_on = params.enabled.air && params.amounts.air > 0.0;
    let ctx = match ctx {
        Some(c) => c,
        None if air_on => Context { cutoff_hz: analyze(&analysis_excerpt(&buf)).cutoff.map(|c| c.hz), ..Default::default() },
        None => Context::default(),
    };
    rep.cutoff_hz = ctx.cutoff_hz;
    rep.ai_used = air_on && ctx.ai_delta.as_ref().is_some_and(|d| d.frames() == buf.frames() && d.sample_rate == buf.sample_rate);

    if stop() {
        return None;
    }
    rep.stages = if let Some(sm) = stems {
        apply_stems(&mut buf, sm.stems, sm.controls, &params, adv, &ctx, &stop)
    } else if buf.frames() > LONG_FILE_SECS * buf.sample_rate as usize {
        {
            let seg_len = SEGMENT_SECS * buf.sample_rate as usize;
            run_stages_segmented(&mut buf, &params, adv, &ctx, seg_len, &stop)
        }
    } else {
        restore_dsp::run_stages_with(&mut buf, &params, adv, &ctx, &stop)
    };
    if stop() {
        return None;
    }
    rep.warnings.extend(rep.stages.warnings.iter().cloned());
    if !params.fx.is_neutral() {
        rep.comp_max_gr_db = restore_dsp::fx::apply_fx(&mut buf.channels, buf.sample_rate, &params.fx).comp_max_gr_db;
        if stop() {
            return None;
        }
    }

    // Loudness trim (before the limiter), at most +-6 dB.
    if params.output.loudness_match && params.output.maximizer_lufs.is_none() {
        let target = params
            .output
            .target_lufs
            .map(|t| t as f64)
            .or(rep.source_lufs);
        let cur = measure_loudness(&buf).integrated_lufs;
        rep.pre_limiter_lufs = cur;
        if let (Some(t), Some(c)) = (target, cur) {
            let trim = (t - c).clamp(-6.0, 6.0);
            rep.trim_db = trim;
            buf.apply_gain(db_to_amp(trim) as f32);
        } else {
            rep.warnings
                .push("loudness not measurable (silence/too short): trim skipped".into());
        }
    }

    let ceiling_db = params.output.ceiling_dbtp;
    if let Some(target) = params.output.maximizer_lufs.map(|t| t as f64) {
        // Maximizer: push to the target loudness, re-measuring after the limiter (it removes some level).
        match measure_loudness(&buf).integrated_lufs {
            Some(c) => {
                let pre = buf.clone();
                let mut g = (target - c).clamp(-6.0, MAX_GAIN_DB);
                for _ in 0..4 {
                    buf = pre.clone();
                    buf.apply_gain(db_to_amp(g) as f32);
                    rep.limiter = limiter::limit(&mut buf.channels, buf.sample_rate, ceiling_db);
                    let out = measure_loudness(&buf).integrated_lufs.unwrap_or(target);
                    if (target - out).abs() <= 0.3 || (out < target && g >= MAX_GAIN_DB) {
                        break;
                    }
                    g = (g + (target - out)).clamp(-6.0, MAX_GAIN_DB);
                }
                rep.trim_db = g;
                if g >= MAX_GAIN_DB - 0.01 {
                    rep.warnings.push(format!(
                        "maximizer reached its +{MAX_GAIN_DB:.0} dB gain limit; {target:.1} LUFS may not be reached"
                    ));
                }
            }
            None => {
                rep.warnings.push("maximizer skipped: loudness not measurable".into());
                rep.limiter = limiter::limit(&mut buf.channels, buf.sample_rate, ceiling_db);
            }
        }
    } else {
        rep.limiter = limiter::limit(&mut buf.channels, buf.sample_rate, ceiling_db);
    }
    if rep.limiter.mean_reduction_db > 3.0 || rep.limiter.frac_over_3db > 0.2 {
        rep.warnings.push(format!(
            "limiter works hard (mean {:.1} dB, max {:.1} dB): consider a lower output trim",
            rep.limiter.mean_reduction_db, rep.limiter.max_reduction_db
        ));
    }

    // Verify and, if needed, attenuate the whole file (tolerance +0.1 dB).
    let ceiling = params.output.ceiling_dbtp as f64;
    let mut tp = measure_true_peak_dbtp(&buf);
    for _ in 0..3 {
        if tp <= ceiling + 0.1 {
            break;
        }
        buf.apply_gain(db_to_amp(-(tp - ceiling) - 0.05) as f32);
        tp = measure_true_peak_dbtp(&buf);
    }
    if tp > ceiling + 0.1 {
        rep.warnings.push(format!(
            "true peak {tp:.2} dBTP still above ceiling {ceiling:.1}"
        ));
    }
    rep.true_peak_dbtp = tp;
    rep.output_lufs = measure_loudness(&buf).integrated_lufs;
    if stop() {
        return None;
    }
    Some((buf, rep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use restore_core::Preset;
    use std::f64::consts::PI;

    fn music_like(fs: u32, secs: usize) -> AudioBuffer {
        let n = fs as usize * secs;
        let mut seed = 5u32;
        let mut l = vec![0.0f32; n];
        let mut r = vec![0.0f32; n];
        for i in 0..n {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let nz = ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.05;
            let t = i as f64 / fs as f64;
            let env = (-(t * 4.0 % 1.0) * 6.0).exp() as f32;
            let kick = (0.6 * env as f64 * (2.0 * PI * 70.0 * t).sin()) as f32;
            let pad =
                (0.12 * (2.0 * PI * 330.0 * t).sin() + 0.08 * (2.0 * PI * 3300.0 * t).sin()) as f32;
            l[i] = kick + pad + nz;
            r[i] = kick + 0.9 * pad - nz;
        }
        AudioBuffer::new(fs, vec![l, r])
    }

    #[test]
    fn bypass_is_bit_identical() {
        let b = music_like(48000, 2);
        let (out, rep) = render(&b, &Preset::Bypass.params(), &Advanced::default(), None);
        assert!(rep.bypass);
        assert_eq!(out.channels, b.channels);
    }

    #[test]
    fn full_chain_is_finite_peak_safe_and_loudness_matched() {
        let b = music_like(48000, 6);
        let p = Preset::NeutralRestore.params();
        let (out, rep) = render(&b, &p, &Advanced::default(), None);
        assert_eq!(out.frames(), b.frames());
        assert!(out.channels.iter().flatten().all(|v| v.is_finite()));
        assert!(
            rep.true_peak_dbtp <= -1.0 + 0.1,
            "tp {}",
            rep.true_peak_dbtp
        );
        let (s, o) = (rep.source_lufs.unwrap(), rep.output_lufs.unwrap());
        assert!((s - o).abs() < 1.0, "source {s} output {o}");
    }

    #[test]
    fn deterministic() {
        let b = music_like(44100, 3);
        let p = Preset::AiryElectronic.params();
        let (a, _) = render(&b, &p, &Advanced::default(), None);
        let (c, _) = render(&b, &p, &Advanced::default(), None);
        assert_eq!(a.channels, c.channels);
    }

    #[test]
    fn odd_inputs_do_not_panic() {
        let p = Preset::NeutralRestore.params();
        for frames in [0usize, 1, 7, 513] {
            let b = AudioBuffer::new(48000, vec![vec![0.3; frames], vec![-0.3; frames]]);
            let (o, _) = render(&b, &p, &Advanced::default(), None);
            assert_eq!(o.frames(), frames);
        }
        let mut b = music_like(48000, 1);
        b.channels[0][100] = f32::NAN;
        b.channels[1][200] = f32::INFINITY;
        let (o, rep) = render(&b, &p, &Advanced::default(), None);
        assert_eq!(rep.nan_replaced, 2);
        assert!(o.channels.iter().flatten().all(|v| v.is_finite()));
    }
}

#[cfg(test)]
mod maximizer_tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn maximizer_reaches_target_loudness_within_ceiling() {
        let fs = 48000u32;
        let n = fs as usize * 10;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / fs as f64;
                let env = 0.5 + 0.5 * (-(t * 2.0 % 1.0) * 5.0).exp();
                (0.12 * env * (2.0 * PI * 220.0 * t).sin() + 0.05 * (2.0 * PI * 2500.0 * t).sin()) as f32
            })
            .collect();
        let b = AudioBuffer::new(fs, vec![x.clone(), x]);
        let mut p = restore_core::Preset::Bypass.params();
        p.amounts.clarity = 1.0; // not bypass
        p.output.maximizer_lufs = Some(-10.0);
        let (out, rep) = render(&b, &p, &Advanced::default(), None);
        let l = rep.output_lufs.unwrap();
        assert!((l + 10.0).abs() < 0.6, "loudness {l}");
        assert!(rep.true_peak_dbtp <= -1.0 + 0.1, "tp {}", rep.true_peak_dbtp);
        assert!(out.channels.iter().flatten().all(|v| v.is_finite()));
    }
}

/// Run the module chain over a long file in segments (2 s of context on each side, 0.1 s
/// cross-fade at each seam) so that the working set stays small. Module statistics are per
/// segment, so this is used only above [`LONG_FILE_SECS`].
pub fn run_stages_segmented(
    buf: &mut AudioBuffer,
    p: &Params,
    adv: &Advanced,
    ctx: &Context,
    seg_len: usize,
    cancelled: &dyn Fn() -> bool,
) -> StageReport {
    let n = buf.frames();
    let nch = buf.num_channels();
    let rate = buf.sample_rate as usize;
    let (ctx_len, xf) = (2 * rate, rate / 10);
    let mut report = StageReport::default();
    // Original samples just before the current segment (left context) and the previous
    // segment's rendering of the first `xf` frames of this one (for the seam cross-fade).
    let mut saved_tail: Vec<Vec<f32>> = vec![Vec::new(); nch];
    let mut prev_overlap: Vec<Vec<f32>> = vec![Vec::new(); nch];
    let mut a = 0usize;
    while a < n {
        if cancelled() {
            break;
        }
        let b = (a + seg_len).min(n);
        let left = saved_tail[0].len().min(ctx_len);
        let right = (n - b).min(ctx_len.max(xf));
        let channels: Vec<Vec<f32>> = (0..nch)
            .map(|c| {
                let mut v = Vec::with_capacity(left + (b - a) + right);
                v.extend_from_slice(&saved_tail[c][saved_tail[c].len() - left..]);
                v.extend_from_slice(&buf.channels[c][a..b + right]);
                v
            })
            .collect();
        let mut seg = AudioBuffer::new(buf.sample_rate, channels);
        let seg_ctx = Context {
            cutoff_hz: ctx.cutoff_hz,
            ai_delta: ctx.ai_delta.as_ref().filter(|d| d.frames() == n).map(|d| {
                std::sync::Arc::new(AudioBuffer::new(d.sample_rate, d.channels.iter().map(|c| c[a - left..b + right].to_vec()).collect()))
            }),
        };
        let r = restore_dsp::run_stages_with(&mut seg, p, adv, &seg_ctx, cancelled);
        report.clarity = report.clarity.or(r.clarity);
        report.punch = report.punch.or(r.punch);
        report.air = report.air.or(r.air);
        report.depth = report.depth.or(r.depth);
        for w in r.warnings {
            if !report.warnings.contains(&w) {
                report.warnings.push(w);
            }
        }
        for c in 0..nch {
            // Keep the original tail for the next segment's left context (before overwriting).
            let mut joined = std::mem::take(&mut saved_tail[c]);
            joined.extend_from_slice(&buf.channels[c][a..b]);
            let keep = joined.len().saturating_sub(ctx_len);
            saved_tail[c] = joined.split_off(keep);
            for i in 0..(b - a) {
                let mut v = seg.channels[c][left + i];
                if a > 0 && i < xf && prev_overlap[c].len() == xf {
                    let w = (i as f32 + 0.5) / xf as f32;
                    v = prev_overlap[c][i] * (1.0 - w) + v * w;
                }
                buf.channels[c][a + i] = v;
            }
            prev_overlap[c] = if right >= xf { seg.channels[c][left + (b - a)..left + (b - a) + xf].to_vec() } else { Vec::new() };
        }
        a = b;
    }
    report
}

#[cfg(test)]
mod segmented_tests {
    use super::*;
    use restore_core::Preset;
    use std::f64::consts::PI;

    #[test]
    fn segmented_matches_whole_file_closely_and_keeps_length() {
        let fs = 48000u32;
        let n = fs as usize * 24;
        let mut seed = 3u32;
        let mk = |ph: f64| -> Vec<f32> {
            (0..n)
                .map(|i| {
                    let t = i as f64 / fs as f64;
                    let beat = (-(t * 2.0 % 1.0) * 6.0).exp();
                    ((0.4 * beat * (2.0 * PI * 80.0 * t).sin()) + 0.1 * (2.0 * PI * 440.0 * t + ph).sin() + 0.04 * (2.0 * PI * 3000.0 * t).sin()) as f32
                })
                .collect()
        };
        seed = seed.wrapping_add(1);
        let _ = seed;
        let src = AudioBuffer::new(fs, vec![mk(0.0), mk(0.3)]);
        let p = Preset::NeutralRestore.params();
        let adv = Advanced::default();
        let ctx = Context::default();
        let mut whole = src.clone();
        restore_dsp::run_stages_with(&mut whole, &p, &adv, &ctx, &|| false);
        let mut seg = src.clone();
        run_stages_segmented(&mut seg, &p, &adv, &ctx, fs as usize * 5, &|| false);
        assert_eq!(seg.frames(), whole.frames());
        assert!(seg.channels.iter().flatten().all(|v| v.is_finite()));
        let (mut d, mut s) = (0.0f64, 0.0f64);
        for c in 0..2 {
            for (a, b) in whole.channels[c].iter().zip(&seg.channels[c]) {
                d += ((a - b) as f64).powi(2);
                s += (*a as f64).powi(2);
            }
        }
        let rel_db = 10.0 * (d / s).log10();
        assert!(rel_db < -30.0, "segmented differs from whole by {rel_db} dB");
    }
}

#[cfg(test)]
mod ai_tests {
    use super::*;
    use restore_dsp::filters::bandpass;
    use std::f64::consts::PI;
    use std::sync::Arc;

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    /// Band-limited "music" (nothing above ~8 kHz) and a 13.5 kHz AI-style delta.
    fn fixture(secs: usize) -> (AudioBuffer, Arc<AudioBuffer>) {
        let fs = 48000u32;
        let n = fs as usize * secs;
        let src: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / fs as f64;
                (0.25 * (2.0 * PI * 220.0 * t).sin() + 0.12 * (2.0 * PI * 1800.0 * t).sin() + 0.08 * (2.0 * PI * 5200.0 * t).sin()) as f32
            })
            .collect();
        let delta: Vec<f32> = (0..n).map(|i| (0.02 * (2.0 * PI * 13500.0 * i as f64 / fs as f64).sin()) as f32).collect();
        (AudioBuffer::new(fs, vec![src.clone(), src]), Arc::new(AudioBuffer::new(fs, vec![delta.clone(), delta])))
    }

    fn air_only() -> Params {
        let mut p = restore_core::Preset::Bypass.params();
        p.amounts.air = 100.0;
        p.output.loudness_match = false;
        p
    }

    #[test]
    fn ai_delta_adds_high_band_through_air_and_is_level_capped() {
        let (src, delta) = fixture(6);
        let adv = Advanced { air: restore_dsp::air::AirOpts { shelf_db: 0.0, ..Default::default() }, ..Default::default() };
        let hf = |b: &AudioBuffer| rms(&bandpass(&b.channels[0][48000..], 48000.0, 12000.0, 16000.0));
        let (plain, rp) = render(&src, &air_only(), &adv, Some(Context::default()));
        let (with_ai, ra) = render(&src, &air_only(), &adv, Some(Context { ai_delta: Some(delta.clone()), ..Default::default() }));
        assert!(!rp.ai_used && ra.ai_used);
        assert!(hf(&with_ai) > 2.5 * hf(&plain).max(1e-6), "no AI {} vs AI {}", hf(&plain), hf(&with_ai));
        // The supplement is capped relative to the donor band (3.5-8.5 kHz): at most -15 dB.
        let donor = rms(&bandpass(&src.channels[0][48000..], 48000.0, 3500.0, 8500.0));
        assert!(hf(&with_ai) < donor * 10f64.powf(-15.0 / 20.0) * 1.3, "AI HF {} too loud vs donor {}", hf(&with_ai), donor);
        // A delta of the wrong length is ignored, never applied out of alignment.
        let short = Arc::new(AudioBuffer::new(48000, vec![vec![0.5; 1000]; 2]));
        let (_, rs) = render(&src, &air_only(), &adv, Some(Context { ai_delta: Some(short), ..Default::default() }));
        assert!(!rs.ai_used);
    }

    #[test]
    fn segmented_path_slices_the_delta_consistently() {
        let (src, delta) = fixture(16);
        let p = air_only();
        let adv = Advanced::default();
        let ctx = Context { ai_delta: Some(delta), ..Default::default() };
        let mut whole = src.clone();
        restore_dsp::run_stages_with(&mut whole, &p, &adv, &ctx, &|| false);
        let mut seg = src.clone();
        run_stages_segmented(&mut seg, &p, &adv, &ctx, 48000 * 5, &|| false);
        assert_eq!(seg.frames(), whole.frames());
        let (a, b) = (rms(&bandpass(&whole.channels[0][96000..], 48000.0, 12000.0, 16000.0)), rms(&bandpass(&seg.channels[0][96000..], 48000.0, 12000.0, 16000.0)));
        assert!(a > 1e-4 && (a - b).abs() / a < 0.15, "whole {a} segmented {b}");
    }
}

#[cfg(test)]
mod fx_tests {
    use super::*;
    use restore_core::{CompFx, Preset};
    use std::f64::consts::PI;

    #[test]
    fn manual_effects_run_even_when_all_modules_are_off_and_bypass_stays_exact_otherwise() {
        let n = 48000 * 3;
        let x: Vec<f32> = (0..n).map(|i| (0.8 * (2.0 * PI * 400.0 * i as f64 / 48000.0).sin()) as f32).collect();
        let src = AudioBuffer::new(48000, vec![x.clone(), x]);
        let mut p = Preset::Bypass.params();
        let (out, rep) = render(&src, &p, &Advanced::default(), None);
        assert!(rep.bypass && out.channels == src.channels);
        p.fx.comp = CompFx { on: true, threshold_db: -20.0, ratio: 4.0, attack_ms: 1.0, release_ms: 50.0, knee_db: 0.0, makeup_db: 0.0, mix: 1.0 };
        p.output.loudness_match = false;
        let (out, rep) = render(&src, &p, &Advanced::default(), None);
        assert!(!rep.bypass && rep.comp_max_gr_db > 5.0);
        let peak = out.channels[0][24000..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.5, "compressed peak {peak}");
    }
}
