//! `probe <model.onnx>`: print input/output names and shapes (needs the `onnx` feature).
#[cfg(feature = "onnx")]
fn main() {
    let path = std::env::args().nth(1).expect("model path");
    let env = ort::init().build().unwrap();
    let session = ort::session::Session::builder(&env).unwrap().commit_from_file(path).unwrap();
    for i in session.inputs() {
        println!("input  {} {:?}", i.name(), i.dtype());
    }
    for o in session.outputs() {
        println!("output {} {:?}", o.name(), o.dtype());
    }
}
#[cfg(not(feature = "onnx"))]
fn main() {
    eprintln!("build with --features onnx");
}
