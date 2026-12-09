use platenpus_contracts::ContractError;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("archive not initialized at {0}")]
    NotInitialized(PathBuf),
    #[error("archive already initialized at {0}")]
    AlreadyInitialized(PathBuf),
    #[error("archive directory is not empty: {0}")]
    DirtyArchive(PathBuf),
    #[error("immutable asset already exists: {0}")]
    AssetExists(PathBuf),
    #[error("unknown ledger schema version: {0}")]
    UnknownSchema(String),
    #[error("contract error: {0}")]
    Contract(#[from] ContractError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl CoreError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
