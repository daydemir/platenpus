use platenpus_contracts::{ContractError, RecordId};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("archive not initialized at {0}")]
    NotInitialized(PathBuf),
    #[error("archive already initialized at {0}")]
    AlreadyInitialized(PathBuf),
    #[error("archive directory is not empty: {0}")]
    DirtyArchive(PathBuf),
    #[error("content-addressed asset bytes do not match their digest: {0}")]
    CorruptAsset(PathBuf),
    #[error("capture id already recorded: {0}")]
    DuplicateCaptureId(RecordId),
    #[error("unknown archived contract: {0}")]
    UnknownContract(String),
    #[error("ledger line {line} is corrupt: {source}")]
    CorruptLedger {
        line: usize,
        source: serde_json::Error,
    },
    #[error("ledger line {0} is empty")]
    EmptyLedgerLine(usize),
    #[error("ledger hash chain mismatch at record: {0}")]
    ChainMismatch(String),
    #[error("source file has no usable extension: {0}")]
    MissingFileExtension(PathBuf),
    #[error("path is not valid UTF-8: {0}")]
    NonUtf8Path(PathBuf),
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
