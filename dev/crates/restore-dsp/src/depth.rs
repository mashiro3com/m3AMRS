//! Depth: band-dependent Side width + short early-reflection ambience.

use crate::filters::{lr4_highpass, lr4_lowpass};
use crate::util::{rms, window_correlation};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DepthOpts {
    pub low_width: f32,
    pub high_width: f32,
    pub wet: f32,
    pub tail_ms: f32,
}

impl Default for DepthOpts {
    fn default() -> Self {
        DepthOpts {
            low_width: 0.85,
            high_width: 1.12,
            wet: 0.025,
            tail_ms: 100.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DepthStats {
    pub corr_in: Option<f64>,
    pub corr_out: Option<f64>,
    pub reduced: bool,
    pub skipped_reason: Option<&'static str>,
}

fn lcg(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    (*seed >> 8) as f32 / (1u32 << 24) as f32
}

/// (delay_samples, coefficient) taps per channel, sum |c| == 1.
fn taps(fs: f64, tail_ms: f32) -> [Vec<(usize, f32)>; 2] {
    let ms = |t: f64| (t * fs / 1000.0).round() as usize;
    let mut l = vec![(ms(11.0), 0.53), (ms(23.0), -0.28), (ms(41.0), 0.19)];
    let mut r = vec![(ms(15.0), 0.49), (ms(31.0), -0.31), (ms(47.0), 0.20)];
    // Sparse deterministic tail (finite, decaying) between 50 ms and tail_ms.
    let tail = tail_ms.clamp(50.0, 150.0) as f64;
    for (v, seed0) in [(&mut l, 12345u32), (&mut r, 54321u32)] {
        let mut seed = seed0;
        for i in 0..10 {
            let t = 50.0 + (tail - 50.0) * (i as f64 + lcg(&mut seed) as f64) / 10.0;
            let amp = 0.14 * (-(t - 50.0) / (tail * 0.4 + 1.0)).exp() as f32;
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            v.push((ms(t), sign * amp));
        }
        let sum: f32 = v.iter().map(|(_, c)| c.abs()).sum();
        v.iter_mut().for_each(|(_, c)| *c /= sum);
    }
    [l, r]
}

fn render(
    l: &[f32],
    r: &[f32],
    fs: f64,
    s: f32,
    width_scale: f32,
    wet_scale: f32,
    o: &DepthOpts,
) -> (Vec<f32>, Vec<f32>) {
    let len = l.len();
    let m: Vec<f32> = l.iter().zip(r).map(|(a, b)| 0.5 * (a + b)).collect();
    let side: Vec<f32> = l.iter().zip(r).map(|(a, b)| 0.5 * (a - b)).collect();

    let mut wl = (s * (o.low_width.clamp(0.7, 1.0) - 1.0) * width_scale) as f32;
    let mut wh = (s * (o.high_width.clamp(0.9, 1.25) - 1.0) * width_scale) as f32;
    // Do not widen the highs if Side already rivals Mid there.
    let hs = lr4_highpass(&side, fs, 2500.0);
    let hm = lr4_highpass(&m, fs, 2500.0);
    if rms(&hs) > 0.7 * rms(&hm) {
        wh = wh.min(0.0);
    }
    let lows = lr4_lowpass(&side, fs, 150.0);
    let s_out: Vec<f32> = (0..len)
        .map(|i| side[i] + wl * lows[i] + wh * hs[i])
        .collect();
    wl = 0.0;
    let _ = wl;

    // Early reflections from the band-limited Mid.
    let u = lr4_lowpass(&lr4_highpass(&m, fs, 300.0), fs, 9000.0);
    let wet = (o.wet.clamp(0.0, 0.05) * 2.0 * s * wet_scale).min(0.05);
    let t = taps(fs, o.tail_ms);
    let mut out = [vec![0.0f32; len], vec![0.0f32; len]];
    for (c, taps) in t.iter().enumerate() {
        let sign = if c == 0 { 1.0 } else { -1.0 };
        for i in 0..len {
            let mut refl = 0.0f32;
            for &(d, k) in taps {
                if i >= d {
                    refl += k * u[i - d];
                }
            }
            out[c][i] = m[i] + sign * s_out[i] + wet * refl;
        }
    }
    let [a, b] = out;
    (a, b)
}

pub fn process(chs: &mut [Vec<f32>], rate: u32, s: f32, o: &DepthOpts) -> DepthStats {
    let mut st = DepthStats::default();
    if s <= 0.0 || chs.len() < 2 || chs[0].is_empty() {
        if chs.len() < 2 {
            st.skipped_reason = Some("mono input: Depth skipped");
        }
        return st;
    }
    let fs = rate as f64;
    let rho_in = window_correlation(&chs[0], &chs[1], rate);
    st.corr_in = rho_in;
    let (mut ws, mut es) = (1.0f32, 1.0f32);
    if rho_in.is_some_and(|r| r < 0.1) {
        ws = 0.0;
        es = 0.0;
        st.skipped_reason = Some("low inter-channel correlation: Depth suppressed");
    }
    if rho_in.is_none() {
        st.skipped_reason = Some("no usable stereo content: Depth skipped");
        return st;
    }
    if ws == 0.0 && es == 0.0 {
        return st;
    }
    let (mut l, mut r) = render(&chs[0], &chs[1], fs, s, ws, es, o);
    let mut rho_out = window_correlation(&l, &r, rate);
    if let (Some(a), Some(b)) = (rho_in, rho_out) {
        if a - b > 0.15 {
            // Correlation got worse: halve widening and ambience, then re-render.
            let (l2, r2) = render(&chs[0], &chs[1], fs, s, 0.5, 0.5, o);
            l = l2;
            r = r2;
            rho_out = window_correlation(&l, &r, rate);
            st.reduced = true;
        }
    }
    st.corr_out = rho_out;
    chs[0] = l;
    chs[1] = r;
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn mono_and_dual_mono_safe() {
        let mut mono = vec![vec![0.1f32; 4800]];
        let st = process(&mut mono, 48000, 1.0, &DepthOpts::default());
        assert!(st.skipped_reason.is_some());
        assert_eq!(mono[0].len(), 4800);

        // Dual mono: Side is zero -> L stays equal to R, correlation stays 1.
        let x: Vec<f32> = (0..48000)
            .map(|i| 0.3 * (2.0 * PI * 440.0 * i as f64 / 48000.0).sin() as f32)
            .collect();
        let mut chs = vec![x.clone(), x];
        process(&mut chs, 48000, 1.0, &DepthOpts::default());
        let diff = chs[0]
            .iter()
            .zip(&chs[1])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        // Reflections differ per channel, so a small L/R difference is expected.
        assert!(diff < 0.2);
        let rho = window_correlation(&chs[0], &chs[1], 48000).unwrap();
        assert!(rho > 0.9, "rho {rho}");
    }

    #[test]
    fn anti_phase_input_not_widened() {
        let x: Vec<f32> = (0..48000)
            .map(|i| 0.3 * (2.0 * PI * 440.0 * i as f64 / 48000.0).sin() as f32)
            .collect();
        let neg: Vec<f32> = x.iter().map(|v| -v).collect();
        let mut chs = vec![x.clone(), neg.clone()];
        let st = process(&mut chs, 48000, 1.0, &DepthOpts::default());
        assert!(st.skipped_reason.is_some());
        assert_eq!(chs[0], x);
        assert_eq!(chs[1], neg);
    }
}

/// Remove Side content below `fc` Hz (mono bass). Mid is untouched.
pub fn bass_mono(chs: &mut [Vec<f32>], rate: u32, fc: f32) {
    if fc <= 0.0 || chs.len() < 2 || chs[0].is_empty() {
        return;
    }
    let side: Vec<f32> = chs[0]
        .iter()
        .zip(&chs[1])
        .map(|(a, b)| 0.5 * (a - b))
        .collect();
    // Zero-phase high-pass (forward-backward LR4) keeps Side phase intact above fc.
    let mut hp = lr4_highpass(&side, rate as f64, fc as f64);
    hp.reverse();
    let mut hp = lr4_highpass(&hp, rate as f64, fc as f64);
    hp.reverse();
    for i in 0..hp.len() {
        let m = 0.5 * (chs[0][i] + chs[1][i]);
        chs[0][i] = m + hp[i];
        chs[1][i] = m - hp[i];
    }
}

#[cfg(test)]
mod bass_tests {
    use super::*;
    use std::f64::consts::PI;
    #[test]
    fn side_below_cutoff_removed_highs_kept() {
        let n = 48000;
        let t = |f: f64, i: usize| (2.0 * PI * f * i as f64 / 48000.0).sin() as f32;
        let mut chs = vec![
            (0..n)
                .map(|i| 0.3 * t(50.0, i) + 0.3 * t(2000.0, i))
                .collect::<Vec<_>>(),
            (0..n)
                .map(|i| -0.3 * t(50.0, i) + 0.3 * t(2000.0, i))
                .collect::<Vec<_>>(),
        ];
        bass_mono(&mut chs, 48000, 90.0);
        let side: Vec<f32> = chs[0]
            .iter()
            .zip(&chs[1])
            .map(|(a, b)| 0.5 * (a - b))
            .collect();
        assert!(rms(&crate::filters::lr4_lowpass(&side[n / 2..], 48000.0, 90.0)) < 0.02);
        let mid_hi = rms(&chs[0][n / 2..]);
        assert!(mid_hi > 0.15);
    }
}
