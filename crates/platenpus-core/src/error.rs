use platenpus_contracts::{ContractError, RelativeAssetPath};
use serde::Serialize;
use std::path::PathBuf;

use crate::fsx::AssetConflict;
use crate::verify::{ArchiveIssue, VerificationIssue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    NotInitialized,
    AlreadyInitialized,
    DirtyArchive,
    LockMissing,
    Archive,
    Invariant,
    Asset,
    UnknownContract,
    NonUtf8Path,
    OffsetOutOfRange,
    Contract,
    Json,
    Io,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssetFault {
    Missing,
    NotRegularFile,
    Unreadable,
    HashMismatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AssetIssue {
    pub path: RelativeAssetPath,
    pub fault: AssetFault,
}

impl AssetIssue {
    pub fn of(path: RelativeAssetPath, conflict: AssetConflict) -> Self {
        Self {
            path,
            fault: match conflict {
                AssetConflict::Missing => AssetFault::Missing,
                AssetConflict::NotRegularFile => AssetFault::NotRegularFile,
                AssetConflict::Unreadable { .. } => AssetFault::Unreadable,
                AssetConflict::HashMismatch { .. } => AssetFault::HashMismatch,
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("archive not initialized at {0}")]
    NotInitialized(PathBuf),
    #[error("archive already initialized at {0}")]
    AlreadyInitialized(PathBuf),
    #[error("archive directory is not empty: {0}")]
    DirtyArchive(PathBuf),
    #[error("archive is missing its lock file at {0}")]
    LockMissing(PathBuf),
    #[error("archive integrity failure: {0}")]
    Archive(ArchiveIssue),
    #[error("record would break a verified archive invariant: {0}")]
    Invariant(VerificationIssue),
    #[error("stored asset {0:?}")]
    Asset(AssetIssue),
    #[error("unknown archived contract: {0}")]
    UnknownContract(String),
    #[error("path is not valid UTF-8: {0}")]
    NonUtf8Path(PathBuf),
    #[error("byte offset {offset} is beyond the {length} bytes of {path}")]
    OffsetOutOfRange {
        path: PathBuf,
        offset: u64,
        length: u64,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorDetail<'a> {
    Issue(&'a VerificationIssue),
    AssetIssue(&'a AssetIssue),
    ArchiveIssue(&'a ArchiveIssue),
    Contract(&'a ContractError),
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
            Self::LockMissing(_) => ErrorKind::LockMissing,
            Self::Archive(_) => ErrorKind::Archive,
            Self::Invariant(_) => ErrorKind::Invariant,
            Self::Asset(_) => ErrorKind::Asset,
            Self::UnknownContract(_) => ErrorKind::UnknownContract,
            Self::NonUtf8Path(_) => ErrorKind::NonUtf8Path,
            Self::OffsetOutOfRange { .. } => ErrorKind::OffsetOutOfRange,
            Self::Contract(_) => ErrorKind::Contract,
            Self::Json(_) => ErrorKind::Json,
            Self::Io { .. } => ErrorKind::Io,
        }
    }

    pub const fn detail(&self) -> Option<ErrorDetail<'_>> {
        match self {
            Self::Invariant(issue) => Some(ErrorDetail::Issue(issue)),
            Self::Asset(issue) => Some(ErrorDetail::AssetIssue(issue)),
            Self::Archive(issue) => Some(ErrorDetail::ArchiveIssue(issue)),
            Self::Contract(error) => Some(ErrorDetail::Contract(error)),
            _ => None,
        }
    }
}
