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
    ArchiveSummary, IngestReceipt, IngestRequest, LedgerRepair, RepairReceipt, append, entries,
    ingest_file, init, read_manifest, repair_manifest, status, verify,
};
pub use verify::{ArchiveIssue, IssueKind, VerificationIssue, VerificationReport};
