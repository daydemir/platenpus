#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod error;
mod fsx;
mod ledger;
mod store;
mod verify;

pub use error::{AssetFault, AssetIssue, CoreError, ErrorDetail, ErrorKind};
pub use ledger::{ArchiveManifest, LedgerEntry, LedgerRecord};
pub use store::{
    ArchiveSummary, Attachment, IngestRequest, LedgerRepair, LedgerState, RepairReceipt,
    SealedReceipt, SidecarDir, append, entries, ingest_file, init, ledger_state, records,
    repair_manifest, require, status, verify,
};
pub use verify::{
    ArchiveIssue, IoErrorKind, IssueKind, UnreadableCause, VerificationIssue, VerificationReport,
};
