use platenpus_contracts::{
    AcquisitionKind, AssertionState, BatchId, CaptureRecord, ChannelOrder, ChannelPlane,
    CompletionState, Contract, LogicalItemId, PhysicalSide, PlaneRole, ProducerVersion,
    ReceiptStatus, RecordId, RelativeAssetPath, Revision, Sha256Digest, UtcTimestamp,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use crate::ledger::{MANIFEST_FORMAT_VERSION, ManifestRelation};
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
    TornLedgerTail {
        line: usize,
        byte_offset: u64,
    },
    UnparseableEntry {
        line: usize,
    },
    ChainMismatch {
        line: usize,
    },
    OrphanAsset {
        path: String,
    },
    RawDirUnreadable {
        detail: String,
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

#[derive(Debug, Clone)]
pub struct LedgerScan {
    lines: Vec<String>,
    tail: Option<fsx::LedgerTail>,
    terminated: bool,
    length: u64,
}

impl LedgerScan {
    pub fn depth(&self) -> usize {
        self.lines.len()
    }

    pub fn tail(&self) -> Option<&fsx::LedgerTail> {
        self.tail.as_ref()
    }

    pub fn missing_terminator(&self) -> bool {
        !self.terminated && !self.lines.is_empty()
    }

    pub fn torn_tail(&self) -> Option<(usize, u64)> {
        match self.tail() {
            Some(tail) => Some((tail.line, tail.byte_offset)),
            None if self.missing_terminator() => Some((self.depth(), self.length)),
            None => None,
        }
    }

    pub fn parse(&self) -> Result<Vec<LedgerEntry>, CoreError> {
        self.lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                serde_json::from_str::<LedgerEntry>(line).map_err(|source| {
                    CoreError::CorruptLedger {
                        line: index + 1,
                        source,
                    }
                })
            })
            .collect()
    }

    pub fn lines_with_depth(&self) -> impl Iterator<Item = (usize, &str)> {
        self.lines
            .iter()
            .enumerate()
            .map(|(index, line)| (index + 1, line.as_str()))
    }
}

fn scan_ledger(root: &Path) -> Result<LedgerScan, CoreError> {
    let text = fsx::read_ledger_text(&fsx::ledger_path(root))?;
    let mut lines = text.lines;
    let mut tail = text.tail;
    if let Some(fragment) = &tail
        && serde_json::from_str::<LedgerEntry>(&fragment.text).is_ok()
    {
        lines.push(fragment.text.clone());
        tail = None;
    }
    Ok(LedgerScan {
        lines,
        tail,
        terminated: text.terminated,
        length: text.length,
    })
}

fn reject_torn_tail(scan: &LedgerScan) -> Result<(), CoreError> {
    match scan.torn_tail() {
        Some((line, byte_offset)) => Err(CoreError::TornLedgerTail { line, byte_offset }),
        None => Ok(()),
    }
}

pub fn init(root: &Path) -> Result<ArchiveSummary, CoreError> {
    let _lock = fsx::ArchiveLock::acquire(root)?;
    reject_existing(root)?;
    fsx::ensure_root(root)?;
    fsx::write_atomic(&fsx::ledger_path(root), b"")?;
    fsx::write_json_atomic(&fsx::manifest_path(root), &ArchiveManifest::default())?;
    crate::summary::summarize(root, &[])
}

fn reject_existing(root: &Path) -> Result<(), CoreError> {
    let archive = fsx::archive_root(root);
    let listing = match std::fs::read_dir(&archive) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(CoreError::io(&archive, source)),
    };
    let mut names = listing
        .map(|entry| {
            entry
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .map_err(|source| CoreError::io(&archive, source))
        })
        .collect::<Result<Vec<_>, _>>()?;
    names.retain(|name| name != fsx::LOCK_FILE);
    if names
        .iter()
        .any(|name| name == fsx::LEDGER_FILE || name == fsx::MANIFEST_FILE)
    {
        return Err(CoreError::AlreadyInitialized(archive));
    }
    names.sort_unstable();
    match names.first() {
        Some(name) => Err(CoreError::DirtyArchive(archive.join(name))),
        None => Ok(()),
    }
}

