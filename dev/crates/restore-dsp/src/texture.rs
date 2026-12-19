//! Texture: 700 Hz - 5 kHz presence/texture supplement.

use crate::filters::bandpass;
use crate::oversample::Oversampler4;
use crate::util::{alpha, map_channels, rms, shape_delta};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextureOpts {
    pub drive: f32,
    pub mix: f32,
    pub cap_db: f32,
    pub beta: f32,
}

impl Default for TextureOpts {
    fn default() -> Self {
        TextureOpts {
            drive: 2.0,
            mix: 0.10,
            cap_db: -22.0,
            beta: 0.025,
        }
    }
}

pub fn process(chs: &mut [Vec<f32>], rate: u32, s: f32, o: &TextureOpts) {
    if s <= 0.0 || chs.first().is_none_or(|c| c.is_empty()) {
        return;
    }
    let fs = rate as f64;
    let drive = o.drive.clamp(1.0, 5.0);
    let beta = o.beta.clamp(0.0, 0.10);
    let cap = (o.cap_db as f64).clamp(-30.0, -6.0);
    let mut gain = s * (o.mix.clamp(0.0, 0.20) / 0.10);

    // Back off when 2-5 kHz already stands well above 500-2k (global estimate).
    let (mut e_pres, mut e_body) = (0.0, 0.0);
    for ch in chs.iter() {
        e_pres += rms(&bandpass(ch, fs, 2000.0, 5000.0)).powi(2);
        e_body += rms(&bandpass(ch, fs, 500.0, 2000.0)).powi(2);
    }
    if e_body > 1e-14 {
        let r = 10.0 * (e_pres / e_body).log10();
        gain *= ((1.0 - (r - 3.0) / 6.0).clamp(0.0, 1.0)) as f32;
    }

    let os = Oversampler4::new();
    let a = alpha(0.05, rate as f64 * 4.0);
    let ea = alpha(0.01, rate as f64 * 4.0);
    let deltas = map_channels(chs, |_, x| {
        let u = bandpass(x, fs, 650.0, 2500.0);
        let mut ema = 0.0f64;
        let mut env = 0.0f64;
        let d = os.process_with(&u, |v| {
            let sq = (v as f64) * (v as f64);
            ema = a * ema + (1.0 - a) * sq;
            // Level-normalised saturation: harmonic content no longer vanishes on quiet material.
            env = ea * env + (1.0 - ea) * (v as f64).abs();
            let e = (env * 1.5708).max(1e-5);
            let vn = v as f64 / e;
            let z = e * (drive as f64 * vn).tanh() / drive as f64;
            (z - v as f64) as f32 + beta * (sq - ema) as f32
        });
        let d = bandpass(&d, fs, 1200.0, 5500.0);
        let reference = bandpass(x, fs, 1200.0, 5500.0);
        shape_delta(&d, &reference, fs, cap, 40.0)
    });
    for (ch, d) in chs.iter_mut().zip(&deltas) {
        for (x, &dv) in ch.iter_mut().zip(d) {
            *x += gain * dv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_and_finite() {
        let mut z = vec![vec![0.0f32; 20000], vec![0.0f32; 20000]];
        process(&mut z, 48000, 1.0, &TextureOpts::default());
        assert!(z.iter().flatten().all(|&v| v == 0.0));
    }
}
