/// Planar f32 audio. 1 or 2 channels, all the same length.
#[derive(Clone, Debug)]
pub struct AudioBuffer {
    pub sample_rate: u32,
    pub channels: Vec<Vec<f32>>,
}

impl AudioBuffer {
    pub fn new(sample_rate: u32, channels: Vec<Vec<f32>>) -> Self {
        debug_assert!(channels.windows(2).all(|w| w[0].len() == w[1].len()));
        Self {
            sample_rate,
            channels,
        }
    }

    pub fn silent(sample_rate: u32, channels: usize, frames: usize) -> Self {
        Self {
            sample_rate,
            channels: vec![vec![0.0; frames]; channels],
        }
    }

    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, |c| c.len())
    }

    pub fn num_channels(&self) -> usize {
        self.channels.len()
    }

    pub fn duration_secs(&self) -> f64 {
        self.frames() as f64 / self.sample_rate.max(1) as f64
    }

    /// Replace NaN/Inf with 0. Returns how many samples were replaced.
    pub fn sanitize(&mut self) -> usize {
        let mut n = 0;
        for ch in &mut self.channels {
            for s in ch.iter_mut() {
                if !s.is_finite() {
                    *s = 0.0;
                    n += 1;
                }
            }
        }
        n
    }

    /// Sample peak (linear) over all channels.
    pub fn sample_peak(&self) -> f32 {
        self.channels
            .iter()
            .flat_map(|c| c.iter())
            .fold(0.0f32, |m, &s| m.max(s.abs()))
    }

    pub fn apply_gain(&mut self, g: f32) {
        for ch in &mut self.channels {
            for s in ch.iter_mut() {
                *s *= g;
            }
        }
    }
}

pub fn db_to_amp(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn amp_to_db(a: f64) -> f64 {
    20.0 * a.abs().max(1e-9).log10()
}

pub fn power_to_db(p: f64) -> f64 {
    10.0 * p.max(1e-18).log10()
}
