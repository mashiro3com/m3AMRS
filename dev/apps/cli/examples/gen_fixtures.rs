//! Generates synthetic, license-free fixtures: `cargo run --release --example gen_fixtures -- fixtures`
use restore_core::AudioBuffer;
use restore_io::{write_wav, WavFormat};
use std::f64::consts::PI;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "fixtures".into()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, fs, secs, lp) in [
        ("synth_48k_20s.wav", 48000u32, 20usize, true),
        ("synth_44k_10s.wav", 44100, 10, false),
    ] {
        let n = fs as usize * secs;
        let mut seed = 11u32;
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        for i in 0..n {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let nz = ((seed >> 8) as f64 / (1u64 << 24) as f64 - 0.5) * 0.02;
            let t = i as f64 / fs as f64;
            let beat = (t * 2.0) % 1.0;
            let kick = 0.55
                * (-beat * 9.0).exp()
                * (2.0 * PI * (55.0 + 60.0 * (-beat * 30.0).exp()) * t).sin();
            let chord: f64 = [220.0, 277.18, 329.63]
                .iter()
                .map(|f| 0.07 * (2.0 * PI * f * t).sin())
                .sum();
            let mud = 0.05 * (2.0 * PI * 380.0 * t).sin();
            let hat = if lp {
                0.0
            } else {
                nz * (1.0 - (beat * 4.0 % 1.0)).powi(3) * 4.0
            };
            let lead =
                0.06 * (2.0 * PI * 2200.0 * t).sin() * (0.5 + 0.5 * (2.0 * PI * 0.5 * t).sin());
            let m = kick + chord + mud + lead;
            l[i] = (m + 0.02 * (2.0 * PI * 1500.0 * t).sin() + nz + hat) as f32;
            r[i] = (m - 0.02 * (2.0 * PI * 1500.0 * t).sin() - nz + hat) as f32;
        }
        let buf = AudioBuffer::new(fs, vec![l, r]);
        write_wav(&dir.join(name), &buf, WavFormat::Float32, true, 1).unwrap();
        println!("wrote {}", dir.join(name).display());
    }
}
