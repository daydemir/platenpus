#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod error;
mod fsx;
mod ledger;
mod scan;
mod store;
mod verify;

pub use error::{
    AssetFault, AssetIssue, CoreError, ErrorDetail, ErrorKind, IoErrorKind, UnreadableCause,
};
pub use ledger::{ArchiveManifest, LedgerEntry, LedgerRecord};
pub use store::{
    ArchiveSummary, Attachment, IngestRequest, LedgerRepair, RepairReceipt, SealedReceipt,
    SidecarDir, append, entries, ingest_file, init, repair_manifest, status, verify,
};
pub use verify::{ArchiveIssue, IssueKind, VerificationIssue, VerificationReport};
