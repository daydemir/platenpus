use platenpus_contracts::{
    AcquisitionKind, AssertionState, BatchId, CaptureRecord, ChannelOrder, ChannelPlane,
    CompletionState, Contract, LogicalItemId, PhysicalSide, PlaneRole, ProducerVersion,
    ReceiptStatus, RecordId, RelativeAssetPath, Revision, Sha256Digest, UtcTimestamp,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use crate::ledger::{
    ArchiveManifest, Chain, LedgerDamage, ManifestRelation, ManifestState, read_chain,
};
use crate::{CoreError, LedgerEntry, LedgerRecord, VerificationReport, fsx, verify::orphans};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepairReceipt {
    pub manifest: ArchiveManifest,
    pub quarantined_assets: Vec<String>,
}

pub fn init(root: &Path) -> Result<ArchiveSummary, CoreError> {
    let _lock = fsx::ArchiveLock::acquire(root)?;
    reject_existing(root)?;
    fsx::ensure_root(root)?;
    fsx::write_atomic(&fsx::ledger_path(root), b"")?;
    fsx::write_json_atomic(&fsx::manifest_path(root), &ArchiveManifest::default())?;
    crate::summary::summarize(root, &chain_entries(root)?)
}

fn chain_entries(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    Ok(read_chain(root)?.entries().cloned().collect())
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
    fsx::require(root, fsx::Requirement::Manifest)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let entries = read_verified_chain(root)?;
    crate::summary::summarize(root, &entries)
}

pub fn entries(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    read_verified_chain(root)
}

fn read_verified_chain(root: &Path) -> Result<Vec<LedgerEntry>, CoreError> {
    let chain = read_chain(root)?;
    match chain.damage().as_slice() {
        [] => {}
        [LedgerDamage::TornTail { line, byte_offset }] => {
            return Err(CoreError::TornLedgerTail {
                line: *line,
                byte_offset: *byte_offset,
            });
        }
        [LedgerDamage::Unlinked { line }, ..] => {
            return Err(CoreError::ChainMismatch { line: *line });
        }
        [damage @ LedgerDamage::Unparseable { .. }, ..] => return Err(damage.error()),
        _ => {
            let line = chain.damage()[0].line();
            return Err(CoreError::ChainMismatch { line });
        }
    }
    Ok(chain.entries().cloned().collect())
}

fn preflight(chain: &Chain) -> Result<ArchiveManifest, CoreError> {
    if let [damage, ..] = chain.damage().as_slice() {
        return Err(damage.error());
    }
    match &chain.manifest {
        ManifestState::Parsed(manifest)
            if manifest.relation(&chain.hashes()) == ManifestRelation::Current =>
        {
            Ok(manifest.clone())
        }
        ManifestState::Parsed(manifest) => Err(CoreError::ManifestMismatch {
            manifest_seq: manifest.record_count,
            ledger_seq: chain.hashes().len(),
        }),
        ManifestState::Missing | ManifestState::Unreadable(_) => Err(CoreError::ManifestMismatch {
            manifest_seq: 0,
            ledger_seq: chain.hashes().len(),
        }),
        ManifestState::UnsupportedVersion { found, expected } => {
            Err(CoreError::UnsupportedManifestVersion {
                found: *found,
                expected: *expected,
            })
        }
    }
}

fn seal_entry(chain: &Chain, record: LedgerRecord) -> Result<LedgerEntry, CoreError> {
    LedgerEntry::seal(chain.hashes().last().cloned(), record)
}

fn append_entry(root: &Path, entry: &LedgerEntry) -> Result<(), CoreError> {
    fsx::append_line(&fsx::ledger_path(root), &serde_json::to_string(entry)?)
}

pub fn append(root: &Path, record: LedgerRecord) -> Result<LedgerEntry, CoreError> {
    record.validate().map_err(CoreError::Contract)?;
    fsx::require(root, fsx::Requirement::Manifest)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    preflight(&chain)?;
    assert_fresh(&chain, &record)?;
    let entry = seal_entry(&chain, record)?;
    append_entry(root, &entry)?;
    let mut sealed = chain.hashes();
    sealed.push(entry.entry_sha256.clone());
    write_manifest_of_hashes(root, &sealed)?;
    Ok(entry)
}

fn write_manifest_of_hashes(root: &Path, hashes: &[Sha256Digest]) -> Result<(), CoreError> {
    fsx::write_json_atomic(
        &fsx::manifest_path(root),
        &ArchiveManifest::from_hashes(hashes),
    )
}

fn assert_fresh(chain: &Chain, record: &LedgerRecord) -> Result<(), CoreError> {
    let declared = declared_captures(chain);
    if chain.entries().any(|entry| {
        entry
            .parse()
            .is_ok_and(|existing| existing.id() == record.id())
    }) {
        return Err(CoreError::DuplicateRecordId(record.id().clone()));
    }
    for (capture_id, digest) in record.capture_references() {
        let known: Vec<&Sha256Digest> = declared
            .iter()
            .filter(|(id, _)| id == capture_id)
            .map(|(_, digest)| digest)
            .collect();
        match known.as_slice() {
            [] => return Err(CoreError::DanglingCapture(capture_id.clone())),
            known if digest.is_some_and(|digest| !known.contains(&digest)) => {
                return Err(CoreError::CaptureDigestMismatch {
                    capture_id: capture_id.clone(),
                    found: digest.cloned(),
                });
            }
            _ => {}
        }
    }
    Ok(())
}

fn declared_captures(chain: &Chain) -> Vec<(RecordId, Sha256Digest)> {
    chain
        .entries()
        .filter_map(|entry| entry.parse().ok())
        .filter_map(|record| match record {
            LedgerRecord::Capture(capture) => Some(*capture),
            _ => None,
        })
        .flat_map(|capture| {
            let id = capture.id;
            capture
                .channel_planes
                .into_iter()
                .map(move |plane| (id.clone(), plane.sha256))
        })
        .collect()
}

pub fn read_manifest(root: &Path) -> Result<ArchiveManifest, CoreError> {
    fsx::read_json(&fsx::manifest_path(root))
}

pub fn repair_manifest(root: &Path) -> Result<RepairReceipt, CoreError> {
    fsx::require(root, fsx::Requirement::Ledger)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    match chain.damage().as_slice() {
        [] => {}
        [LedgerDamage::TornTail { byte_offset, .. }] if *byte_offset == chain.length => {
            fsx::append_bytes(&fsx::ledger_path(root), b"\n")?
        }
        [LedgerDamage::TornTail { byte_offset, .. }] => {
            fsx::truncate_file(&fsx::ledger_path(root), *byte_offset)?
        }
        [damage, ..] => return Err(damage.error()),
    }
    let hashes = chain.hashes();
    let manifest = match &chain.manifest {
        ManifestState::Parsed(manifest) => match manifest.relation(&hashes) {
            ManifestRelation::Current => manifest.clone(),
            ManifestRelation::Behind => rebuild(root, &chain)?,
            ManifestRelation::Mismatch => {
                return Err(CoreError::ManifestMismatch {
                    manifest_seq: manifest.record_count,
                    ledger_seq: hashes.len(),
                });
            }
        },
        ManifestState::Missing | ManifestState::Unreadable(_) => rebuild(root, &chain)?,
        ManifestState::UnsupportedVersion { found, expected } => {
            return Err(CoreError::UnsupportedManifestVersion {
                found: *found,
                expected: *expected,
            });
        }
    };
    let quarantined_assets = quarantine_orphans(root, &chain)?;
    Ok(RepairReceipt {
        manifest,
        quarantined_assets,
    })
}

fn rebuild(root: &Path, chain: &Chain) -> Result<ArchiveManifest, CoreError> {
    let repaired = ArchiveManifest::from_hashes(&chain.hashes());
    fsx::write_json_atomic(&fsx::manifest_path(root), &repaired)?;
    Ok(repaired)
}

fn quarantine_orphans(root: &Path, chain: &Chain) -> Result<Vec<String>, CoreError> {
    let references = crate::verify::referenced_paths(chain);
    let found = orphans(root, &references)?;
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let quarantine = fsx::quarantine_dir(root);
    fsx::ensure_dir(&quarantine)?;
    for relative in &found {
        let source = fsx::archive_root(root).join(relative);
        let name = source
            .file_name()
            .ok_or_else(|| CoreError::NonUtf8Path(source.clone()))?;
        std::fs::rename(&source, quarantine.join(name))
            .map_err(|error| CoreError::io(&source, error))?;
    }
    fsx::sync_dir(&quarantine)?;
    Ok(found)
}

pub fn ingest_file(root: &Path, request: IngestRequest) -> Result<IngestReceipt, CoreError> {
    fsx::require(root, fsx::Requirement::Manifest)?;
    let (original_filename, extension) = file_parts(&request.source_path)?;
    let digest = fsx::hash_file(&request.source_path)?;
    let relative = fsx::raw_asset_path(&digest, &extension)?;
    let record = capture_record(&request, &relative, &digest, &original_filename)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    preflight(&chain)?;
    assert_fresh(&chain, &LedgerRecord::Capture(Box::new(record.clone())))?;
    let asset = fsx::archive_root(root).join(relative.as_str());
    fsx::staged_asset(&asset, &request.source_path, &digest)?;
    let entry = seal_entry(&chain, LedgerRecord::Capture(Box::new(record.clone())))?;
    append_entry(root, &entry)?;
    let mut sealed = chain.hashes();
    sealed.push(entry.entry_sha256.clone());
    write_manifest_of_hashes(root, &sealed)?;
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
    fsx::require(root, fsx::Requirement::Ledger)?;
    let _lock = fsx::ArchiveLock::acquire(root)?;
    let chain = read_chain(root)?;
    crate::verify::verify(root, &chain)
}
