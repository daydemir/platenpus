use platenpus_contracts::{
    AssertionRecord, AssertionState, AssertionSubject, AttemptId, DestinationKind, FieldName,
    ItemRevisionRefs, LogicalItemId, NonBlankText, PlaneRole, ReceiptStatus, RecordId,
    RelativeAssetPath, Revision, Sha256Digest, SideSelection,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ledger::{CaptureReference, Chain, ReferenceCheck};
use crate::{LedgerRecord, fsx};
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerificationIssue {
    pub record_id: RecordId,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IoErrorKind {
    NotFound,
    PermissionDenied,
    Other,
}

impl IoErrorKind {
    pub const fn of(kind: std::io::ErrorKind) -> Self {
        match kind {
            std::io::ErrorKind::NotFound => Self::NotFound,
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnreadableCause {
    Io(IoErrorKind),
    InvalidJson,
}

impl UnreadableCause {
    pub fn of(error: &std::io::Error) -> Self {
        Self::Io(IoErrorKind::of(error.kind()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IssueKind {
    #[error("duplicate record id")]
    DuplicateId,
    #[error("invalid contract: {0}")]
    InvalidContract(#[from] platenpus_contracts::ContractError),
    #[error("asset missing: {path}")]
    AssetMissing { path: RelativeAssetPath },
    #[error("asset unreadable: {path}: {cause:?}")]
    AssetUnreadable {
        path: RelativeAssetPath,
        cause: UnreadableCause,
    },
    #[error("capture bytes were never measured before append: {capture_id}")]
    UnmeasuredCaptureAppend { capture_id: RecordId },
    #[error("asset hash mismatch: {path}: {found}")]
    AssetHashMismatch {
        path: RelativeAssetPath,
        found: Sha256Digest,
    },
    #[error("asset is not a regular file: {path}")]
    AssetNotRegularFile { path: RelativeAssetPath },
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArchiveIssue {
    #[error("manifest.json is missing")]
    ManifestMissing,
    #[error("manifest.json is unreadable: {cause:?}")]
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
    #[error("archive directory is unreadable: {cause:?}")]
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
enum RevisionScope {
    Geometry(LogicalItemId),
    Assertion(LogicalItemId, FieldName, AssertionSubjectKey),
    Render(LogicalItemId),
    Export(ExportKey),
}

#[derive(Default)]
struct HeadState {
    geometry: BTreeMap<LogicalItemId, (Revision, bool)>,
    assertions: BTreeMap<RevisionScope, (Revision, AssertionState)>,
    receipts: BTreeMap<RevisionScope, (Revision, ReceiptStatus)>,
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
    scopes: BTreeMap<RevisionScope, Vec<Revision>>,
    supersedes: Vec<(RecordId, RevisionScope, Revision)>,
    settled: BTreeSet<ExportKey>,
    geometry_refs: Vec<(RecordId, LogicalItemId, Revision)>,
    item_refs: Vec<(RecordId, LogicalItemId, ItemRevisionRefs)>,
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
                self.observe_revision(
                    &geometry.id,
                    RevisionScope::Geometry(item.clone()),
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
                let scope = RevisionScope::Assertion(
                    item.clone(),
                    assertion.field_name,
                    assertion_subject(assertion),
                );
                self.observe_revision(
                    &assertion.id,
                    scope.clone(),
                    assertion.revision,
                    &mut issues,
                );
                if let Some(previous) = assertion.superseded_revision {
                    self.supersedes
                        .push((assertion.id.clone(), scope.clone(), previous));
                }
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
                    scope,
                    assertion.revision,
                    assertion.state,
                );
            }
            LedgerRecord::Render(render) => {
                let item = render.logical_item_id.clone();
                self.observe_revision(
                    &render.id,
                    RevisionScope::Render(item.clone()),
                    render.revision,
                    &mut issues,
                );
                self.items.insert(item.clone());
                self.geometry_refs.push((
                    render.id.clone(),
                    item,
                    render.immutable_original_ref.item_geometry_revision,
                ));
            }
            LedgerRecord::Export(receipt) => {
                let item = receipt.logical_item_id.clone();
                let settled = ExportKey {
                    logical_item_id: item.clone(),
                    destination: receipt.destination.kind,
                    target_id: receipt.destination.target_id.clone(),
                    side_selection: receipt.side_selection,
                };
                let scope = RevisionScope::Export(settled.clone());
                self.observe_revision(&receipt.id, scope.clone(), receipt.revision, &mut issues);
                self.items.insert(item.clone());
                if receipt.status.is_settled() && !self.settled.insert(settled) {
                    issues.push(VerificationIssue::new(
                        id.clone(),
                        IssueKind::DuplicateSettledExport {
                            attempt_id: receipt.attempt_id.clone(),
                        },
                    ));
                }
                self.item_refs
                    .push((receipt.id.clone(), item, receipt.item_revision_refs.clone()));
                keep_head(
                    &mut self.heads.receipts,
                    scope,
                    receipt.revision,
                    receipt.status,
                );
            }
            LedgerRecord::Evaluation(_) => self.evaluation_runs += 1,
        }
        for (dir, path, sha256) in asset_refs(record) {
            if !content_addressed(dir, &path, &sha256) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::NonContentAddressedAsset { path },
                ));
            }
        }
        for reference in record.capture_references() {
            self.resolve(&id, reference, &mut issues);
        }
        issues
    }

    fn observe_revision(
        &mut self,
        id: &RecordId,
        scope: RevisionScope,
        revision: Revision,
        issues: &mut Vec<VerificationIssue>,
    ) {
        let trace = self.scopes.entry(scope).or_default();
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
        let mut issues = self.dangling_supersedes();
        issues.extend(self.dangling_references());
        issues.extend(self.dangling_conflicts());
        issues
    }

    fn dangling_supersedes(&self) -> Vec<VerificationIssue> {
        self.supersedes
            .iter()
            .filter(|(_, scope, previous)| {
                self.scopes
                    .get(scope)
                    .is_none_or(|trace| !trace.contains(previous))
            })
            .map(|(id, _, previous)| {
                VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingSupersedes {
                        previous: *previous,
                    },
                )
            })
            .collect()
    }

    fn dangling_references(&self) -> Vec<VerificationIssue> {
        let mut issues = Vec::new();
        for (id, item, revision) in &self.geometry_refs {
            if !self.has_revision(
                |scope| *scope == RevisionScope::Geometry(item.clone()),
                revision,
            ) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingGeometryRevision {
                        revision: *revision,
                    },
                ));
            }
        }
        for (id, item, refs) in &self.item_refs {
            if !self.has_revision(
                |scope| *scope == RevisionScope::Geometry(item.clone()),
                &refs.geometry_rev,
            ) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingGeometryRevision {
                        revision: refs.geometry_rev,
                    },
                ));
            }
            if !self.has_revision(
                |scope| matches!(scope, RevisionScope::Render(owner) if owner == item),
                &refs.render_rev,
            ) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingRenderRevision {
                        revision: refs.render_rev,
                    },
                ));
            }
            for revision in &refs.assertion_revs {
                if !self.has_revision(
                    |scope| matches!(scope, RevisionScope::Assertion(owner, _, _) if owner == item),
                    revision,
                ) {
                    issues.push(VerificationIssue::new(
                        id.clone(),
                        IssueKind::DanglingAssertionRevision {
                            revision: *revision,
                        },
                    ));
                }
            }
        }
        issues
    }

    fn has_revision(
        &self,
        scope_matches: impl Fn(&RevisionScope) -> bool,
        revision: &Revision,
    ) -> bool {
        self.scopes
            .iter()
            .any(|(scope, trace)| scope_matches(scope) && trace.contains(revision))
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
        self.scopes
            .iter()
            .filter_map(|(scope, revisions)| match scope {
                RevisionScope::Geometry(item) => Some((item.clone(), revisions.clone())),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn preserved_blank_backs(&self) -> usize {
        self.heads
            .geometry
            .values()
            .filter(|(_, blank)| *blank)
            .count()
    }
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
    let anchored = anchor.is_some();
    if let Some(anchor) = anchor
        && !valid_hashes.contains(&anchor)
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
        let checked = checked_assets(root, record);
        assets_checked += checked.checked;
        issues.extend(checked.issues);
    }
    issues.extend(audit.final_issues());
    let head_entry_sha256 = valid_hashes.last().cloned();
    let record_count = valid_hashes.len();
    let scan = stray_assets(root, &referenced_paths(records.iter().copied()));
    let scan = match scan {
        Ok(scan) => scan,
        Err(error) => {
            archive_issues.push(ArchiveIssue::ArchiveUnreadable {
                cause: UnreadableCause::of(&error),
            });
            return VerificationReport {
                ok: false,
                head_entry_sha256,
                record_count,
                anchored,
                records_checked: records.len(),
                assets_checked,
                logical_items_checked: audit.item_count(),
                archive_issues,
                issues,
            };
        }
    };
    archive_issues.extend(
        scan.orphans
            .into_iter()
            .map(|path| ArchiveIssue::OrphanAsset { path }),
    );
    archive_issues.extend(
        scan.unexpected
            .into_iter()
            .map(|path| ArchiveIssue::UnexpectedDirectory { path }),
    );
    archive_issues.extend(
        scan.unexpected_entries
            .into_iter()
            .map(|path| ArchiveIssue::UnexpectedEntry { path }),
    );
    archive_issues.extend(
        scan.non_portable
            .into_iter()
            .map(|path_lossy| ArchiveIssue::NonPortableEntry { path_lossy }),
    );
    let ok = issues.is_empty() && archive_issues.is_empty();
    VerificationReport {
        ok,
        head_entry_sha256,
        record_count,
        anchored,
        records_checked: records.len(),
        assets_checked,
        logical_items_checked: audit.item_count(),
        archive_issues,
        issues,
    }
}

pub(crate) fn referenced_paths<'a>(
    records: impl IntoIterator<Item = &'a LedgerRecord>,
) -> BTreeSet<RelativeAssetPath> {
    records
        .into_iter()
        .flat_map(|record| asset_refs(record).into_iter().map(|(_, path, _)| path))
        .collect()
}

