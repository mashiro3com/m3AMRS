//! `probe_run <model.onnx> <input_name> <output_name>`: try a few input shapes and report which run.
#[cfg(feature = "onnx")]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let env = ort::init().build().unwrap();
    let mut s = ort::session::Session::builder(&env).unwrap().commit_from_file(&a[0]).unwrap();
    for (b, n) in [(1usize, 16000usize), (1, 80000), (2, 80000), (1, 48000), (1, 4096), (1, 15360), (1, 1)] {
        let data: Vec<f32> = (0..b * n).map(|i| 0.2 * (i as f32 * 0.05).sin()).collect();
        let t = ort::value::Tensor::from_array(([b, n], data.into_boxed_slice())).unwrap();
        match s.run(ort::inputs![a[1].as_str() => t]) {
            Ok(o) => {
                let (sh, d) = o[a[2].as_str()].try_extract_tensor::<f32>().unwrap();
                let dims: Vec<i64> = sh.iter().copied().collect();
                println!("[{b},{n}] ok -> {dims:?} (first values {:?})", &d[..3.min(d.len())]);
            }
            Err(e) => println!("[{b},{n}] ERR {}", e.to_string().chars().take(160).collect::<String>()),
        }
    }
}
#[cfg(not(feature = "onnx"))]
fn main() {}
