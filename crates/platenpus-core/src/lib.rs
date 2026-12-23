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
pub use fsx::{hash_bytes, hash_file};
pub use ledger::{ArchiveManifest, LedgerEntry, LedgerRecord};
pub use store::{
    ArchiveSummary, Attachment, AttachmentSource, CaptureAsset, HardwareIngestRequest,
    HardwareIrPlane, IngestRequest, LedgerRepair, RepairReceipt, SealedReceipt, SidecarDir, append,
    append_at, append_batch, append_batch_at, archived_digests, back_geometry_heads, capture_asset,
    entries, geometry_head, geometry_heads, ingest_file, ingest_hardware_capture, init,
    ledger_head, read_capture_plane, read_sidecar, records, repair_manifest, status, verify,
};
pub use verify::{ArchiveIssue, IssueKind, VerificationIssue, VerificationReport};
