use platenpus_contracts::{
    AssertionKey, AssertionState, AssetDigestRef, AttemptId, DestinationKind, ItemRevisionRefs,
    LogicalItemId, NonBlankText, PhysicalSide, PlaneRole, ReceiptStatus, RecordId,
    RelativeAssetPath, Revision, Sha256Digest, SideSelection,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::error::{AssetIssue, UnreadableCause};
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
    #[error("stored asset {0}")]
    Asset(AssetIssue),
    #[error("capture bytes were never measured before append")]
    UnmeasuredCaptureAppend,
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
    #[error("capture {capture_id} has physical side {side:?} that contradicts its geometry role")]
    ContradictoryPhysicalSide {
        capture_id: RecordId,
        side: PhysicalSide,
    },
    #[error("capture {capture_id} cannot be paired with itself")]
    SelfPairedCapture { capture_id: RecordId },
    #[error("dangling geometry revision: {}", revision.get())]
    DanglingGeometryRevision { revision: Revision },
    #[error("dangling superseded geometry: {previous}")]
    DanglingGeometrySupersedes { previous: RecordId },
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
    #[error("crashed quarantine temp {path} holds the bytes of {original}")]
    CrashedQuarantineTemp {
        path: RelativeAssetPath,
        original: String,
    },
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
struct ExportKey {
    logical_item_id: LogicalItemId,
    destination: DestinationKind,
    target_id: NonBlankText,
    side_selection: SideSelection,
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
    assertion_ids: BTreeMap<RecordId, (AssertionKey, Revision)>,
    capture_planes: BTreeMap<RecordId, BTreeMap<PlaneRole, BTreeSet<Sha256Digest>>>,
    capture_count: usize,
    evaluation_runs: usize,
    items: BTreeSet<LogicalItemId>,
    geometries: BTreeMap<LogicalItemId, Vec<Revision>>,
    geometry_ids: BTreeMap<RecordId, Revision>,
    renders: BTreeMap<LogicalItemId, Vec<Revision>>,
    assertions: BTreeMap<AssertionKey, Vec<Revision>>,
    exports: BTreeMap<ExportKey, Vec<Revision>>,
    settled: BTreeSet<ExportKey>,
    conflicts: Vec<(RecordId, RecordId)>,
    heads: HeadState,
}

impl LogicalAudit {
    pub(crate) fn note(&mut self, record: &LedgerRecord, issues: &mut Vec<VerificationIssue>) {
        if let Err(error) = record.validate() {
            issues.push(VerificationIssue::new(
                record.id().clone(),
                IssueKind::InvalidContract(error),
            ));
        }
        issues.extend(self.observe(record));
    }

    pub(crate) fn observe(&mut self, record: &LedgerRecord) -> Vec<VerificationIssue> {
        let id = record.id().clone();
        let mut issues = Vec::new();
        let new_id = self.ids.insert(id.clone());
        if !new_id && !matches!(record, LedgerRecord::Assertion(_)) {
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
                if let Some(previous) = &geometry.supersedes
                    && !self.geometry_ids.contains_key(previous)
                {
                    issues.push(VerificationIssue::new(
                        id.clone(),
                        IssueKind::DanglingGeometrySupersedes {
                            previous: previous.clone(),
                        },
                    ));
                }
                self.geometry_ids
                    .insert(geometry.id.clone(), geometry.revision);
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
                let key = assertion.key();
                if !new_id
                    && !self
                        .assertion_ids
                        .get(&id)
                        .is_some_and(|(previous_key, previous)| {
                            previous_key == &key
                                && assertion.superseded_revision == Some(*previous)
                                && self.assertions.get(&key).and_then(|trace| trace.last())
                                    == Some(previous)
                        })
                {
                    issues.push(VerificationIssue::new(id.clone(), IssueKind::DuplicateId));
                }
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
                self.assertion_ids
                    .insert(id.clone(), (key.clone(), assertion.revision));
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
            .any(|(key, trace)| &key.logical_item_id == item && trace.contains(revision))
    }

    fn dangling_conflicts(&self) -> Vec<VerificationIssue> {
        self.conflicts
            .iter()
            .filter(|(id, conflict)| conflict == id || !self.assertion_ids.contains_key(conflict))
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
    let mut archive_issues = chain_audit.issues();
    let anchored = anchor
        .as_ref()
        .is_some_and(|anchor| chain_audit.hashes.contains(anchor));
    if let Some(anchor) = anchor
        && !anchored
    {
        archive_issues.push(ArchiveIssue::AnchorMissing { anchor });
    }
    let records = chain.records();
    let mut assets_checked = 0;
    for record in &records {
        audit.note(record, &mut issues);
        let (verified, found) = asset_issues(root, record, &[]);
        assets_checked += verified;
        issues.extend(
            found
                .into_iter()
                .map(|kind| VerificationIssue::new(record.id().clone(), kind)),
        );
    }
    issues.extend(audit.final_issues());
    let mut quarantine_inventory = Vec::new();
    match crate::scan::scan(root, &referenced_paths(records.iter().copied())) {
        Ok(scanned) => {
            archive_issues.extend(scanned.issues());
            quarantine_inventory = scanned.inventory;
        }
        Err(error) => archive_issues.push(ArchiveIssue::ArchiveUnreadable {
            cause: UnreadableCause::of(&error),
        }),
    }
    VerificationReport {
        ok: issues.is_empty() && archive_issues.is_empty(),
        head_entry_sha256: chain_audit.hashes.last().cloned(),
        record_count: chain_audit.hashes.len(),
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
    fsx::asset_fault(&candidate, expected).map(|fault| {
        IssueKind::Asset(AssetIssue {
            path: path.clone(),
            fault,
        })
    })
}
