use ebur128::{EbuR128, Mode};
use restore_core::AudioBuffer;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Loudness {
    /// Integrated LUFS; None when the gating produced no result (silence/too short).
    pub integrated_lufs: Option<f64>,
    pub lra: Option<f64>,
    pub true_peak_dbtp: f64,
    pub sample_peak_db: f64,
}

fn lin_to_db(v: f64) -> f64 {
    20.0 * v.max(1e-9).log10()
}

pub fn measure(buf: &AudioBuffer) -> Loudness {
    let ch = buf.num_channels() as u32;
    let mut sample_peak = 0.0f64;
    let mut true_peak = 0.0f64;
    let mut lufs = None;
    let mut lra = None;
    if ch > 0 && buf.frames() > 0 {
        let mode = Mode::I | Mode::LRA | Mode::TRUE_PEAK | Mode::SAMPLE_PEAK;
        if let Ok(mut m) = EbuR128::new(ch, buf.sample_rate, mode) {
            let slices: Vec<&[f32]> = buf.channels.iter().map(|c| c.as_slice()).collect();
            if m.add_frames_planar_f32(&slices).is_ok() {
                lufs = m.loudness_global().ok().filter(|v| v.is_finite());
                lra = m.loudness_range().ok().filter(|v| v.is_finite());
                for c in 0..ch {
                    true_peak = true_peak.max(m.true_peak(c).unwrap_or(0.0));
                    sample_peak = sample_peak.max(m.sample_peak(c).unwrap_or(0.0));
                }
            }
        }
    }
    Loudness {
        integrated_lufs: lufs,
        lra,
        true_peak_dbtp: lin_to_db(true_peak),
        sample_peak_db: lin_to_db(sample_peak),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// EBU Tech 3341: stereo 997 Hz sine at -23 dBFS reads -23.0 LUFS.
    #[test]
    fn reference_tone_reads_minus_23_lufs() {
        let fs = 48000;
        let a = 10f64.powf(-23.0 / 20.0);
        let x: Vec<f32> = (0..fs * 20)
            .map(|i| (a * (2.0 * PI * 997.0 * i as f64 / fs as f64).sin()) as f32)
            .collect();
        let buf = AudioBuffer::new(fs as u32, vec![x.clone(), x]);
        let l = measure(&buf);
        let v = l.integrated_lufs.expect("loudness");
        assert!((v + 23.0).abs() < 0.2, "got {v}");
    }

    #[test]
    fn silence_has_no_integrated_value() {
        let buf = AudioBuffer::silent(48000, 2, 48000 * 3);
        assert!(measure(&buf).integrated_lufs.is_none());
    }
}
