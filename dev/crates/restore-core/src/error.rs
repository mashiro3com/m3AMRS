use thiserror::Error;

pub type Result<T> = std::result::Result<T, CoreError>;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid parameter: {0}")]
    InvalidParam(String),
    #[error("unsupported audio: {0}")]
    Unsupported(String),
    #[error("preset error: {0}")]
    Preset(String),
}
