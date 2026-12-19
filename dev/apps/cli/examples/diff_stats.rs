//! diff_stats <a> <b>: RMS of (b-a) relative to a, overall and per band, after loudness-agnostic comparison.
use restore_dsp::filters::bandpass;
use restore_io::{decode_file, DecodeLimits};
fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let l = DecodeLimits::default();
    let x = decode_file(a[0].as_ref(), &l).unwrap();
    let y = decode_file(a[1].as_ref(), &l).unwrap();
    let n = x.frames().min(y.frames());
    let fs = x.sample_rate as f64;
    let mut line = String::new();
    for (lo, hi) in [
        (40.0, 200.0),
        (200.0, 800.0),
        (800.0, 3000.0),
        (3000.0, 8000.0),
        (8000.0, 20000.0),
    ] {
        let bx = bandpass(&x.channels[0][..n], fs, lo, hi);
        let by = bandpass(&y.channels[0][..n], fs, lo, hi);
        let d: Vec<f32> = bx.iter().zip(&by).map(|(p, q)| q - p).collect();
        line += &format!(
            " {lo:.0}-{hi:.0}Hz: diff {:+.1} dB re band | level change {:+.2} dB;",
            20.0 * (rms(&d) / rms(&bx)).log10(),
            20.0 * (rms(&by) / rms(&bx)).log10()
        );
    }
    println!("{}", line.replace(';', "\n"));
}
