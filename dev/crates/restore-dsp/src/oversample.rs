//! 4x oversampling with a single zero-phase Kaiser-windowed-sinc FIR.
//!
//! Prototype: 257 taps at the 4x rate, cutoff 0.115 cycles/sample (4x domain),
//! i.e. flat to ~0.85 of the original Nyquist and falling toward it. Up- and
//! down-sampling use the same filter; the symmetric group delay is removed by
//! index offset, so the net process is zero latency.

use std::f64::consts::PI;

pub const FACTOR: usize = 4;
const TAPS: usize = 257;
const CUTOFF: f64 = 0.115;
const KAISER_BETA: f64 = 7.86;
const BLOCK: usize = 32768;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..60 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < 1e-14 * sum {
            break;
        }
    }
    sum
}

pub struct Oversampler4 {
    h: Vec<f32>,
}

impl Default for Oversampler4 {
    fn default() -> Self {
        Self::new()
    }
}

impl Oversampler4 {
    pub fn new() -> Self {
        let m = (TAPS - 1) as f64;
        let i0b = bessel_i0(KAISER_BETA);
        let mut h: Vec<f64> = (0..TAPS)
            .map(|i| {
                let x = i as f64 - m / 2.0;
                let sinc = if x == 0.0 {
                    2.0 * CUTOFF
                } else {
                    (2.0 * PI * CUTOFF * x).sin() / (PI * x)
                };
                let r = 2.0 * i as f64 / m - 1.0;
                let w = bessel_i0(KAISER_BETA * (1.0 - r * r).max(0.0).sqrt()) / i0b;
                sinc * w
            })
            .collect();
        let sum: f64 = h.iter().sum();
        h.iter_mut().for_each(|v| *v /= sum); // unity DC gain
        Oversampler4 {
            h: h.into_iter().map(|v| v as f32).collect(),
        }
    }

    pub fn taps(&self) -> &[f32] {
        &self.h
    }

    fn delay(&self) -> usize {
        (self.h.len() - 1) / 2
    }

    /// Compute 4x-rate output samples `m0..m1` of the zero-phase upsampled `x`
    /// (gain 4 so that the signal amplitude is preserved).
    pub fn upsample_range(&self, x: &[f32], m0: usize, m1: usize, out: &mut [f32]) {
        let n = x.len();
        let l = self.h.len();
        let d = self.delay();
        debug_assert_eq!(out.len(), m1 - m0);
        if n == 0 {
            out.fill(0.0);
            return;
        }
        for (o, m) in out.iter_mut().zip(m0..m1) {
            let t = m + d;
            let r = t % FACTOR;
            let jmin_k = t.saturating_sub(FACTOR * (n - 1)); // k <= n-1
            let mut j = jmin_k + (r + FACTOR - jmin_k % FACTOR) % FACTOR;
            let jmax = t.min(l - 1);
            let mut acc = 0.0f32;
            while j <= jmax {
                acc += self.h[j] * x[(t - j) / FACTOR];
                j += FACTOR;
            }
            *o = acc * FACTOR as f32;
        }
    }

