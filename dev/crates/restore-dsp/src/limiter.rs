//! True-peak look-ahead limiter (offline, zero latency).

use crate::oversample::Oversampler4;
use crate::util::{alpha, map_channels};
use restore_core::audio::db_to_amp;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Default)]
pub struct LimiterStats {
    pub max_reduction_db: f32,
    pub mean_reduction_db: f32,
    /// Fraction of samples with more than 3 dB of reduction.
    pub frac_over_3db: f32,
}

/// Maximum true-peak (linear) over all channels, 4x interpolated.
pub fn true_peak(chs: &[Vec<f32>]) -> f32 {
    let os = Oversampler4::new();
    map_channels(chs, |_, x| {
        vec![os.peak_curve(x).into_iter().fold(0.0, f32::max)]
    })
    .into_iter()
    .map(|v| v[0])
    .fold(0.0, f32::max)
}

/// Limit to `ceiling_dbtp` (a further 0.2 dB safety margin is kept).
/// Look-ahead 5 ms, release 80 ms, stereo-linked.
pub fn limit(chs: &mut [Vec<f32>], rate: u32, ceiling_dbtp: f32) -> LimiterStats {
    let len = chs.first().map_or(0, |c| c.len());
    let mut st = LimiterStats::default();
    if len == 0 {
        return st;
    }
    let target = db_to_amp(ceiling_dbtp as f64 - 0.2) as f32;
    let os = Oversampler4::new();
    let curves = map_channels(chs, |_, x| os.peak_curve(x));
    let mut req = vec![1.0f32; len];
    for i in 0..len {
        let p = curves.iter().fold(0.0f32, |m, c| m.max(c[i]));
        if p > target {
            req[i] = target / p;
        }
    }
    drop(curves);
    if req.iter().all(|&g| g >= 1.0) {
        return st;
    }

    let look = ((rate as f64 * 0.005).round() as usize).max(1);
    // Sliding minimum over [i-look, i+look].
    let mut gmin = vec![1.0f32; len];
    let mut dq: VecDeque<usize> = VecDeque::new();
    let mut next = 0usize;
    for i in 0..len {
        let hi = (i + look).min(len - 1);
        while next <= hi {
            while dq.back().is_some_and(|&b| req[b] >= req[next]) {
                dq.pop_back();
            }
            dq.push_back(next);
            next += 1;
        }
        while dq.front().is_some_and(|&f| f + look < i) {
            dq.pop_front();
        }
        gmin[i] = req[*dq.front().expect("window non-empty")];
    }
    // Box average over the same window: every average includes mins that are
    // <= req at the sample they protect, so the result never exceeds `req`.
    // Sliding window sum (no full-length prefix array: keeps long files within the memory budget).
    let rel = alpha(0.08, rate as f64);
    let mut g = 1.0f64;
    let mut sum: f64 = gmin[..(look + 1).min(len)].iter().map(|&v| v as f64).sum();
    let (mut sum_db, mut over) = (0.0f64, 0usize);
    for i in 0..len {
        let a = i.saturating_sub(look);
        let b = (i + look + 1).min(len);
        let avg = sum / (b - a) as f64;
        let rising = g + (1.0 - g) * (1.0 - rel);
        g = avg.min(rising);
        let gv = g as f32;
        for ch in chs.iter_mut() {
            ch[i] *= gv;
        }
        let r = -20.0 * g.log10();
        st.max_reduction_db = st.max_reduction_db.max(r as f32);
        sum_db += r;
        if r > 3.0 {
            over += 1;
        }
        // Slide the window to [i+1-look, i+look+2).
        if i + look + 1 < len {
            sum += gmin[i + look + 1] as f64;
        }
        if i >= look {
            sum -= gmin[i - look] as f64;
        }
    }
    st.mean_reduction_db = (sum_db / len as f64) as f32;
    st.frac_over_3db = over as f32 / len as f32;
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn limits_hot_signal_below_ceiling() {
        let fs = 48000;
        let x: Vec<f32> = (0..fs * 2)
            .map(|i| {
                let env = if (i / 6000) % 2 == 0 { 1.6 } else { 0.4 };
                (env * (2.0 * PI * 997.0 * i as f64 / fs as f64).sin()) as f32
            })
            .collect();
        let mut chs = vec![x.clone(), x];
        let st = limit(&mut chs, fs as u32, -1.0);
        let tp = true_peak(&chs);
        let tp_db = 20.0 * (tp as f64).log10();
        assert!(tp_db <= -1.0 + 0.1, "true peak {tp_db}");
        assert!(st.max_reduction_db > 3.0);
    }

    #[test]
    fn quiet_signal_untouched() {
        let x: Vec<f32> = (0..9600).map(|i| 0.1 * (i as f32 * 0.05).sin()).collect();
        let mut chs = vec![x.clone()];
        limit(&mut chs, 48000, -1.0);
        assert_eq!(chs[0], x);
    }

    #[test]
    fn intersample_peak_fixture() {
        // fs/4 sine at 45 deg phase: samples ±0.7071*A but true peak A.
        let a = 1.2f32;
        let x: Vec<f32> = (0..4800)
            .map(|i| a * (2.0 * PI * 0.25 * i as f64 + PI / 4.0).sin() as f32)
            .collect();
        let sp = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(sp < 0.9);
        let mut chs = vec![x];
        limit(&mut chs, 48000, -1.0);
        let tp = 20.0 * (true_peak(&chs) as f64).log10();
        assert!(tp <= -0.9, "tp {tp}");
    }
}
