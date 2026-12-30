pub mod clip;
pub mod config;
pub mod library;
pub mod pacing;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum KloppingError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("Windows API error: {0}")]
    Windows(String),
    #[error("Capture error: {0}")]
    Capture(String),
    #[error("Audio error: {0}")]
    Audio(String),
    #[error("Encoder error: {0}")]
    Encoder(String),
    #[error("Invalid configuration: {0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, KloppingError>;
