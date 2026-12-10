use platenpus_contracts::{BitDepth, ContainerBitDepth, RecordId, Transport};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum AcquireError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("image decode failed: {0}")]
    Decode(#[from] image::ImageError),
    #[error("image has empty dimensions")]
    EmptyImage,
    #[error("padded {effective:?} samples inside a {container:?} container")]
    PaddedBitDepth {
        container: ContainerBitDepth,
        effective: BitDepth,
    },
    #[error("{transport:?} backend unavailable: {detail}")]
    BackendUnavailable {
        transport: Transport,
        detail: String,
    },
    #[error("scanner protocol error: {0}")]
    Protocol(String),
    #[error("archive error: {0}")]
    Archive(#[from] platenpus_core::CoreError),
    #[error("contract error: {0}")]
    Contract(#[from] platenpus_contracts::ContractError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("capture not found: {0}")]
    CaptureNotFound(RecordId),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("scanner helper timed out after {millis} ms")]
    Timeout { millis: u64 },
    #[error("scanner helper failed: {detail}")]
    HelperFailed { detail: String },
}

impl AcquireError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
