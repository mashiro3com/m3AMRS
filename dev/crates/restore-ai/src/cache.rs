//! On-disk cache of generated deltas (spec 16.2: key = source hash + model hash + settings + engine rate).
//! Files live in `%LOCALAPPDATA%\m3AMRS\ai-cache`; the least recently written ones are pruned above 3 GiB.

use crate::Manifest;
use restore_core::AudioBuffer;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;

const MAGIC: &[u8; 8] = b"M3AIDLT1";
const MAX_TOTAL: u64 = 3 * 1024 * 1024 * 1024;

pub fn dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("m3AMRS").join("ai-cache"))
}

/// Hex key over the source samples, the model hash, chunking/normalisation and the delta's lower edge.
pub fn key(src: &AudioBuffer, m: &Manifest, fc_hz: f32) -> String {
    let mut h = Sha256::new();
    h.update(m.sha256.to_lowercase().as_bytes());
    h.update(format!("|{}|{}|{}|{:?}|{:.1}|", m.sample_rate, m.chunk_secs, m.overlap_secs, m.normalization, fc_hz).as_bytes());
    h.update(src.sample_rate.to_le_bytes());
    h.update((src.num_channels() as u32).to_le_bytes());
    h.update((src.frames() as u64).to_le_bytes());
    for ch in &src.channels {
        for block in ch.chunks(65536) {
            let bytes: Vec<u8> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
            h.update(&bytes);
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn path(key: &str) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("{key}.m3ai")))
}

pub fn load(key: &str) -> Option<AudioBuffer> {
    let mut f = std::fs::File::open(path(key)?).ok()?;
    let mut head = [0u8; 8 + 4 + 4 + 8];
    f.read_exact(&mut head).ok()?;
    if &head[..8] != MAGIC {
        return None;
    }
    let rate = u32::from_le_bytes(head[8..12].try_into().ok()?);
    let ch = u32::from_le_bytes(head[12..16].try_into().ok()?) as usize;
    let frames = u64::from_le_bytes(head[16..24].try_into().ok()?) as usize;
    if ch == 0 || ch > 2 || frames == 0 || frames > 1 << 31 {
        return None;
    }
    let mut channels = Vec::with_capacity(ch);
    for _ in 0..ch {
        let mut bytes = vec![0u8; frames * 4];
        f.read_exact(&mut bytes).ok()?;
        channels.push(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect::<Vec<f32>>());
    }
    if channels.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    Some(AudioBuffer::new(rate, channels))
}

pub fn store(key: &str, buf: &AudioBuffer) -> std::io::Result<()> {
    let Some(p) = path(key) else { return Ok(()) };
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("tmp");
    {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        f.write_all(MAGIC)?;
        f.write_all(&buf.sample_rate.to_le_bytes())?;
        f.write_all(&(buf.num_channels() as u32).to_le_bytes())?;
        f.write_all(&(buf.frames() as u64).to_le_bytes())?;
        for ch in &buf.channels {
            for block in ch.chunks(65536) {
                let bytes: Vec<u8> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
                f.write_all(&bytes)?;
            }
        }
        f.flush()?;
    }
    std::fs::rename(&tmp, &p)?;
    prune();
    Ok(())
}