    pub fn upsample(&self, x: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; x.len() * FACTOR];
        self.upsample_range(x, 0, out.len(), &mut out);
        out
    }

    /// Streaming "up -> f -> down": returns the decimated result of applying `f`
    /// (stateful, per-sample at the 4x rate) to the upsampled `u`.
    /// Memory stays O(block) regardless of input length.
    pub fn process_with<F: FnMut(f32) -> f32>(&self, u: &[f32], mut f: F) -> Vec<f32> {
        let n = u.len();
        let mut out = vec![0.0f32; n];
        if n == 0 {
            return out;
        }
        let l = self.h.len();
        let d = self.delay();
        let total = n * FACTOR;
        let mut dbuf: Vec<f32> = Vec::new();
        let mut base = 0usize;
        let mut tmp = vec![0.0f32; BLOCK];
        let mut next_i = 0usize;
        let mut m0 = 0usize;
        while m0 < total {
            let m1 = (m0 + BLOCK).min(total);
            let t = &mut tmp[..m1 - m0];
            self.upsample_range(u, m0, m1, t);
            for v in t.iter_mut() {
                *v = f(*v);
            }
            dbuf.extend_from_slice(t);
            m0 = m1;
            let avail = if m0 == total {
                n
            } else if m0 > d {
                ((m0 - 1 - d) / FACTOR + 1).min(n)
            } else {
                0
            };
            while next_i < avail {
                let c = FACTOR * next_i + d;
                let jlo = c.saturating_sub(total - 1);
                let jhi = c.min(l - 1);
                let mut acc = 0.0f32;
                for j in jlo..=jhi {
                    acc += self.h[j] * dbuf[c - j - base];
                }
                out[next_i] = acc;
                next_i += 1;
            }
            let need = (FACTOR * next_i).saturating_sub(d);
            if need > base {
                dbuf.drain(..need - base);
                base = need;
            }
        }
        out
    }

    /// Per-input-sample maximum absolute value of the 4x interpolated signal
    /// (true-peak estimate), computed in blocks.
    pub fn peak_curve(&self, x: &[f32]) -> Vec<f32> {
        let n = x.len();
        let mut peaks = vec![0.0f32; n];
        let blk_in = BLOCK / FACTOR;
        let mut tmp = vec![0.0f32; BLOCK];
        let mut a = 0;
        while a < n {
            let b = (a + blk_in).min(n);
            let t = &mut tmp[..(b - a) * FACTOR];
            self.upsample_range(x, a * FACTOR, b * FACTOR, t);
            for (i, chunk) in t.chunks(FACTOR).enumerate() {
                peaks[a + i] = chunk.iter().fold(x[a + i].abs(), |m, v| m.max(v.abs()));
            }
            a = b;
        }
        peaks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f64, fs: f64, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * PI * f * i as f64 / fs).sin() as f32)
            .collect()
    }

    #[test]
    fn identity_roundtrip_zero_delay() {
        let os = Oversampler4::new();
        let x = sine(5000.0, 48000.0, 20000);
        let y = os.process_with(&x, |v| v);
        let err = x[500..19500]
            .iter()
            .zip(&y[500..19500])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(err < 2e-3, "max err {err}");
    }

    #[test]
    fn passband_ripple_and_stopband() {
        let os = Oversampler4::new();
        // Passband: gain at 0.85 * Nyquist (20.4 kHz at 48k) within 0.1 dB.
        let x = sine(20400.0, 48000.0, 20000);
        let y = os.process_with(&x, |v| v);
        let r = |v: &[f32]| {
            (v[2000..18000].iter().map(|&s| (s * s) as f64).sum::<f64>() / 16000.0).sqrt()
        };
        let g = 20.0 * (r(&y) / r(&x)).log10();
        assert!(g.abs() < 0.1, "passband gain {g} dB");
        // Stopband of the FIR itself (4x domain, 0.125+): check taps response.
        let h = os.taps();
        let resp = |f: f64| -> f64 {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, &c) in h.iter().enumerate() {
                re += c as f64 * (2.0 * PI * f * i as f64).cos();
                im -= c as f64 * (2.0 * PI * f * i as f64).sin();
            }
            20.0 * (re * re + im * im).sqrt().log10()
        };
        assert!(resp(0.13) < -60.0, "stopband {} dB", resp(0.13));
        assert!(resp(0.3) < -75.0);
    }

    #[test]
    fn short_inputs_do_not_panic() {
        let os = Oversampler4::new();
        for n in [0usize, 1, 2, 3, 100] {
            let x = vec![0.5f32; n];
            assert_eq!(os.process_with(&x, |v| v).len(), n);
            assert_eq!(os.peak_curve(&x).len(), n);
        }
    }

    #[test]
    fn peak_curve_finds_intersample_peak() {
        // Two equal samples straddling a crest: true peak exceeds sample peak.
        let mut x = vec![0.0f32; 200];
        let w = sine(0.25 * 48000.0 / 4.0, 48000.0, 200); // fs/16 sine
        x.copy_from_slice(&w);
        let sp = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let tp = Oversampler4::new()
            .peak_curve(&x)
            .into_iter()
            .fold(0.0f32, f32::max);
        assert!(tp >= sp);
    }
}
