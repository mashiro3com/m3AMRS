//! Offline sample-rate conversion with a Kaiser-windowed sinc (high quality, no external crate).
//!
//! The kernel only depends on the fractional phase of the output position, and that phase repeats every
//! `to / gcd(from, to)` outputs, so the kernel is evaluated once per phase and reused. Channels are
//! converted in parallel.

use restore_core::AudioBuffer;
use std::f64::consts::PI;

const ZERO_CROSSINGS: usize = 32;
const KAISER_BETA: f64 = 9.0;
/// Above this many distinct phases (odd rates) the kernel is computed per output instead of tabulated.
const MAX_PHASES: usize = 4096;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    for k in 1..80 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < 1e-15 * sum {
            break;
        }
    }
    sum
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

struct Kernel {
    cutoff: f64,
    half: isize,
    i0b: f64,
}

impl Kernel {
    /// Weight of input sample offset `d` (input samples from the output position).
    fn weight(&self, d: f64) -> f64 {
        let r = d / self.half as f64;
        if r.abs() >= 1.0 {
            return 0.0;
        }
        self.cutoff * sinc(d * self.cutoff) * bessel_i0(KAISER_BETA * (1.0 - r * r).sqrt()) / self.i0b
    }
}

/// Resample every channel from `buf.sample_rate` to `to`. Output length is
/// `round(frames * to / from)`; the signal is band-limited to 0.97 of the lower Nyquist.
pub fn resample(buf: &AudioBuffer, to: u32) -> AudioBuffer {
    let from = buf.sample_rate;
    if from == to || buf.frames() == 0 {
        return AudioBuffer::new(to, buf.channels.clone());
    }
    let cutoff = (1.0f64).min(to as f64 / from as f64) * 0.97; // relative to the input Nyquist
    let half = (ZERO_CROSSINGS as f64 / cutoff).ceil() as isize;
    let kernel = Kernel { cutoff, half, i0b: bessel_i0(KAISER_BETA) };
    let n_in = buf.frames();
    let n_out = ((n_in as f64) * to as f64 / from as f64).round() as usize;
    let g = gcd(from as u64, to as u64);
    let (step_num, phases) = (from as u64 / g, (to as u64 / g) as usize); // position = o * step_num / phases
    let taps = (2 * half) as usize;
    // table[p][k]: weight of input sample (center - half + 1 + k) for phase p (= fractional position p/phases).
    let table: Option<Vec<f32>> = (phases <= MAX_PHASES).then(|| {
        let mut t = Vec::with_capacity(phases * taps);
        for p in 0..phases {
            let frac = p as f64 / phases as f64;
            let mut w: Vec<f64> = (0..taps).map(|k| kernel.weight((-half + 1 + k as isize) as f64 - frac)).collect();
            let s: f64 = w.iter().sum();
            w.iter_mut().for_each(|v| *v /= s); // exact unity DC gain for a full kernel
            t.extend(w.iter().map(|&v| v as f32));
        }
        t
    });

    let convert = |x: &[f32]| -> Vec<f32> {
        let mut out = Vec::with_capacity(n_out);
        for o in 0..n_out {
            let num = o as u64 * step_num;
            let center = (num / phases as u64) as isize;
            let p = (num % phases as u64) as usize;
            let first = center - half + 1;
            let (mut acc, mut wsum) = (0.0f64, 0.0f64);
            if first >= 0 && (first as usize + taps) <= n_in {
                // Interior: full kernel.
                match &table {
                    Some(t) => {
                        let w = &t[p * taps..(p + 1) * taps];
                        let xs = &x[first as usize..first as usize + taps];
                        let a: f32 = w.iter().zip(xs).map(|(w, v)| w * v).sum();
                        out.push(a);
                        continue;
                    }
                    None => {
                        let frac = p as f64 / phases as f64;
                        for k in 0..taps {
                            let w = kernel.weight((-half + 1 + k as isize) as f64 - frac);
                            wsum += w;
                            acc += w * x[first as usize + k] as f64;
                        }
                    }
                }
            } else {
                // File edges: only the in-range part of the kernel, renormalised (keeps DC level).
                let frac = p as f64 / phases as f64;
                for k in 0..taps {
                    let idx = first + k as isize;
                    if idx >= 0 && (idx as usize) < n_in {
                        let w = kernel.weight((-half + 1 + k as isize) as f64 - frac);
                        wsum += w;
                        acc += w * x[idx as usize] as f64;
                    }
                }
            }
            out.push(if wsum.abs() > 1e-12 { (acc / wsum) as f32 } else { 0.0 });
        }
        out
    };

    let channels = if buf.channels.len() == 1 {
        vec![convert(&buf.channels[0])]
    } else {
        std::thread::scope(|sc| {
            let hs: Vec<_> = buf.channels.iter().map(|c| sc.spawn(|| convert(c))).collect();
            hs.into_iter().map(|h| h.join().expect("resample thread")).collect()
        })
    };
    AudioBuffer::new(to, channels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f64, fs: u32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (2.0 * PI * f * i as f64 / fs as f64).sin() as f32).collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn length_level_and_dc_are_preserved() {
        let b = AudioBuffer::new(44100, vec![sine(1000.0, 44100, 44100 * 2)]);
        let r = resample(&b, 48000);
        assert_eq!(r.sample_rate, 48000);
        assert_eq!(r.frames(), 96000);
        let (a, o) = (rms(&b.channels[0][5000..80000]), rms(&r.channels[0][5000..85000]));
        assert!((20.0 * (o / a).log10()).abs() < 0.05, "level {a} -> {o}");
        let dc = AudioBuffer::new(32000, vec![vec![0.5; 32000]]);
        let r = resample(&dc, 48000);
        assert!(r.channels[0].iter().all(|&v| (v - 0.5).abs() < 1e-3));
    }

    #[test]
    fn downsampling_removes_content_above_new_nyquist() {
        let b = AudioBuffer::new(96000, vec![sine(30000.0, 96000, 96000)]);
        let r = resample(&b, 48000);
        assert!(rms(&r.channels[0][4000..44000]) < 1e-3);
        assert_eq!(resample(&b, 96000).channels, b.channels);
    }

    #[test]
    fn frequency_is_preserved_and_odd_rates_work() {
        // 1 kHz must stay 1 kHz (checked by correlating with the ideal output sine), stereo, awkward ratio.
        let b = AudioBuffer::new(44100, vec![sine(1000.0, 44100, 30000), sine(1000.0, 44100, 30000)]);
        let r = resample(&b, 48000);
        let ideal = sine(1000.0, 48000, r.frames());
        let err: f64 = (3000..r.frames() - 3000).map(|i| ((r.channels[1][i] - ideal[i]) as f64).powi(2)).sum::<f64>() / (r.frames() - 6000) as f64;
        assert!(err.sqrt() < 2e-3, "rms error {}", err.sqrt());
        // A rate pair with a huge number of phases takes the untabulated path.
        let odd = resample(&AudioBuffer::new(44101, vec![sine(500.0, 44101, 8000)]), 48000);
        assert_eq!(odd.frames(), (8000.0f64 * 48000.0 / 44101.0).round() as usize);
        assert!(odd.channels[0].iter().all(|v| v.is_finite()));
    }
}
