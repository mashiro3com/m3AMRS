//! Model-independent inference pipeline: resample -> chunk -> (normalise) -> model -> weighted
//! overlap-add -> high-band delta (spec 16.2). The model sees stereo audio at its own sample rate;
//! only `HP(model - original, fc)` is ever used downstream, so the original low/mid band is never
//! replaced by generated content.

use crate::{AiError, Manifest, Normalization, Result};
use restore_core::AudioBuffer;
use restore_dsp::filters::lr4_highpass;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// One inference call: `chunk` is `channels x chunk_samples` (f32, planar); the model returns the
/// same shape. Implementations are expected to be deterministic and side-effect free.
pub trait Model {
    fn run(&mut self, chunk: &[Vec<f32>]) -> Result<Vec<Vec<f32>>>;
}

#[derive(Clone, Debug, Default)]
pub struct AiStats {
    pub chunks: usize,
    pub chunks_skipped_silent: usize,
    pub fc_hz: f32,
    /// RMS of the delta relative to the RMS of the source (dB), a sanity indicator.
    pub delta_vs_source_db: f32,
}

const SILENT_PEAK: f32 = 1e-4;

fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

/// Zero-phase high-pass (forward-backward 4th-order Linkwitz-Riley).
pub(crate) fn hp_zero_phase(x: &[f32], fs: f64, fc: f64) -> Vec<f32> {
    let mut y = lr4_highpass(x, fs, fc);
    y.reverse();
    let mut y = lr4_highpass(&y, fs, fc);
    y.reverse();
    y
}

/// Fade-in weight at position `i` of an `overlap`-long ramp (raised cosine; in + out == 1).
fn ramp(i: usize, overlap: usize) -> f32 {
    let t = (i as f32 + 0.5) / overlap as f32;
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}

