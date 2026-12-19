//! `cargo run -p restore-ai --example make_test_model -- <dir> [gain]` writes a synthetic ONNX model + manifest.
fn main() {
    let mut a = std::env::args().skip(1);
    let dir = a.next().unwrap_or_else(|| "test-model".into());
    let gain: f32 = a.next().and_then(|g| g.parse().ok()).unwrap_or(1.5);
    let p = restore_ai::testing::write_gain_model(std::path::Path::new(&dir), gain).expect("write");
    println!("{}", p.display());
}
