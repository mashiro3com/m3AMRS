//! Air: shelf + harmonic high-frequency supplement + HF protection.

use crate::filters::{apply, bandpass, Biquad};
use crate::oversample::Oversampler4;
use crate::util::{alpha, map_channels, rms, shape_delta};
use restore_core::audio::db_to_amp;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AirOpts {
    pub shelf_db: f32,
    pub shelf_fc: f32,
    pub drive: f32,
    pub mix: f32,
    pub cap_db: f32,
    pub protection: bool,
    /// Estimated source cutoff (Hz), from analysis. None = unknown.
    pub cutoff_hz: Option<f32>,
}

impl Default for AirOpts {
    fn default() -> Self {
        AirOpts {
            shelf_db: 2.0,
            shelf_fc: 11_500.0,
            drive: 3.0,
            mix: 0.15,
            cap_db: -24.0,
            protection: true,
            cutoff_hz: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AirStats {
    pub harmonic_enabled: bool,
    pub protection_max_db: f32,
    pub deficit: f32,
}

/// Protection gain per sample (1.0 = untouched). Looks at 5-10 kHz vs 1-5 kHz
/// power; if the upper band is within 6 dB of the lower one, supplements are
/// reduced by up to 6 dB. Attack 5 ms, release 100 ms.
/// Spectral-flatness / flux gate (spec 6.4): noisy, rapidly changing high-band content (flatness > 0.6 and a
/// large positive flux) lowers the supplement gain by 6 dB. Returns one factor (1.0 or 0.5) per sample.
pub(crate) fn hf_noise_gate(mono: &[f32], fs: f64) -> Vec<f32> {
    use realfft::RealFftPlanner;
    const N: usize = 1024;
    const HOP: usize = 256;
    let len = mono.len();
    let mut out = vec![1.0f32; len];
    if len < N {
        return out;
    }
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N);
    let mut spec = fft.make_output_vec();
    let mut buf = vec![0.0f32; N];
    let bin_hz = fs / N as f64;
    let (b0, b1) = ((5000.0 / bin_hz) as usize, ((18_000.0f64).min(0.9 * fs / 2.0) / bin_hz) as usize);
    if b1 <= b0 + 8 {
        return out;
    }
    let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect();
    let mut prev: Vec<f32> = vec![0.0; b1 - b0];
    let mut t = 0usize;
    while t + N <= len {
        for i in 0..N {
            buf[i] = mono[t + i] * win[i];
        }
        if fft.process(&mut buf, &mut spec).is_err() {
            break;
        }
        let mag: Vec<f32> = spec[b0..b1].iter().map(|c| c.norm()).collect();
        let total: f32 = mag.iter().sum();
        let mut factor = 1.0f32;
        if total > 1e-3 {
            let n = mag.len() as f32;
            let arith = mag.iter().map(|m| m * m).sum::<f32>() / n;
            let geo = (mag.iter().map(|m| (m * m + 1e-20).ln()).sum::<f32>() / n).exp();
            let flatness = geo / (arith + 1e-20);
            let flux = mag.iter().zip(&prev).map(|(m, p)| (m - p).max(0.0)).sum::<f32>() / total;
            if flatness > 0.6 && flux > 0.45 {
                factor = 0.5;
            }
        }
        prev = mag;
        for o in out[t + N / 2 - HOP / 2..(t + N / 2 + HOP / 2).min(len)].iter_mut() {
            *o = factor;
        }
        t += HOP;
    }
    out
}

fn protection_gain(chs: &[Vec<f32>], fs: f64) -> Vec<f32> {
    let len = chs[0].len();
    let mut mono = vec![0.0f32; len];
    for ch in chs {
        for (m, &v) in mono.iter_mut().zip(ch) {
            *m += v / chs.len() as f32;
        }
    }
    let noise = hf_noise_gate(&mono, fs);
    let lo = bandpass(&mono, fs, 1000.0, 5000.0);
    let hi = bandpass(&mono, fs, 5000.0, 10_000.0);
    let a = alpha(0.05, fs);
    let (a_att, a_rel) = (alpha(0.005, fs), alpha(0.1, fs));
    let (mut e1, mut e2, mut g) = (0.0f64, 0.0f64, 1.0f64);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        e1 = a * e1 + (1.0 - a) * (lo[i] as f64).powi(2);
        e2 = a * e2 + (1.0 - a) * (hi[i] as f64).powi(2);
        let target = if e1 < 1e-10 {
            1.0
        } else {
            let ratio_db = 10.0 * ((e2 + 1e-18) / (e1 + 1e-18)).log10();
            let red = ((ratio_db + 2.0) / 10.0).clamp(0.0, 1.0) * 3.0;
            db_to_amp(-red)
        };
        let target = target.min(noise[i] as f64);
        let k = if target < g { a_att } else { a_rel };
        g = k * g + (1.0 - k) * target;
        out.push(g as f32);
    }
    out
}

pub fn process(chs: &mut [Vec<f32>], rate: u32, s: f32, o: &AirOpts) -> AirStats {
    process_ext(chs, rate, s, o, None)
}

/// Like [`process`]. With `external` (per-channel high-band delta from an AI model, same length as `chs`)
/// the synthesised harmonics are replaced by that delta; it goes through the same donor-relative level
/// cap, "already has HF" factor and HF protection, so it can never exceed -15 dB of the donor band.
pub fn process_ext(chs: &mut [Vec<f32>], rate: u32, s: f32, o: &AirOpts, external: Option<&[Vec<f32>]>) -> AirStats {
    let mut stats = AirStats::default();
    let len = chs.first().map_or(0, |c| c.len());
    if s <= 0.0 || len == 0 {
        return stats;
    }
    let fs = rate as f64;
    let nyq = fs / 2.0;

    // --- Shelf ---
    let shelf_fc = (o.shelf_fc as f64).clamp(9000.0, 15000.0).min(0.7 * nyq);
    let shelf_gain = (o.shelf_db.clamp(0.0, 4.0) * s) as f64;

    // --- Harmonic supplement geometry ---
    let donor_hi_nat = 8500.0f64.min(0.8 * nyq);
    let donor_hi = o
        .cutoff_hz
        .map_or(donor_hi_nat, |c| (c as f64).min(donor_hi_nat));
    let hi = 18_000.0f64.min(0.88 * nyq);
    let lo = o
        .cutoff_hz
        .map_or(9500.0, |c| (c as f64).clamp(8000.0, 12000.0));
    let harmonic_ok = hi - lo >= 1500.0 && donor_hi > 3500.0 + 500.0;
    stats.harmonic_enabled = harmonic_ok;

    let prot = if o.protection {
        Some(protection_gain(chs, fs))
    } else {
        None
    };
    if let Some(p) = &prot {
        let m = p.iter().fold(1.0f32, |m, &v| m.min(v));
        stats.protection_max_db = (-20.0 * (m as f64).log10()) as f32;
    }

    let drive = o.drive.clamp(1.0, 6.0);
    let cap = (o.cap_db as f64).clamp(-32.0, -15.0);
    let h_gain = s * (o.mix.clamp(0.0, 0.35) / 0.15);
    let even = 0.05f32;
    let os = Oversampler4::new();
    let ema_a = alpha(0.05, fs * 4.0);

    // Global "already has HF" factor: existing band energy vs target supplement level.
    let mut need = 1.0f64;
    if harmonic_ok {
        let (mut ru, mut rh) = (0.0, 0.0);
        for ch in chs.iter() {
            ru += rms(&bandpass(ch, fs, 3500.0, donor_hi)).powi(2);
            rh += rms(&bandpass(ch, fs, lo, hi)).powi(2);
        }
        // HF counts as "already present" when it reaches 12 dB above the supplement level.
        let target = db_to_amp(cap + 12.0) * ru.sqrt();
        if target > 1e-9 {
            need = (1.0 - rh.sqrt() / target).clamp(0.0, 1.0);
        } else {
            need = 0.0;
        }
        stats.deficit = need as f32;
    }

    let ai_cap = (cap + 9.0).min(-15.0);
    let outs = map_channels(chs, |ci, x| {
        let shelved = apply(x, Biquad::high_shelf(fs, shelf_fc, shelf_gain, 0.8));
        let mut sup: Vec<f32> = shelved.iter().zip(x).map(|(a, b)| a - b).collect();
        if harmonic_ok && need > 0.0 {
            let u = bandpass(x, fs, 3500.0, donor_hi);
            let h = match external.filter(|e| ci < e.len() && e[ci].len() == x.len()) {
                Some(e) => shape_delta(&bandpass(&e[ci], fs, lo, hi), &u, fs, ai_cap, 30.0),
                None => {
                    let mut ema = 0.0f64;
                    let z = os.process_with(&u, |v| {
                        let sq = (v as f64) * (v as f64);
                        ema = ema_a * ema + (1.0 - ema_a) * sq;
                        (drive * v).tanh() / drive - v + even * (sq - ema) as f32
                    });
                    let h = bandpass(&z, fs, lo, hi);
                    shape_delta(&h, &u, fs, cap, 30.0)
                }
            };
            let g = h_gain * need as f32;
            for (sv, &hv) in sup.iter_mut().zip(&h) {
                *sv += g * hv;
            }
        }
        let mut y = x.to_vec();
        for i in 0..y.len() {
            let p = prot.as_ref().map_or(1.0, |p| p[i]);
            y[i] += p * sup[i];
        }
        y
    });
    for (ch, y) in chs.iter_mut().zip(outs) {
        *ch = y;
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn noise(n: usize, seed: u32, amp: f32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * amp
            })
            .collect()
    }

