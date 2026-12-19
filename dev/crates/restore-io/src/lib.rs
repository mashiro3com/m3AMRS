//! Decode (WAV/FLAC/MP3 via Symphonia) and export (WAV via hound).

pub mod decode;
pub mod encode;
pub mod resample;

pub use decode::{decode_file, decode_file_cancel, decode_file_ex, Decoded, DecodeLimits};
pub use encode::{write_audio, write_flac, write_wav, OutFormat, WavFormat};
pub use resample::resample;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum IoError {
    #[error("cannot open {0}: {1}")]
    Open(String, std::io::Error),
    #[error("decode failed: {0}")]
    Decode(String),
    #[error("unsupported audio: {0}")]
    Unsupported(String),
    #[error("output exists (use --overwrite): {0}")]
    Exists(String),
    #[error("export failed: {0}")]
    Export(String),
    #[error("cancelled")]
    Cancelled,
}
