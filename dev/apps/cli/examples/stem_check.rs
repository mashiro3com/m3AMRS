//! stem_check <original> <edited> <stem.wav>: how much of `stem` was removed from the mix (dB, relative).
use restore_io::{decode_file, DecodeLimits};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let l = DecodeLimits::default();
    let (orig, edit, stem) = (decode_file(a[0].as_ref(), &l).unwrap(), decode_file(a[1].as_ref(), &l).unwrap(), decode_file(a[2].as_ref(), &l).unwrap());
    let n = orig.frames().min(edit.frames()).min(stem.frames());
    let (mut removed, mut st, mut err) = (0.0f64, 0.0f64, 0.0f64);
    for c in 0..2 {
        for i in 0..n {
            let d = (orig.channels[c][i] - edit.channels[c][i]) as f64; // what the edit took away
            let s = stem.channels[c][i] as f64;
            removed += d * d;
            st += s * s;
            err += (d - s) * (d - s);
        }
    }
    println!("removed rms / stem rms = {:+.2} dB ; error vs ideal removal = {:+.1} dB re stem", 10.0 * (removed / st).log10(), 10.0 * (err / st).log10());
}
