//! Core types shared by every crate: audio buffer, parameters, presets, errors.

pub mod audio;
pub mod error;
pub mod fx;
pub mod params;

pub use audio::AudioBuffer;
pub use error::{CoreError, Result};
pub use fx::{BandKind, CompFx, EnhFx, EqBand, EqFx, FxSettings, SatFx, SatKind, SpaceFx, EQ_BANDS};
pub use params::{
    Amounts, Enabled, OutputSettings, Params, Preset, PresetFile, PRESET_SCHEMA_VERSION,
};
