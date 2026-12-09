#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod error;
mod fsx;
mod ledger;
mod store;
mod summary;
mod verify;

pub use error::CoreError;
pub use ledger::{ArchiveManifest, LedgerEntry, LedgerRecord};
pub use store::{
    ArchiveIssue, ArchiveSummary, IngestReceipt, IngestRequest, IssueKind, VerificationIssue,
    VerificationReport, append, entries, ingest_file, init, read_manifest, repair_manifest, status,
    verify,
};
pub use summary::summarize;
