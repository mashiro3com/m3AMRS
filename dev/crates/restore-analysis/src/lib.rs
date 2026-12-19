//! Whole-track analysis (loudness, spectrum statistics, cutoff) and rule-based
//! parameter suggestions.

pub mod features;
pub mod loudness;
pub mod suggest;

pub use features::{analyze, Analysis, CutoffEstimate};
pub use loudness::{measure as measure_loudness, Loudness};
pub use suggest::{suggest, suggest_with_reference, SuggestConfig, Suggestion};