/// Run `model` over `src` and return the high-band delta at the source rate.
///
/// * `cutoff_hz`: detected source cutoff; the delta starts there (clamped to 8-12 kHz), else the
///   manifest default. Content below it is never modified.
/// * `progress` gets values in 0..1; `cancel` aborts with [`AiError::Cancelled`].
pub fn generate_delta(
    src: &AudioBuffer,
    model: &mut dyn Model,
    m: &Manifest,
    cutoff_hz: Option<f32>,
    cancel: &AtomicBool,
    progress: &dyn Fn(f32),
) -> Result<(AudioBuffer, AiStats)> {
    m.validate()?;
    let src_frames = src.frames();
    let mono = src.num_channels() == 1;
    let stereo = if mono {
        AudioBuffer::new(src.sample_rate, vec![src.channels[0].clone(), src.channels[0].clone()])
    } else {
        src.clone()
    };
    let r = m.ratio(); // output samples per input sample (1 unless the model upsamples)
    let supplement = m.delta_mode == "supplement";
    let orig = restore_io::resample(&stereo, m.sample_rate); // at the model's input rate
    let n = orig.frames();
    let (chunk, overlap) = (m.chunk_samples(), m.overlap_samples());
    let (chunk_o, overlap_o) = (chunk * r, overlap * r);
    let hop = chunk - overlap;
    let mut starts = vec![0usize];
    while starts.last().unwrap() + chunk < n {
        starts.push(starts.last().unwrap() + hop);
    }
    let n_o = n * r;
    let mut acc = vec![vec![0.0f32; n_o]; 2];
    let mut wsum = vec![0.0f32; n_o];
    let mut stats = AiStats { chunks: starts.len(), ..Default::default() };

    for (k, &s) in starts.iter().enumerate() {
        if cancel.load(Relaxed) {
            return Err(AiError::Cancelled);
        }
        progress(k as f32 / starts.len() as f32);
        let end = (s + chunk).min(n);
        let mut input: Vec<Vec<f32>> = orig.channels.iter().map(|c| {
            let mut v = c[s..end].to_vec();
            v.resize(chunk, 0.0);
            v
        }).collect();
        let peak = input.iter().flatten().fold(0.0f32, |a, &v| a.max(v.abs()));
        let output: Vec<Vec<f32>> = if peak < SILENT_PEAK {
            stats.chunks_skipped_silent += 1;
            if r == 1 { input.clone() } else { vec![vec![0.0; chunk_o]; 2] } // silence in, silence out: no model call
        } else {
            let scale = match m.normalization {
                Normalization::None => 1.0,
                Normalization::PeakPerChunk { target_peak } => target_peak / peak,
            };
            if scale != 1.0 {
                input.iter_mut().flatten().for_each(|v| *v *= scale);
            }
            let mut out = model.run(&input)?;
            if out.len() != 2 || out.iter().any(|c| c.len() != chunk_o) {
                return Err(AiError::BadOutput(format!(
                    "expected 2 x {chunk_o} samples, got {} x {}",
                    out.len(),
                    out.first().map_or(0, |c| c.len())
                )));
            }
            if out.iter().flatten().any(|v| !v.is_finite()) {
                return Err(AiError::BadOutput("non-finite samples in the model output".into()));
            }
            if scale != 1.0 {
                out.iter_mut().flatten().for_each(|v| *v /= scale);
            }
            out
        };
        // Weighted overlap-add at the output rate. The first chunk has no fade-in and the last no fade-out.
        let len_o = (end - s) * r;
        for i in 0..len_o {
            let mut w = 1.0f32;
            if k > 0 && i < overlap_o {
                w = w.min(ramp(i, overlap_o));
            }
            if k + 1 < starts.len() && i >= chunk_o - overlap_o {
                w = w.min(1.0 - ramp(i - (chunk_o - overlap_o), overlap_o));
            }
            for c in 0..2 {
                acc[c][s * r + i] += w * output[c][i];
            }
            wsum[s * r + i] += w;
        }
    }
    progress(1.0);

    // Normalise by the weight sum, then take the high band (of the difference to the original, or of the output itself).
    let out_rate = m.out_rate();
    let fc = cutoff_hz.map_or(m.default_fc_hz, |c| c.clamp(8_000.0, 12_000.0));
    let fc = fc.min(0.45 * out_rate.min(src.sample_rate) as f32);
    stats.fc_hz = fc;
    let delta_model: Vec<Vec<f32>> = (0..2)
        .map(|c| {
            let d: Vec<f32> = if supplement {
                (0..n_o).map(|i| acc[c][i] / wsum[i].max(1e-6)).collect()
            } else {
                (0..n_o).map(|i| acc[c][i] / wsum[i].max(1e-6) - orig.channels[c][i]).collect()
            };
            hp_zero_phase(&d, out_rate as f64, fc as f64)
        })
        .collect();
    let mut delta = restore_io::resample(&AudioBuffer::new(out_rate, delta_model), src.sample_rate);
    for ch in &mut delta.channels {
        ch.resize(src_frames, 0.0);
    }
    if delta.channels.iter().flatten().any(|v| !v.is_finite()) {
        return Err(AiError::BadOutput("non-finite samples after post-processing".into()));
    }
    if mono {
        delta.channels.truncate(1);
    }
    let (rd, rs) = (rms(&delta.channels[0]), rms(&src.channels[0]));
    stats.delta_vs_source_db = (20.0 * ((rd + 1e-12) / (rs + 1e-12)).log10()) as f32;
    Ok((delta, stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn manifest() -> Manifest {
        serde_json::from_str(
            r#"{"model_id":"mock","version":"1","file":"x.onnx","sha256":"0000000000000000000000000000000000000000000000000000000000000000",
               "license":"MIT","sample_rate":48000,"input_name":"i","output_name":"o","chunk_secs":1.0,"overlap_secs":0.25}"#,
        )
        .unwrap()
    }

    fn music(fs: u32, secs: f32) -> AudioBuffer {
        let n = (fs as f32 * secs) as usize;
        let mk = |ph: f64| -> Vec<f32> {
            (0..n)
                .map(|i| {
                    let t = i as f64 / fs as f64;
                    (0.3 * (2.0 * PI * 330.0 * t + ph).sin() + 0.1 * (2.0 * PI * 5000.0 * t).sin() + 0.03 * (2.0 * PI * 11000.0 * t + ph).sin()) as f32
                })
                .collect()
        };
        AudioBuffer::new(fs, vec![mk(0.0), mk(0.5)])
    }

    struct Identity {
        calls: usize,
    }
    impl Model for Identity {
        fn run(&mut self, c: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
            self.calls += 1;
            Ok(c.to_vec())
        }
    }

    /// y = x + 0.5 * HP(x, 10 kHz): a deterministic "exciter" whose output depends only on the input,
    /// so the overlap-added result must match a single whole-file run.
    struct Exciter;
    impl Model for Exciter {
        fn run(&mut self, c: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
            Ok(c.iter().map(|ch| ch.iter().zip(hp_zero_phase(ch, 48000.0, 10000.0)).map(|(a, h)| a + 0.5 * h).collect()).collect())
        }
    }

    struct Fixed(Vec<Vec<f32>>);
    impl Model for Fixed {
        fn run(&mut self, _: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn identity_model_gives_no_delta_and_covers_whole_file() {
        let src = music(48000, 3.3);
        let mut id = Identity { calls: 0 };
        let (d, st) = generate_delta(&src, &mut id, &manifest(), None, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(d.frames(), src.frames());
        assert!(st.chunks >= 4 && id.calls == st.chunks);
        assert!(d.channels.iter().flatten().all(|v| v.abs() < 1e-3));
    }

    #[test]
    fn overlap_add_matches_a_single_pass_and_only_adds_the_high_band() {
        let src = music(48000, 4.0);
        let (d, _) = generate_delta(&src, &mut Exciter, &manifest(), None, &AtomicBool::new(false), &|_| {}).unwrap();
        let want: Vec<f32> = hp_zero_phase(&hp_zero_phase(&src.channels[0], 48000.0, 10000.0), 48000.0, 10000.0).iter().map(|v| 0.5 * v).collect();
        // Skip the file edges (filter start-up) and compare.
        let (a, b) = (24000, src.frames() - 24000);
        let err: f64 = (a..b).map(|i| ((d.channels[0][i] - want[i]) as f64).powi(2)).sum::<f64>().sqrt();
        let refe: f64 = (a..b).map(|i| (want[i] as f64).powi(2)).sum::<f64>().sqrt();
        assert!(20.0 * (err / refe).log10() < -20.0, "delta mismatch {:.1} dB", 20.0 * (err / refe).log10());
        // Nothing below the delta's lower edge.
        let low = restore_dsp::filters::lr4_lowpass(&d.channels[0][a..b], 48000.0, 6000.0);
        assert!(rms(&low) < 0.05 * rms(&d.channels[0][a..b]));
    }

    #[test]
    fn rejects_bad_model_output() {
        let src = music(48000, 1.2);
        let nan = Fixed(vec![vec![f32::NAN; 48000], vec![0.0; 48000]]);
        let short = Fixed(vec![vec![0.0; 100], vec![0.0; 100]]);
        let mono = Fixed(vec![vec![0.0; 48000]]);
        for (name, mut m) in [("nan", nan), ("short", short), ("mono", mono)] {
            let r = generate_delta(&src, &mut m, &manifest(), None, &AtomicBool::new(false), &|_| {});
            assert!(matches!(r, Err(AiError::BadOutput(_))), "{name}");
        }
    }

    #[test]
    fn cancel_silence_and_rate_conversion() {
        let src = music(44100, 2.0);
        let (d, _) = generate_delta(&src, &mut Identity { calls: 0 }, &manifest(), Some(9000.0), &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(d.sample_rate, 44100);
        assert_eq!(d.frames(), src.frames());
        assert!(matches!(generate_delta(&src, &mut Identity { calls: 0 }, &manifest(), None, &AtomicBool::new(true), &|_| {}), Err(AiError::Cancelled)));
        let silent = AudioBuffer::silent(48000, 2, 48000 * 3);
        let mut id = Identity { calls: 0 };
        let (d, st) = generate_delta(&silent, &mut id, &manifest(), None, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(id.calls, 0, "silent chunks must not reach the model");
        assert_eq!(st.chunks_skipped_silent, st.chunks);
        assert!(d.channels.iter().flatten().all(|&v| v == 0.0));
        // Mono and very short sources.
        let mono = AudioBuffer::new(48000, vec![music(48000, 0.4).channels[0].clone()]);
        let (d, _) = generate_delta(&mono, &mut Identity { calls: 0 }, &manifest(), None, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!((d.num_channels(), d.frames()), (1, mono.frames()));
    }
}

#[cfg(test)]
mod upsample_tests {
    use super::*;
    use std::f64::consts::PI;

    /// A 16 kHz -> 48 kHz "generator": repeats every input sample 3 times and adds a 14 kHz carrier
    /// whose level follows the input's envelope (a stand-in for a super-resolution model).
    struct Gen3;
    impl Model for Gen3 {
        fn run(&mut self, c: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
            Ok(c.iter().map(|ch| {
                let env = ch.iter().fold(0.0f32, |a, v| a.max(v.abs()));
                (0..ch.len() * 3).map(|i| ch[i / 3] + 0.3 * env * (2.0 * PI * 14000.0 * i as f64 / 48000.0).sin() as f32).collect()
            }).collect())
        }
    }

    #[test]
    fn upsampling_supplement_model_produces_a_high_band_at_the_source_rate() {
        let m: Manifest = serde_json::from_str(
            r#"{"model_id":"gen","version":"1","file":"x","sha256":"0000000000000000000000000000000000000000000000000000000000000000",
               "license":"MIT","sample_rate":16000,"output_rate":48000,"layout":"batch_bt","delta_mode":"supplement",
               "input_name":"i","output_name":"o","chunk_secs":1.0,"overlap_secs":0.25}"#,
        )
        .unwrap();
        m.validate().unwrap();
        assert_eq!((m.ratio(), m.out_rate()), (3, 48000));
        let n = 44100 * 3;
        let x: Vec<f32> = (0..n).map(|i| (0.3 * (2.0 * PI * 440.0 * i as f64 / 44100.0).sin()) as f32).collect();
        let src = AudioBuffer::new(44100, vec![x.clone(), x]);
        let (d, st) = generate_delta(&src, &mut Gen3, &m, None, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!((d.sample_rate, d.frames()), (44100, n));
        assert!(st.chunks >= 3);
        let hf = rms(&restore_dsp::filters::bandpass(&d.channels[0][22050..], 44100.0, 12500.0, 16000.0));
        let lo = rms(&restore_dsp::filters::lr4_lowpass(&d.channels[0][22050..], 44100.0, 5000.0));
        assert!(hf > 0.02 && lo < 0.005, "hf {hf} lo {lo}");
        // The difference mode must refuse to upsample.
        let mut bad = m.clone();
        bad.delta_mode = "difference".into();
        assert!(bad.validate().is_err());
    }
}
