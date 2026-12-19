//! Stem separation (e.g. HT-Demucs): resample to the model rate, run overlapping segments through
//! the model, overlap-add with cross-fades, resample every stem back to the source rate.

use crate::{AiError, Result, StemManifest};
use restore_core::AudioBuffer;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// One inference call: `chunk` is `2 x segment_samples`; the result is `[stem][channel][segment_samples]`.
pub trait StemModel {
    /// Called once with the whole (resampled, stereo) mix before the first `run` (track-level statistics).
    fn prepare(&mut self, _mix: &[Vec<f32>]) {}
    fn run(&mut self, chunk: &[Vec<f32>]) -> Result<Vec<Vec<Vec<f32>>>>;
}

/// Separated stems, each at the source's sample rate and length.
pub struct Stems {
    pub names: Vec<String>,
    pub buffers: Vec<AudioBuffer>,
}

const SILENT_PEAK: f32 = 1e-4;

fn ramp(i: usize, overlap: usize) -> f32 {
    let t = (i as f32 + 0.5) / overlap as f32;
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}

pub fn separate(src: &AudioBuffer, model: &mut dyn StemModel, m: &StemManifest, cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<Stems> {
    m.validate()?;
    let mono = src.num_channels() == 1;
    let stereo = if mono { AudioBuffer::new(src.sample_rate, vec![src.channels[0].clone(), src.channels[0].clone()]) } else { src.clone() };
    let mix = restore_io::resample(&stereo, m.sample_rate);
    model.prepare(&mix.channels);
    let n = mix.frames();
    let (seg, overlap) = (m.segment_samples, m.overlap_samples());
    let hop = seg - overlap;
    let mut starts = vec![0usize];
    while starts.last().unwrap() + seg < n {
        starts.push(starts.last().unwrap() + hop);
    }
    let n_stems = m.stems.len();
    let mut acc = vec![vec![vec![0.0f32; n]; 2]; n_stems];
    let mut wsum = vec![0.0f32; n];

    for (k, &s) in starts.iter().enumerate() {
        if cancel.load(Relaxed) {
            return Err(AiError::Cancelled);
        }
        progress(k as f32 / starts.len() as f32);
        let end = (s + seg).min(n);
        let input: Vec<Vec<f32>> = mix.channels.iter().map(|c| {
            let mut v = c[s..end].to_vec();
            v.resize(seg, 0.0);
            v
        }).collect();
        let peak = input.iter().flatten().fold(0.0f32, |a, &v| a.max(v.abs()));
        let out: Vec<Vec<Vec<f32>>> = if peak < SILENT_PEAK {
            vec![vec![vec![0.0; seg]; 2]; n_stems]
        } else {
            let out = model.run(&input)?;
            if out.len() != n_stems || out.iter().any(|st| st.len() != 2 || st.iter().any(|c| c.len() != seg)) {
                return Err(AiError::BadOutput(format!("expected {n_stems} stems x 2 x {seg} samples")));
            }
            if out.iter().flatten().flatten().any(|v| !v.is_finite()) {
                return Err(AiError::BadOutput("non-finite samples in the model output".into()));
            }
            out
        };
        for i in 0..(end - s) {
            let mut w = 1.0f32;
            if k > 0 && i < overlap {
                w = w.min(ramp(i, overlap));
            }
            if k + 1 < starts.len() && i >= seg - overlap {
                w = w.min(1.0 - ramp(i - (seg - overlap), overlap));
            }
            for (st, stem) in out.iter().enumerate() {
                for c in 0..2 {
                    acc[st][c][s + i] += w * stem[c][i];
                }
            }
            wsum[s + i] += w;
        }
    }
    progress(1.0);

    let mut buffers = Vec::with_capacity(n_stems);
    for stem in acc {
        let chs: Vec<Vec<f32>> = stem.into_iter().map(|c| c.iter().zip(&wsum).map(|(v, w)| v / w.max(1e-6)).collect()).collect();
        let mut b = restore_io::resample(&AudioBuffer::new(m.sample_rate, chs), src.sample_rate);
        for ch in &mut b.channels {
            ch.resize(src.frames(), 0.0);
        }
        if mono {
            b.channels.truncate(1);
        }
        buffers.push(b);
    }
    Ok(Stems { names: m.stems.clone(), buffers })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn manifest() -> StemManifest {
        serde_json::from_str(
            r#"{"model_id":"mock","version":"1","file":"x","sha256":"0000000000000000000000000000000000000000000000000000000000000000",
               "license":"MIT","sample_rate":48000,"input_name":"mix","output_name":"stems","segment_samples":48000,
               "overlap_fraction":0.25,"stems":["a","b","c","d"]}"#,
        )
        .unwrap()
    }

    fn music(fs: u32, secs: f32) -> AudioBuffer {
        let n = (fs as f32 * secs) as usize;
        let mk = |ph: f64| (0..n).map(|i| (0.3 * (2.0 * PI * 330.0 * i as f64 / fs as f64 + ph).sin() + 0.1 * (2.0 * PI * 3000.0 * i as f64 / fs as f64).sin()) as f32).collect::<Vec<_>>();
        AudioBuffer::new(fs, vec![mk(0.0), mk(0.6)])
    }

    /// Splits the signal 40/30/20/10 %: the stems must add back up to the input.
    struct Split(usize);
    impl StemModel for Split {
        fn run(&mut self, c: &[Vec<f32>]) -> Result<Vec<Vec<Vec<f32>>>> {
            self.0 += 1;
            Ok([0.4f32, 0.3, 0.2, 0.1].iter().map(|g| c.iter().map(|ch| ch.iter().map(|v| v * g).collect()).collect()).collect())
        }
    }
    struct Fixed(Vec<Vec<Vec<f32>>>);
    impl StemModel for Fixed {
        fn run(&mut self, _: &[Vec<f32>]) -> Result<Vec<Vec<Vec<f32>>>> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn stems_sum_back_to_the_mix_across_overlapping_segments() {
        let src = music(48000, 4.7);
        let mut model = Split(0);
        let st = separate(&src, &mut model, &manifest(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert!(model.0 >= 5, "expected several segments, got {}", model.0);
        assert_eq!(st.names, ["a", "b", "c", "d"]);
        for c in 0..2 {
            for i in (0..src.frames()).step_by(131) {
                let sum: f32 = st.buffers.iter().map(|b| b.channels[c][i]).sum();
                assert!((sum - src.channels[c][i]).abs() < 2e-4, "frame {i}: {sum} vs {}", src.channels[c][i]);
            }
        }
    }

    #[test]
    fn rate_conversion_mono_silence_cancel_and_bad_output() {
        let src = music(44100, 2.0);
        let st = separate(&src, &mut Split(0), &manifest(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert!(st.buffers.iter().all(|b| b.sample_rate == 44100 && b.frames() == src.frames()));
        let mono = AudioBuffer::new(48000, vec![music(48000, 1.0).channels[0].clone()]);
        let st = separate(&mono, &mut Split(0), &manifest(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert!(st.buffers.iter().all(|b| b.num_channels() == 1));
        let silent = AudioBuffer::silent(48000, 2, 100_000);
        let mut m = Split(0);
        separate(&silent, &mut m, &manifest(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(m.0, 0, "silent segments must not reach the model");
        assert!(matches!(separate(&src, &mut Split(0), &manifest(), &AtomicBool::new(true), &|_| {}), Err(AiError::Cancelled)));
        let bad = Fixed(vec![vec![vec![f32::NAN; 48000]; 2]; 4]);
        assert!(matches!(separate(&music(48000, 1.0), &mut { bad }, &manifest(), &AtomicBool::new(false), &|_| {}), Err(AiError::BadOutput(_))));
        let few = Fixed(vec![vec![vec![0.0; 48000]; 2]; 3]);
        assert!(matches!(separate(&music(48000, 1.0), &mut { few }, &manifest(), &AtomicBool::new(false), &|_| {}), Err(AiError::BadOutput(_))));
    }
}
