//! Clarity: adaptive STFT resonance suppression + a gentle static mud bell.

use crate::filters::{apply, Biquad};
use crate::util::alpha;
use realfft::{num_complex::Complex, RealFftPlanner};
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClarityOpts {
    pub threshold_db: f32,
    pub strength: f32,
    pub max_reduction_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub mud_fc: f32,
    pub mud_q: f32,
}

impl Default for ClarityOpts {
    fn default() -> Self {
        ClarityOpts {
            threshold_db: 5.0,
            strength: 0.5,
            max_reduction_db: 4.0,
            attack_ms: 25.0,
            release_ms: 130.0,
            mud_fc: 320.0,
            mud_q: 0.8,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ClarityStats {
    pub max_reduction_db: f32,
    pub bell_db: f32,
    pub mid_ratio_db: f32,
}

/// Frequency weighting W(f): 150-5000 Hz, peak 250-900 Hz, half weight 2-5 kHz.
pub fn weight(f: f64) -> f32 {
    let pts: [(f64, f64); 7] = [
        (150.0, 0.0),
        (250.0, 1.0),
        (900.0, 1.0),
        (2000.0, 0.5),
        (5000.0, 0.5),
        (6000.0, 0.0),
        (1e9, 0.0),
    ];
    if f <= pts[0].0 {
        return 0.0;
    }
    for w in pts.windows(2) {
        if f < w[1].0 {
            let t = (f.ln() - w[0].0.ln()) / (w[1].0.ln() - w[0].0.ln());
            return (w[0].1 + (w[1].1 - w[0].1) * t) as f32;
        }
    }
    0.0
}

pub fn fft_size(rate: u32) -> usize {
    if rate <= 50_000 {
        2048
    } else {
        4096
    }
}

pub fn process(chs: &mut [Vec<f32>], rate: u32, s: f32, o: &ClarityOpts) -> ClarityStats {
    let mut stats = ClarityStats::default();
    let len = chs.first().map_or(0, |c| c.len());
    if s <= 0.0 || len == 0 {
        return stats;
    }
    let nch = chs.len().min(2);
    let n = fft_size(rate);
    let h = n / 4;
    let bins = n / 2 + 1;
    let fs = rate as f64;

    // Periodic Hann; analysis and synthesis window are sqrt(hann).
    let hann: Vec<f32> = (0..n)
        .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32)
        .collect();
    let win: Vec<f32> = hann.iter().map(|v| v.sqrt()).collect();

    // Zero-padded signal: n zeros in front, enough behind for full coverage.
    let padded_len = {
        let body = n + len + n;
        let frames = (body.saturating_sub(n)).div_ceil(h) + 1;
        (frames - 1) * h + n
    };
    let frames = (padded_len - n) / h + 1;
    let padded: Vec<Vec<f32>> = (0..nch)
        .map(|c| {
            let mut p = vec![0.0f32; padded_len];
            p[n..n + len].copy_from_slice(&chs[c]);
            p
        })
        .collect();
    let mut out: Vec<Vec<f32>> = vec![vec![0.0f32; padded_len]; nch];
    let mut norm = vec![0.0f32; padded_len];

    let mut planner = RealFftPlanner::<f32>::new();
    let fwd = planner.plan_fft_forward(n);
    let inv = planner.plan_fft_inverse(n);
    let mut scratch_f = fwd.make_scratch_vec();
    let mut scratch_i = inv.make_scratch_vec();
    let mut tbuf = vec![0.0f32; n];
    let mut spec: Vec<Vec<Complex<f32>>> = vec![vec![Complex::new(0.0, 0.0); bins]; nch];

    // Which bins are processed.
    let bin_hz = fs / n as f64;
    let w_bin: Vec<f32> = (0..bins).map(|k| weight(k as f64 * bin_hz)).collect();
    let k_lo = w_bin.iter().position(|&w| w > 0.0).unwrap_or(bins);
    let k_hi = w_bin.iter().rposition(|&w| w > 0.0).map_or(0, |k| k + 1);

    let bell_depth_max = 2.5 * s as f64;
    let max_red = (o.max_reduction_db as f64)
        .min(6.0 - bell_depth_max)
        .max(0.0);
    let frame_rate = fs / h as f64;
    let a_att = alpha(o.attack_ms as f64 / 1000.0, frame_rate) as f32;
    let a_rel = alpha(o.release_ms as f64 / 1000.0, frame_rate) as f32;

    let mut state = vec![0.0f32; bins]; // smoothed reduction (dB, positive)
    let mut pdb = vec![0.0f64; bins];
    let mut prefix = vec![0.0f64; bins + 1];
    let mut red = vec![0.0f32; bins];
    let mut red_s = vec![0.0f32; bins];

    // Statistics for the mud bell (power density 200-500 vs 500-2000 Hz).
    let band = |lo: f64, hi: f64| -> (usize, usize) {
        (
            ((lo / bin_hz).ceil() as usize).min(bins - 1),
            ((hi / bin_hz).floor() as usize).min(bins - 1),
        )
    };
    let (m_lo, m_hi) = band(200.0, 500.0);
    let (b_lo, b_hi) = band(500.0, 2000.0);
    let (mut acc_m, mut acc_b, mut acc_n) = (0.0f64, 0.0f64, 0usize);

    for t in 0..frames {
        let start = t * h;
        // Gate from time-domain level of this frame.
        let mut pw = 0.0f64;
        for c in 0..nch {
            pw += padded[c][start..start + n]
                .iter()
                .map(|&v| (v as f64) * (v as f64))
                .sum::<f64>();
        }
        let rms_db = 10.0 * (pw / (n * nch) as f64 + 1e-18).log10();
        let gate = ((rms_db + 65.0) / 10.0).clamp(0.0, 1.0) as f32;

        for c in 0..nch {
            for i in 0..n {
                tbuf[i] = padded[c][start + i] * win[i];
            }
            fwd.process_with_scratch(&mut tbuf, &mut spec[c], &mut scratch_f)
                .expect("fft");
        }

        if gate > 0.0 {
            // Linked power spectrum in dB.
            for k in 0..bins {
                let mut p = 0.0f32;
                for c in 0..nch {
                    p += spec[c][k].norm_sqr();
                }
                p /= nch as f32;
                pdb[k] = 10.0 * (p.max(1e-12) as f64).log10();
            }
            prefix[0] = 0.0;
            for k in 0..bins {
                prefix[k + 1] = prefix[k] + pdb[k];
            }
            red.iter_mut().for_each(|v| *v = 0.0);
            for k in k_lo..k_hi {
                let kk = k as f64;
                let lo = ((kk / 1.26) as usize).min(k.saturating_sub(3)).max(1);
                let hi = (((kk * 1.26).ceil() as usize).max(k + 3)).min(bins - 1);
                let cnt = (hi - lo + 1) as f64 - 3.0;
                if cnt < 2.0 || k == 0 || k + 1 >= bins {
                    continue;
                }
                let sum = prefix[hi + 1] - prefix[lo] - (pdb[k - 1] + pdb[k] + pdb[k + 1]);
                let baseline = sum / cnt;
                let excess = (pdb[k] - baseline - o.threshold_db as f64).max(0.0);
                let r = s as f64
                    * (max_red).min(o.strength as f64 * excess)
                    * w_bin[k] as f64
                    * gate as f64;
                red[k] = r as f32;
            }
            // Frequency smoothing over adjacent bins.
            for k in 0..bins {
                let a = red[k.saturating_sub(1)];
                let b = red[k];
                let c = red[(k + 1).min(bins - 1)];
                red_s[k] = 0.25 * a + 0.5 * b + 0.25 * c;
            }
            if gate > 0.5 && b_hi > b_lo && m_hi > m_lo {
                let mean_lin = |lo: usize, hi: usize| -> f64 {
                    (lo..=hi).map(|k| 10f64.powf(pdb[k] / 10.0)).sum::<f64>() / (hi - lo + 1) as f64
                };
                acc_m += mean_lin(m_lo, m_hi);
                acc_b += mean_lin(b_lo, b_hi);
                acc_n += 1;
            }
        } else {
            red_s.iter_mut().for_each(|v| *v = 0.0);
        }

        // Time smoothing (attack when more reduction is requested).
        let mut frame_max = 0.0f32;
        for k in 0..bins {
            let a = if red_s[k] > state[k] { a_att } else { a_rel };
            state[k] = a * state[k] + (1.0 - a) * red_s[k];
            frame_max = frame_max.max(state[k]);
        }
        stats.max_reduction_db = stats.max_reduction_db.max(frame_max);

        for c in 0..nch {
            if frame_max > 1e-4 {
                for k in 0..bins {
                    let g = 10f32.powf(-state[k] / 20.0);
                    spec[c][k] *= g;
                }
            }
            // Required for realfft inverse: DC and Nyquist must be real.
            spec[c][0].im = 0.0;
            spec[c][bins - 1].im = 0.0;
            inv.process_with_scratch(&mut spec[c], &mut tbuf, &mut scratch_i)
                .expect("ifft");
            let inv_n = 1.0 / n as f32;
            for i in 0..n {
                out[c][start + i] += tbuf[i] * inv_n * win[i];
            }
        }
        for i in 0..n {
            norm[start + i] += hann[i];
        }
    }

    for c in 0..nch {
        for i in 0..len {
            let nm = norm[n + i];
            chs[c][i] = if nm > 1e-6 { out[c][n + i] / nm } else { 0.0 };
        }
    }

    // Static mud bell, scaled by how much 200-500 Hz stands above 500-2k.
    if acc_n > 0 && acc_b > 0.0 {
        let ratio = 10.0 * (acc_m / acc_b).log10();
        stats.mid_ratio_db = ratio as f32;
        let drive = ((ratio - MID_RATIO_FLOOR_DB) / MID_RATIO_SPAN_DB).clamp(0.0, 1.0);
        let gain = -bell_depth_max * drive;
        stats.bell_db = gain as f32;
        if gain.abs() > 0.01 {
            for ch in chs.iter_mut() {
                *ch = apply(
                    ch,
                    Biquad::peaking(fs, o.mud_fc as f64, o.mud_q as f64, gain),
                );
            }
        }
    }
    stats
}

/// Bell starts engaging when 200-500 Hz density exceeds 500-2k by this many dB
/// and reaches full depth `SPAN` dB later. Placeholder thresholds, tune on material.
const MID_RATIO_FLOOR_DB: f64 = 4.0;
const MID_RATIO_SPAN_DB: f64 = 8.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.2
            })
            .collect()
    }

    #[test]
    fn stft_unity_when_nothing_to_remove() {
        // Very low-level signal is fully gated => pure analysis/synthesis path.
        for &rate in &[44100u32, 48000, 96000] {
            let x: Vec<f32> = noise(30000, 1).iter().map(|v| v * 1e-4).collect();
            let mut chs = vec![x.clone(), x.clone()];
            // Force the processing path by lowering nothing: s>0, gate=0 -> zero reduction.
            process(&mut chs, rate, 1.0, &ClarityOpts::default());
            let err = x
                .iter()
                .zip(&chs[0])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(err <= 1e-5, "rate {rate}: err {err}");
        }
    }

    #[test]
    fn suppresses_400hz_resonance_but_not_far_bands() {
        let rate = 48000u32;
        let n = 96000;
        let bg = noise(n, 7);
        let x: Vec<f32> = (0..n)
            .map(|i| bg[i] + 0.15 * (2.0 * PI * 400.0 * i as f64 / rate as f64).sin() as f32)
            .collect();
        let mut chs = vec![x.clone(), x.clone()];
        let o = ClarityOpts {
            threshold_db: 3.0,
            strength: 1.0,
            ..Default::default()
        };
        process(&mut chs, rate, 1.0, &o);
        let tone_level = |v: &[f32], f: f64| -> f64 {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, &s) in v[24000..72000].iter().enumerate() {
                let w = 2.0 * PI * f * (i + 24000) as f64 / rate as f64;
                re += s as f64 * w.cos();
                im += s as f64 * w.sin();
            }
            20.0 * ((re * re + im * im).sqrt() / 24000.0).log10()
        };
        let before = tone_level(&x, 400.0);
        let after = tone_level(&chs[0], 400.0);
        assert!(before - after > 1.5, "reduced only {} dB", before - after);
        assert!(before - after < 6.1, "reduced too much: {}", before - after);
        // Far band (10 kHz noise power) unchanged within 0.3 dB.
        let band = |v: &[f32]| v[24000..72000].iter().map(|&s| (s * s) as f64).sum::<f64>();
        let hp = |v: &[f32]| crate::filters::lr4_highpass(v, rate as f64, 8000.0);
        let d = 10.0 * (band(&hp(&x)) / band(&hp(&chs[0]))).log10();
        assert!(d.abs() < 0.3, "HF changed {d} dB");
    }

    #[test]
    fn short_and_empty_inputs() {
        for len in [0usize, 1, 5, 3000] {
            let mut chs = vec![vec![0.1f32; len]];
            process(&mut chs, 48000, 0.5, &ClarityOpts::default());
            assert_eq!(chs[0].len(), len);
            assert!(chs[0].iter().all(|v| v.is_finite()));
        }
    }
}
