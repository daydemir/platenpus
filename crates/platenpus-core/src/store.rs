use platenpus_contracts::{
    AcquisitionKind, AssertionState, AssetDigestRef, BatchId, CaptureRecord, ChannelOrder,
    ChannelPlane, CompletionState, Contract, LogicalItemId, NonBlankText, PhysicalSide, PlaneRole,
    ProducerVersion, ReceiptStatus, RecordId, RelativeAssetPath, Revision, Sha256Digest,
    UtcTimestamp,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ledger::{
    ArchiveManifest, Chain, ChainAudit, JsonRecord, LedgerEntry, LedgerRecord, ManifestState,
    read_chain,
};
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SealedReceipt {
    pub entry_sha256: Sha256Digest,
    pub sequence: usize,
    record: JsonRecord,
}

impl SealedReceipt {
    fn seal(sequence: usize, entry: &LedgerEntry) -> Self {
        Self {
            entry_sha256: entry.entry_sha256().clone(),
            sequence,
            record: JsonRecord::new(entry.record_raw().to_owned()),
        }
    }

    pub fn record_raw(&self) -> &serde_json::value::RawValue {
        self.record.as_raw()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ArchiveSummary {
    pub archive_root: PathBuf,
    pub head_entry_sha256: Option<Sha256Digest>,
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
        quarantined: AssetDigestRef,
    },
    Terminated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepairReceipt {
    pub manifest: ArchiveManifest,
    pub ledger_action: LedgerRepair,
    pub quarantined_assets: Vec<AssetDigestRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LedgerState {
    Present,
    MissingInArchive,
    Absent,
}

fn ledger_state(root: &Path) -> Result<LedgerState, CoreError> {
    if fsx::ledger_path(root).is_file() {
        return Ok(LedgerState::Present);
    }
    match fsx::archive_entries(root)?.is_empty() {
        true => Ok(LedgerState::Absent),
        false => Ok(LedgerState::MissingInArchive),
    }
}

fn require(root: &Path) -> Result<(), CoreError> {
    match ledger_state(root)? {
        LedgerState::Present => Ok(()),
        LedgerState::MissingInArchive => Err(CoreError::Archive(ArchiveIssue::LedgerMissing)),
        LedgerState::Absent => Err(CoreError::NotInitialized(root.to_path_buf())),
    }
}

pub fn init(root: &Path) -> Result<ArchiveSummary, CoreError> {
    reject_existing(root)?;
    let _lock = fsx::ArchiveLock::create_for_init(root)?;
    reject_existing(root)?;
    fsx::write_atomic(&fsx::ledger_path(root), b"")?;
    fsx::ensure_dir(&fsx::raw_dir(root))?;
    fsx::write_json_atomic(&fsx::manifest_path(root), &ArchiveManifest::default())?;
    Ok(ArchiveSummary {
        archive_root: fsx::archive_root(root),
        ..ArchiveSummary::default()
    })
}

fn reject_existing(root: &Path) -> Result<(), CoreError> {
    let archive = fsx::archive_root(root);
    let entries = fsx::archive_entries(root)?;
    if entries.iter().any(|path| {
        path.file_name()
            .is_some_and(|name| name == fsx::LEDGER_FILE || name == fsx::MANIFEST_FILE)
    }) {
        return Err(CoreError::AlreadyInitialized(archive));
    }
    match entries.into_iter().next() {
        Some(path) => Err(CoreError::DirtyArchive(path)),
        None => Ok(()),
    }
}

pub fn status(root: &Path) -> Result<ArchiveSummary, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    let (chain, audit) = checked(root)?;
    Ok(summarise(root, &chain, &audit))
}

fn summarise(root: &Path, chain: &Chain, audit: &LogicalAudit) -> ArchiveSummary {
    ArchiveSummary {
        archive_root: fsx::archive_root(root),
        head_entry_sha256: chain.valid_hashes().last().cloned(),
        capture_count: audit.capture_count(),
        logical_item_ids: audit.logical_item_ids(),
        assertions_by_state: audit.assertions_by_state(),
        export_receipts_by_status: audit.receipts_by_status(),
        geometry_revisions_by_item: audit.geometry_revisions(),
        preserved_blank_backs: audit.preserved_blank_backs(),
        evaluation_runs: audit.evaluation_runs(),
    }
}

fn audited<'a>(
    records: impl IntoIterator<Item = &'a LedgerRecord>,
) -> Result<LogicalAudit, CoreError> {
    let mut audit = LogicalAudit::default();
    for record in records {
        record.validate().map_err(CoreError::Contract)?;
        fail_fast(audit.observe(record))?;
    }
    fail_fast(audit.final_issues())?;
    Ok(audit)
}

fn fail_fast(issues: Vec<VerificationIssue>) -> Result<(), CoreError> {
    match issues.into_iter().next() {
        None => Ok(()),
        Some(issue) => Err(CoreError::Invariant(issue)),
    }
}

fn invariant(record_id: &RecordId, kind: IssueKind) -> CoreError {
    CoreError::Invariant(VerificationIssue::new(record_id.clone(), kind))
}

pub fn entries(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    checked(root).map(|(chain, _)| chain.entries().cloned().collect())
}

fn checked(root: &Path) -> Result<(Chain, LogicalAudit), CoreError> {
    let chain = read_chain(root)?;
    preflight(&chain)?;
    let audit = audited(chain.records())?;
    Ok((chain, audit))
}

fn locked(root: &Path) -> Result<fsx::ArchiveLock, CoreError> {
    require(root)?;
    let lock = fsx::ArchiveLock::acquire(root)?;
    require(root)?;
    Ok(lock)
}

fn locked_and_checked(
    root: &Path,
) -> Result<(fsx::ArchiveLock, Chain, ChainAudit, LogicalAudit), CoreError> {
    let lock = locked(root)?;
    let chain = read_chain(root)?;
    let audit = preflight(&chain)?;
    let logical = audited(chain.records())?;
    Ok((lock, chain, audit, logical))
}

fn preflight(chain: &Chain) -> Result<ChainAudit, CoreError> {
    let audit = chain.audit();
    match audit.first() {
        None => Ok(audit),
        Some(issue) => Err(CoreError::Archive(issue.clone())),
    }
}

pub fn append(
    root: &Path,
    record: LedgerRecord,
    attachments: &[Attachment],
) -> Result<SealedReceipt, CoreError> {
    record.validate().map_err(CoreError::Contract)?;
    let (_lock, chain, audit, logical) = locked_and_checked(root)?;
    if let LedgerRecord::Capture(capture) = &record {
        return Err(invariant(
            &capture.id,
            IssueKind::UnmeasuredCaptureAppend {
                capture_id: capture.id.clone(),
            },
        ));
    }
    let staged = attachments
        .iter()
        .map(|attachment| stage(root, &attachment.path, attachment.dir.asset_dir()))
        .collect::<Result<Vec<_>, _>>()?;
    let staged_refs = staged_refs(&staged);
    require_attached(&record, &staged_refs)?;
    check_assets(root, &record, &staged_refs)?;
    if let Some(receipt) = settled(root, &chain, &record)? {
        return Ok(receipt);
    }
    preflight_staged(&staged)?;
    admit(&record, logical)?;
    for asset in staged {
        asset.install()?;
    }
    commit_locked(root, &audit.hashes, record)
}

fn require_attached(record: &LedgerRecord, staged: &[AssetDigestRef]) -> Result<(), CoreError> {
    let referenced = crate::verify::referenced_paths([record]);
    match staged
        .iter()
        .find(|asset| !referenced.contains(&asset.path))
    {
        None => Ok(()),
        Some(asset) => Err(invariant(
            record.id(),
            IssueKind::UnreferencedAttachment {
                path: asset.path.clone(),
            },
        )),
    }
}

fn staged_refs(staged: &[StagedAsset]) -> Vec<AssetDigestRef> {
    staged.iter().map(StagedAsset::digest_ref).collect()
}

fn commit_locked(
    root: &Path,
    hashes: &[Sha256Digest],
    record: LedgerRecord,
) -> Result<SealedReceipt, CoreError> {
    let entry = LedgerEntry::seal(hashes.last().cloned(), record)?;
    fsx::append_line(&fsx::ledger_path(root), &serde_json::to_string(&entry)?)?;
    let mut sealed = hashes.to_vec();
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
        return Err(invariant(record.id(), IssueKind::DuplicateId));
    }
    existing.validate().map_err(CoreError::Contract)?;
    check_assets(root, existing, &[])?;
    Ok(Some(SealedReceipt::seal(sequence, entry)))
}

fn admit(record: &LedgerRecord, mut audit: LogicalAudit) -> Result<(), CoreError> {
    fail_fast(audit.observe(record))?;
    fail_fast(audit.final_issues())
}

fn preflight_staged(staged: &[StagedAsset]) -> Result<(), CoreError> {
    for asset in staged {
        asset.preflight()?;
    }
    Ok(())
}

fn check_assets(
    root: &Path,
    record: &LedgerRecord,
    staged: &[AssetDigestRef],
) -> Result<(), CoreError> {
    match crate::verify::asset_issues(root, record, staged).1.first() {
        None => Ok(()),
        Some(kind) => Err(invariant(record.id(), kind.clone())),
    }
}

pub fn repair_manifest(
    root: &Path,
    anchor: Option<Sha256Digest>,
) -> Result<RepairReceipt, CoreError> {
    let _lock = locked(root)?;
    let chain = read_chain(root)?;
    let audit = chain.audit();
    let surviving = chain.records();
    let references = crate::verify::referenced_paths(surviving.iter().copied());
    let scan = crate::verify::stray_assets(root, &references)
        .map_err(|source| CoreError::io(fsx::archive_root(root), source))?;
    let (_, quarantine_strays) = crate::verify::quarantine_audit(root);
    repairable(&audit)?;
    verify_anchor(
        &chain,
        anchor.as_ref(),
        !scan.is_empty() || !quarantine_strays.is_empty(),
    )?;
    preflight_repair(root, &surviving, &scan, &quarantine_strays)?;
    let ledger_action = repair_ledger(root, &audit)?;
    assert_repaired(&read_chain(root)?.audit())?;
    let mut quarantined_assets = recover_quarantine_temps(&quarantine_strays)?;
    quarantined_assets.extend(quarantine_orphans(root, &scan)?);
    let manifest = ArchiveManifest::from_hashes(&audit.hashes);
    fsx::write_json_atomic(&fsx::manifest_path(root), &manifest)?;
    Ok(RepairReceipt {
        manifest,
        ledger_action,
        quarantined_assets,
    })
}

fn recover_quarantine_temps(
    strays: &[crate::verify::QuarantineStray],
) -> Result<Vec<AssetDigestRef>, CoreError> {
    strays
        .iter()
        .filter_map(|stray| match stray {
            crate::verify::QuarantineStray::Temp {
                source, original, ..
            } => Some(fsx::publish_recovered(source, original)),
            crate::verify::QuarantineStray::Issue(_) => None,
        })
        .collect()
}

fn preflight_repair(
    root: &Path,
    surviving: &[&LedgerRecord],
    scan: &[ArchiveIssue],
    quarantine_strays: &[crate::verify::QuarantineStray],
) -> Result<(), CoreError> {
    audited(surviving.iter().copied())?;
    for record in surviving {
        check_assets(root, record, &[])?;
    }
    match scan
        .iter()
        .chain(quarantine_strays.iter().filter_map(|stray| match stray {
            crate::verify::QuarantineStray::Temp { .. } => None,
            crate::verify::QuarantineStray::Issue(issue) => Some(issue),
        }))
        .find(|issue| !matches!(issue, ArchiveIssue::OrphanAsset { .. }))
    {
        None => Ok(()),
        Some(issue) => Err(CoreError::Archive(issue.clone())),
    }
}

fn verify_anchor(
    chain: &Chain,
    anchor: Option<&Sha256Digest>,
    surviving_bytes: bool,
) -> Result<(), CoreError> {
    let unanchored = matches!(
        chain.manifest,
        ManifestState::Missing | ManifestState::Unreadable(_)
    ) && (chain.depth() > 0 || surviving_bytes);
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

fn repairable(audit: &ChainAudit) -> Result<(), CoreError> {
    match audit.damage.as_slice() {
        []
        | [ArchiveIssue::UnterminatedLedgerTail { .. }]
        | [ArchiveIssue::TornLedgerTail { .. }] => refuse_manifest(audit),
        [issue, ..] => Err(CoreError::Archive(issue.clone())),
    }
}

fn repair_ledger(root: &Path, audit: &ChainAudit) -> Result<LedgerRepair, CoreError> {
    match audit.damage.as_slice() {
        [] => Ok(LedgerRepair::None),
        [ArchiveIssue::UnterminatedLedgerTail { .. }] => {
            fsx::append_bytes(&fsx::ledger_path(root), b"\n")?;
            Ok(LedgerRepair::Terminated)
        }
        [ArchiveIssue::TornLedgerTail { byte_offset, .. }] => truncate_to(root, *byte_offset),
        [issue, ..] => Err(CoreError::Archive(issue.clone())),
    }
}

fn refuse_manifest(audit: &ChainAudit) -> Result<(), CoreError> {
    match &audit.manifest {
        Some(
            ArchiveIssue::ManifestBehindLedger { .. }
            | ArchiveIssue::ManifestMissing
            | ArchiveIssue::ManifestUnreadable { .. },
        )
        | None => Ok(()),
        Some(issue) => Err(CoreError::Archive(issue.clone())),
    }
}

fn truncate_to(root: &Path, byte_offset: u64) -> Result<LedgerRepair, CoreError> {
    let tail = fsx::read_tail(&fsx::ledger_path(root), byte_offset)?;
    let name = format!("ledger-tail-{byte_offset}.bin");
    let written = fsx::write_new(&fsx::quarantine_dir(root), &name, &tail)?;
    fsx::truncate_file(&fsx::ledger_path(root), byte_offset)?;
    Ok(LedgerRepair::Truncated {
        byte_offset,
        bytes: tail.len() as u64,
        quarantined: AssetDigestRef {
            path: fsx::quarantine_relative(fsx::file_name_str(&written)?)?,
            sha256: fsx::hash_bytes(&tail),
        },
    })
}

fn assert_repaired(audit: &ChainAudit) -> Result<(), CoreError> {
    match audit.damage.first() {
        None => Ok(()),
        Some(issue) => Err(CoreError::Archive(issue.clone())),
    }
}

fn quarantine_orphans(
    root: &Path,
    found: &[ArchiveIssue],
) -> Result<Vec<AssetDigestRef>, CoreError> {
    let orphans: Vec<&RelativeAssetPath> = found
        .iter()
        .filter_map(|issue| match issue {
            ArchiveIssue::OrphanAsset { path } => Some(path),
            _ => None,
        })
        .collect();
    if orphans.is_empty() {
        return Ok(Vec::new());
    }
    let mut quarantined = Vec::with_capacity(orphans.len());
    for relative in orphans {
        let source = fsx::archive_root(root).join(relative.as_str());
        quarantined.push(fsx::move_new(root, &source)?);
    }
    Ok(quarantined)
}

pub fn ingest_file(root: &Path, request: IngestRequest) -> Result<SealedReceipt, CoreError> {
    let (_lock, chain, audit, logical) = locked_and_checked(root)?;
    let rgb = stage(root, &request.source_path, fsx::AssetDir::Raw)?;
    let profile = request
        .icc_profile
        .as_deref()
        .map(|path| stage(root, path, fsx::AssetDir::Profiles))
        .transpose()?;
    let ir = request
        .ir_plane
        .as_deref()
        .map(|path| stage(root, path, fsx::AssetDir::Raw))
        .transpose()?;
    let record = capture_record(&request, &rgb, profile.as_ref(), ir.as_ref())?;
    let pending = LedgerRecord::Capture(Box::new(record));
    if let Some(receipt) = settled(root, &chain, &pending)? {
        return Ok(receipt);
    }
    let staged: Vec<StagedAsset> = [rgb].into_iter().chain(profile).chain(ir).collect();
    preflight_staged(&staged)?;
    admit(&pending, logical)?;
    for asset in staged {
        asset.install()?;
    }
    commit_locked(root, &audit.hashes, pending)
}

#[derive(Debug)]
pub(crate) struct StagedAsset {
    pub original_filename: NonBlankText,
    staged: fsx::StagedBytes,
}

impl StagedAsset {
    fn install(self) -> Result<(), CoreError> {
        self.staged.install()
    }

    fn preflight(&self) -> Result<(), CoreError> {
        self.staged.preflight()
    }

    fn digest_ref(&self) -> AssetDigestRef {
        AssetDigestRef {
            path: self.staged.relative().clone(),
            sha256: self.staged.digest().clone(),
        }
    }

    fn plane(&self, role: PlaneRole) -> ChannelPlane {
        ChannelPlane {
            role,
            channel_order: ChannelOrder::Unknown,
            path: self.staged.relative().clone(),
            original_filename: self.original_filename.clone(),
            sha256: self.staged.digest().clone(),
        }
    }
}

fn stage(root: &Path, source: &Path, directory: fsx::AssetDir) -> Result<StagedAsset, CoreError> {
    let staged = fsx::stage(root, directory, source)?;
    Ok(StagedAsset {
        original_filename: NonBlankText::new(fsx::file_name_str(source)?)?,
        staged,
    })
}

fn capture_record(
    request: &IngestRequest,
    rgb: &StagedAsset,
    profile: Option<&StagedAsset>,
    ir: Option<&StagedAsset>,
) -> Result<CaptureRecord, CoreError> {
    let record = CaptureRecord {
        schema_version: Contract::CaptureV1,
        id: request.capture_id.clone(),
        revision: Revision::FIRST,
        producer_version: request.producer_version.clone(),
        batch_id: request.batch_id.clone(),
        physical_side: request.side,
        pass_index: None,
        acquisition_kind: AcquisitionKind::FileIngest,
        device: None,
        backend: None,
        requested_settings: None,
        actual_settings: None,
        dimensions_px: None,
        effective_bit_depth: None,
        container_bit_depth: None,
        transfer_function: None,
        icc_profile_ref: profile.map(StagedAsset::digest_ref),
        black_level_ref: None,
        white_level_ref: None,
        channel_planes: planes(rgb, ir),
        completion_state: CompletionState::Completed,
        captured_at_utc: request.captured_at_utc,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

fn planes(rgb: &StagedAsset, ir: Option<&StagedAsset>) -> Vec<ChannelPlane> {
    let mut planes = vec![rgb.plane(PlaneRole::RawOriginal)];
    if let Some(ir) = ir {
        planes.push(ir.plane(PlaneRole::Ir));
    }
    planes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarDir {
    Preview,
    ExportSpool,
}

impl SidecarDir {
    pub const ALL: [Self; 2] = [Self::Preview, Self::ExportSpool];

    const fn asset_dir(self) -> fsx::AssetDir {
        match self {
            Self::Preview => fsx::AssetDir::Preview,
            Self::ExportSpool => fsx::AssetDir::ExportSpool,
        }
    }

    pub const fn name(self) -> &'static str {
        self.asset_dir().name()
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|dir| dir.name() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub dir: SidecarDir,
    pub path: PathBuf,
}

impl Attachment {
    pub fn new(dir: SidecarDir, path: impl Into<PathBuf>) -> Self {
        Self {
            dir,
            path: path.into(),
        }
    }
}

pub fn verify(root: &Path, anchor: Option<Sha256Digest>) -> Result<VerificationReport, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    match ledger_state(root)? {
        LedgerState::Present => {}
        LedgerState::MissingInArchive => return Ok(crate::verify::ledger_missing()),
        LedgerState::Absent => return Err(CoreError::NotInitialized(root.to_path_buf())),
    }
    let chain = read_chain(root)?;
    Ok(crate::verify::verify(root, &chain, anchor))
}
