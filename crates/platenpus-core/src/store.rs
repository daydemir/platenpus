use platenpus_contracts::{
    AcquisitionKind, ActualSettings, AssertionState, AssetDigestRef, Backend, BatchId, BitDepth,
    CaptureRecord, ChannelOrder, ChannelPlane, CompletionState, ContainerBitDepth, Contract,
    Device, DimensionsPx, ItemGeometryRecord, LogicalItemId, NonBlankText, PhysicalSide, PlaneRole,
    ProducerVersion, ReceiptStatus, RecordId, RelativeAssetPath, RequestedSettings, Revision,
    Sha256Digest, TransferFunction, UtcTimestamp,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::num::{NonZeroU32, NonZeroUsize};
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
    pub lock_recreated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LedgerState {
    Present,
    MissingInArchive,
    Absent,
}

fn ledger_state(root: &Path) -> Result<LedgerState, CoreError> {
    if fsx::require_regular(&fsx::ledger_path(root))? {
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
        let mut issues = Vec::new();
        audit.note(record, &mut issues);
        fail_fast(issues)?;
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

pub fn records(root: &Path) -> Result<Vec<LedgerRecord>, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    checked(root).map(|(chain, _)| chain.records().into_iter().cloned().collect())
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

fn locked_for_repair(root: &Path) -> Result<(fsx::ArchiveLock, bool), CoreError> {
    require(root)?;
    let (lock, recreated) = match fsx::ArchiveLock::acquire(root) {
        Ok(lock) => (lock, false),
        Err(CoreError::LockMissing(_)) => recreate_lock(root)?,
        Err(error) => return Err(error),
    };
    require(root)?;
    Ok((lock, recreated))
}

fn recreate_lock(root: &Path) -> Result<(fsx::ArchiveLock, bool), CoreError> {
    match fsx::ArchiveLock::recreate(root) {
        Ok(lock) => Ok((lock, true)),
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok((fsx::ArchiveLock::acquire(root)?, false))
        }
        Err(error) => Err(error),
    }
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
    append_impl(root, None, record, attachments)
}

pub fn append_at(
    root: &Path,
    expected_head: Option<&Sha256Digest>,
    record: LedgerRecord,
    attachments: &[Attachment],
) -> Result<SealedReceipt, CoreError> {
    append_impl(root, Some(expected_head), record, attachments)
}

fn append_impl(
    root: &Path,
    expected_head: Option<Option<&Sha256Digest>>,
    record: LedgerRecord,
    attachments: &[Attachment],
) -> Result<SealedReceipt, CoreError> {
    record.validate().map_err(CoreError::Contract)?;
    let (_lock, chain, audit, logical) = locked_and_checked(root)?;
    if let Some(expected) = expected_head {
        check_head(&audit, expected)?;
    }
    if let LedgerRecord::Capture(capture) = &record {
        return Err(invariant(&capture.id, IssueKind::UnmeasuredCaptureAppend));
    }
    let staged = attachments
        .iter()
        .map(|attachment| {
            let directory = attachment.dir.asset_dir();
            match &attachment.source {
                AttachmentSource::File(path) => fsx::stage(root, directory, path),
                AttachmentSource::Bytes(bytes) => fsx::stage_bytes(root, directory, bytes),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let staged_refs = staged
        .iter()
        .map(fsx::StagedBytes::digest_ref)
        .collect::<Vec<_>>();
    require_attached(&record, &staged_refs)?;
    check_assets(root, &record, &staged_refs)?;
    if let Some(receipt) = settled(root, &chain, &record)? {
        return Ok(receipt);
    }
    check_geometry_admission(&chain, &record)?;
    preflight_staged(&staged)?;
    admit(&record, logical)?;
    install_staged(staged)?;
    commit_locked(root, &audit.hashes, record)
}

fn check_head(audit: &ChainAudit, expected: Option<&Sha256Digest>) -> Result<(), CoreError> {
    let found = audit.hashes.last();
    if found != expected {
        return Err(CoreError::StaleArchiveHead {
            expected: expected.cloned(),
            found: found.cloned(),
        });
    }
    Ok(())
}

pub fn ledger_head(root: &Path) -> Result<Option<Sha256Digest>, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    let (chain, _) = checked(root)?;
    Ok(chain.valid_hashes().last().cloned())
}

enum BatchAdmission {
    Settled(SealedReceipt),
    New(LedgerRecord),
}

pub fn append_batch(
    root: &Path,
    records: Vec<LedgerRecord>,
) -> Result<Vec<SealedReceipt>, CoreError> {
    append_batch_impl(root, None, records)
}

pub fn append_batch_at(
    root: &Path,
    expected_head: Option<&Sha256Digest>,
    records: Vec<LedgerRecord>,
) -> Result<Vec<SealedReceipt>, CoreError> {
    append_batch_impl(root, Some(expected_head), records)
}

fn append_batch_impl(
    root: &Path,
    expected_head: Option<Option<&Sha256Digest>>,
    records: Vec<LedgerRecord>,
) -> Result<Vec<SealedReceipt>, CoreError> {
    let (_lock, chain, audit, mut logical) = locked_and_checked(root)?;
    if let Some(expected) = expected_head {
        check_head(&audit, expected)?;
    }
    let admissions = records
        .into_iter()
        .map(|record| {
            record.validate().map_err(CoreError::Contract)?;
            if let LedgerRecord::Capture(capture) = &record {
                return Err(invariant(&capture.id, IssueKind::UnmeasuredCaptureAppend));
            }
            if let Some(receipt) = settled(root, &chain, &record)? {
                return Ok(BatchAdmission::Settled(receipt));
            }
            check_geometry_admission(&chain, &record)?;
            check_assets(root, &record, &[])?;
            fail_fast(logical.observe(&record))?;
            Ok(BatchAdmission::New(record))
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    fail_fast(logical.final_issues())?;
    let count = admissions
        .iter()
        .filter(|admission| matches!(admission, BatchAdmission::New(_)))
        .count();
    let batch_size = NonZeroUsize::new(count).filter(|size| size.get() > 1);
    let mut remaining = count;
    let mut hashes = audit.hashes;
    let mut pending = Vec::new();
    let receipts = admissions
        .into_iter()
        .map(|admission| match admission {
            BatchAdmission::Settled(receipt) => Ok(receipt),
            BatchAdmission::New(record) => {
                remaining -= 1;
                let previous = hashes.last().cloned();
                let entry = match batch_size.filter(|_| remaining == 0) {
                    Some(size) => LedgerEntry::seal_batch_tail(previous, record, size)?,
                    None => LedgerEntry::seal(previous, record)?,
                };
                hashes.push(entry.entry_sha256().clone());
                serde_json::to_writer(&mut pending, &entry)?;
                pending.push(b'\n');
                Ok(SealedReceipt::seal(hashes.len(), &entry))
            }
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    if !pending.is_empty() {
        let path = fsx::ledger_path(root);
        let mut ledger = fsx::read_bytes(&path)?;
        ledger.extend(pending);
        fsx::write_atomic(&path, &ledger)?;
        fsx::write_json_atomic(
            &fsx::manifest_path(root),
            &ArchiveManifest::from_hashes(&hashes),
        )?;
    }
    Ok(receipts)
}

fn capture_in_chain<'a>(chain: &'a Chain, id: &RecordId) -> Option<&'a CaptureRecord> {
    chain.records().into_iter().find_map(|record| match record {
        LedgerRecord::Capture(capture) if &capture.id == id => Some(capture.as_ref()),
        _ => None,
    })
}

fn check_geometry_admission(chain: &Chain, record: &LedgerRecord) -> Result<(), CoreError> {
    let LedgerRecord::Geometry(geometry) = record else {
        return Ok(());
    };
    if let Some(front) = &geometry.front_region
        && geometry.is_self_paired()
    {
        return Err(invariant(
            &geometry.id,
            IssueKind::SelfPairedCapture {
                capture_id: front.capture.capture_id.clone(),
            },
        ));
    }
    if let Some(front) = &geometry.front_region
        && let Some(capture) = capture_in_chain(chain, &front.capture.capture_id)
        && !capture.physical_side.allows_front()
    {
        return Err(invariant(
            &geometry.id,
            IssueKind::ContradictoryPhysicalSide {
                capture_id: capture.id.clone(),
                side: capture.physical_side,
            },
        ));
    }
    if let Some(back) = &geometry.back_association.capture
        && let Some(capture) = capture_in_chain(chain, &back.capture_id)
        && !capture.physical_side.allows_back()
    {
        return Err(invariant(
            &geometry.id,
            IssueKind::ContradictoryPhysicalSide {
                capture_id: capture.id.clone(),
                side: capture.physical_side,
            },
        ));
    }
    Ok(())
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
    let prior = chain.decoded().find(|(_, _, existing)| {
        existing.id() == record.id()
            && match (existing, record) {
                (LedgerRecord::Assertion(left), LedgerRecord::Assertion(right)) => {
                    left.revision == right.revision
                }
                _ => true,
            }
    });
    let Some((sequence, entry, existing)) = prior else {
        return Ok(None);
    };
    if !same_record(existing, record)? {
        return Err(invariant(record.id(), IssueKind::DuplicateId));
    }
    check_assets(root, existing, &[])?;
    Ok(Some(SealedReceipt::seal(sequence, entry)))
}

fn same_record(existing: &LedgerRecord, record: &LedgerRecord) -> Result<bool, CoreError> {
    match (existing, record) {
        (LedgerRecord::Capture(existing), LedgerRecord::Capture(record)) => {
            let mut comparable = record.as_ref().clone();
            comparable.captured_at_utc = existing.captured_at_utc;
            Ok(comparable == *existing.as_ref())
        }
        _ => Ok(existing.to_raw()?.get() == record.to_raw()?.get()),
    }
}

fn admit(record: &LedgerRecord, mut audit: LogicalAudit) -> Result<(), CoreError> {
    fail_fast(audit.observe(record))?;
    fail_fast(audit.final_issues())
}

fn preflight_staged(staged: &[fsx::StagedBytes]) -> Result<(), CoreError> {
    staged.iter().try_for_each(fsx::StagedBytes::preflight)
}

fn install_staged(staged: Vec<fsx::StagedBytes>) -> Result<(), CoreError> {
    staged.into_iter().try_for_each(fsx::StagedBytes::install)
}

fn check_assets(
    root: &Path,
    record: &LedgerRecord,
    staged: &[AssetDigestRef],
) -> Result<(), CoreError> {
    match crate::verify::asset_issues(root, record, staged)
        .1
        .into_iter()
        .next()
    {
        None => Ok(()),
        Some(kind) => Err(asset_failure(record, kind)),
    }
}

fn asset_failure(record: &LedgerRecord, kind: IssueKind) -> CoreError {
    match kind {
        IssueKind::Asset(issue) => CoreError::Asset(issue),
        kind => invariant(record.id(), kind),
    }
}

pub fn repair_manifest(
    root: &Path,
    anchor: Option<Sha256Digest>,
) -> Result<RepairReceipt, CoreError> {
    let (_lock, lock_recreated) = locked_for_repair(root)?;
    let chain = read_chain(root)?;
    let audit = chain.audit();
    let surviving = chain.records();
    let references = crate::verify::referenced_paths(surviving.iter().copied());
    let scan = crate::scan::scan(root, &references)
        .map_err(|source| CoreError::io(fsx::archive_root(root), source))?;
    let ledger_plan = plan(&audit)?;
    verify_anchor(&chain, anchor.as_ref(), scan.found_bytes())?;
    preflight_repair(root, &surviving, &scan)?;
    let ledger_action = repair_ledger(root, ledger_plan)?;
    let repaired = assert_repaired(read_chain(root)?.audit())?;
    let mut quarantined_assets = recover_quarantine_temps(&scan.recoverable_temps)?;
    quarantined_assets.extend(quarantine_orphans(root, &scan.orphans)?);
    let manifest = ArchiveManifest::from_hashes(&repaired.hashes);
    fsx::write_json_atomic(&fsx::manifest_path(root), &manifest)?;
    Ok(RepairReceipt {
        manifest,
        ledger_action,
        quarantined_assets,
        lock_recreated,
    })
}

fn recover_quarantine_temps(
    temps: &[crate::scan::QuarantineTemp],
) -> Result<Vec<AssetDigestRef>, CoreError> {
    temps
        .iter()
        .map(|temp| fsx::publish_recovered(&temp.source, &temp.original))
        .collect()
}

fn preflight_repair(
    root: &Path,
    surviving: &[&LedgerRecord],
    scan: &crate::scan::ArchiveScan,
) -> Result<(), CoreError> {
    audited(surviving.iter().copied())?;
    for record in surviving {
        check_assets(root, record, &[])?;
    }
    match scan.blocking.first() {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LedgerRepairPlan {
    None,
    Terminate,
    Truncate(u64),
}

fn plan(audit: &ChainAudit) -> Result<LedgerRepairPlan, CoreError> {
    let truncation = match audit.damage.as_slice() {
        [] => LedgerRepairPlan::None,
        [ArchiveIssue::UnterminatedLedgerTail { .. }] => LedgerRepairPlan::Terminate,
        [ArchiveIssue::TornLedgerTail { byte_offset, .. }] => {
            LedgerRepairPlan::Truncate(*byte_offset)
        }
        [issue, ..] => return Err(CoreError::Archive(issue.clone())),
    };
    refuse_manifest(audit)?;
    Ok(truncation)
}

fn repair_ledger(root: &Path, plan: LedgerRepairPlan) -> Result<LedgerRepair, CoreError> {
    match plan {
        LedgerRepairPlan::None => Ok(LedgerRepair::None),
        LedgerRepairPlan::Terminate => {
            fsx::append_bytes(&fsx::ledger_path(root), b"\n")?;
            Ok(LedgerRepair::Terminated)
        }
        LedgerRepairPlan::Truncate(byte_offset) => truncate_to(root, byte_offset),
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

fn assert_repaired(audit: ChainAudit) -> Result<ChainAudit, CoreError> {
    match audit.damage.first() {
        None => Ok(audit),
        Some(issue) => Err(CoreError::Archive(issue.clone())),
    }
}

fn quarantine_orphans(
    root: &Path,
    orphans: &[RelativeAssetPath],
) -> Result<Vec<AssetDigestRef>, CoreError> {
    orphans
        .iter()
        .map(|relative| {
            let source = fsx::archive_root(root).join(relative.as_str());
            fsx::move_new(root, &source)
        })
        .collect()
}

pub fn ingest_file(root: &Path, request: IngestRequest) -> Result<SealedReceipt, CoreError> {
    let (_lock, chain, audit, logical) = locked_and_checked(root)?;
    let rgb = stage_named(root, &request.source_path, fsx::AssetDir::Raw)?;
    let profile = request
        .icc_profile
        .as_deref()
        .map(|path| stage_named(root, path, fsx::AssetDir::Profiles))
        .transpose()?;
    let ir = request
        .ir_plane
        .as_deref()
        .map(|path| stage_named(root, path, fsx::AssetDir::Raw))
        .transpose()?;
    let record = capture_record(
        &request,
        UtcTimestamp::now_utc()?,
        &rgb,
        profile.as_ref(),
        ir.as_ref(),
    )?;
    let pending = LedgerRecord::Capture(Box::new(record));
    if let Some(receipt) = settled(root, &chain, &pending)? {
        return Ok(receipt);
    }
    let staged = [rgb]
        .into_iter()
        .chain(profile)
        .chain(ir)
        .map(|asset| asset.staged)
        .collect::<Vec<_>>();
    preflight_staged(&staged)?;
    admit(&pending, logical)?;
    install_staged(staged)?;
    commit_locked(root, &audit.hashes, pending)
}

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareIrPlane {
    pub bytes: Vec<u8>,
    pub original_filename: NonBlankText,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareIngestRequest {
    pub bytes: Vec<u8>,
    pub ir_plane: Option<HardwareIrPlane>,
    pub original_filename: NonBlankText,
    pub capture_id: RecordId,
    pub batch_id: BatchId,
    pub side: PhysicalSide,
    pub producer_version: ProducerVersion,
    pub device: Device,
    pub backend: Backend,
    pub requested_settings: RequestedSettings,
    pub actual_settings: ActualSettings,
    pub dimensions_px: DimensionsPx,
    pub effective_bit_depth: BitDepth,
    pub container_bit_depth: ContainerBitDepth,
    pub transfer_function: TransferFunction,
    pub channel_order: ChannelOrder,
}

pub fn ingest_hardware_capture(
    root: &Path,
    request: HardwareIngestRequest,
) -> Result<SealedReceipt, CoreError> {
    let (_lock, chain, audit, logical) = locked_and_checked(root)?;
    let rgb = StagedAsset {
        original_filename: request.original_filename.clone(),
        staged: fsx::stage_bytes(root, fsx::AssetDir::Raw, &request.bytes)?,
    };
    let ir = request
        .ir_plane
        .as_ref()
        .map(|plane| {
            Ok::<_, CoreError>(StagedAsset {
                original_filename: plane.original_filename.clone(),
                staged: fsx::stage_bytes(root, fsx::AssetDir::Raw, &plane.bytes)?,
            })
        })
        .transpose()?;
    let record = hardware_record(&request, UtcTimestamp::now_utc()?, &rgb, ir.as_ref())?;
    let pending = LedgerRecord::Capture(Box::new(record));
    if let Some(receipt) = settled(root, &chain, &pending)? {
        return Ok(receipt);
    }
    let mut staged = vec![rgb.staged];
    staged.extend(ir.map(|plane| plane.staged));
    preflight_staged(&staged)?;
    admit(&pending, logical)?;
    install_staged(staged)?;
    commit_locked(root, &audit.hashes, pending)
}

fn hardware_record(
    request: &HardwareIngestRequest,
    captured_at_utc: UtcTimestamp,
    rgb: &StagedAsset,
    ir: Option<&StagedAsset>,
) -> Result<CaptureRecord, CoreError> {
    let record = CaptureRecord {
        schema_version: Contract::CaptureV1,
        id: request.capture_id.clone(),
        revision: Revision::FIRST,
        producer_version: request.producer_version.clone(),
        batch_id: request.batch_id.clone(),
        physical_side: request.side,
        pass_index: Some(NonZeroU32::MIN),
        acquisition_kind: AcquisitionKind::DirectOs,
        device: Some(request.device.clone()),
        backend: Some(request.backend.clone()),
        requested_settings: Some(request.requested_settings.clone()),
        actual_settings: Some(request.actual_settings.clone()),
        dimensions_px: Some(request.dimensions_px),
        effective_bit_depth: Some(request.effective_bit_depth),
        container_bit_depth: Some(request.container_bit_depth),
        transfer_function: Some(request.transfer_function),
        icc_profile_ref: None,
        black_level_ref: None,
        white_level_ref: None,
        channel_planes: std::iter::once(rgb.plane(PlaneRole::RawOriginal, request.channel_order))
            .chain(ir.map(|plane| plane.plane(PlaneRole::Ir, ChannelOrder::Gray)))
            .collect(),
        completion_state: CompletionState::Completed,
        captured_at_utc,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaptureAsset {
    pub record: CaptureRecord,
    pub digest: Sha256Digest,
    pub bytes: Vec<u8>,
}

pub fn capture_asset(root: &Path, capture_id: &RecordId) -> Result<CaptureAsset, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    let (chain, _) = checked(root)?;
    let record = chain
        .records()
        .into_iter()
        .find_map(|record| match record {
            LedgerRecord::Capture(capture) if &capture.id == capture_id => {
                Some(capture.as_ref().clone())
            }
            _ => None,
        })
        .ok_or_else(|| CoreError::CaptureNotFound(capture_id.clone()))?;
    let plane = record
        .channel_planes
        .iter()
        .find(|plane| plane.role.is_primary())
        .ok_or_else(|| CoreError::CaptureNotFound(capture_id.clone()))?;
    let bytes = read_capture_plane(root, plane)?;
    Ok(CaptureAsset {
        digest: plane.sha256.clone(),
        bytes,
        record,
    })
}

pub fn read_capture_plane(root: &Path, plane: &ChannelPlane) -> Result<Vec<u8>, CoreError> {
    read_asset(root, fsx::AssetDir::Raw, &plane.path, &plane.sha256)
}

pub fn read_sidecar(
    root: &Path,
    directory: SidecarDir,
    path: &RelativeAssetPath,
    digest: &Sha256Digest,
) -> Result<Vec<u8>, CoreError> {
    read_asset(root, directory.asset_dir(), path, digest)
}

fn read_asset(
    root: &Path,
    directory: fsx::AssetDir,
    path: &RelativeAssetPath,
    digest: &Sha256Digest,
) -> Result<Vec<u8>, CoreError> {
    if path != &directory.relative_path(digest)? {
        return Err(CoreError::Contract(
            platenpus_contracts::ContractError::InvalidRelativePath(path.to_string()),
        ));
    }
    fsx::read_verified_bytes(
        &fsx::archive_root(root).join(path.as_str()),
        &AssetDigestRef {
            path: path.clone(),
            sha256: digest.clone(),
        },
    )
}

pub fn archived_digests(root: &Path) -> Result<BTreeSet<Sha256Digest>, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    let (chain, _) = checked(root)?;
    Ok(chain
        .records()
        .into_iter()
        .flat_map(|record| record.asset_refs())
        .map(|(_, asset)| asset.sha256)
        .collect())
}

pub fn geometry_head(
    root: &Path,
    item_id: &LogicalItemId,
) -> Result<Option<ItemGeometryRecord>, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    let (chain, _) = checked(root)?;
    Ok(chain
        .records()
        .into_iter()
        .filter_map(|record| match record {
            LedgerRecord::Geometry(geometry) if &geometry.logical_item_id == item_id => {
                Some(geometry.as_ref().clone())
            }
            _ => None,
        })
        .max_by_key(|geometry| geometry.revision))
}

fn geometry_head_map(chain: &Chain) -> BTreeMap<LogicalItemId, ItemGeometryRecord> {
    let mut heads: BTreeMap<LogicalItemId, ItemGeometryRecord> = BTreeMap::new();
    for record in chain.records() {
        let LedgerRecord::Geometry(geometry) = record else {
            continue;
        };
        let supersedes_head = heads
            .get(&geometry.logical_item_id)
            .is_none_or(|head| head.revision < geometry.revision);
        if supersedes_head {
            heads.insert(geometry.logical_item_id.clone(), geometry.as_ref().clone());
        }
    }
    heads
}

fn ordered_geometry_heads(
    root: &Path,
    capture_id: &RecordId,
    back_associated: bool,
) -> Result<Vec<ItemGeometryRecord>, CoreError> {
    let _lock = fsx::ArchiveLock::shared(root)?;
    require(root)?;
    let (chain, _) = checked(root)?;
    let mut ordered = geometry_head_map(&chain)
        .into_values()
        .filter(|geometry| {
            if back_associated {
                geometry
                    .back_association
                    .capture
                    .as_ref()
                    .is_some_and(|capture| &capture.capture_id == capture_id)
            } else if let Some(region) = &geometry.front_region {
                &region.capture.capture_id == capture_id
            } else {
                geometry
                    .back_association
                    .capture
                    .as_ref()
                    .is_some_and(|capture| &capture.capture_id == capture_id)
            }
        })
        .collect::<Vec<_>>();
    ordered.sort_by_key(|geometry| (geometry.sequence_index, geometry.logical_item_id.clone()));
    Ok(ordered)
}

pub fn geometry_heads(
    root: &Path,
    capture_id: &RecordId,
) -> Result<Vec<ItemGeometryRecord>, CoreError> {
    ordered_geometry_heads(root, capture_id, false)
}

pub fn back_geometry_heads(
    root: &Path,
    capture_id: &RecordId,
) -> Result<Vec<ItemGeometryRecord>, CoreError> {
    ordered_geometry_heads(root, capture_id, true)
}

#[derive(Debug)]
pub(crate) struct StagedAsset {
    pub original_filename: NonBlankText,
    staged: fsx::StagedBytes,
}

impl StagedAsset {
    fn digest_ref(&self) -> AssetDigestRef {
        self.staged.digest_ref()
    }

    fn plane(&self, role: PlaneRole, channel_order: ChannelOrder) -> ChannelPlane {
        ChannelPlane {
            role,
            channel_order,
            path: self.staged.relative().clone(),
            original_filename: self.original_filename.clone(),
            sha256: self.staged.digest().clone(),
        }
    }
}

fn stage_named(
    root: &Path,
    source: &Path,
    directory: fsx::AssetDir,
) -> Result<StagedAsset, CoreError> {
    let original_filename = NonBlankText::new(fsx::file_name_str(source)?)?;
    let staged = fsx::stage(root, directory, source)?;
    Ok(StagedAsset {
        original_filename,
        staged,
    })
}

fn capture_record(
    request: &IngestRequest,
    captured_at_utc: UtcTimestamp,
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
        captured_at_utc,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

fn planes(rgb: &StagedAsset, ir: Option<&StagedAsset>) -> Vec<ChannelPlane> {
    let mut planes = vec![rgb.plane(PlaneRole::RawOriginal, ChannelOrder::Unknown)];
    if let Some(ir) = ir {
        planes.push(ir.plane(PlaneRole::Ir, ChannelOrder::Unknown));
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
pub enum AttachmentSource {
    File(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub dir: SidecarDir,
    pub source: AttachmentSource,
}

impl Attachment {
    pub fn new(dir: SidecarDir, path: impl Into<PathBuf>) -> Self {
        Self {
            dir,
            source: AttachmentSource::File(path.into()),
        }
    }

    pub fn from_bytes(dir: SidecarDir, bytes: Vec<u8>) -> Self {
        Self {
            dir,
            source: AttachmentSource::Bytes(bytes),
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
