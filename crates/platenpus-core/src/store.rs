use platenpus_contracts::{
    AcquisitionKind, AssertionState, BatchId, CaptureRecord, ChannelOrder, ChannelPlane,
    CompletionState, Contract, LogicalItemId, PhysicalSide, PlaneRole, ProducerVersion,
    ReceiptStatus, RecordId, RelativeAssetPath, Revision, Sha256Digest, UtcTimestamp,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{ArchiveManifest, CoreError, LedgerEntry, LedgerRecord, fsx};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestRequest {
    pub source_path: PathBuf,
    pub capture_id: RecordId,
    pub batch_id: BatchId,
    pub side: PhysicalSide,
    pub captured_at_utc: UtcTimestamp,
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
    pub evaluation_runs: usize,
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
    AssetUnreadable {
        path: RelativeAssetPath,
        detail: String,
    },
    AssetHashMismatch {
        path: RelativeAssetPath,
        found: Sha256Digest,
    },
    OrphanAsset {
        path: RelativeAssetPath,
    },
    NonMonotonicRevision {
        revisions: Vec<u32>,
    },
    DanglingSupersedes {
        previous: u32,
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
    BlankBackNotRecorded,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArchiveIssue {
    ManifestMissing,
    ManifestUnreadable {
        detail: String,
    },
    ManifestVersionUnsupported {
        found: u32,
        expected: u32,
    },
    ManifestBehindLedger {
        manifest_seq: usize,
        ledger_seq: usize,
    },
    ManifestMismatch {
        expected_head: Option<Sha256Digest>,
        found_head: Option<Sha256Digest>,
        expected_count: usize,
        found_count: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VerificationReport {
    pub ok: bool,
    pub records_checked: usize,
    pub assets_checked: usize,
    pub logical_items_checked: usize,
    pub archive_issues: Vec<ArchiveIssue>,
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
    let _lock = fsx::ArchiveLock::acquire(root)?;
    fsx::write_atomic(&fsx::ledger_path(root), b"")?;
    fsx::write_json_atomic(&fsx::manifest_path(root), &ArchiveManifest::default())?;
    status(root)
}

fn reject_existing(root: &Path) -> Result<(), CoreError> {
    let archive = fsx::archive_root(root);
    let mut entries = match std::fs::read_dir(&archive) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(CoreError::io(&archive, source)),
    };
    let Some(entry) = entries.next() else {
        return Ok(());
    };
    let name = entry
        .map_err(|source| CoreError::io(&archive, source))?
        .file_name();
    if matches!(name.to_str(), Some(fsx::LEDGER_FILE | fsx::MANIFEST_FILE)) {
        Err(CoreError::AlreadyInitialized(archive))
    } else {
        Err(CoreError::DirtyArchive(archive.join(name)))
    }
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

fn read_verified_chain(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    let entries = entries(root)?;
    let mut previous: Option<Sha256Digest> = None;
    for entry in &entries {
        entry.verify_chain_link(previous.as_ref())?;
        previous = Some(entry.entry_sha256.clone());
    }
    Ok(entries)
}

fn seal_locked(
    root: &Path,
    record: LedgerRecord,
    entries: &[LedgerEntry],
) -> Result<LedgerEntry, CoreError> {
    let entry = LedgerEntry::seal(
        entries.last().map(|entry| entry.entry_sha256.clone()),
        record,
    )?;
    fsx::append_line(&fsx::ledger_path(root), &serde_json::to_string(&entry)?)?;
    let mut sealed = entries.to_vec();
    sealed.push(entry.clone());
    fsx::write_json_atomic(&fsx::manifest_path(root), &ArchiveManifest::of(&sealed))?;
    Ok(entry)
}

pub fn append(root: &Path, record: LedgerRecord) -> Result<LedgerEntry, CoreError> {
    record.validate().map_err(CoreError::Contract)?;
    fsx::require_initialized(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let entries = read_verified_chain(root)?;
    seal_locked(root, record, &entries)
}

pub fn read_manifest(root: &Path) -> Result<ArchiveManifest, CoreError> {
    fsx::read_json(&fsx::manifest_path(root))
}

pub fn repair_manifest(root: &Path) -> Result<ArchiveManifest, CoreError> {
    fsx::require_ledger(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let entries = read_verified_chain(root)?;
    let repaired = ArchiveManifest::of(&entries);
    let current = read_manifest(root).ok();
    if current.as_ref() == Some(&repaired) {
        return Ok(repaired);
    }
    fsx::write_json_atomic(&fsx::manifest_path(root), &repaired)?;
    Ok(repaired)
}

pub fn ingest_file(root: &Path, request: IngestRequest) -> Result<IngestReceipt, CoreError> {
    fsx::require_initialized(root)?;
    let bytes = fsx::read_bytes(&request.source_path)?;
    let digest = fsx::hash_bytes(&bytes)?;
    let (original_filename, extension) = file_parts(&request.source_path)?;
    let relative = fsx::raw_asset_path(&digest, &extension)?;
    let record = capture_record(&request, &relative, &digest, &original_filename)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let entries = read_verified_chain(root)?;
    if entries
        .iter()
        .filter_map(|entry| entry.parse().ok())
        .any(|entry| entry.id() == &request.capture_id)
    {
        return Err(CoreError::DuplicateCaptureId(request.capture_id.clone()));
    }
    let asset = fsx::archive_root(root).join(relative.as_str());
    let created = fsx::staged_asset(&asset, &bytes, &digest)?;
    if let Err(error) = seal_locked(
        root,
        LedgerRecord::Capture(Box::new(record.clone())),
        &entries,
    ) {
        if created {
            fsx::remove_file(&asset)?;
        }
        return Err(error);
    }
    Ok(IngestReceipt {
        capture_id: request.capture_id,
        path: relative,
        original_filename,
        sha256: digest,
        record,
    })
}

fn file_parts(source: &Path) -> Result<(String, String), CoreError> {
    let name = source
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| CoreError::NonUtf8Path(source.to_path_buf()))?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .filter(|ext| !ext.is_empty() && ext.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .ok_or_else(|| CoreError::MissingFileExtension(source.to_path_buf()))?;
    Ok((name.to_owned(), extension.to_owned()))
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
    fsx::require_ledger(root)?;
    let entries = entries(root)?;
    Ok(crate::verify::verify(root, &entries))
}
