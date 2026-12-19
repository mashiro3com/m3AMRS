//! Helpers for tests and demos: a tiny hand-written ONNX model (no Python needed).
//! `output = input * gain`, tensors `[1, 2, N]` f32, input name "input", output name "output".

fn varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}
fn field_varint(f: u32, v: u64, out: &mut Vec<u8>) {
    varint((f as u64) << 3, out);
    varint(v, out);
}
fn field_bytes(f: u32, b: &[u8], out: &mut Vec<u8>) {
    varint(((f as u64) << 3) | 2, out);
    varint(b.len() as u64, out);
    out.extend_from_slice(b);
}
fn value_info(name: &str, n: usize) -> Vec<u8> {
    let mut shape = Vec::new();
    for d in [1u64, 2, n as u64] {
        let mut dim = Vec::new();
        field_varint(1, d, &mut dim);
        field_bytes(1, &dim, &mut shape);
    }
    let mut tensor = Vec::new();
    field_varint(1, 1, &mut tensor); // FLOAT
    field_bytes(2, &shape, &mut tensor);
    let mut ty = Vec::new();
    field_bytes(1, &tensor, &mut ty);
    let mut vi = Vec::new();
    field_bytes(1, name.as_bytes(), &mut vi);
    field_bytes(2, &ty, &mut vi);
    vi
}

/// Serialized ONNX `ModelProto` computing `y = x * gain` for `[1, 2, n]` f32 tensors.
pub fn gain_model(n: usize, gain: f32) -> Vec<u8> {
    let mut node = Vec::new();
    field_bytes(1, b"input", &mut node);
    field_bytes(1, b"gain", &mut node);
    field_bytes(2, b"output", &mut node);
    field_bytes(3, b"mul", &mut node);
    field_bytes(4, b"Mul", &mut node);
    let mut init = Vec::new();
    field_varint(1, 1, &mut init);
    field_varint(2, 1, &mut init);
    field_bytes(4, &gain.to_le_bytes(), &mut init);
    field_bytes(8, b"gain", &mut init);
    let mut graph = Vec::new();
    field_bytes(1, &node, &mut graph);
    field_bytes(2, b"g", &mut graph);
    field_bytes(5, &init, &mut graph);
    field_bytes(11, &value_info("input", n), &mut graph);
    field_bytes(12, &value_info("output", n), &mut graph);
    let mut opset = Vec::new();
    field_varint(2, 17, &mut opset);
    let mut model = Vec::new();
    field_varint(1, 8, &mut model);
    field_bytes(2, b"m3amrs-test", &mut model);
    field_bytes(7, &graph, &mut model);
    field_bytes(8, &opset, &mut model);
    model
}

/// Writes `gain.onnx` and `gain.manifest.json` (48 kHz, 5 s chunks, 1 s overlap) into `dir`.
pub fn write_gain_model(dir: &std::path::Path, gain: f32) -> std::io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    let onnx = dir.join("gain.onnx");
    std::fs::write(&onnx, gain_model(48000 * 5, gain))?;
    let sha = crate::manifest::sha256_hex(&onnx).map_err(|e| std::io::Error::other(e.to_string()))?;
    let manifest = format!(
        r#"{{
  "model_id": "test-gain",
  "version": "1",
  "file": "gain.onnx",
  "sha256": "{sha}",
  "license": "CC0-1.0 (generated test model, y = x * {gain})",
  "sample_rate": 48000,
  "channels": 2,
  "input_name": "input",
  "output_name": "output",
  "chunk_secs": 5.0,
  "overlap_secs": 1.0,
  "normalization": {{ "kind": "none" }},
  "default_fc_hz": 10000.0,
  "tested_providers": ["CPU"],
  "notes": "Synthetic model for pipeline tests. It only scales the signal; it adds no real high-frequency content."
}}
"#
    );
    let mp = dir.join("gain.manifest.json");
    std::fs::write(&mp, manifest)?;
    Ok(mp)
}
