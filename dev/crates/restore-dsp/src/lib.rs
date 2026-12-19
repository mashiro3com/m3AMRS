//! Offline DSP for AI Music Restoration Studio.
//!
//! All modules process whole planar buffers with zero net latency (zero-phase
//! FIR oversampling, STFT with explicit overlap-add normalisation). Block-based
//! real-time wrappers belong in `restore-engine` (not implemented yet).

pub mod air;
pub mod clarity;
pub mod density;
pub mod depth;
pub mod filters;
pub mod fx;
pub mod limiter;
pub mod oversample;
pub mod pipeline;
pub mod punch;
pub mod texture;
pub mod util;

pub use pipeline::{run_stages, run_stages_with, Advanced, Context, StageReport};
