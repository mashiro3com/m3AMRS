//! Punch: multiband envelope-difference transient enhancement.

use crate::filters::bandpass;
use crate::util::{alpha, map_channels};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PunchOpts {
    pub threshold_db: f32,
    pub max_boost_db: f32,
    pub release_ms: f32,
}

impl Default for PunchOpts {
    fn default() -> Self {
        PunchOpts {
            threshold_db: 2.0,
            max_boost_db: 2.5,
            release_ms: 60.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PunchStats {
    pub max_boost_db: f32,
}

pub fn process(chs: &mut [Vec<f32>], rate: u32, s: f32, o: &PunchOpts) -> PunchStats {
    let mut st = PunchStats::default();
    let len = chs.first().map_or(0, |c| c.len());
    if s <= 0.0 || len == 0 {
        return st;
    }
    let fs = rate as f64;
    let bands: [(f64, f64); 3] = [(45.0, 180.0), (180.0, 2000.0), (2000.0, 7000.0)];
    let max_boost = o.max_boost_db.clamp(0.0, 8.0) as f64;
    let thr = o.threshold_db.clamp(0.0, 6.0) as f64;

    // Band signals per channel: bands[b][ch].
    let band_sigs: Vec<Vec<Vec<f32>>> = bands
        .iter()
        .map(|&(lo, hi)| map_channels(chs, |_, x| bandpass(x, fs, lo, hi)))
        .collect();

    let (fa_att, fa_rel) = (alpha(0.002, fs), alpha(0.030, fs));
    let (sa_att, sa_rel) = (alpha(0.020, fs), alpha(0.120, fs));
    let (ga_att, ga_rel) = (
        alpha(0.002, fs),
        alpha(o.release_ms.clamp(25.0, 150.0) as f64 / 1000.0, fs),
    );
    let nch = chs.len();

    // Per band: smoothed gain curve in dB.
    let mut gains: Vec<Vec<f32>> = Vec::new();
    for sig in &band_sigs {
        let (mut ef, mut es, mut g) = (0.0f64, 0.0f64, 0.0f64);
        let mut curve = Vec::with_capacity(len);
        for i in 0..len {
            let mut p = 0.0f64;
            for c in 0..nch {
                p += (sig[c][i] as f64).powi(2);
            }
            let v = (p / nch as f64).sqrt();
            ef = if v > ef { fa_att } else { fa_rel } * ef
                + (1.0 - if v > ef { fa_att } else { fa_rel }) * v;
            es = if v > es { sa_att } else { sa_rel } * es
                + (1.0 - if v > es { sa_att } else { sa_rel }) * v;
            let td = 20.0 * ((ef + 1e-5) / (es + 1e-5)).log10();
            let gate = if es > 1e-3 { 1.0 } else { 0.0 };
            let raw = s as f64 * ((td - thr) * 0.9).clamp(0.0, max_boost) * gate;
            let k = if raw > g { ga_att } else { ga_rel };
            g = k * g + (1.0 - k) * raw;
            curve.push(g as f32);
        }
        gains.push(curve);
    }

    // Total boost limit across bands.
    let total_cap = (max_boost * 1.5) as f32;
    for i in 0..len {
        let tot: f32 = gains.iter().map(|g| g[i]).sum();
        if tot > total_cap {
            let k = total_cap / tot;
            for g in gains.iter_mut() {
                g[i] *= k;
            }
        }
        st.max_boost_db = st.max_boost_db.max(gains.iter().map(|g| g[i]).sum::<f32>());
    }

    for c in 0..nch {
        for (b, sig) in band_sigs.iter().enumerate() {
            for i in 0..len {
                let a = 10f32.powf(gains[b][i] / 20.0) - 1.0;
                chs[c][i] += sig[c][i] * a;
            }
        }
    }
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn steady_sine_untouched_and_drum_attack_boosted() {
        let fs = 48000usize;
        // Steady sine: no gain changes after the initial settle.
        let x: Vec<f32> = (0..fs * 2)
            .map(|i| 0.3 * (2.0 * PI * 100.0 * i as f64 / fs as f64).sin() as f32)
            .collect();
        let mut chs = vec![x.clone()];
        process(&mut chs, fs as u32, 1.0, &PunchOpts::default());
        let tail_err = x[fs..]
            .iter()
            .zip(&chs[0][fs..])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(tail_err < 0.01, "steady err {tail_err}");

        // Drum-like bursts: decaying 100 Hz hits every 0.5 s.
        let mut d = vec![0.0f32; fs * 2];
        for hit in 0..4 {
            let start = hit * fs / 2 + 2000;
            for i in 0..fs / 4 {
                if start + i < d.len() {
                    let t = i as f64 / fs as f64;
                    d[start + i] = (0.6 * (-t * 20.0).exp() * (2.0 * PI * 100.0 * t).sin()) as f32;
                }
            }
        }
        let mut chs = vec![d.clone()];
        let st = process(&mut chs, fs as u32, 1.0, &PunchOpts::default());
        assert!(st.max_boost_db > 0.3, "no boost: {}", st.max_boost_db);
        assert!(st.max_boost_db <= 9.01);
        assert!(chs[0].iter().all(|v| v.is_finite()));
    }
}
