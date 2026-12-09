use platenpus_contracts::{
    AcquisitionKind, AssertionState, AssetDigestRef, BatchId, CaptureRecord, ChannelOrder,
    ChannelPlane, CompletionState, Contract, LogicalItemId, NonBlankText, PhysicalSide, PlaneRole,
    ProducerVersion, ReceiptStatus, RecordId, RelativeAssetPath, Revision, Sha256Digest,
    UtcTimestamp,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use crate::ledger::{ArchiveManifest, Chain, LedgerEntry, LedgerRecord, ManifestState, read_chain};
use crate::verify::{ArchiveIssue, IssueKind, LogicalAudit, VerificationIssue};
use crate::{CoreError, VerificationReport, fsx};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestRequest {
    pub source_path: PathBuf,
    pub icc_profile: Option<PathBuf>,
    pub ir_plane: Option<PathBuf>,
    pub capture_id: RecordId,
    pub batch_id: BatchId,
    pub side: PhysicalSide,
    pub captured_at_utc: UtcTimestamp,
    pub producer_version: ProducerVersion,
}

#[derive(Debug, Clone, Serialize)]
pub struct SealedReceipt {
    pub entry_sha256: Sha256Digest,
    pub sequence: usize,
    pub record: Box<serde_json::value::RawValue>,
}

impl PartialEq for SealedReceipt {
    fn eq(&self, other: &Self) -> bool {
        self.entry_sha256 == other.entry_sha256
            && self.sequence == other.sequence
            && self.record.get() == other.record.get()
    }
}

impl SealedReceipt {
    fn seal(sequence: usize, entry: &LedgerEntry) -> Self {
        Self {
            entry_sha256: entry.entry_sha256().clone(),
            sequence,
            record: entry.record_raw().to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ArchiveSummary {
    pub archive_root: PathBuf,
    pub capture_count: usize,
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
        ..ArchiveSummary::default()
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
    for record in chain.records() {
        record.validate().map_err(CoreError::Contract)?;
        fail_fast(audit.observe(record))?;
    }
    fail_fast(audit.final_issues())?;
    Ok(audit)
}

fn fail_fast(issues: Vec<VerificationIssue>) -> Result<(), CoreError> {
    match issues.into_iter().next() {
        None => Ok(()),
        Some(issue) => Err(CoreError::Invariant(issue.kind)),
    }
}

pub fn entries(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    preflighted(root).map(|chain| chain.entries().cloned().collect())
}

pub fn records(root: &Path) -> Result<Vec<LedgerRecord>, CoreError> {
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    preflighted(root).map(|chain| chain.records().into_iter().cloned().collect())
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

pub fn append(root: &Path, record: LedgerRecord) -> Result<SealedReceipt, CoreError> {
    let record = record.validated().map_err(CoreError::Contract)?;
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = preflighted(root)?;
    if let LedgerRecord::Capture(capture) = &record {
        return Err(CoreError::Invariant(IssueKind::UnmeasuredCaptureAppend {
            capture_id: capture.id.clone(),
        }));
    }
    if let Some(receipt) = settled(root, &chain, &record)? {
        return Ok(receipt);
    }
    admit(&chain, &record)?;
    check_assets(root, &record)?;
    commit_locked(root, &chain, record)
}

fn commit_locked(
    root: &Path,
    chain: &Chain,
    record: LedgerRecord,
) -> Result<SealedReceipt, CoreError> {
    let mut sealed = chain.hashes();
    let entry = LedgerEntry::seal(sealed.last().cloned(), record)?;
    fsx::append_line(&fsx::ledger_path(root), &serde_json::to_string(&entry)?)?;
    sealed.push(entry.entry_sha256().clone());
    fsx::write_json_atomic(
        &fsx::manifest_path(root),
        &ArchiveManifest::from_hashes(&sealed),
    )?;
    Ok(SealedReceipt::seal(sealed.len(), &entry))
}

fn settled(
    root: &Path,
    chain: &Chain,
    record: &LedgerRecord,
) -> Result<Option<SealedReceipt>, CoreError> {
    let raw = record.to_raw()?;
    let prior = chain
        .decoded()
        .find(|(_, _, existing)| existing.id() == record.id());
    let Some((sequence, entry, existing)) = prior else {
        return Ok(None);
    };
    if entry.record_raw().get() != raw.get() {
        return Err(CoreError::Invariant(IssueKind::DuplicateId));
    }
    existing.validate().map_err(CoreError::Contract)?;
    check_assets(root, existing)?;
    Ok(Some(SealedReceipt::seal(sequence, entry)))
}

fn admit(chain: &Chain, record: &LedgerRecord) -> Result<(), CoreError> {
    let mut audit = audited(chain)?;
    fail_fast(audit.observe(record))?;
    fail_fast(audit.final_issues())
}

fn check_assets(root: &Path, record: &LedgerRecord) -> Result<(), CoreError> {
    match crate::verify::record_assets_issue(root, record) {
        None => Ok(()),
        Some(issue) => Err(CoreError::Invariant(issue)),
    }
}

pub fn repair_manifest(
    root: &Path,
    anchor: Option<Sha256Digest>,
) -> Result<RepairReceipt, CoreError> {
    fsx::require(root)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    let action = repairable_action(&chain)?;
    verify_anchor(&chain, anchor.as_ref())?;
    let ledger_action = apply_repair(root, action)?;
    let chain = read_chain(root)?;
    assert_repaired(&chain)?;
    let records = chain.records();
    for record in &records {
        record.validate().map_err(CoreError::Contract)?;
    }
    let references = crate::verify::referenced_paths(records.iter().copied());
    let scan = crate::verify::stray_assets(root, &references)?;
    if let Some(issue) = scan
        .unexpected
        .first()
        .map(|path| ArchiveIssue::UnexpectedDirectory { path: path.clone() })
    {
        return Err(CoreError::Archive(issue));
    }
    let quarantined_assets = quarantine_orphans(root, &scan.orphans)?;
    let manifest = ArchiveManifest::from_hashes(&chain.hashes());
    fsx::write_json_atomic(&fsx::manifest_path(root), &manifest)?;
    Ok(RepairReceipt {
        manifest,
        ledger_action,
        quarantined_assets,
    })
}

fn verify_anchor(chain: &Chain, anchor: Option<&Sha256Digest>) -> Result<(), CoreError> {
    let unanchored = matches!(
        chain.manifest,
        ManifestState::Missing | ManifestState::Unreadable(_)
    ) && chain.depth() > 0;
    match (unanchored, anchor) {
        (true, None) => Err(CoreError::Archive(ArchiveIssue::AnchorRequired)),
        (_, None) => Ok(()),
        (_, Some(anchor)) => match chain.valid_hashes().contains(anchor) {
            true => Ok(()),
            false => Err(CoreError::Archive(ArchiveIssue::AnchorMissing {
                anchor: anchor.clone(),
            })),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LedgerAction {
    None,
    Terminate,
    Truncate { byte_offset: u64 },
}

fn repairable_action(chain: &Chain) -> Result<LedgerAction, CoreError> {
    let action = match chain.damage().as_slice() {
        [] => LedgerAction::None,
        [ArchiveIssue::UnterminatedLedgerTail { .. }] => LedgerAction::Terminate,
        [ArchiveIssue::TornLedgerTail { byte_offset, .. }] => LedgerAction::Truncate {
            byte_offset: *byte_offset,
        },
        [issue, ..] => return Err(CoreError::Archive(issue.clone())),
    };
    let chain_valid = !matches!(action, LedgerAction::Truncate { .. });
    match chain.manifest_issue(chain_valid) {
        Some(
            ArchiveIssue::ManifestBehindLedger { .. }
            | ArchiveIssue::ManifestMissing
            | ArchiveIssue::ManifestUnreadable { .. },
        )
        | None => Ok(action),
        Some(issue) => Err(CoreError::Archive(issue)),
    }
}

fn apply_repair(root: &Path, action: LedgerAction) -> Result<LedgerRepair, CoreError> {
    match action {
        LedgerAction::None => Ok(LedgerRepair::None),
        LedgerAction::Terminate => {
            fsx::append_bytes(&fsx::ledger_path(root), b"\n")?;
            Ok(LedgerRepair::Terminated)
        }
        LedgerAction::Truncate { byte_offset } => truncate_to(root, byte_offset),
    }
}

fn truncate_to(root: &Path, byte_offset: u64) -> Result<LedgerRepair, CoreError> {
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
    found: &[RelativeAssetPath],
) -> Result<Vec<RelativeAssetPath>, CoreError> {
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let quarantine = fsx::quarantine_dir(root);
    fsx::ensure_dir(&quarantine)?;
    let mut quarantined = Vec::with_capacity(found.len());
    for relative in found {
        let source = fsx::archive_root(root).join(relative.as_str());
        let moved = fsx::move_new(&source, &quarantine)?;
        quarantined.push(quarantine_relative(fsx::file_name_str(&moved)?)?);
    }
    Ok(quarantined)
}

pub fn ingest_file(root: &Path, request: IngestRequest) -> Result<SealedReceipt, CoreError> {
    fsx::require(root)?;
    let original_filename = fsx::file_name_str(&request.source_path)?.to_owned();
    let digest = fsx::hash_file(&request.source_path)?;
    let relative = fsx::raw_asset_path(&digest)?;
    let profile = measure_profile(&request.icc_profile)?;
    let ir = measure_plane(&request.ir_plane)?;
    let record = capture_record(
        &request,
        &relative,
        &digest,
        &original_filename,
        profile.as_ref().map(|(path, sha256, _)| (path, sha256)),
        ir.as_ref().map(|(path, sha256, _)| (path, sha256)),
    )?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = preflighted(root)?;
    let pending = LedgerRecord::Capture(Box::new(record));
    if let Some(receipt) = settled(root, &chain, &pending)? {
        return Ok(receipt);
    }
    admit(&chain, &pending)?;
    let archive = fsx::archive_root(root);
    if let Some((profile_path, profile_digest, profile_source)) = &profile {
        fsx::staged_asset(
            &archive.join(profile_path.as_str()),
            profile_source,
            profile_digest,
        )?;
    }
    if let Some((ir_path, ir_digest, ir_source)) = &ir {
        fsx::staged_asset(&archive.join(ir_path.as_str()), ir_source, ir_digest)?;
    }
    fsx::staged_asset(
        &archive.join(relative.as_str()),
        &request.source_path,
        &digest,
    )?;
    commit_locked(root, &chain, pending)
}

type MeasuredPlane<'a> = Option<(&'a RelativeAssetPath, &'a Sha256Digest)>;

type MeasuredSource = Option<(RelativeAssetPath, Sha256Digest, PathBuf)>;

fn measure_profile(source: &Option<PathBuf>) -> Result<MeasuredSource, CoreError> {
    match source {
        None => Ok(None),
        Some(source) => measure(source, "profiles", "icc"),
    }
}

fn measure_plane(source: &Option<PathBuf>) -> Result<MeasuredSource, CoreError> {
    match source {
        None => Ok(None),
        Some(source) => measure(source, fsx::RAW_DIR, ""),
    }
}

fn measure(source: &Path, directory: &str, extension: &str) -> Result<MeasuredSource, CoreError> {
    let digest = fsx::hash_file(source)?;
    let name = match extension.is_empty() {
        true => digest.hex().to_owned(),
        false => format!("{}.{extension}", digest.hex()),
    };
    Ok(Some((
        RelativeAssetPath::new(format!("{directory}/{name}")).map_err(CoreError::Contract)?,
        digest,
        source.to_path_buf(),
    )))
}

fn capture_record(
    request: &IngestRequest,
    relative: &RelativeAssetPath,
    digest: &Sha256Digest,
    original_filename: &str,
    profile: MeasuredPlane<'_>,
    ir: MeasuredPlane<'_>,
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
        icc_profile_ref: profile.map(|(path, sha256)| AssetDigestRef {
            path: path.clone(),
            sha256: sha256.clone(),
        }),
        black_level_ref: None,
        white_level_ref: None,
        channel_planes: planes(relative, digest, original_filename, ir)?,
        completion_state: CompletionState::Completed,
        captured_at_utc: request.captured_at_utc,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

fn planes(
    relative: &RelativeAssetPath,
    digest: &Sha256Digest,
    original_filename: &str,
    ir: MeasuredPlane<'_>,
) -> Result<Vec<ChannelPlane>, CoreError> {
    let original_filename = NonBlankText::new(original_filename)?;
    let mut planes = vec![ChannelPlane {
        role: PlaneRole::RawOriginal,
        channel_order: ChannelOrder::Unknown,
        path: relative.clone(),
        original_filename: original_filename.clone(),
        sha256: digest.clone(),
    }];
    if let Some((path, sha256)) = ir {
        planes.push(ChannelPlane {
            role: PlaneRole::Ir,
            channel_order: ChannelOrder::Gray,
            path: path.clone(),
            original_filename,
            sha256: sha256.clone(),
        });
    }
    Ok(planes)
}

pub fn verify(root: &Path, anchor: Option<Sha256Digest>) -> Result<VerificationReport, CoreError> {
    match fsx::ledger_state(root)? {
        fsx::LedgerState::Present => {}
        fsx::LedgerState::MissingInArchive => return Ok(crate::verify::ledger_missing()),
        fsx::LedgerState::Absent => return Err(CoreError::NotInitialized(root.to_path_buf())),
    }
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    Ok(crate::verify::verify(root, &chain, anchor))
}
