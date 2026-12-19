use crate::loudness::{measure, Loudness};
use realfft::RealFftPlanner;
use restore_core::AudioBuffer;
use serde::Serialize;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct CutoffEstimate {
    pub hz: f32,
    /// Fraction of active frames that voted for this cutoff (>= 0.6 required).
    pub confidence: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Analysis {
    pub sample_rate: u32,
    pub channels: usize,
    pub duration_s: f64,
    pub active_s: f64,
    pub loudness: Loudness,
    pub dc_offset: Vec<f32>,
    /// Longest run of consecutive samples at/above 0.999 full scale.
    pub clip_run_max: usize,
    pub clipped_fraction: f64,
    /// Power-density band levels (dB, median over active frames).
    pub band_low_mid_db: f64,
    pub band_body_db: f64,
    pub band_presence_db: f64,
    pub band_hf_db: f64,
    pub band_air_db: f64,
    pub mid_ratio_db: f64,
    pub presence_ratio_db: f64,
    pub air_ratio_db: f64,
    pub flatness_hf: f64,
    pub centroid_hz: f64,
    pub rolloff95_hz: f64,
    pub crest_db_median: f64,
    /// 10log10(E_side / E_mid); None for mono.
    pub side_mid_db: Option<f64>,
    pub corr_median: Option<f64>,
    pub cutoff: Option<CutoffEstimate>,
    pub warnings: Vec<String>,
}

const N: usize = 4096;
const HOP: usize = 2048;

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

pub fn analyze(buf: &AudioBuffer) -> Analysis {
    let fs = buf.sample_rate as f64;
    let len = buf.frames();
    let nch = buf.num_channels();
    let mut warnings = Vec::new();
    let loudness = measure(buf);

    let dc_offset: Vec<f32> = buf
        .channels
        .iter()
        .map(|c| {
            if c.is_empty() {
                0.0
            } else {
                (c.iter().map(|&v| v as f64).sum::<f64>() / c.len() as f64) as f32
            }
        })
        .collect();
    if dc_offset.iter().any(|d| d.abs() > 0.005) {
        warnings.push("DC offset above 0.005".into());
    }

    // Clipping: runs of samples pinned at full scale.
    let (mut run_max, mut clipped) = (0usize, 0usize);
    for c in &buf.channels {
        let mut run = 0usize;
        for &v in c {
            if v.abs() >= 0.999 {
                run += 1;
                clipped += 1;
                run_max = run_max.max(run);
            } else {
                run = 0;
            }
        }
    }
    let clipped_fraction = clipped as f64 / (len * nch.max(1)).max(1) as f64;

    // Mono mix + frame levels.
    let mono: Vec<f32> = (0..len)
        .map(|i| buf.channels.iter().map(|c| c[i]).sum::<f32>() / nch.max(1) as f32)
        .collect();
    let nframes = if len >= N { (len - N) / HOP + 1 } else { 0 };
    let mut frame_db = Vec::with_capacity(nframes);
    for t in 0..nframes {
        let s = &mono[t * HOP..t * HOP + N];
        let p = s.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / N as f64;
        frame_db.push(10.0 * (p + 1e-18).log10());
    }
    let max_db = frame_db.iter().cloned().fold(-200.0, f64::max);
    let active: Vec<bool> = frame_db
        .iter()
        .map(|&d| d >= max_db - 45.0 && d >= -65.0)
        .collect();
    let n_active = active.iter().filter(|&&a| a).count();
    let active_s = (n_active * HOP) as f64 / fs;

    // Spectrum per active frame.
    let hann: Vec<f32> = (0..N)
        .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / N as f64).cos()) as f32)
        .collect();
    let mut planner = RealFftPlanner::<f32>::new();
    let fwd = planner.plan_fft_forward(N);
    let mut scratch = fwd.make_scratch_vec();
    let mut spec = fwd.make_output_vec();
    let mut tbuf = vec![0.0f32; N];
    let bins = N / 2 + 1;
    let bin_hz = fs / N as f64;
    let nyq = fs / 2.0;
    let rng = |lo: f64, hi: f64| -> (usize, usize) {
        let a = ((lo / bin_hz).ceil() as usize).clamp(1, bins - 1);
        let b = ((hi.min(nyq * 0.999) / bin_hz).floor() as usize).clamp(a, bins - 1);
        (a, b)
    };
    let bands = [
        rng(200.0, 500.0),
        rng(500.0, 2000.0),
        rng(2000.0, 5000.0),
        rng(8000.0, 12000.0),
        rng(12000.0, 19000f64.min(0.9 * nyq)),
    ];
    let mut band_vals: Vec<Vec<f64>> = vec![Vec::new(); 5];
    let (mut flat_v, mut cent_v, mut roll_v) = (Vec::new(), Vec::new(), Vec::new());

    // 1/6-octave bands from 6 kHz to min(19k, 0.9 nyq) for cutoff detection.
    let top = 19000f64.min(0.9 * nyq);
    let mut edges = Vec::new();
    let mut e = 6000.0f64;
    while e < top {
        edges.push(e);
        e *= 2f64.powf(1.0 / 6.0);
    }
    edges.push(top);
    let nb = edges.len().saturating_sub(1);
    let mut votes: Vec<usize> = vec![0; nb + 1];

    for t in 0..nframes {
        if !active[t] {
            continue;
        }
        for i in 0..N {
            tbuf[i] = mono[t * HOP + i] * hann[i];
        }
        fwd.process_with_scratch(&mut tbuf, &mut spec, &mut scratch)
            .expect("fft");
        let pw: Vec<f64> = spec.iter().map(|c| c.norm_sqr() as f64).collect();
        for (bi, &(a, b)) in bands.iter().enumerate() {
            let m = pw[a..=b].iter().sum::<f64>() / (b - a + 1) as f64;
            band_vals[bi].push(10.0 * (m + 1e-18).log10());
        }
        // HF flatness (8-19k), centroid, rolloff.
        let (a, b) = rng(8000.0, 19000f64.min(0.9 * nyq));
        let slice = &pw[a..=b];
        let am = slice.iter().sum::<f64>() / slice.len() as f64;
        let gm = (slice.iter().map(|v| (v + 1e-18).ln()).sum::<f64>() / slice.len() as f64).exp();
        flat_v.push(gm / (am + 1e-18));
        let total: f64 = pw.iter().sum();
        if total > 0.0 {
            cent_v.push(
                pw.iter()
                    .enumerate()
                    .map(|(k, p)| k as f64 * bin_hz * p)
                    .sum::<f64>()
                    / total,
            );
            let mut acc = 0.0;
            for (k, p) in pw.iter().enumerate() {
                acc += p;
                if acc >= 0.95 * total {
                    roll_v.push(k as f64 * bin_hz);
                    break;
                }
            }
        }
        // Cutoff vote: largest sustained drop between adjacent 1/6-oct bands.
        if nb >= 4 {
            let bdb: Vec<f64> = (0..nb)
                .map(|i| {
                    let a = ((edges[i] / bin_hz).ceil() as usize).min(bins - 1);
                    let b = ((edges[i + 1] / bin_hz).ceil() as usize).clamp(a + 1, bins);
                    10.0 * (pw[a..b].iter().sum::<f64>() / (b - a) as f64 + 1e-18).log10()
                })
                .collect();
            let mut best: Option<(usize, f64)> = None;
            for i in 1..nb {
                let drop = bdb[i - 1] - bdb[i];
                let upper = bdb[i..].iter().sum::<f64>() / (nb - i) as f64;
                if drop >= 12.0 && bdb[i - 1] - upper >= 12.0 && best.is_none_or(|(_, d)| drop > d)
                {
                    best = Some((i, drop));
                }
            }
            if let Some((i, _)) = best {
                votes[i] += 1;
            }
        }
    }

    let med = |i: usize| median(&mut band_vals[i].clone());
    let (b_lm, b_body, b_pres, b_hf, b_air) = (med(0), med(1), med(2), med(3), med(4));

    // Cutoff: modal edge index, counting +-1 neighbours, needs >= 60% of active frames.
    let mut cutoff = None;
    if n_active > 0 && nb >= 4 {
        let (mut bi, mut top_v) = (0usize, 0usize);
        for i in 1..nb {
            if votes[i] > top_v {
                top_v = votes[i];
                bi = i;
            }
        }
        let bv = if bi == 0 {
            0
        } else {
            votes[bi - 1] + votes[bi] + votes.get(bi + 1).copied().unwrap_or(0)
        };
        let conf = bv as f32 / n_active as f32;
        if conf >= 0.6 {
            cutoff = Some(CutoffEstimate {
                hz: edges[bi] as f32,
                confidence: conf.min(1.0),
            });
        }
    }

    // Crest factor (400 ms windows) and stereo statistics.
    let w = (fs * 0.4) as usize;
    let mut crest = Vec::new();
    if w > 0 {
        for chunk in mono.chunks(w).filter(|c| c.len() == w) {
            let rms = (chunk.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / w as f64).sqrt();
            if rms > 10f64.powf(-55.0 / 20.0) {
                let pk = chunk.iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
                crest.push(20.0 * (pk / rms).log10());
            }
        }
    }
    let (mut side_mid, mut corr_median) = (None, None);
    if nch == 2 {
        let (mut em, mut es) = (0.0f64, 0.0f64);
        for i in 0..len {
            let (l, r) = (buf.channels[0][i] as f64, buf.channels[1][i] as f64);
            em += (0.5 * (l + r)).powi(2);
            es += (0.5 * (l - r)).powi(2);
        }
        if em > 1e-12 {
            side_mid = Some(10.0 * ((es + 1e-18) / em).log10());
        }
        let mut rho = Vec::new();
        for (cl, cr) in buf.channels[0]
            .chunks(w.max(1))
            .zip(buf.channels[1].chunks(w.max(1)))
        {
            let (mut ll, mut rr, mut lr) = (0.0f64, 0.0f64, 0.0f64);
            for (&a, &b) in cl.iter().zip(cr) {
                let (a, b) = (a as f64, b as f64);
                ll += a * a;
                rr += b * b;
                lr += a * b;
            }
            let n = cl.len() as f64;
            if (ll / n).sqrt() > 1e-3 && (rr / n).sqrt() > 1e-3 {
                rho.push(lr / (ll * rr).sqrt());
            }
        }
        if !rho.is_empty() {
            corr_median = Some(median(&mut rho));
        }
    }

    if clipped_fraction > 0.0005 || run_max >= 4 {
        warnings.push(format!("possible clipping (longest run {run_max} samples)"));
    }
    if active_s < 2.0 {
        warnings.push("less than 2 s of active audio: Auto suggestions disabled".into());
    }

    Analysis {
        sample_rate: buf.sample_rate,
        channels: nch,
        duration_s: len as f64 / fs,
        active_s,
        loudness,
        dc_offset,
        clip_run_max: run_max,
        clipped_fraction,
        band_low_mid_db: b_lm,
        band_body_db: b_body,
        band_presence_db: b_pres,
        band_hf_db: b_hf,
        band_air_db: b_air,
        mid_ratio_db: b_lm - b_body,
        presence_ratio_db: b_pres - b_body,
        air_ratio_db: b_air - b_pres,
        flatness_hf: median(&mut flat_v),
        centroid_hz: median(&mut cent_v),
        rolloff95_hz: median(&mut roll_v),
        crest_db_median: median(&mut crest),
        side_mid_db: side_mid,
        corr_median,
        cutoff,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.5
            })
            .collect()
    }

    #[test]
    fn detects_16k_lowpass_cutoff() {
        let fs = 48000;
        // Brick-wall via FFT-free approach: sum of tones below 15.5 kHz.
        let n = fs * 4;
        let mut x = vec![0.0f32; n];
        for k in 0..120 {
            let f = 200.0 + k as f64 * 125.0; // up to ~15.1 kHz
            let ph = k as f64 * 0.7;
            for (i, v) in x.iter_mut().enumerate() {
                *v += (0.01 * (2.0 * PI * f * i as f64 / fs as f64 + ph).sin()) as f32;
            }
        }
        let tiny = noise(n, 9);
        for (v, t) in x.iter_mut().zip(&tiny) {
            *v += t * 1e-5;
        }
        let a = analyze(&AudioBuffer::new(fs as u32, vec![x.clone(), x]));
        let c = a.cutoff.expect("cutoff expected");
        assert!(c.hz > 14000.0 && c.hz < 17500.0, "cutoff {:?}", c);
    }

    #[test]
    fn white_noise_has_no_cutoff_and_silence_is_inactive() {
        let x = noise(48000 * 3, 2);
        let a = analyze(&AudioBuffer::new(48000, vec![x]));
        assert!(a.cutoff.is_none());
        let s = analyze(&AudioBuffer::silent(48000, 2, 48000 * 3));
        assert_eq!(s.active_s, 0.0);
    }

    #[test]
    fn short_input_does_not_panic() {
        let a = analyze(&AudioBuffer::new(48000, vec![vec![0.1; 10]]));
        assert!(a.warnings.iter().any(|w| w.contains("2 s")));
    }
}
