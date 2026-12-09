use platenpus_contracts::{ContractError, RecordId, Sha256Digest};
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
    #[error("record id already recorded: {0}")]
    DuplicateRecordId(RecordId),
    #[error("record references an unknown capture: {0}")]
    DanglingCapture(RecordId),
    #[error("record references capture {capture_id} with an unrecorded digest: {found:?}")]
    CaptureDigestMismatch {
        capture_id: RecordId,
        found: Option<Sha256Digest>,
    },
    #[error("unknown archived contract: {0}")]
    UnknownContract(String),
    #[error("ledger line {line} is corrupt: {detail}")]
    CorruptLedger { line: usize, detail: String },
    #[error("ledger ends with a torn line at byte {byte_offset} (line {line})")]
    TornLedgerTail { line: usize, byte_offset: u64 },
    #[error("ledger hash chain mismatch at line {line}")]
    ChainMismatch { line: usize },
    #[error("manifest format version {found} is unsupported, expected {expected}")]
    UnsupportedManifestVersion { found: u32, expected: u32 },
    #[error("manifest holds {manifest_seq} record(s) but the ledger holds {ledger_seq}")]
    ManifestMismatch {
        manifest_seq: usize,
        ledger_seq: usize,
    },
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