    fn band_rms(x: &[f32], lo: f64, hi: f64) -> f64 {
        rms(&bandpass(&x[24000..], 48000.0, lo, hi))
    }

    #[test]
    fn adds_hf_to_lowpassed_source_and_stays_silent_on_silence() {
        let n = 96000;
        // Source with HF lost: noise lowpassed at 8 kHz plus tonal content.
        let raw = noise(n, 3, 0.4);
        let lp = crate::filters::lr4_lowpass(
            &crate::filters::lr4_lowpass(
                &crate::filters::lr4_lowpass(&raw, 48000.0, 7000.0),
                48000.0,
                7000.0,
            ),
            48000.0,
            7000.0,
        );
        let x: Vec<f32> = lp
            .iter()
            .enumerate()
            .map(|(i, &v)| v + 0.1 * (2.0 * PI * 5000.0 * i as f64 / 48000.0).sin() as f32)
            .collect();
        let mut chs = vec![x.clone(), x.clone()];
        let st = process(&mut chs, 48000, 1.0, &AirOpts::default());
        assert!(st.harmonic_enabled, "{st:?}");
        let before = band_rms(&x, 9500.0, 18000.0);
        let after = band_rms(&chs[0], 9500.0, 18000.0);
        assert!(after > before * 1.08, "HF {before} -> {after}");
        // Supplement must stay modest: <= ~ -15 dB re donor + shelf contribution.
        let donor = band_rms(&x, 3500.0, 8500.0);
        assert!(
            after < donor * 0.4,
            "HF too strong: {after} vs donor {donor}"
        );

        let mut z = vec![vec![0.0f32; 48000]];
        process(&mut z, 48000, 1.0, &AirOpts::default());
        assert!(z[0].iter().all(|&v| v == 0.0));
    }

