use platenpus_contracts::ContractError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::verify::{ArchiveIssue, IssueKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    NotInitialized,
    AlreadyInitialized,
    DirtyArchive,
    CorruptAsset,
    Archive,
    Invariant,
    UnknownContract,
    MissingFileExtension,
    NonUtf8Path,
    OffsetOutOfRange,
    Contract,
    Json,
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
    #[error("archive integrity failure: {0}")]
    Archive(ArchiveIssue),
    #[error("record would break a verified archive invariant: {0}")]
    Invariant(IssueKind),
    #[error("unknown archived contract: {0}")]
    UnknownContract(String),
    #[error("source file has no usable extension: {0}")]
    MissingFileExtension(PathBuf),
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
            Self::Archive(_) => ErrorKind::Archive,
            Self::Invariant(_) => ErrorKind::Invariant,
            Self::UnknownContract(_) => ErrorKind::UnknownContract,
            Self::MissingFileExtension(_) => ErrorKind::MissingFileExtension,
            Self::NonUtf8Path(_) => ErrorKind::NonUtf8Path,
            Self::OffsetOutOfRange { .. } => ErrorKind::OffsetOutOfRange,
            Self::Contract(_) => ErrorKind::Contract,
            Self::Json(_) => ErrorKind::Json,
            Self::Io { .. } => ErrorKind::Io,
        }
    }

    pub const fn issue(&self) -> Option<&IssueKind> {
        match self {
            Self::Invariant(issue) => Some(issue),
            _ => None,
        }
    }

    pub const fn archive_issue(&self) -> Option<&ArchiveIssue> {
        match self {
            Self::Archive(issue) => Some(issue),
            _ => None,
        }
    }
}
