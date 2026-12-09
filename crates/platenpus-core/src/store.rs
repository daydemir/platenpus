use platenpus_contracts::{
    AcquisitionKind, AssertionState, BatchId, CaptureRecord, ChannelOrder, ChannelPlane,
    CompletionState, Contract, LogicalItemId, PhysicalSide, PlaneRole, ProducerVersion,
    ReceiptStatus, RecordId, RelativeAssetPath, Revision, Sha256Digest, UtcTimestamp,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use crate::ledger::{ArchiveManifest, Chain, LedgerEntry, LedgerRecord, read_chain};
use crate::verify::{ArchiveIssue, IssueKind, LogicalAudit};
use crate::{CoreError, VerificationReport, fsx};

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
    pub entry_sha256: Sha256Digest,
    pub sequence: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchiveSummary {
    pub archive_root: PathBuf,
    pub capture_count: usize,
    pub logical_item_count: usize,
    pub logical_item_ids: Vec<LogicalItemId>,
    pub assertions_by_state: BTreeMap<AssertionState, usize>,
    pub export_receipts_by_status: BTreeMap<ReceiptStatus, usize>,
    pub geometry_revisions_by_item: BTreeMap<LogicalItemId, Vec<Revision>>,
    pub preserved_blank_backs: usize,
    pub evaluation_runs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LedgerRepair {
    None,
    Truncated {
        byte_offset: u64,
        bytes: u64,
        quarantined_path: RelativeAssetPath,
    },
    Terminated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepairReceipt {
    pub manifest: ArchiveManifest,
    pub ledger_action: LedgerRepair,
    pub quarantined_assets: Vec<RelativeAssetPath>,
}

pub fn init(root: &Path) -> Result<ArchiveSummary, CoreError> {
    let _lock = fsx::ArchiveLock::acquire(root)?;
    reject_existing(root)?;
    fsx::ensure_root(root)?;
    fsx::write_atomic(&fsx::ledger_path(root), b"")?;
    fsx::write_json_atomic(&fsx::manifest_path(root), &ArchiveManifest::default())?;
    Ok(ArchiveSummary {
        archive_root: fsx::archive_root(root),
        capture_count: 0,
        logical_item_count: 0,
        logical_item_ids: Vec::new(),
        assertions_by_state: BTreeMap::new(),
        export_receipts_by_status: BTreeMap::new(),
        geometry_revisions_by_item: BTreeMap::new(),
        preserved_blank_backs: 0,
        evaluation_runs: 0,
    })
}

fn reject_existing(root: &Path) -> Result<(), CoreError> {
    let archive = fsx::archive_root(root);
    let listing = match std::fs::read_dir(&archive) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(CoreError::io(&archive, source)),
    };
    let mut names = listing
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| CoreError::io(&archive, source))?;
    names.retain(|path| path.file_name().is_some_and(|name| name != fsx::LOCK_FILE));
    if names.iter().any(|path| {
        path.file_name()
            .is_some_and(|name| name == fsx::LEDGER_FILE || name == fsx::MANIFEST_FILE)
    }) {
        return Err(CoreError::AlreadyInitialized(archive));
    }
    names.sort();
    match names.into_iter().next() {
        Some(path) => Err(CoreError::DirtyArchive(path)),
        None => Ok(()),
    }
}

pub fn status(root: &Path) -> Result<ArchiveSummary, CoreError> {
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = preflighted(root)?;
    summarise(root, &chain)
}

fn summarise(root: &Path, chain: &Chain) -> Result<ArchiveSummary, CoreError> {
    let audit = audited(chain)?;
    Ok(ArchiveSummary {
        archive_root: fsx::archive_root(root),
        capture_count: audit.capture_count(),
        logical_item_count: audit.item_count(),
        logical_item_ids: audit.logical_item_ids(),
        assertions_by_state: audit.assertions_by_state(),
        export_receipts_by_status: audit.receipts_by_status(),
        geometry_revisions_by_item: audit.geometry_revisions(),
        preserved_blank_backs: audit.preserved_blank_backs(),
        evaluation_runs: audit.evaluation_runs(),
    })
}

fn audited(chain: &Chain) -> Result<LogicalAudit, CoreError> {
    let mut audit = LogicalAudit::default();
    for record in chain.records()? {
        audit.observe(&record);
    }
    Ok(audit)
}

pub fn entries(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    preflighted(root).map(|chain| chain.entries().cloned().collect())
}

fn preflighted(root: &Path) -> Result<Chain, CoreError> {
    let chain = read_chain(root)?;
    preflight(&chain)?;
    Ok(chain)
}

fn preflight(chain: &Chain) -> Result<(), CoreError> {
    if let Some(issue) = chain.damage().into_iter().next() {
        return Err(CoreError::Archive(issue));
    }
    match chain.manifest_issue(true) {
        None => Ok(()),
        Some(issue) => Err(CoreError::Archive(issue)),
    }
}

fn require_repairable(chain: &Chain) -> Result<(), CoreError> {
    match chain.manifest_issue(true) {
        None => Ok(()),
        Some(
            ArchiveIssue::ManifestBehindLedger { .. }
            | ArchiveIssue::ManifestMissing
            | ArchiveIssue::ManifestUnreadable { .. },
        ) => Ok(()),
        Some(issue) => Err(CoreError::Archive(issue)),
    }
}

pub fn append(root: &Path, record: LedgerRecord) -> Result<LedgerEntry, CoreError> {
    let record = record.validated().map_err(CoreError::Contract)?;
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = preflighted(root)?;
    admit(&chain, &record)?;
    check_capture_assets(root, &record)?;
    commit_locked(root, &chain, record)
}

fn commit_locked(
    root: &Path,
    chain: &Chain,
    record: LedgerRecord,
) -> Result<LedgerEntry, CoreError> {
    let entry = LedgerEntry::seal(chain.hashes().last().cloned(), record)?;
    fsx::append_line(&fsx::ledger_path(root), &serde_json::to_string(&entry)?)?;
    let mut sealed = chain.hashes();
    sealed.push(entry.entry_sha256.clone());
    fsx::write_json_atomic(
        &fsx::manifest_path(root),
        &ArchiveManifest::from_hashes(&sealed),
    )?;
    Ok(entry)
}

fn admit(chain: &Chain, record: &LedgerRecord) -> Result<(), CoreError> {
    let mut audit = audited(chain)?;
    let mut issues = audit.observe(record);
    issues.extend(audit.final_issues());
    match issues.into_iter().next() {
        None => Ok(()),
        Some(issue) => Err(CoreError::Invariant(issue.kind)),
    }
}

fn check_capture_assets(root: &Path, record: &LedgerRecord) -> Result<(), CoreError> {
    let issue = match record {
        LedgerRecord::Capture(capture) => crate::verify::capture_assets_issue(root, capture),
        _ => None,
    };
    match issue {
        None => Ok(()),
        Some(issue) => Err(CoreError::Invariant(issue)),
    }
}

pub fn repair_manifest(root: &Path) -> Result<RepairReceipt, CoreError> {
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    require_repairable(&chain)?;
    let ledger_action = repair_ledger(root, &chain)?;
    let chain = read_chain(root)?;
    assert_repaired(&chain)?;
    let records = chain.records()?;
    for record in &records {
        record.validate().map_err(CoreError::Contract)?;
    }
    let manifest = ArchiveManifest::from_hashes(&chain.hashes());
    fsx::write_json_atomic(&fsx::manifest_path(root), &manifest)?;
    let quarantined_assets = quarantine_orphans(root, &crate::verify::referenced_paths(&records))?;
    Ok(RepairReceipt {
        manifest,
        ledger_action,
        quarantined_assets,
    })
}

fn repair_ledger(root: &Path, chain: &Chain) -> Result<LedgerRepair, CoreError> {
    let damage = chain.damage();
    let byte_offset = match damage.as_slice() {
        [] => return Ok(LedgerRepair::None),
        [ArchiveIssue::UnterminatedLedgerTail { .. }] => {
            fsx::append_bytes(&fsx::ledger_path(root), b"\n")?;
            return Ok(LedgerRepair::Terminated);
        }
        [ArchiveIssue::TornLedgerTail { byte_offset, .. }] => *byte_offset,
        [issue, ..] => return Err(CoreError::Archive(issue.clone())),
    };
    let tail = fsx::read_tail(&fsx::ledger_path(root), byte_offset)?;
    let name = format!("ledger-tail-{byte_offset}.bin");
    let written = fsx::write_new(&fsx::quarantine_dir(root), &name, &tail)?;
    fsx::truncate_file(&fsx::ledger_path(root), byte_offset)?;
    let file_name = fsx::file_name_str(&written)?;
    Ok(LedgerRepair::Truncated {
        byte_offset,
        bytes: tail.len() as u64,
        quarantined_path: quarantine_relative(file_name)?,
    })
}

fn quarantine_relative(name: &str) -> Result<RelativeAssetPath, CoreError> {
    RelativeAssetPath::new(format!("{}/{name}", fsx::QUARANTINE_DIR)).map_err(CoreError::Contract)
}

fn assert_repaired(chain: &Chain) -> Result<(), CoreError> {
    match chain.damage().first() {
        None => Ok(()),
        Some(issue) => Err(CoreError::Archive(issue.clone())),
    }
}

fn quarantine_orphans(
    root: &Path,
    references: &BTreeSet<RelativeAssetPath>,
) -> Result<Vec<RelativeAssetPath>, CoreError> {
    let found = crate::verify::orphans(root, references)?;
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let quarantine = fsx::quarantine_dir(root);
    fsx::ensure_dir(&quarantine)?;
    let mut quarantined = Vec::with_capacity(found.len());
    for relative in &found {
        let source = fsx::archive_root(root).join(relative.as_str());
        let moved = fsx::move_new(&source, &quarantine)?;
        quarantined.push(quarantine_relative(fsx::file_name_str(&moved)?)?);
    }
    fsx::sync_dir(&quarantine)?;
    fsx::sync_dir(&fsx::raw_dir(root))?;
    Ok(quarantined)
}

pub fn ingest_file(root: &Path, request: IngestRequest) -> Result<IngestReceipt, CoreError> {
    fsx::require(root)?;
    let (original_filename, extension) = file_parts(&request.source_path)?;
    let digest = fsx::hash_file(&request.source_path)?;
    let relative = fsx::raw_asset_path(&digest, &extension)?;
    let record = capture_record(&request, &relative, &digest, &original_filename)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = preflighted(root)?;
    if let Some(receipt) = settled_capture(root, &chain, &record)? {
        return Ok(receipt);
    }
    admit(&chain, &LedgerRecord::Capture(Box::new(record.clone())))?;
    let asset = fsx::archive_root(root).join(relative.as_str());
    fsx::staged_asset(&asset, &request.source_path, &digest)?;
    let entry = commit_locked(
        root,
        &chain,
        LedgerRecord::Capture(Box::new(record.clone())),
    )?;
    Ok(IngestReceipt {
        record,
        entry_sha256: entry.entry_sha256,
        sequence: chain.hashes().len() + 1,
    })
}

fn settled_capture(
    root: &Path,
    chain: &Chain,
    record: &CaptureRecord,
) -> Result<Option<IngestReceipt>, CoreError> {
    let settled = chain.entries().zip(chain.records()?).enumerate().find_map(
        |(position, (entry, existing))| match existing {
            LedgerRecord::Capture(prior) if prior.id == record.id => {
                Some((position, prior, entry.entry_sha256.clone()))
            }
            _ => None,
        },
    );
    let Some((position, prior, entry_sha256)) = settled else {
        return Ok(None);
    };
    prior.validate().map_err(CoreError::Contract)?;
    if !same_capture(&prior, record) {
        return Err(CoreError::Invariant(IssueKind::DuplicateId));
    }
    if let Some(issue) = crate::verify::capture_assets_issue(root, &prior) {
        return Err(CoreError::Invariant(issue));
    }
    Ok(Some(IngestReceipt {
        record: *prior,
        entry_sha256,
        sequence: position + 1,
    }))
}

fn same_capture(prior: &CaptureRecord, record: &CaptureRecord) -> bool {
    let planes = |capture: &CaptureRecord| {
        capture
            .channel_planes
            .iter()
            .map(|plane| {
                (
                    plane.role,
                    plane.path.clone(),
                    plane.original_filename.clone(),
                    plane.sha256.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    prior.acquisition_kind == record.acquisition_kind
        && prior.batch_id == record.batch_id
        && prior.physical_side == record.physical_side
        && prior.captured_at_utc == record.captured_at_utc
        && planes(prior) == planes(record)
}

fn file_parts(source: &Path) -> Result<(String, String), CoreError> {
    let name = fsx::file_name_str(source)?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .filter(|ext| !ext.is_empty() && ext.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .ok_or_else(|| CoreError::MissingFileExtension(source.to_path_buf()))?;
    Ok((name.to_owned(), extension.to_ascii_lowercase()))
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

pub fn verify(root: &Path, anchor: Option<Sha256Digest>) -> Result<VerificationReport, CoreError> {
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    crate::verify::verify(root, &chain, anchor)
}
