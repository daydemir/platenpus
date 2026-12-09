#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod error;
mod fsx;
mod ledger;
mod store;
mod verify;

pub use error::{CoreError, ErrorKind};
pub use ledger::{ArchiveManifest, CaptureReference, LedgerEntry, LedgerRecord, PlaneMatcher};
pub use store::{
    ArchiveSummary, IngestReceipt, IngestRequest, LedgerRepair, RepairReceipt, append, entries,
    ingest_file, init, repair_manifest, status, verify,
};
pub use verify::{ArchiveIssue, IssueKind, VerificationIssue, VerificationReport};
