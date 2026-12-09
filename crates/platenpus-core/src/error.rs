use platenpus_contracts::ContractError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    NotInitialized,
    AlreadyInitialized,
    DirtyArchive,
    CorruptAsset,
    ManifestMissing,
    ManifestUnreadable,
    Invariant,
    UnknownContract,
    CorruptLedger,
    TornLedgerTail,
    ChainMismatch,
    UnsupportedManifestVersion,
    ManifestMismatch,
    MissingFileExtension,
    NonUtf8Path,
    Contract,
    Json,
    VerificationFailed,
    InvalidArguments,
    Io,
}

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
    #[error("manifest.json is missing")]
    ManifestMissing,
    #[error("manifest.json is unreadable: {0}")]
    ManifestUnreadable(String),
    #[error("record would break a verified archive invariant: {0:?}")]
    Invariant(crate::verify::IssueKind),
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

    pub const fn kind(&self) -> ErrorKind {
        match self {
            Self::NotInitialized(_) => ErrorKind::NotInitialized,
            Self::AlreadyInitialized(_) => ErrorKind::AlreadyInitialized,
            Self::DirtyArchive(_) => ErrorKind::DirtyArchive,
            Self::CorruptAsset(_) => ErrorKind::CorruptAsset,
            Self::ManifestMissing => ErrorKind::ManifestMissing,
            Self::ManifestUnreadable(_) => ErrorKind::ManifestUnreadable,
            Self::Invariant(_) => ErrorKind::Invariant,
            Self::UnknownContract(_) => ErrorKind::UnknownContract,
            Self::CorruptLedger { .. } => ErrorKind::CorruptLedger,
            Self::TornLedgerTail { .. } => ErrorKind::TornLedgerTail,
            Self::ChainMismatch { .. } => ErrorKind::ChainMismatch,
            Self::UnsupportedManifestVersion { .. } => ErrorKind::UnsupportedManifestVersion,
            Self::ManifestMismatch { .. } => ErrorKind::ManifestMismatch,
            Self::MissingFileExtension(_) => ErrorKind::MissingFileExtension,
            Self::NonUtf8Path(_) => ErrorKind::NonUtf8Path,
            Self::Contract(_) => ErrorKind::Contract,
            Self::Json(_) => ErrorKind::Json,
            Self::Io { .. } => ErrorKind::Io,
        }
    }
}