fn asset_refs(record: &LedgerRecord) -> Vec<(fsx::AssetDir, RelativeAssetPath, Sha256Digest)> {
    match record {
        LedgerRecord::Capture(capture) => capture
            .channel_planes
            .iter()
            .map(|plane| (fsx::AssetDir::Raw, plane.path.clone(), plane.sha256.clone()))
            .chain(capture.icc_profile_ref.iter().map(|profile| {
                (
                    fsx::AssetDir::Profiles,
                    profile.path.clone(),
                    profile.sha256.clone(),
                )
            }))
            .collect(),
        LedgerRecord::Render(render) => render
            .preview_path
            .iter()
            .map(|path| {
                (
                    fsx::AssetDir::Preview,
                    path.clone(),
                    render.output_artifacts.preview_srgb_sha256.clone(),
                )
            })
            .collect(),
        LedgerRecord::Export(receipt) => receipt
            .retained_payload_path
            .iter()
            .map(|path| {
                (
                    fsx::AssetDir::ExportSpool,
                    path.clone(),
                    receipt.payload_sha256.clone(),
                )
            })
            .collect(),
        LedgerRecord::Geometry(_) | LedgerRecord::Assertion(_) | LedgerRecord::Evaluation(_) => {
            Vec::new()
        }
    }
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

pub(crate) fn record_assets_issue(root: &Path, record: &LedgerRecord) -> Option<IssueKind> {
    asset_refs(record)
        .into_iter()
        .find_map(
            |(dir, path, sha256)| match content_addressed(dir, &path, &sha256) {
                false => Some(IssueKind::NonContentAddressedAsset { path }),
                true => digest_issue(root, &path, &sha256),
            },
        )
}

struct CheckedAssets {
    checked: usize,
    issues: Vec<VerificationIssue>,
}

fn checked_assets(root: &Path, record: &LedgerRecord) -> CheckedAssets {
    let record_id = record.id();
    let findings = asset_refs(record);
    let addressed: Vec<_> = findings
        .into_iter()
        .filter(|(dir, path, sha256)| content_addressed(*dir, path, sha256))
        .collect();
    CheckedAssets {
        checked: addressed.len(),
        issues: addressed
            .into_iter()
            .filter_map(|(_, path, sha256)| digest_issue(root, &path, &sha256))
            .map(|kind| VerificationIssue::new(record_id.clone(), kind))
            .collect(),
    }
}

fn digest_issue(
    root: &Path,
    path: &RelativeAssetPath,
    expected: &Sha256Digest,
) -> Option<IssueKind> {
    let candidate = fsx::archive_root(root).join(path.as_str());
    match std::fs::symlink_metadata(&candidate) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Some(IssueKind::AssetNotRegularFile { path: path.clone() });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Some(IssueKind::AssetMissing { path: path.clone() });
        }
        Err(error) => {
            return Some(IssueKind::AssetUnreadable {
                path: path.clone(),
                cause: UnreadableCause::of(&error),
            });
        }
    }
    match fsx::hash_file(&candidate) {
        Ok(actual) if actual == *expected => None,
        Ok(found) => Some(IssueKind::AssetHashMismatch {
            path: path.clone(),
            found,
        }),
        Err(error) => Some(IssueKind::AssetUnreadable {
            path: path.clone(),
            cause: UnreadableCause::of(&error),
        }),
    }
}

