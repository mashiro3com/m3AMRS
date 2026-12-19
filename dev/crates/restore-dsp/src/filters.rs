//! RBJ biquads (DF2T, f64 state) and Linkwitz-Riley style band-pass helpers.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn new(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Biquad {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn safe_freq(fs: f64, f: f64) -> f64 {
        f.clamp(1.0, fs * 0.49)
    }

    pub fn identity() -> Self {
        Biquad::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
    }

    pub fn peaking(fs: f64, f: f64, q: f64, gain_db: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * PI * Self::safe_freq(fs, f) / fs;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        Biquad::new(
            1.0 + alpha * a,
            -2.0 * c,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * c,
            1.0 - alpha / a,
        )
    }

    pub fn lowpass(fs: f64, f: f64, q: f64) -> Self {
        let w = 2.0 * PI * Self::safe_freq(fs, f) / fs;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        Biquad::new(
            (1.0 - c) / 2.0,
            1.0 - c,
            (1.0 - c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }

    pub fn highpass(fs: f64, f: f64, q: f64) -> Self {
        let w = 2.0 * PI * Self::safe_freq(fs, f) / fs;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        Biquad::new(
            (1.0 + c) / 2.0,
            -(1.0 + c),
            (1.0 + c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }

    /// RBJ low shelf, Q-controlled (alpha = sin(w) / 2Q).
    pub fn low_shelf_q(fs: f64, f: f64, gain_db: f64, q: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * PI * Self::safe_freq(fs, f) / fs;
        let (c, sn) = (w.cos(), w.sin());
        let t = 2.0 * a.sqrt() * (sn / (2.0 * q));
        Biquad::new(
            a * ((a + 1.0) - (a - 1.0) * c + t),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - t),
            (a + 1.0) + (a - 1.0) * c + t,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - t,
        )
    }

    /// RBJ high shelf, Q-controlled.
    pub fn high_shelf_q(fs: f64, f: f64, gain_db: f64, q: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * PI * Self::safe_freq(fs, f) / fs;
        let (c, sn) = (w.cos(), w.sin());
        let t = 2.0 * a.sqrt() * (sn / (2.0 * q));
        Biquad::new(
            a * ((a + 1.0) + (a - 1.0) * c + t),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - t),
            (a + 1.0) - (a - 1.0) * c + t,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - t,
        )
    }

    pub fn notch(fs: f64, f: f64, q: f64) -> Self {
        let w = 2.0 * PI * Self::safe_freq(fs, f) / fs;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        Biquad::new(1.0, -2.0 * c, 1.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
    }

    /// RBJ high shelf with shelf slope `s` (1.0 = steepest without overshoot).
    pub fn high_shelf(fs: f64, f: f64, gain_db: f64, s: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * PI * Self::safe_freq(fs, f) / fs;
        let c = w.cos();
        let sn = w.sin();
        let alpha = sn / 2.0 * ((a + 1.0 / a) * (1.0 / s - 1.0) + 2.0).sqrt();
        let t = 2.0 * a.sqrt() * alpha;
        Biquad::new(
            a * ((a + 1.0) + (a - 1.0) * c + t),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - t),
            (a + 1.0) - (a - 1.0) * c + t,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - t,
        )
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        if self.z1.abs() < 1e-15 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-15 {
            self.z2 = 0.0;
        }
        y as f32
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    /// Magnitude response in dB at `f` (for tests / diagnostics).
    pub fn response_db(&self, fs: f64, f: f64) -> f64 {
        let w = 2.0 * PI * f / fs;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10()
    }
}

const BW_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// 4th-order Linkwitz-Riley high-pass (two cascaded Butterworth sections).
pub fn lr4_highpass(x: &[f32], fs: f64, f: f64) -> Vec<f32> {
    let mut a = Biquad::highpass(fs, f, BW_Q);
    let mut b = Biquad::highpass(fs, f, BW_Q);
    x.iter().map(|&v| b.process(a.process(v))).collect()
}

pub fn lr4_lowpass(x: &[f32], fs: f64, f: f64) -> Vec<f32> {
    let mut a = Biquad::lowpass(fs, f, BW_Q);
    let mut b = Biquad::lowpass(fs, f, BW_Q);
    x.iter().map(|&v| b.process(a.process(v))).collect()
}

/// Band-pass as HP(lo) followed by LP(hi), both LR4. Returns silence if the
/// band is empty or entirely above 0.45 fs.
pub fn bandpass(x: &[f32], fs: f64, lo: f64, hi: f64) -> Vec<f32> {
    let hi = hi.min(fs * 0.45);
    if lo >= hi || lo <= 0.0 {
        return vec![0.0; x.len()];
    }
    lr4_lowpass(&lr4_highpass(x, fs, lo), fs, hi)
}

/// Apply a biquad to a copy of `x`.
pub fn apply(x: &[f32], mut f: Biquad) -> Vec<f32> {
    x.iter().map(|&v| f.process(v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaking_response_matches_spec() {
        let f = Biquad::peaking(48000.0, 1000.0, 1.0, 6.0);
        assert!((f.response_db(48000.0, 1000.0) - 6.0).abs() < 0.05);
        assert!(f.response_db(48000.0, 50.0).abs() < 0.2);
        assert!(f.response_db(48000.0, 20000.0).abs() < 0.3);
    }

    #[test]
    fn high_shelf_gain() {
        let f = Biquad::high_shelf(48000.0, 11500.0, 3.0, 0.7);
        assert!((f.response_db(48000.0, 22000.0) - 3.0).abs() < 0.3);
        assert!(f.response_db(48000.0, 500.0).abs() < 0.05);
    }

    #[test]
    fn lr4_bandpass_passes_center_blocks_edges() {
        let fs = 48000.0;
        let n = 48000;
        let tone = |f: f64| -> Vec<f32> {
            (0..n)
                .map(|i| (2.0 * PI * f * i as f64 / fs).sin() as f32)
                .collect()
        };
        let rms = |v: &[f32]| {
            (v[n / 2..].iter().map(|&s| (s * s) as f64).sum::<f64>() / (n / 2) as f64).sqrt()
        };
        let mid = rms(&bandpass(&tone(1000.0), fs, 200.0, 5000.0));
        let low = rms(&bandpass(&tone(30.0), fs, 200.0, 5000.0));
        let high = rms(&bandpass(&tone(20000.0), fs, 200.0, 5000.0));
        assert!(mid > 0.65);
        assert!(low < 0.01 && high < 0.01);
    }
}
