use crate::IoError;
use restore_core::AudioBuffer;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavFormat {
    Pcm16,
    Pcm24,
    Float32,
}

impl WavFormat {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "wav-16" | "wav16" | "pcm16" => Some(WavFormat::Pcm16),
            "wav-24" | "wav24" | "pcm24" => Some(WavFormat::Pcm24),
            "wav-f32" | "wavf32" | "float32" | "f32" => Some(WavFormat::Float32),
            _ => None,
        }
    }

    fn bits(self) -> u16 {
        match self {
            WavFormat::Pcm16 => 16,
            WavFormat::Pcm24 => 24,
            WavFormat::Float32 => 32,
        }
    }
}

struct XorShift(u64);
impl XorShift {
    fn next_unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn temp_path(dest: &Path) -> PathBuf {
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(format!(".{}.tmp", std::process::id()));
    dest.with_file_name(name)
}

/// Write a WAV atomically (temp file in the same directory, then rename).
/// Integer formats get one pass of TPDF dither (seeded -> reproducible).
pub fn write_wav(
    dest: &Path,
    buf: &AudioBuffer,
    fmt: WavFormat,
    overwrite: bool,
    dither_seed: u64,
) -> Result<(), IoError> {
    if dest.exists() && !overwrite {
        return Err(IoError::Exists(dest.display().to_string()));
    }
    let ch = buf.num_channels();
    let frames = buf.frames();
    let data_bytes = frames as u64 * ch as u64 * (fmt.bits() / 8) as u64;
    if data_bytes > 0xFFFF_FFFFu64 - 1024 {
        return Err(IoError::Export(
            "output would exceed the 4 GiB RIFF limit (RF64 is not implemented)".into(),
        ));
    }
    let spec = hound::WavSpec {
        channels: ch as u16,
        sample_rate: buf.sample_rate,
        bits_per_sample: fmt.bits(),
        sample_format: if fmt == WavFormat::Float32 {
            hound::SampleFormat::Float
        } else {
            hound::SampleFormat::Int
        },
    };
    let tmp = temp_path(dest);
    let result = (|| -> Result<(), IoError> {
        let mut w =
            hound::WavWriter::create(&tmp, spec).map_err(|e| IoError::Export(e.to_string()))?;
        let mut rng = XorShift(dither_seed | 1);
        let full = (1i64 << (fmt.bits() - 1)) as f64;
        let (lo, hi) = (-full, full - 1.0);
        for i in 0..frames {
            for c in 0..ch {
                let v = buf.channels[c][i];
                let r = match fmt {
                    WavFormat::Float32 => w.write_sample(v),
                    _ => {
                        let dither = rng.next_unit() - rng.next_unit(); // TPDF, in LSB
                        let q = (v as f64 * full + dither).round().clamp(lo, hi);
                        w.write_sample(q as i32)
                    }
                };
                r.map_err(|e| IoError::Export(e.to_string()))?;
            }
        }
        w.finalize().map_err(|e| IoError::Export(e.to_string()))?;
        std::fs::rename(&tmp, dest)
            .map_err(|e| IoError::Export(format!("cannot move result into place: {e}")))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{decode_file, DecodeLimits};

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("restore-io-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample() -> AudioBuffer {
        let l: Vec<f32> = (0..4800).map(|i| 0.5 * (i as f32 * 0.03).sin()).collect();
        let r: Vec<f32> = l.iter().map(|v| v * -0.5).collect();
        AudioBuffer::new(48000, vec![l, r])
    }

    #[test]
    fn float32_roundtrip_is_exact_and_overwrite_guarded() {
        let d = tmpdir("f32");
        let p = d.join("日本語 テスト.wav");
        let b = sample();
        write_wav(&p, &b, WavFormat::Float32, false, 1).unwrap();
        let back = decode_file(&p, &DecodeLimits::default()).unwrap();
        assert_eq!(back.sample_rate, 48000);
        assert_eq!(back.channels, b.channels);
        assert!(matches!(
            write_wav(&p, &b, WavFormat::Float32, false, 1),
            Err(IoError::Exists(_))
        ));
        write_wav(&p, &b, WavFormat::Pcm16, true, 1).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pcm24_within_two_lsb_and_reproducible() {
        let d = tmpdir("p24");
        let (p1, p2) = (d.join("a.wav"), d.join("b.wav"));
        let b = sample();
        write_wav(&p1, &b, WavFormat::Pcm24, false, 7).unwrap();
        write_wav(&p2, &b, WavFormat::Pcm24, false, 7).unwrap();
        assert_eq!(std::fs::read(&p1).unwrap(), std::fs::read(&p2).unwrap());
        let back = decode_file(&p1, &DecodeLimits::default()).unwrap();
        let lsb = 1.0 / (1u32 << 23) as f32;
        for c in 0..2 {
            for (a, b) in back.channels[c].iter().zip(&b.channels[c]) {
                assert!((a - b).abs() <= 2.0 * lsb, "{a} vs {b}");
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_and_missing_files_error_cleanly() {
        let d = tmpdir("bad");
        let p = d.join("junk.wav");
        std::fs::write(&p, b"not audio at all").unwrap();
        assert!(decode_file(&p, &DecodeLimits::default()).is_err());
        assert!(decode_file(&d.join("missing.wav"), &DecodeLimits::default()).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Interleaved integer samples with one pass of TPDF dither (bits = 16 or 24).
pub(crate) fn quantize_interleaved(buf: &AudioBuffer, bits: u32, seed: u64) -> Vec<i32> {
    let (ch, frames) = (buf.num_channels(), buf.frames());
    let full = (1i64 << (bits - 1)) as f64;
    let (lo, hi) = (-full, full - 1.0);
    let mut rng = XorShift(seed | 1);
    let mut out = Vec::with_capacity(ch * frames);
    for i in 0..frames {
        for c in 0..ch {
            let dither = rng.next_unit() - rng.next_unit();
            out.push((buf.channels[c][i] as f64 * full + dither).round().clamp(lo, hi) as i32);
        }
    }
    out
}

/// Write a lossless FLAC (16 or 24 bit), atomically, like [`write_wav`].
pub fn write_flac(dest: &Path, buf: &AudioBuffer, bits: u32, overwrite: bool, dither_seed: u64) -> Result<(), IoError> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    if dest.exists() && !overwrite {
        return Err(IoError::Exists(dest.display().to_string()));
    }
    if bits != 16 && bits != 24 {
        return Err(IoError::Export("FLAC export supports 16 or 24 bit".into()));
    }
    if buf.frames() == 0 {
        return Err(IoError::Export("nothing to write".into()));
    }
    let samples = quantize_interleaved(buf, bits, dither_seed);
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|e| IoError::Export(format!("FLAC config: {e:?}")))?;
    let source = flacenc::source::MemSource::from_samples(&samples, buf.num_channels(), bits as usize, buf.sample_rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| IoError::Export(format!("FLAC encode: {e:?}")))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).map_err(|e| IoError::Export(format!("FLAC write: {e:?}")))?;
    // flacenc stores the (shorter) last block size as the minimum block size. The FLAC spec excludes the
    // last block there, and decoders such as Symphonia use min == max to detect fixed-size streams.
    let mut bytes = sink.as_slice().to_vec();
    if bytes.len() > 12 && &bytes[0..4] == b"fLaC" {
        bytes[8] = bytes[10];
        bytes[9] = bytes[11];
    }
    let tmp = temp_path(dest);
    let result = std::fs::write(&tmp, &bytes)
        .and_then(|_| std::fs::rename(&tmp, dest))
        .map_err(|e| IoError::Export(e.to_string()));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod flac_tests {
    use super::*;
    use crate::decode::{decode_file, DecodeLimits};

    #[test]
    fn flac_roundtrip_is_lossless_for_16_and_24_bit() {
        let d = std::env::temp_dir().join(format!("restore-flac-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let l: Vec<f32> = (0..20000).map(|i| 0.6 * (i as f32 * 0.021).sin()).collect();
        let r: Vec<f32> = l.iter().map(|v| -0.4 * v).collect();
        let b = AudioBuffer::new(44100, vec![l, r]);
        for bits in [16u32, 24] {
            let p = d.join(format!("t{bits}.flac"));
            write_flac(&p, &b, bits, false, 5).unwrap();
            let back = decode_file(&p, &DecodeLimits::default()).unwrap();
            assert_eq!(back.sample_rate, 44100);
            assert_eq!(back.frames(), b.frames());
            let q = quantize_interleaved(&b, bits, 5);
            let scale = (1i64 << (bits - 1)) as f64;
            for i in 0..b.frames() {
                for c in 0..2 {
                    let got = (back.channels[c][i] as f64 * scale).round() as i32;
                    assert_eq!(got, q[i * 2 + c], "bits {bits} frame {i}");
                }
            }
            assert!(matches!(write_flac(&p, &b, bits, false, 5), Err(IoError::Exists(_))));
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Any supported output container/format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutFormat {
    Wav(WavFormat),
    Flac(u32),
}

impl OutFormat {
    pub const ALL: [OutFormat; 5] = [
        OutFormat::Wav(WavFormat::Pcm24),
        OutFormat::Wav(WavFormat::Pcm16),
        OutFormat::Wav(WavFormat::Float32),
        OutFormat::Flac(24),
        OutFormat::Flac(16),
    ];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "flac" | "flac-24" | "flac24" => Some(OutFormat::Flac(24)),
            "flac-16" | "flac16" => Some(OutFormat::Flac(16)),
            other => WavFormat::parse(other).map(OutFormat::Wav),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OutFormat::Wav(WavFormat::Pcm24) => "WAV 24-bit",
            OutFormat::Wav(WavFormat::Pcm16) => "WAV 16-bit",
            OutFormat::Wav(WavFormat::Float32) => "WAV 32-bit float",
            OutFormat::Flac(24) => "FLAC 24-bit",
            OutFormat::Flac(_) => "FLAC 16-bit",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            OutFormat::Wav(_) => "wav",
            OutFormat::Flac(_) => "flac",
        }
    }

    /// Stable id for settings files.
    pub fn id(self) -> &'static str {
        match self {
            OutFormat::Wav(WavFormat::Pcm24) => "wav-24",
            OutFormat::Wav(WavFormat::Pcm16) => "wav-16",
            OutFormat::Wav(WavFormat::Float32) => "wav-f32",
            OutFormat::Flac(24) => "flac-24",
            OutFormat::Flac(_) => "flac-16",
        }
    }
}

pub fn write_audio(dest: &Path, buf: &AudioBuffer, fmt: OutFormat, overwrite: bool, dither_seed: u64) -> Result<(), IoError> {
    match fmt {
        OutFormat::Wav(w) => write_wav(dest, buf, w, overwrite, dither_seed),
        OutFormat::Flac(bits) => write_flac(dest, buf, bits, overwrite, dither_seed),
    }
}
