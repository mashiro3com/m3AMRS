//! Density: low-mid harmonic supplement (tanh in a 4x oversampled domain).

use crate::filters::bandpass;
use crate::oversample::Oversampler4;
use crate::util::{alpha, map_channels, shape_delta};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DensityOpts {
    pub drive: f32,
    /// Relative mix; 0.10 is the nominal default (see crate docs).
    pub mix: f32,
    pub cap_db: f32,
}

impl Default for DensityOpts {
    fn default() -> Self {
        DensityOpts {
            drive: 2.0,
            mix: 0.10,
            cap_db: -18.0,
        }
    }
}

pub const MIX_NOMINAL: f32 = 0.10;

pub fn process(chs: &mut [Vec<f32>], rate: u32, s: f32, o: &DensityOpts) {
    if s <= 0.0 || chs.first().is_none_or(|c| c.is_empty()) {
        return;
    }
    let fs = rate as f64;
    let drive = o.drive.clamp(1.0, 5.0);
    let cap = (o.cap_db as f64).clamp(-24.0, -12.0);
    let gain = s * (o.mix.clamp(0.0, 0.25) / MIX_NOMINAL);
    let os = Oversampler4::new();
    let deltas = map_channels(chs, |_, x| {
        let u = bandpass(x, fs, 70.0, 450.0);
        let ea = alpha(0.02, fs * 4.0);
        let mut env = 0.0f64;
        let d = os.process_with(&u, |v| {
            env = ea * env + (1.0 - ea) * (v as f64).abs();
            let e = (env * 1.5708).max(1e-5);
            let z = e * (drive as f64 * (v as f64 / e)).tanh() / drive as f64;
            (z - v as f64) as f32
        });
        // Keep only the supplement band; this also removes DC.
        let d = bandpass(&d, fs, 120.0, 1250.0);
        let reference = bandpass(x, fs, 120.0, 1250.0);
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
    use crate::util::rms;
    use std::f64::consts::PI;

    #[test]
    fn silence_stays_silent_and_cap_holds() {
        let mut z = vec![vec![0.0f32; 48000]];
        process(&mut z, 48000, 1.0, &DensityOpts::default());
        assert!(z[0].iter().all(|&v| v == 0.0));

        let x: Vec<f32> = (0..96000)
            .map(|i| 0.5 * (2.0 * PI * 100.0 * i as f64 / 48000.0).sin() as f32)
            .collect();
        let mut chs = vec![x.clone()];
        process(&mut chs, 48000, 1.0, &DensityOpts::default());
        let diff: Vec<f32> = chs[0].iter().zip(&x).map(|(a, b)| a - b).collect();
        let ref_band = bandpass(&x, 48000.0, 120.0, 1250.0);
        let rel_db = 20.0 * (rms(&diff[24000..]) / rms(&ref_band[24000..])).log10();
        assert!(rel_db <= -11.5, "supplement {rel_db} dB re band");
        assert!(diff.iter().all(|v| v.is_finite()));
    }
}
