//! Optional ONNX-based high-frequency regeneration (spec 16).
//!
//! The crate is split so that everything except the ONNX Runtime call can be tested without a
//! model: [`manifest`] (trusted, hash-checked model description), [`pipeline`] (resampling,
//! chunking, weighted overlap-add, high-band delta extraction) and, behind the `onnx` feature,
//! [`ort_backend`] (the actual inference). Inference is offline only; nothing here is realtime.

pub mod cache;
pub mod catalog;
pub mod demucs_core;
pub mod manifest;
pub mod testing;
pub mod pipeline;
pub mod separate;
#[cfg(feature = "onnx")]
pub mod ort_backend;

pub use manifest::{Manifest, Normalization, StemManifest};
pub use separate::{separate, StemModel, Stems};
pub use pipeline::{generate_delta, AiStats, Model};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AiError {
    #[error("manifest: {0}")]
    Manifest(String),
    #[error("model file: {0}")]
    ModelFile(String),
    #[error("model hash mismatch (expected {expected}, got {actual})")]
    HashMismatch { expected: String, actual: String },
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("model output rejected: {0}")]
    BadOutput(String),
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, AiError>;