    #[test]
    fn full_band_source_gets_little_harmonic() {
        let x = noise(96000, 5, 0.4); // white noise has plenty of HF already
        let mut chs = vec![x.clone()];
        let o = AirOpts {
            shelf_db: 0.0,
            ..Default::default()
        };
        let st = process(&mut chs, 48000, 1.0, &o);
        assert!(st.deficit < 0.05, "deficit {}", st.deficit);
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;
    use std::f64::consts::PI;

    fn lcg(n: usize, seed: u32, amp: f32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * amp
            })
            .collect()
    }

    #[test]
    fn noise_bursts_trigger_the_gate_but_tones_do_not() {
        let fs = 48000.0;
        let n = 48000;
        // Silence with sudden broadband bursts: flat spectrum + big flux at every burst edge.
        let mut burst = vec![0.0f32; n];
        let noise = lcg(n, 9, 0.8);
        for k in 0..8 {
            for i in 0..1500 {
                burst[k * 6000 + 2000 + i] = noise[k * 6000 + i];
            }
        }
        let g = hf_noise_gate(&burst, fs);
        assert!(g.iter().any(|&v| v < 1.0), "noise bursts should lower the gate");
        // Steady 7 kHz tone: not flat.
        let tone: Vec<f32> = (0..n).map(|i| (0.3 * (2.0 * PI * 7000.0 * i as f64 / fs).sin()) as f32).collect();
        assert!(hf_noise_gate(&tone, fs).iter().all(|&v| v == 1.0));
        // Short input / silence never panics.
        assert!(hf_noise_gate(&[0.0; 10], fs).iter().all(|&v| v == 1.0));
        assert!(hf_noise_gate(&vec![0.0; 5000], fs).iter().all(|&v| v == 1.0));
    }
}
