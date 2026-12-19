use crate::IoError;
use restore_core::AudioBuffer;
use std::fs::File;
use std::path::Path;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Native rates (spec 2). Others need SRC, which is not implemented yet.
pub const NATIVE_RATES: [u32; 4] = [44_100, 48_000, 88_200, 96_000];

#[derive(Clone, Copy, Debug)]
pub struct DecodeLimits {
    /// Decoded PCM budget in bytes (f32 planar).
    pub max_bytes: usize,
    pub max_seconds: f64,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        DecodeLimits {
            max_bytes: 1 << 30,
            max_seconds: 20.0 * 60.0,
        }
    }
}

pub struct Decoded {
    pub buf: AudioBuffer,
    /// Set when the file was converted to 48 kHz because its rate is not natively supported.
    pub original_rate: Option<u32>,
}

pub fn decode_file(path: &Path, limits: &DecodeLimits) -> Result<AudioBuffer, IoError> {
    decode_file_ex(path, limits).map(|d| d.buf)
}

pub fn decode_file_ex(path: &Path, limits: &DecodeLimits) -> Result<Decoded, IoError> {
    decode_file_cancel(path, limits, &std::sync::atomic::AtomicBool::new(false))
}

/// Like [`decode_file_ex`], but stops with [`IoError::Cancelled`] when `cancel` becomes true.
pub fn decode_file_cancel(path: &Path, limits: &DecodeLimits, cancel: &std::sync::atomic::AtomicBool) -> Result<Decoded, IoError> {
    let file = File::open(path).map_err(|e| IoError::Open(path.display().to_string(), e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| IoError::Decode(format!("unrecognised or corrupt file: {e}")))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| IoError::Decode("no audio track".into()))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| IoError::Decode("missing audio codec parameters".into()))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| IoError::Decode(format!("no decoder: {e}")))?;

    let mut planes: Vec<Vec<f32>> = Vec::new();
    let mut rate = 0u32;
    let mut scratch: Vec<f32> = Vec::new();
    let mut decode_errors = 0usize;

    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(IoError::Decode(e.to_string())),
        };
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(IoError::Cancelled);
        }
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            Err(SymError::DecodeError(_)) => {
                decode_errors += 1;
                if decode_errors > 50 {
                    return Err(IoError::Decode("too many corrupt packets".into()));
                }
                continue;
            }
            Err(e) => return Err(IoError::Decode(e.to_string())),
        };
        let spec = buf.spec();
        let ch = spec.channels().count();
        if planes.is_empty() {
            rate = spec.rate();
            if ch == 0 || ch > 2 {
                return Err(IoError::Unsupported(format!(
                    "{ch}-channel audio is not supported (mono or stereo only)"
                )));
            }
            planes = vec![Vec::new(); ch];
        } else if ch != planes.len() || spec.rate() != rate {
            return Err(IoError::Unsupported("stream changes format midway".into()));
        }
        let n = buf.samples_interleaved();
        scratch.resize(n, 0.0);
        buf.copy_to_slice_interleaved(&mut scratch);
        for frame in scratch.chunks_exact(ch) {
            for (c, &v) in frame.iter().enumerate() {
                planes[c].push(v);
            }
        }
        let frames = planes[0].len();
        if frames * ch * 4 > limits.max_bytes {
            return Err(IoError::Unsupported(
                "decoded audio exceeds the memory budget (1 GiB)".into(),
            ));
        }
        if frames as f64 / rate as f64 > limits.max_seconds {
            return Err(IoError::Unsupported(
                "audio is longer than 20 minutes".into(),
            ));
        }
    }
    if planes.is_empty() || planes[0].is_empty() {
        return Err(IoError::Decode("file contains no audio".into()));
    }
    let mut out = AudioBuffer::new(rate, planes);
    out.sanitize();
    if NATIVE_RATES.contains(&rate) {
        Ok(Decoded { buf: out, original_rate: None })
    } else {
        Ok(Decoded { buf: crate::resample::resample(&out, 48_000), original_rate: Some(rate) })
    }
}