fn prune() {
    let Some(d) = dir() else { return };
    let Ok(rd) = std::fs::read_dir(&d) else { return };
    let mut files: Vec<_> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.path(), e.metadata().ok()?)))
        .filter(|(p, _)| p.extension().is_some_and(|x| x == "m3ai"))
        .filter_map(|(p, m)| Some((p, m.len(), m.modified().ok()?)))
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.2);
    for (p, len, _) in files {
        if total <= MAX_TOTAL {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_key_sensitivity() {
        let _guard = crate::cache::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m: Manifest = serde_json::from_str(
            r#"{"model_id":"m","version":"1","file":"x","sha256":"0000000000000000000000000000000000000000000000000000000000000000",
               "license":"MIT","sample_rate":48000,"input_name":"i","output_name":"o"}"#,
        )
        .unwrap();
        let a = AudioBuffer::new(48000, vec![(0..5000).map(|i| (i as f32 * 0.01).sin()).collect(), vec![0.1; 5000]]);
        let mut b = a.clone();
        b.channels[1][4999] = 0.2;
        let (ka, kb, kc) = (key(&a, &m, 10000.0), key(&b, &m, 10000.0), key(&a, &m, 11000.0));
        assert!(ka != kb && ka != kc && ka.len() == 64);
        assert_eq!(ka, key(&a, &m, 10000.0));
        // Isolated cache dir for the test.
        let d = std::env::temp_dir().join(format!("m3ai-cache-test-{}", std::process::id()));
        std::env::set_var("LOCALAPPDATA", &d);
        store(&ka, &a).unwrap();
        let back = load(&ka).expect("cached");
        assert_eq!(back.channels, a.channels);
        assert!(load(&kb).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}

// ---------------------------------------------------------------------------------------------
// Separated stems (16-bit storage: half the size; the error is far below separation artefacts)

use crate::{StemManifest, Stems};

const STEM_MAGIC: &[u8; 8] = b"M3AISTM1";
const STEM_MAX_TOTAL: u64 = 6 * 1024 * 1024 * 1024;

pub fn stems_key(src: &AudioBuffer, m: &StemManifest) -> String {
    let mut h = Sha256::new();
    h.update(b"stems|");
    h.update(m.sha256.to_lowercase().as_bytes());
    h.update(format!("|{}|{}|{:?}|", m.sample_rate, m.segment_samples, m.stems).as_bytes());
    h.update(src.sample_rate.to_le_bytes());
    h.update((src.num_channels() as u32).to_le_bytes());
    h.update((src.frames() as u64).to_le_bytes());
    for ch in &src.channels {
        for block in ch.chunks(65536) {
            let bytes: Vec<u8> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
            h.update(&bytes);
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn stems_path(key: &str) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("{key}.m3stems")))
}

pub fn store_stems(key: &str, st: &Stems) -> std::io::Result<()> {
    let Some(p) = stems_path(key) else { return Ok(()) };
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("tmp");
    {
        let first = &st.buffers[0];
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        f.write_all(STEM_MAGIC)?;
        f.write_all(&first.sample_rate.to_le_bytes())?;
        f.write_all(&(st.buffers.len() as u32).to_le_bytes())?;
        f.write_all(&(first.num_channels() as u32).to_le_bytes())?;
        f.write_all(&(first.frames() as u64).to_le_bytes())?;
        for n in &st.names {
            f.write_all(&(n.len() as u16).to_le_bytes())?;
            f.write_all(n.as_bytes())?;
        }
        for b in &st.buffers {
            for ch in &b.channels {
                for block in ch.chunks(65536) {
                    let bytes: Vec<u8> = block.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()).collect();
                    f.write_all(&bytes)?;
                }
            }
        }
        f.flush()?;
    }
    std::fs::rename(&tmp, &p)?;
    prune_ext("m3stems", STEM_MAX_TOTAL);
    Ok(())
}

pub fn load_stems(key: &str) -> Option<Stems> {
    let mut f = std::io::BufReader::new(std::fs::File::open(stems_path(key)?).ok()?);
    let mut head = [0u8; 8 + 4 + 4 + 4 + 8];
    f.read_exact(&mut head).ok()?;
    if &head[..8] != STEM_MAGIC {
        return None;
    }
    let rate = u32::from_le_bytes(head[8..12].try_into().ok()?);
    let n = u32::from_le_bytes(head[12..16].try_into().ok()?) as usize;
    let ch = u32::from_le_bytes(head[16..20].try_into().ok()?) as usize;
    let frames = u64::from_le_bytes(head[20..28].try_into().ok()?) as usize;
    if n == 0 || n > 16 || ch == 0 || ch > 2 || frames == 0 || frames > 1 << 31 {
        return None;
    }
    let mut names = Vec::with_capacity(n);
    for _ in 0..n {
        let mut l = [0u8; 2];
        f.read_exact(&mut l).ok()?;
        let mut s = vec![0u8; u16::from_le_bytes(l) as usize];
        f.read_exact(&mut s).ok()?;
        names.push(String::from_utf8(s).ok()?);
    }
    let mut buffers = Vec::with_capacity(n);
    for _ in 0..n {
        let mut chans = Vec::with_capacity(ch);
        for _ in 0..ch {
            let mut bytes = vec![0u8; frames * 2];
            f.read_exact(&mut bytes).ok()?;
            chans.push(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32767.0).collect::<Vec<f32>>());
        }
        buffers.push(AudioBuffer::new(rate, chans));
    }
    Some(Stems { names, buffers })
}

fn prune_ext(ext: &str, max_total: u64) {
    let Some(d) = dir() else { return };
    let Ok(rd) = std::fs::read_dir(&d) else { return };
    let mut files: Vec<_> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.path(), e.metadata().ok()?)))
        .filter(|(p, _)| p.extension().is_some_and(|x| x == ext))
        .filter_map(|(p, m)| Some((p, m.len(), m.modified().ok()?)))
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.2);
    for (p, len, _) in files {
        if total <= max_total {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod stem_cache_tests {
    use super::*;

    #[test]
    fn stems_roundtrip_with_16_bit_precision() {
        let _guard = crate::cache::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m: StemManifest = serde_json::from_str(
            r#"{"model_id":"m","version":"1","file":"x","sha256":"0000000000000000000000000000000000000000000000000000000000000000",
               "license":"MIT","sample_rate":44100,"input_name":"i","output_name":"o","segment_samples":8192,"stems":["a","b"]}"#,
        )
        .unwrap();
        let mk = |k: f32| AudioBuffer::new(44100, vec![(0..3000).map(|i| 0.5 * (i as f32 * 0.02 * k).sin()).collect(), vec![0.1 * k; 3000]]);
        let st = Stems { names: vec!["a".into(), "b".into()], buffers: vec![mk(1.0), mk(2.0)] };
        let src = mk(3.0);
        let key = stems_key(&src, &m);
        let d = std::env::temp_dir().join(format!("m3stem-cache-test-{}", std::process::id()));
        std::env::set_var("LOCALAPPDATA", &d);
        store_stems(&key, &st).unwrap();
        let back = load_stems(&key).expect("cached");
        assert_eq!(back.names, st.names);
        for (a, b) in back.buffers.iter().zip(&st.buffers) {
            assert!(a.channels.iter().flatten().zip(b.channels.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-4));
        }
        assert!(load_stems("deadbeef").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
