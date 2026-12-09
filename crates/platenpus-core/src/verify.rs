use platenpus_contracts::{
    AssertionRecord, AssertionState, AssertionSubject, AssetDigestRef, AttemptId, DestinationKind,
    FieldName, ItemRevisionRefs, LogicalItemId, NonBlankText, PlaneRole, ReceiptStatus, RecordId,
    RelativeAssetPath, Revision, Sha256Digest, SideSelection,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::error::{AssetFault, UnreadableCause};
use crate::ledger::{CaptureReference, Chain, ReferenceCheck};
use crate::{LedgerRecord, fsx};
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerificationIssue {
    pub record_id: RecordId,
    pub kind: IssueKind,
}

impl std::fmt::Display for VerificationIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.record_id, self.kind)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IssueKind {
    #[error("duplicate record id")]
    DuplicateId,
    #[error("invalid contract: {0}")]
    InvalidContract(#[from] platenpus_contracts::ContractError),
    #[error("stored asset {path}: {fault}")]
    Asset {
        path: RelativeAssetPath,
        #[serde(flatten)]
        fault: AssetFault,
    },
    #[error("capture bytes were never measured before append: {capture_id}")]
    UnmeasuredCaptureAppend { capture_id: RecordId },
    #[error("non-monotonic revision: {revisions:?}")]
    NonMonotonicRevision { revisions: Vec<Revision> },
    #[error("dangling superseded revision: {}", previous.get())]
    DanglingSupersedes { previous: Revision },
    #[error("dangling capture: {capture_id}")]
    DanglingCapture { capture_id: RecordId },
    #[error("capture plane hash mismatch: {capture_id}: {found}")]
    CaptureHashMismatch {
        capture_id: RecordId,
        found: Sha256Digest,
    },
    #[error("dangling geometry revision: {}", revision.get())]
    DanglingGeometryRevision { revision: Revision },
    #[error("dangling render revision: {}", revision.get())]
    DanglingRenderRevision { revision: Revision },
    #[error("dangling assertion revision: {}", revision.get())]
    DanglingAssertionRevision { revision: Revision },
    #[error("dangling conflict: {assertion_id}")]
    DanglingConflict { assertion_id: RecordId },
    #[error("duplicate settled export: {attempt_id}")]
    DuplicateSettledExport { attempt_id: AttemptId },
    #[error("asset path is not content addressed: {path}")]
    NonContentAddressedAsset { path: RelativeAssetPath },
    #[error("attachment is not referenced by the appended record: {path}")]
    UnreferencedAttachment { path: RelativeAssetPath },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArchiveIssue {
    #[error("manifest.json is missing")]
    ManifestMissing,
    #[error("manifest.json is unreadable: {cause}")]
    ManifestUnreadable { cause: UnreadableCause },
    #[error("manifest format version {found} is unsupported, expected {expected}")]
    ManifestVersionUnsupported { found: u32, expected: u32 },
    #[error("manifest holds {manifest_seq} record(s) but the ledger holds {ledger_seq}")]
    ManifestBehindLedger {
        manifest_seq: usize,
        ledger_seq: usize,
    },
    #[error("manifest holds {expected_count} record(s) but the ledger holds {found_count}")]
    ManifestMismatch {
        expected_head: Option<Sha256Digest>,
        found_head: Option<Sha256Digest>,
        expected_count: usize,
        found_count: usize,
    },
    #[error("ledger ends with a torn line at byte {byte_offset} (line {line})")]
    TornLedgerTail { line: usize, byte_offset: u64 },
    #[error("ledger line {line} is not newline-terminated")]
    UnterminatedLedgerTail { line: usize },
    #[error("ledger line {line} is corrupt")]
    UnparseableEntry { line: usize },
    #[error("ledger hash chain mismatch at line {line}")]
    ChainMismatch { line: usize },
    #[error("ledger.jsonl is missing from an archive that still holds records")]
    LedgerMissing,
    #[error("external anchor is not present in the ledger: {anchor}")]
    AnchorMissing { anchor: Sha256Digest },
    #[error("a missing or unreadable manifest requires the known external anchor")]
    AnchorRequired,
    #[error("unreferenced archive asset: {path}")]
    OrphanAsset { path: RelativeAssetPath },
    #[error("unexpected archive entry: {path}")]
    UnexpectedEntry { path: RelativeAssetPath },
    #[error("unexpected archive directory: {path}")]
    UnexpectedDirectory { path: RelativeAssetPath },
    #[error("archive entry name is not portable: {path_lossy}")]
    NonPortableEntry { path_lossy: String },
    #[error("archive directory is unreadable: {cause}")]
    ArchiveUnreadable { cause: UnreadableCause },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerificationReport {
    pub ok: bool,
    pub head_entry_sha256: Option<Sha256Digest>,
    pub record_count: usize,
    pub anchored: bool,
    pub records_checked: usize,
    pub assets_checked: usize,
    pub logical_items_checked: usize,
    pub archive_issues: Vec<ArchiveIssue>,
    pub issues: Vec<VerificationIssue>,
    pub quarantine_inventory: Vec<AssetDigestRef>,
}

impl VerificationIssue {
    pub fn new(record_id: impl Into<RecordId>, kind: IssueKind) -> Self {
        Self {
            record_id: record_id.into(),
            kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum AssertionSubjectKey {
    Item,
    Face(RecordId),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ExportKey {
    logical_item_id: LogicalItemId,
    destination: DestinationKind,
    target_id: NonBlankText,
    side_selection: SideSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AssertionKey {
    item: LogicalItemId,
    field: FieldName,
    subject: AssertionSubjectKey,
}

#[derive(Default)]
struct HeadState {
    geometry: BTreeMap<LogicalItemId, (Revision, bool)>,
    assertions: BTreeMap<AssertionKey, (Revision, AssertionState)>,
    receipts: BTreeMap<ExportKey, (Revision, ReceiptStatus)>,
}

fn keep_head<K: Ord, V>(
    map: &mut BTreeMap<K, (Revision, V)>,
    key: K,
    revision: Revision,
    value: V,
) {
    if map
        .get(&key)
        .is_none_or(|(head_revision, _)| revision >= *head_revision)
    {
        map.insert(key, (revision, value));
    }
}

#[derive(Default)]
pub(crate) struct LogicalAudit {
    ids: BTreeSet<RecordId>,
    assertion_ids: BTreeSet<RecordId>,
    capture_planes: BTreeMap<RecordId, BTreeMap<PlaneRole, BTreeSet<Sha256Digest>>>,
    capture_count: usize,
    evaluation_runs: usize,
    items: BTreeSet<LogicalItemId>,
    geometries: BTreeMap<LogicalItemId, Vec<Revision>>,
    renders: BTreeMap<LogicalItemId, Vec<Revision>>,
    assertions: BTreeMap<AssertionKey, Vec<Revision>>,
    exports: BTreeMap<ExportKey, Vec<Revision>>,
    settled: BTreeSet<ExportKey>,
    conflicts: Vec<(RecordId, RecordId)>,
    heads: HeadState,
}

impl LogicalAudit {
    pub(crate) fn observe(&mut self, record: &LedgerRecord) -> Vec<VerificationIssue> {
        let id = record.id().clone();
        let mut issues = Vec::new();
        if !self.ids.insert(id.clone()) {
            issues.push(VerificationIssue::new(id.clone(), IssueKind::DuplicateId));
        }
        match record {
            LedgerRecord::Capture(capture) => {
                let mut planes: BTreeMap<PlaneRole, BTreeSet<Sha256Digest>> = BTreeMap::new();
                for plane in &capture.channel_planes {
                    planes
                        .entry(plane.role)
                        .or_default()
                        .insert(plane.sha256.clone());
                }
                self.capture_planes.insert(capture.id.clone(), planes);
                self.capture_count += 1;
            }
            LedgerRecord::Geometry(geometry) => {
                let item = geometry.logical_item_id.clone();
                bump(
                    &mut self.geometries,
                    &geometry.id,
                    item.clone(),
                    geometry.revision,
                    &mut issues,
                );
                self.items.insert(item.clone());
                keep_head(
                    &mut self.heads.geometry,
                    item,
                    geometry.revision,
                    geometry.back_association.status.is_blank(),
                );
            }
            LedgerRecord::Assertion(assertion) => {
                let item = assertion.logical_item_id.clone();
                let key = AssertionKey {
                    item: item.clone(),
                    field: assertion.field_name,
                    subject: assertion_subject(assertion),
                };
                if let Some(previous) = assertion.superseded_revision
                    && !self.revises(&key, previous)
                {
                    issues.push(VerificationIssue::new(
                        id.clone(),
                        IssueKind::DanglingSupersedes { previous },
                    ));
                }
                bump(
                    &mut self.assertions,
                    &assertion.id,
                    key.clone(),
                    assertion.revision,
                    &mut issues,
                );
                self.conflicts.extend(
                    assertion
                        .conflicts_with_assertion_ids
                        .iter()
                        .map(|conflict| (assertion.id.clone(), conflict.clone())),
                );
                self.assertion_ids.insert(assertion.id.clone());
                self.items.insert(item);
                keep_head(
                    &mut self.heads.assertions,
                    key,
                    assertion.revision,
                    assertion.state,
                );
            }
            LedgerRecord::Render(render) => {
                let item = render.logical_item_id.clone();
                self.require_geometry(
                    &id,
                    &item,
                    render.immutable_original_ref.item_geometry_revision,
                    &mut issues,
                );
                bump(
                    &mut self.renders,
                    &render.id,
                    item.clone(),
                    render.revision,
                    &mut issues,
                );
                self.items.insert(item);
            }
            LedgerRecord::Export(receipt) => {
                let item = receipt.logical_item_id.clone();
                self.require_refs(&id, &item, &receipt.item_revision_refs, &mut issues);
                let settled = ExportKey {
                    logical_item_id: item.clone(),
                    destination: receipt.destination.kind,
                    target_id: receipt.destination.target_id.clone(),
                    side_selection: receipt.side_selection,
                };
                bump(
                    &mut self.exports,
                    &receipt.id,
                    settled.clone(),
                    receipt.revision,
                    &mut issues,
                );
                self.items.insert(item);
                if receipt.status.is_settled() && !self.settled.insert(settled.clone()) {
                    issues.push(VerificationIssue::new(
                        id.clone(),
                        IssueKind::DuplicateSettledExport {
                            attempt_id: receipt.attempt_id.clone(),
                        },
                    ));
                }
                keep_head(
                    &mut self.heads.receipts,
                    settled,
                    receipt.revision,
                    receipt.status,
                );
            }
            LedgerRecord::Evaluation(_) => self.evaluation_runs += 1,
        }
        for reference in record.capture_references() {
            self.resolve(&id, reference, &mut issues);
        }
        issues
    }

    fn revises(&self, key: &AssertionKey, previous: Revision) -> bool {
        self.assertions
            .get(key)
            .is_some_and(|trace| trace.contains(&previous))
    }

    fn require_geometry(
        &self,
        id: &RecordId,
        item: &LogicalItemId,
        revision: Revision,
        issues: &mut Vec<VerificationIssue>,
    ) {
        if self
            .geometries
            .get(item)
            .is_some_and(|trace| trace.contains(&revision))
        {
            return;
        }
        issues.push(VerificationIssue::new(
            id.clone(),
            IssueKind::DanglingGeometryRevision { revision },
        ));
    }

    fn require_refs(
        &self,
        id: &RecordId,
        item: &LogicalItemId,
        refs: &ItemRevisionRefs,
        issues: &mut Vec<VerificationIssue>,
    ) {
        self.require_geometry(id, item, refs.geometry_rev, issues);
        if !self
            .renders
            .get(item)
            .is_some_and(|trace| trace.contains(&refs.render_rev))
        {
            issues.push(VerificationIssue::new(
                id.clone(),
                IssueKind::DanglingRenderRevision {
                    revision: refs.render_rev,
                },
            ));
        }
        for revision in &refs.assertion_revs {
            if !self.assertion_revision(item, revision) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingAssertionRevision {
                        revision: *revision,
                    },
                ));
            }
        }
    }

    fn resolve(
        &mut self,
        id: &RecordId,
        reference: CaptureReference<'_>,
        issues: &mut Vec<VerificationIssue>,
    ) {
        let Some(planes) = self.capture_planes.get(reference.capture_id) else {
            issues.push(VerificationIssue::new(
                id.clone(),
                IssueKind::DanglingCapture {
                    capture_id: reference.capture_id.clone(),
                },
            ));
            return;
        };
        let ReferenceCheck::Digest { matcher, sha256 } = reference.check else {
            return;
        };
        let matched = planes
            .iter()
            .any(|(role, digests)| matcher.matches(*role) && digests.contains(sha256));
        if !matched {
            issues.push(VerificationIssue::new(
                id.clone(),
                IssueKind::CaptureHashMismatch {
                    capture_id: reference.capture_id.clone(),
                    found: sha256.clone(),
                },
            ));
        }
    }

    pub(crate) fn final_issues(&self) -> Vec<VerificationIssue> {
        self.dangling_conflicts()
    }

    fn assertion_revision(&self, item: &LogicalItemId, revision: &Revision) -> bool {
        self.assertions
            .iter()
            .any(|(key, trace)| &key.item == item && trace.contains(revision))
    }

    fn dangling_conflicts(&self) -> Vec<VerificationIssue> {
        self.conflicts
            .iter()
            .filter(|(id, conflict)| conflict == id || !self.assertion_ids.contains(conflict))
            .map(|(id, conflict)| {
                VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingConflict {
                        assertion_id: conflict.clone(),
                    },
                )
            })
            .collect()
    }

    pub(crate) fn item_count(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn capture_count(&self) -> usize {
        self.capture_count
    }

    pub(crate) fn evaluation_runs(&self) -> usize {
        self.evaluation_runs
    }

    pub(crate) fn logical_item_ids(&self) -> Vec<LogicalItemId> {
        self.items.iter().cloned().collect()
    }

    pub(crate) fn assertions_by_state(&self) -> BTreeMap<AssertionState, usize> {
        tally(self.heads.assertions.values().map(|(_, state)| *state))
    }

    pub(crate) fn receipts_by_status(&self) -> BTreeMap<ReceiptStatus, usize> {
        tally(self.heads.receipts.values().map(|(_, status)| *status))
    }

    pub(crate) fn geometry_revisions(&self) -> BTreeMap<LogicalItemId, Vec<Revision>> {
        self.geometries.clone()
    }

    pub(crate) fn preserved_blank_backs(&self) -> usize {
        self.heads
            .geometry
            .values()
            .filter(|(_, blank)| *blank)
            .count()
    }
}

fn bump<K: Ord>(
    map: &mut BTreeMap<K, Vec<Revision>>,
    id: &RecordId,
    key: K,
    revision: Revision,
    issues: &mut Vec<VerificationIssue>,
) {
    let trace = map.entry(key).or_default();
    if trace.last().is_some_and(|last| *last >= revision) {
        let mut revisions = trace.clone();
        revisions.push(revision);
        issues.push(VerificationIssue::new(
            id.clone(),
            IssueKind::NonMonotonicRevision { revisions },
        ));
    }
    trace.push(revision);
}

fn tally<K: Ord + Copy>(keys: impl Iterator<Item = K>) -> BTreeMap<K, usize> {
    let mut found = BTreeMap::new();
    for key in keys {
        *found.entry(key).or_insert(0) += 1;
    }
    found
}

fn assertion_subject(record: &AssertionRecord) -> AssertionSubjectKey {
    match &record.subject {
        AssertionSubject::FaceRegion { subject_key } => {
            AssertionSubjectKey::Face(subject_key.clone())
        }
        AssertionSubject::Item {} => AssertionSubjectKey::Item,
    }
}

pub(crate) fn ledger_missing() -> VerificationReport {
    VerificationReport {
        ok: false,
        head_entry_sha256: None,
        record_count: 0,
        anchored: false,
        records_checked: 0,
        assets_checked: 0,
        logical_items_checked: 0,
        archive_issues: vec![ArchiveIssue::LedgerMissing],
        issues: Vec::new(),
        quarantine_inventory: Vec::new(),
    }
}

pub(crate) fn verify(
    root: &Path,
    chain: &Chain,
    anchor: Option<Sha256Digest>,
) -> VerificationReport {
    let mut audit = LogicalAudit::default();
    let mut issues = Vec::new();
    let chain_audit = chain.audit();
    let valid_hashes = chain.valid_hashes();
    let mut archive_issues = chain_audit.issues();
    let anchored = anchor
        .as_ref()
        .is_some_and(|anchor| valid_hashes.contains(anchor));
    if let Some(anchor) = anchor
        && !anchored
    {
        archive_issues.push(ArchiveIssue::AnchorMissing { anchor });
    }
    let records = chain.records();
    let mut assets_checked = 0;
    for record in &records {
        if let Err(error) = record.validate() {
            issues.push(VerificationIssue::new(
                record.id().clone(),
                IssueKind::InvalidContract(error),
            ));
        }
        issues.extend(audit.observe(record));
        let (verified, found) = asset_issues(root, record, &[]);
        assets_checked += verified;
        issues.extend(
            found
                .into_iter()
                .map(|kind| VerificationIssue::new(record.id().clone(), kind)),
        );
    }
    issues.extend(audit.final_issues());
    match stray_assets(root, &referenced_paths(records.iter().copied())) {
        Ok(scanned) => archive_issues.extend(scanned),
        Err(error) => archive_issues.push(ArchiveIssue::ArchiveUnreadable {
            cause: UnreadableCause::of(&error),
        }),
    }
    let (quarantine_inventory, quarantine_strays) = quarantine_audit(root);
    archive_issues.extend(quarantine_strays.into_iter().map(QuarantineStray::issue));
    VerificationReport {
        ok: issues.is_empty() && archive_issues.is_empty(),
        head_entry_sha256: valid_hashes.last().cloned(),
        record_count: valid_hashes.len(),
        anchored,
        records_checked: records.len(),
        assets_checked,
        logical_items_checked: audit.item_count(),
        archive_issues,
        issues,
        quarantine_inventory,
    }
}

pub(crate) fn referenced_paths<'a>(
    records: impl IntoIterator<Item = &'a LedgerRecord>,
) -> BTreeSet<RelativeAssetPath> {
    records
        .into_iter()
        .flat_map(|record| record.asset_refs().into_iter().map(|(_, asset)| asset.path))
        .collect()
}

fn content_addressed(
    expected_dir: fsx::AssetDir,
    path: &RelativeAssetPath,
    sha256: &Sha256Digest,
) -> bool {
    expected_dir
        .relative_path(sha256)
        .is_ok_and(|expected| expected == *path)
}

pub(crate) fn asset_issues(
    root: &Path,
    record: &LedgerRecord,
    staged: &[AssetDigestRef],
) -> (usize, Vec<IssueKind>) {
    let mut verified = 0;
    let mut issues = Vec::new();
    for (dir, asset) in record.asset_refs() {
        if !content_addressed(dir, &asset.path, &asset.sha256) {
            issues.push(IssueKind::NonContentAddressedAsset { path: asset.path });
            continue;
        }
        match staged.contains(&asset) {
            true => verified += 1,
            false => match digest_issue(root, &asset.path, &asset.sha256) {
                None => verified += 1,
                Some(kind) => issues.push(kind),
            },
        }
    }
    (verified, issues)
}

fn digest_issue(
    root: &Path,
    path: &RelativeAssetPath,
    expected: &Sha256Digest,
) -> Option<IssueKind> {
    let candidate = fsx::archive_root(root).join(path.as_str());
    fsx::asset_fault(&candidate, expected).map(|fault| IssueKind::Asset {
        path: path.clone(),
        fault,
    })
}

pub(crate) fn stray_assets(
    root: &Path,
    references: &BTreeSet<RelativeAssetPath>,
) -> std::io::Result<Vec<ArchiveIssue>> {
    let archive = fsx::archive_root(root);
    let mut strays = Vec::new();
    walk_archive(&archive, &archive, references, &mut strays)?;
    strays.sort();
    Ok(strays.into_iter().map(ArchiveIssue::from).collect())
}

pub(crate) fn quarantine_audit(root: &Path) -> (Vec<AssetDigestRef>, Vec<QuarantineStray>) {
    let directory = fsx::quarantine_dir(root);
    let mut entries = match std::fs::read_dir(&directory) {
        Ok(listing) => match listing.collect::<Result<Vec<_>, _>>() {
            Ok(entries) => entries,
            Err(error) => {
                return (
                    Vec::new(),
                    vec![QuarantineStray::Issue(ArchiveIssue::ArchiveUnreadable {
                        cause: UnreadableCause::of(&error),
                    })],
                );
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Vec::new(), Vec::new());
        }
        Err(error) => {
            return (
                Vec::new(),
                vec![QuarantineStray::Issue(ArchiveIssue::ArchiveUnreadable {
                    cause: UnreadableCause::of(&error),
                })],
            );
        }
    };
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut audit = QuarantineAudit::default();
    for entry in entries {
        audit.observe(&entry);
    }
    audit.finish()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QuarantineStray {
    Temp {
        path: RelativeAssetPath,
        source: std::path::PathBuf,
        original: String,
    },
    Issue(ArchiveIssue),
}

impl QuarantineStray {
    pub(crate) fn issue(self) -> ArchiveIssue {
        match self {
            Self::Temp { path, .. } => ArchiveIssue::UnexpectedEntry { path },
            Self::Issue(issue) => issue,
        }
    }
}

#[derive(Default)]
struct QuarantineAudit {
    inventory: Vec<AssetDigestRef>,
    strays: Vec<QuarantineStray>,
}

impl QuarantineAudit {
    fn observe(&mut self, entry: &std::fs::DirEntry) {
        let name = match entry.file_name().to_str() {
            Some(name) => name.to_owned(),
            None => {
                return self.issue(ArchiveIssue::NonPortableEntry {
                    path_lossy: entry.file_name().to_string_lossy().into_owned(),
                });
            }
        };
        let relative = match fsx::quarantine_relative(&name) {
            Ok(relative) => relative,
            Err(_) => return self.issue(ArchiveIssue::NonPortableEntry { path_lossy: name }),
        };
        match entry.file_type() {
            Err(error) => self.issue(ArchiveIssue::ArchiveUnreadable {
                cause: UnreadableCause::of(&error),
            }),
            Ok(file_type) if file_type.is_dir() => {
                self.issue(ArchiveIssue::UnexpectedDirectory { path: relative });
            }
            Ok(file_type) if !file_type.is_file() => {
                self.issue(ArchiveIssue::UnexpectedEntry { path: relative });
            }
            Ok(_) => match fsx::temp_original_name(&name) {
                Some(original) => self.strays.push(QuarantineStray::Temp {
                    path: relative,
                    source: entry.path(),
                    original: original.to_owned(),
                }),
                None => match fsx::hash_file(&entry.path()) {
                    Ok(sha256) => self.inventory.push(AssetDigestRef {
                        path: relative,
                        sha256,
                    }),
                    Err(error) => self.issue(ArchiveIssue::ArchiveUnreadable {
                        cause: UnreadableCause::of(&error),
                    }),
                },
            },
        }
    }

    fn issue(&mut self, issue: ArchiveIssue) {
        self.strays.push(QuarantineStray::Issue(issue));
    }

    fn finish(mut self) -> (Vec<AssetDigestRef>, Vec<QuarantineStray>) {
        self.inventory
            .sort_by(|left, right| left.path.cmp(&right.path));
        (self.inventory, self.strays)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Stray {
    Orphan(RelativeAssetPath),
    Directory(RelativeAssetPath),
    Entry(RelativeAssetPath),
    NonPortable(String),
}

impl From<Stray> for ArchiveIssue {
    fn from(stray: Stray) -> Self {
        match stray {
            Stray::Orphan(path) => Self::OrphanAsset { path },
            Stray::Directory(path) => Self::UnexpectedDirectory { path },
            Stray::Entry(path) => Self::UnexpectedEntry { path },
            Stray::NonPortable(path_lossy) => Self::NonPortableEntry { path_lossy },
        }
    }
}

fn walk_archive(
    archive: &Path,
    directory: &Path,
    references: &BTreeSet<RelativeAssetPath>,
    strays: &mut Vec<Stray>,
) -> std::io::Result<()> {
    let listing = match std::fs::read_dir(directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in listing {
        let entry = entry?;
        let path = entry.path();
        let relative = match relative_path(archive, &path) {
            Ok(relative) => relative,
            Err(lossy) => {
                strays.push(Stray::NonPortable(lossy));
                continue;
            }
        };
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if relative.as_str() == fsx::QUARANTINE_DIR {
                continue;
            }
            if classify_directory(&relative) {
                strays.push(Stray::Directory(relative));
            } else {
                walk_archive(archive, &path, references, strays)?;
            }
        } else if !file_type.is_file() {
            strays.push(Stray::Entry(relative));
        } else if !references.contains(&relative) && !fsx::BOOKKEEPING.contains(&relative.as_str())
        {
            strays.push(Stray::Orphan(relative));
        }
    }
    Ok(())
}

fn classify_directory(relative: &RelativeAssetPath) -> bool {
    let text = relative.as_str();
    text.contains('/') || fsx::AssetDir::from_name(text).is_none()
}

fn relative_path(archive: &Path, path: &Path) -> Result<RelativeAssetPath, String> {
    let relative = path
        .strip_prefix(archive)
        .map_err(|_| path.to_string_lossy().into_owned())?;
    let lossy = || relative.to_string_lossy().replace('\\', "/");
    let segments = relative
        .iter()
        .map(|segment| segment.to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(lossy)?;
    RelativeAssetPath::new(segments.join("/")).map_err(|_| lossy())
}
