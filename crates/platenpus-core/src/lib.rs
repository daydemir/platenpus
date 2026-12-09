#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod error;
mod fsx;
mod ledger;
mod store;
mod verify;

pub use error::{CoreError, ErrorKind};
pub use fsx::AssetDir;
pub use ledger::{ArchiveManifest, LedgerEntry, LedgerRecord};
pub use store::{
    ArchiveSummary, IngestRequest, LedgerRepair, RepairReceipt, SealedReceipt, SidecarDir, append,
    entries, ingest_file, init, records, repair_manifest, stage_sidecar, status, verify,
};
pub use verify::{
    ArchiveIssue, IoErrorKind, IssueKind, UnreadableCause, VerificationIssue, VerificationReport,
};
