//! HT-Demucs with the complex part kept outside the network (the "core" ONNX graphs).
//!
//! The ONNX graph contains only the conv encoder / transformer / decoder. The STFT, the inverse STFT and
//! the track-level normalisation are done here, reproducing `HTDemucs._spec` / `_ispec` exactly
//! (reflect padding by 3*hop/2, periodic Hann window, ortho scaling, Nyquist bin dropped, two frames
//! trimmed at each end). The layout follows the MIT-licensed reference implementation at
//! <https://github.com/HRSadeghi/demucs-onnx>. Compared with graphs that embed a convolutional STFT this
//! needs far less memory, which is what makes GPU execution possible.

use crate::separate::StemModel;
use crate::{AiError, Result};
use realfft::{num_complex::Complex, ComplexToReal, RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// One call of the network: `mix` is `[2, seg]` (normalised), `mag` the complex spectrogram `[4, freq, frames]`.
/// Returns `(spec [stems, 4, freq, frames], wav [stems, 2, seg])`.
pub trait CoreNet {
    fn run(&mut self, mix: &[f32], mag: &[f32]) -> Result<(Vec<f32>, Vec<f32>)>;
}

pub struct Spectrogram {
    nfft: usize,
    hop: usize,
    channels: usize,
    length: usize,
    pad: usize,
    right_pad: usize,
    padded: usize,
    centred: usize,
    total_samples: usize,
    trim: usize,
    pub freq_bins: usize,
    pub frames: usize,
    window: Vec<f32>,
    envelope: Vec<f32>,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
}

fn reflect_pad(x: &[f32], left: usize, right: usize) -> Vec<f32> {
    let n = x.len();
    let mut out = Vec::with_capacity(left + n + right);
    for i in 0..left {
        out.push(x[left - i]);
    }
    out.extend_from_slice(x);
    for i in 0..right {
        out.push(x[n - 2 - i]);
    }
    out
}

impl Spectrogram {
    pub fn new(nfft: usize, hop: usize, channels: usize, length: usize) -> Result<Self> {
        if hop == 0 || nfft % hop != 0 || nfft < 4 || length < nfft {
            return Err(AiError::Manifest("invalid nfft / hop / segment for the spectrogram".into()));
        }
        let frames = length.div_ceil(hop);
        let pad = hop / 2 * 3;
        let right_pad = pad + frames * hop - length;
        let padded = length + pad + right_pad;
        let total_frames = 1 + padded / hop;
        let total_samples = nfft + hop * (total_frames - 1);
        let window: Vec<f32> = (0..nfft).map(|i| (0.5 * (1.0 - (2.0 * std::f64::consts::PI * i as f64 / nfft as f64).cos())) as f32).collect();
        let mut envelope = vec![0.0f32; total_samples];
        for t in 0..total_frames {
            for j in 0..nfft {
                envelope[t * hop + j] += window[j] * window[j];
            }
        }
        let mut planner = RealFftPlanner::<f32>::new();
        Ok(Spectrogram {
            nfft,
            hop,
            channels,
            length,
            pad,
            right_pad,
            padded,
            centred: padded + nfft,
            total_samples,
            trim: nfft / 2 + pad,
            freq_bins: nfft / 2,
            frames,
            window,
            envelope,
            fwd: planner.plan_fft_forward(nfft),
            inv: planner.plan_fft_inverse(nfft),
        })
    }

    /// `[channels][length]` planar -> `[2*channels][freq_bins][frames]` (plane 2c = real, 2c+1 = imaginary).
    pub fn forward(&self, mix: &[f32]) -> Vec<f32> {
        let plane = self.freq_bins * self.frames;
        let mut out = vec![0.0f32; 2 * self.channels * plane];
        let scale = 1.0 / (self.nfft as f32).sqrt();
        let mut windowed = vec![0.0f32; self.nfft];
        let mut spec = self.fwd.make_output_vec();
        let mut scratch = self.fwd.make_scratch_vec();
        for c in 0..self.channels {
            let inner = reflect_pad(&mix[c * self.length..(c + 1) * self.length], self.pad, self.right_pad);
            debug_assert_eq!(inner.len(), self.padded);
            let centred = reflect_pad(&inner, self.nfft / 2, self.nfft / 2);
            debug_assert_eq!(centred.len(), self.centred);
            for frame in 0..self.frames {
                let at = (frame + 2) * self.hop;
                for j in 0..self.nfft {
                    windowed[j] = centred[at + j] * self.window[j];
                }
                self.fwd.process_with_scratch(&mut windowed, &mut spec, &mut scratch).expect("fft");
                for f in 0..self.freq_bins {
                    out[(2 * c) * plane + f * self.frames + frame] = spec[f].re * scale;
                    out[(2 * c + 1) * plane + f * self.frames + frame] = spec[f].im * scale;
                }
            }
        }
        out
    }

    /// `[items][2*channels][freq_bins][frames]` -> `[items][channels][length]`.
    pub fn inverse(&self, spec: &[f32], items: usize) -> Vec<f32> {
        let plane = self.freq_bins * self.frames;
        let mut out = vec![0.0f32; items * self.channels * self.length];
        // irfft here is unnormalised; torch's is divided by nfft and the model scale is sqrt(nfft).
        let scale = 1.0 / (self.nfft as f32).sqrt();
        let mut bins = vec![Complex::new(0.0f32, 0.0); self.freq_bins + 1];
        let mut time = vec![0.0f32; self.nfft];
        let mut scratch = self.inv.make_scratch_vec();
        let mut acc = vec![0.0f32; self.total_samples];
        for item in 0..items {
            for c in 0..self.channels {
                acc.iter_mut().for_each(|v| *v = 0.0);
                let re_base = (item * 2 * self.channels + 2 * c) * plane;
                let im_base = re_base + plane;
                for frame in 0..self.frames {
                    for f in 0..self.freq_bins {
                        bins[f] = Complex::new(spec[re_base + f * self.frames + frame], spec[im_base + f * self.frames + frame]);
                    }
                    bins[0].im = 0.0;
                    bins[self.freq_bins] = Complex::new(0.0, 0.0); // dropped Nyquist bin
                    self.inv.process_with_scratch(&mut bins, &mut time, &mut scratch).expect("ifft");
                    let at = (frame + 2) * self.hop;
                    for j in 0..self.nfft {
                        acc[at + j] += time[j] * scale * self.window[j];
                    }
                }
                let base = (item * self.channels + c) * self.length;
                for i in 0..self.length {
                    out[base + i] = acc[self.trim + i] / self.envelope[self.trim + i];
                }
            }
        }
        out
    }
}

/// A [`StemModel`] around a [`CoreNet`]: normalisation, STFT, network, ISTFT, waveform branch.
pub struct DemucsCore {
    net: Box<dyn CoreNet>,
    spec: Spectrogram,
    seg: usize,
    stems: usize,
    mean: f32,
    gain: f32,
}

impl DemucsCore {
    pub fn new(net: Box<dyn CoreNet>, nfft: usize, hop: usize, segment: usize, stems: usize) -> Result<Self> {
        Ok(DemucsCore { net, spec: Spectrogram::new(nfft, hop, 2, segment)?, seg: segment, stems, mean: 0.0, gain: 1.0 })
    }
}

impl StemModel for DemucsCore {
    /// Demucs normalises by the mean and standard deviation of the mono down-mix of the whole track.
    fn prepare(&mut self, mix: &[Vec<f32>]) {
        let n = mix[0].len().max(1);
        let (mut s, mut ss) = (0.0f64, 0.0f64);
        for i in 0..n {
            let v = mix.iter().map(|c| c[i] as f64).sum::<f64>() / mix.len() as f64;
            s += v;
            ss += v * v;
        }
        let mean = s / n as f64;
        self.mean = mean as f32;
        self.gain = ((ss / n as f64 - mean * mean).max(0.0).sqrt() + 1e-8) as f32;
    }

    fn run(&mut self, chunk: &[Vec<f32>]) -> Result<Vec<Vec<Vec<f32>>>> {
        let seg = self.seg;
        let mut norm = Vec::with_capacity(2 * seg);
        for c in 0..2 {
            norm.extend(chunk[c].iter().map(|v| (v - self.mean) / self.gain));
        }
        let mag = self.spec.forward(&norm);
        let (spec_out, wav) = self.net.run(&norm, &mag)?;
        let plane = self.spec.freq_bins * self.spec.frames;
        if spec_out.len() != self.stems * 4 * plane || wav.len() != self.stems * 2 * seg {
            return Err(AiError::BadOutput("network output has an unexpected size".into()));
        }
        let time = self.spec.inverse(&spec_out, self.stems);
        Ok((0..self.stems)
            .map(|s| {
                (0..2)
                    .map(|c| {
                        let at = (s * 2 + c) * seg;
                        (0..seg).map(|i| (time[at + i] + wav[at + i]) * self.gain + self.mean).collect()
                    })
                    .collect()
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn forward_then_inverse_reconstructs_band_limited_audio() {
        let (nfft, hop, len) = (4096, 1024, 343_980);
        let sp = Spectrogram::new(nfft, hop, 2, len).unwrap();
        assert_eq!((sp.freq_bins, sp.frames), (2048, 336));
        let mk = |ph: f64| -> Vec<f32> {
            (0..len).map(|i| (0.4 * (2.0 * PI * 220.0 * i as f64 / 44100.0 + ph).sin() + 0.2 * (2.0 * PI * 3100.0 * i as f64 / 44100.0).sin() + 0.1 * (2.0 * PI * 9000.0 * i as f64 / 44100.0 + ph).cos()) as f32).collect()
        };
        let mut x = mk(0.0);
        x.extend(mk(1.1));
        let spec = sp.forward(&x);
        assert_eq!(spec.len(), 4 * 2048 * 336);
        let y = sp.inverse(&spec, 1);
        // Demucs drops two STFT frames at each end, so the first/last ~4096 samples of a segment are not exact
        // (they are cross-faded away between segments); check the interior of both channels.
        let interior = |v: &[f32]| -> Vec<f32> { (0..2).flat_map(|c| v[c * len + 4096..(c + 1) * len - 4096].to_vec()).collect() };
        let (xi, yi) = (interior(&x), interior(&y));
        let err = xi.iter().zip(&yi).map(|(a, b)| ((a - b) as f64).powi(2)).sum::<f64>().sqrt();
        let refe = xi.iter().map(|a| (*a as f64).powi(2)).sum::<f64>().sqrt();
        assert!(20.0 * (err / refe).log10() < -60.0, "reconstruction error {:.1} dB", 20.0 * (err / refe).log10());
    }

    /// A network that returns the magnitude it was given as the "spec" of stem 0 and nothing else:
    /// stem 0 must come back equal to the mix, the other stems silent.
    struct Passthrough(usize, usize);
    impl CoreNet for Passthrough {
        fn run(&mut self, _mix: &[f32], mag: &[f32]) -> Result<(Vec<f32>, Vec<f32>)> {
            let mut spec = mag.to_vec();
            spec.extend(vec![0.0; (self.0 - 1) * mag.len()]);
            Ok((spec, vec![0.0; self.0 * 2 * self.1]))
        }
    }

    #[test]
    fn core_wrapper_normalises_and_restores_level() {
        let (len, stems) = (16_384usize, 4usize);
        let mut m = DemucsCore::new(Box::new(Passthrough(stems, len)), 2048, 512, len, stems).unwrap();
        let mk = |a: f64| -> Vec<f32> { (0..len).map(|i| (0.3 + a * (2.0 * PI * 330.0 * i as f64 / 44100.0).sin()) as f32).collect() };
        let chunk = vec![mk(0.2), mk(0.1)];
        m.prepare(&chunk);
        let out = m.run(&chunk).unwrap();
        assert_eq!(out.len(), stems);
        let mid = 4096..len - 4096;
        let err = out[0][0][mid.clone()].iter().zip(&chunk[0][mid.clone()]).map(|(a, b)| ((a - b) as f64).powi(2)).sum::<f64>().sqrt() / chunk[0][mid].iter().map(|a| (*a as f64).powi(2)).sum::<f64>().sqrt();
        assert!(err < 1e-3, "stem 0 should equal the mix, rel err {err}");
        assert!(out[1][0].iter().map(|v| v.abs()).fold(0.0, f32::max) < 0.31 + 1e-3); // = mean only (silent stem + de-normalised offset)
    }
}
