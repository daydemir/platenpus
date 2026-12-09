#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod capture;
mod demo;
mod error;
mod fsx;
mod ledger;
mod store;
mod summary;
mod verify;

pub use error::CoreError;
pub use fsx::{archive_root, ledger_path, manifest_path, raw_dir};
pub use ledger::LedgerRecord;
pub use store::{
    ArchiveStore, ArchiveSummary, IngestReceipt, IngestRequest, VerificationIssue,
    VerificationReport,
};
pub use summary::{raw_files, summarize};
