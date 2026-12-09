use platenpus_contracts::{
    AcquisitionKind, AssertionState, BatchId, CaptureRecord, ChannelOrder, ChannelPlane,
    CompletionState, Contract, LogicalItemId, PhysicalSide, PlaneRole, ProducerVersion,
    ReceiptStatus, RecordId, RelativeAssetPath, Revision, Sha256Digest,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

use crate::{ArchiveManifest, CoreError, LedgerEntry, LedgerRecord, fsx};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestRequest {
    pub source_path: PathBuf,
    pub capture_id: RecordId,
    pub batch_id: BatchId,
    pub side: PhysicalSide,
    pub captured_at_utc: OffsetDateTime,
    pub producer_version: ProducerVersion,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IngestReceipt {
    pub capture_id: RecordId,
    pub path: RelativeAssetPath,
    pub original_filename: String,
    pub sha256: Sha256Digest,
    pub record: CaptureRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchiveSummary {
    pub archive_root: PathBuf,
    pub capture_count: usize,
    pub logical_item_count: usize,
    pub logical_item_ids: Vec<LogicalItemId>,
    pub assertions_by_state: BTreeMap<AssertionState, usize>,
    pub export_receipts_by_status: BTreeMap<ReceiptStatus, usize>,
    pub geometry_revisions_by_item: BTreeMap<LogicalItemId, Vec<u32>>,
    pub preserved_blank_backs: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VerificationIssue {
    pub record_id: RecordId,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IssueKind {
    DuplicateId,
    InvalidContract(platenpus_contracts::ContractError),
    AssetMissing {
        path: RelativeAssetPath,
    },
    AssetHashMismatch {
        path: RelativeAssetPath,
        found: Sha256Digest,
    },
    NonMonotonicRevision {
        revisions: Vec<u32>,
    },
    DanglingCapture {
        capture_id: RecordId,
    },
    CaptureHashMismatch {
        capture_id: RecordId,
        found: Sha256Digest,
    },
    DuplicateReconciledExport {
        attempt_id: String,
    },
    ChainMismatch {
        entry_sha256: Sha256Digest,
    },
    ManifestMismatch {
        expected_head: Option<Sha256Digest>,
        found_head: Option<Sha256Digest>,
        expected_count: usize,
        found_count: usize,
    },
    BlankBackNotPreserved,
    ManifestMissing,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VerificationReport {
    pub ok: bool,
    pub records_checked: usize,
    pub assets_checked: usize,
    pub logical_items_checked: usize,
    pub archive_issues: Vec<IssueKind>,
    pub issues: Vec<VerificationIssue>,
}

impl VerificationIssue {
    pub fn new(record_id: impl Into<RecordId>, kind: IssueKind) -> Self {
        Self {
            record_id: record_id.into(),
            kind,
        }
    }
}

pub fn init(root: &Path) -> Result<ArchiveSummary, CoreError> {
    reject_existing(root)?;
    fsx::ensure_root(root)?;
    fsx::write_atomic(&fsx::ledger_path(root), b"")?;
    fsx::write_json(&fsx::manifest_path(root), &ArchiveManifest::default())?;
    status(root)
}

fn reject_existing(root: &Path) -> Result<(), CoreError> {
    let archive = fsx::archive_root(root);
    let entries = match std::fs::read_dir(&archive) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(());
        }
        Err(source) => return Err(CoreError::io(&archive, source)),
    };
    for entry in entries {
        let entry = entry.map_err(|source| CoreError::io(&archive, source))?;
        let known = matches!(
            entry.file_name().to_str(),
            Some(fsx::LEDGER_FILE | fsx::MANIFEST_FILE | fsx::RAW_DIR)
        );
        if !known {
            return Err(CoreError::DirtyArchive(entry.path()));
        }
    }
    if fsx::manifest_path(root).is_file() {
        return Err(CoreError::AlreadyInitialized(archive));
    }
    Ok(())
}

pub fn status(root: &Path) -> Result<ArchiveSummary, CoreError> {
    fsx::require_initialized(root)?;
    Ok(crate::summary::summarize(root, &entries(root)?))
}

pub fn entries(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    fsx::read_lines(&fsx::ledger_path(root))?
        .iter()
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_str::<LedgerEntry>(line).map_err(|source| CoreError::CorruptLedger {
                line: index + 1,
                source,
            })
        })
        .collect()
}

pub fn read_manifest(root: &Path) -> Result<ArchiveManifest, CoreError> {
    fsx::read_json(&fsx::manifest_path(root))
}

pub fn append(
    root: &Path,
    entries: &mut Vec<LedgerEntry>,
    record: LedgerRecord,
) -> Result<(), CoreError> {
    record.validate().map_err(CoreError::Contract)?;
    let entry = LedgerEntry::seal(
        entries.last().map(|entry| entry.entry_sha256.clone()),
        record,
    )?;
    fsx::append_line(&fsx::ledger_path(root), &serde_json::to_string(&entry)?)?;
    entries.push(entry);
    fsx::write_json(&fsx::manifest_path(root), &ArchiveManifest::of(entries))?;
    Ok(())
}

pub fn ingest_file(root: &Path, request: IngestRequest) -> Result<IngestReceipt, CoreError> {
    fsx::require_initialized(root)?;
    let existing = entries(root)?;
    if existing
        .iter()
        .any(|entry| entry.record.token() == &request.capture_id)
    {
        return Err(CoreError::DuplicateCaptureId(
            request.capture_id.as_str().to_owned(),
        ));
    }
    let bytes = std::fs::read(&request.source_path)
        .map_err(|source| CoreError::io(&request.source_path, source))?;
    let digest = fsx::hash_bytes(&bytes)?;
    let (original_filename, extension) = file_parts(&request.source_path)?;
    let relative = fsx::raw_asset_path(&digest, &extension)?;
    let record = capture_record(&request, &relative, &digest, &original_filename)?;
    record.validate()?;
    fsx::write_immutable(&fsx::archive_root(root).join(relative.as_str()), &bytes)?;
    append(
        root,
        &mut existing.clone(),
        LedgerRecord::Capture(Box::new(record.clone())),
    )?;
    Ok(IngestReceipt {
        capture_id: request.capture_id,
        path: relative,
        original_filename,
        sha256: digest,
        record,
    })
}

fn file_parts(source: &Path) -> Result<(String, String), CoreError> {
    let invalid = || CoreError::NonUtf8Path(source.to_path_buf());
    let name = source
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(invalid)?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .filter(|ext| !ext.is_empty() && ext.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .ok_or_else(invalid)?;
    (name.len() > extension.len() + 1)
        .then(|| (name.to_owned(), extension.to_owned()))
        .ok_or_else(invalid)
}

fn capture_record(
    request: &IngestRequest,
    relative: &RelativeAssetPath,
    digest: &Sha256Digest,
    original_filename: &str,
) -> Result<CaptureRecord, CoreError> {
    let record = CaptureRecord {
        schema_version: Contract::CaptureV1,
        id: request.capture_id.clone(),
        revision: Revision::new(1)?,
        producer_version: request.producer_version.clone(),
        batch_id: request.batch_id.clone(),
        physical_side: request.side,
        pass_index: 1,
        acquisition_kind: AcquisitionKind::FileIngest,
        device: None,
        backend: None,
        requested_settings: None,
        actual_settings: None,
        dimensions_px: None,
        effective_bit_depth: None,
        container_bit_depth: None,
        transfer_function: None,
        icc_profile_ref: None,
        black_level_ref: None,
        white_level_ref: None,
        channel_planes: vec![ChannelPlane {
            role: PlaneRole::RawOriginal,
            channel_order: ChannelOrder::Unknown,
            path: relative.clone(),
            original_filename: original_filename.to_owned(),
            sha256: digest.clone(),
            original_raw_sha256: digest.clone(),
        }],
        completion_state: CompletionState::Completed,
        captured_at_utc: request.captured_at_utc,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

pub fn verify(root: &Path) -> Result<VerificationReport, CoreError> {
    fsx::require_initialized(root)?;
    let entries = entries(root)?;
    Ok(crate::verify::verify(root, &entries))
}