pub(crate) struct StrayScan {
    pub orphans: Vec<RelativeAssetPath>,
    pub unexpected: Vec<RelativeAssetPath>,
    pub unexpected_entries: Vec<RelativeAssetPath>,
    pub non_portable: Vec<String>,
}

impl StrayScan {
    pub fn surviving(&self) -> bool {
        !(self.orphans.is_empty()
            && self.unexpected.is_empty()
            && self.unexpected_entries.is_empty()
            && self.non_portable.is_empty())
    }
}

pub(crate) fn stray_assets(
    root: &Path,
    references: &BTreeSet<RelativeAssetPath>,
) -> std::io::Result<StrayScan> {
    let archive = fsx::archive_root(root);
    let mut scan = StrayScan {
        orphans: Vec::new(),
        unexpected: Vec::new(),
        unexpected_entries: Vec::new(),
        non_portable: Vec::new(),
    };
    walk_archive(&archive, &archive, references, &mut scan)?;
    scan.orphans.sort_unstable();
    scan.unexpected.sort_unstable();
    scan.unexpected_entries.sort_unstable();
    scan.non_portable.sort_unstable();
    Ok(scan)
}

fn walk_archive(
    archive: &Path,
    directory: &Path,
    references: &BTreeSet<RelativeAssetPath>,
    scan: &mut StrayScan,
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
                scan.non_portable.push(lossy);
                continue;
            }
        };
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if relative.as_str() == fsx::QUARANTINE_DIR {
                continue;
            }
            if classify_directory(&relative) {
                scan.unexpected.push(relative);
            } else {
                walk_archive(archive, &path, references, scan)?;
            }
        } else if !file_type.is_file() {
            scan.unexpected_entries.push(relative);
        } else if !references.contains(&relative) && !fsx::BOOKKEEPING.contains(&relative.as_str())
        {
            scan.orphans.push(relative);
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