pub fn status(root: &Path) -> Result<ArchiveSummary, CoreError> {
    fsx::require_initialized(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let entries = read_verified_chain(root)?;
    crate::summary::summarize(root, &entries)
}

pub fn entries(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    let scan = scan_ledger(root)?;
    reject_torn_tail(&scan)?;
    scan.parse()
}

fn verify_chain(entries: &[LedgerEntry]) -> Result<(), CoreError> {
    let mut previous: Option<Sha256Digest> = None;
    for (index, entry) in entries.iter().enumerate() {
        if !entry.links_to(previous.as_ref())? {
            return Err(CoreError::ChainMismatch { line: index + 1 });
        }
        previous = Some(entry.entry_sha256.clone());
    }
    Ok(())
}

fn read_verified_chain(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    let entries = entries(root)?;
    verify_chain(&entries)?;
    Ok(entries)
}

fn manifest_relation(
    manifest: &ArchiveManifest,
    entries: &[LedgerEntry],
) -> Result<ManifestRelation, CoreError> {
    if manifest.format_version != MANIFEST_FORMAT_VERSION {
        return Err(CoreError::UnsupportedManifestVersion {
            found: manifest.format_version,
            expected: MANIFEST_FORMAT_VERSION,
        });
    }
    Ok(manifest.relation(entries.len(), |index| {
        entries.get(index).map(|entry| &entry.entry_sha256)
    }))
}

fn preflight_manifest(root: &Path, entries: &[LedgerEntry]) -> Result<(), CoreError> {
    let manifest = read_manifest(root)?;
    if manifest_relation(&manifest, entries)? == ManifestRelation::Current {
        return Ok(());
    }
    Err(CoreError::ManifestMismatch {
        manifest_seq: manifest.record_count,
        ledger_seq: entries.len(),
    })
}

fn seal_entry(entries: &[LedgerEntry], record: LedgerRecord) -> Result<LedgerEntry, CoreError> {
    LedgerEntry::seal(
        entries.last().map(|entry| entry.entry_sha256.clone()),
        record,
    )
}

fn append_entry(root: &Path, entry: &LedgerEntry) -> Result<(), CoreError> {
    fsx::append_line(&fsx::ledger_path(root), &serde_json::to_string(entry)?)
}

fn write_manifest(root: &Path, sealed: &[LedgerEntry]) -> Result<(), CoreError> {
    fsx::write_json_atomic(&fsx::manifest_path(root), &ArchiveManifest::of(sealed))
}

pub fn append(root: &Path, record: LedgerRecord) -> Result<LedgerEntry, CoreError> {
    record.validate().map_err(CoreError::Contract)?;
    fsx::require_initialized(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let entries = read_verified_chain(root)?;
    preflight_manifest(root, &entries)?;
    let entry = seal_entry(&entries, record)?;
    append_entry(root, &entry)?;
    let mut sealed = entries;
    sealed.push(entry.clone());
    write_manifest(root, &sealed)?;
    Ok(entry)
}

pub fn read_manifest(root: &Path) -> Result<ArchiveManifest, CoreError> {
    fsx::read_json(&fsx::manifest_path(root))
}

enum ManifestDisposition {
    Current(ArchiveManifest),
    Rebuild,
}

fn manifest_disposition(
    root: &Path,
    entries: &[LedgerEntry],
) -> Result<ManifestDisposition, CoreError> {
    let manifest = match read_manifest(root) {
        Ok(manifest) => manifest,
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManifestDisposition::Rebuild);
        }
        Err(CoreError::Json(_)) => return Ok(ManifestDisposition::Rebuild),
        Err(error) => return Err(error),
    };
    match manifest_relation(&manifest, entries)? {
        ManifestRelation::Current => Ok(ManifestDisposition::Current(manifest)),
        ManifestRelation::Behind => Ok(ManifestDisposition::Rebuild),
        ManifestRelation::Mismatch => Err(CoreError::ManifestMismatch {
            manifest_seq: manifest.record_count,
            ledger_seq: entries.len(),
        }),
    }
}

pub fn repair_manifest(root: &Path) -> Result<ArchiveManifest, CoreError> {
    fsx::require_ledger(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let scan = scan_ledger(root)?;
    let entries = scan.parse()?;
    verify_chain(&entries)?;
    let disposition = manifest_disposition(root, &entries)?;
    match scan.tail() {
        Some(tail) => fsx::truncate_file(&fsx::ledger_path(root), tail.byte_offset)?,
        None if scan.missing_terminator() => fsx::append_bytes(&fsx::ledger_path(root), b"\n")?,
        None => {}
    }
    match disposition {
        ManifestDisposition::Current(manifest) => Ok(manifest),
        ManifestDisposition::Rebuild => {
            let repaired = ArchiveManifest::of(&entries);
            fsx::write_json_atomic(&fsx::manifest_path(root), &repaired)?;
            Ok(repaired)
        }
    }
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
    for entry in &entries {
        if entry.parse()?.id() == &request.capture_id {
            return Err(CoreError::DuplicateCaptureId(request.capture_id.clone()));
        }
    }
    preflight_manifest(root, &entries)?;
    let asset = fsx::archive_root(root).join(relative.as_str());
    let created = fsx::staged_asset(&asset, &bytes, &digest)?;
    let entry = seal_entry(&entries, LedgerRecord::Capture(Box::new(record.clone())))?;
    if let Err(error) = append_entry(root, &entry) {
        if created {
            let _ = fsx::remove_file(&asset);
        }
        return Err(error);
    }
    let mut sealed = entries;
    sealed.push(entry);
    write_manifest(root, &sealed)?;
    Ok(IngestReceipt { record })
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
        pass_index: NonZeroU32::MIN,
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
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let scan = scan_ledger(root)?;
    crate::verify::verify(root, &scan)
}
