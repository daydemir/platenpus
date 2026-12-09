use platenpus_contracts::{
    AssertionRecord, AssertionState, AssertionValue, AttemptId, BackStatus, ChannelPlane,
    DestinationKind, FieldName, ItemRevisionRefs, LogicalItemId, PlaneRole, ReceiptStatus,
    RecordId, RelativeAssetPath, Revision, Sha256Digest, SideSelection,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ledger::{CaptureReference, Chain, LineOutcome, ManifestRelation, ManifestState};
use crate::{ArchiveSummary, CoreError, LedgerRecord, fsx};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerificationIssue {
    pub record_id: RecordId,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
    DanglingGeometryRevision {
        revision: Revision,
    },
    DanglingRenderRevision {
        revision: Revision,
    },
    DanglingAssertionRevision {
        revision: Revision,
    },
    DanglingConflict {
        assertion_id: RecordId,
    },
    DuplicateSettledExport {
        attempt_id: AttemptId,
    },
}

impl std::fmt::Display for IssueKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateId => f.write_str("duplicate record id"),
            Self::InvalidContract(error) => write!(f, "invalid contract: {error}"),
            Self::AssetMissing { path } => write!(f, "asset missing: {path}"),
            Self::AssetUnreadable { path, detail } => {
                write!(f, "asset unreadable: {path}: {detail}")
            }
            Self::AssetHashMismatch { path, found } => {
                write!(f, "asset hash mismatch: {path}: {found}")
            }
            Self::NonMonotonicRevision { revisions } => {
                write!(f, "non-monotonic revision: {revisions:?}")
            }
            Self::DanglingSupersedes { previous } => {
                write!(f, "dangling superseded revision: {previous}")
            }
            Self::DanglingCapture { capture_id } => write!(f, "dangling capture: {capture_id}"),
            Self::CaptureHashMismatch { capture_id, found } => {
                write!(f, "capture plane hash mismatch: {capture_id}: {found}")
            }
            Self::DanglingGeometryRevision { revision } => {
                write!(f, "dangling geometry revision: {}", revision.get())
            }
            Self::DanglingRenderRevision { revision } => {
                write!(f, "dangling render revision: {}", revision.get())
            }
            Self::DanglingAssertionRevision { revision } => {
                write!(f, "dangling assertion revision: {}", revision.get())
            }
            Self::DanglingConflict { assertion_id } => {
                write!(f, "dangling conflict: {assertion_id}")
            }
            Self::DuplicateSettledExport { attempt_id } => {
                write!(f, "duplicate settled export: {attempt_id}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
        path: RelativeAssetPath,
    },
    RawDirUnreadable {
        detail: String,
    },
}

impl std::fmt::Display for ArchiveIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ManifestMissing => f.write_str("manifest.json is missing"),
            Self::ManifestUnreadable { detail } => {
                write!(f, "manifest.json is unreadable: {detail}")
            }
            Self::ManifestVersionUnsupported { found, expected } => write!(
                f,
                "manifest format version {found} is unsupported, expected {expected}"
            ),
            Self::ManifestBehindLedger {
                manifest_seq,
                ledger_seq,
            } => write!(
                f,
                "manifest holds {manifest_seq} record(s) but the ledger holds {ledger_seq}"
            ),
            Self::ManifestMismatch {
                expected_count,
                found_count,
                ..
            } => write!(
                f,
                "manifest holds {expected_count} record(s) but the ledger holds {found_count}"
            ),
            Self::TornLedgerTail { line, byte_offset } => {
                write!(
                    f,
                    "ledger ends with a torn line at byte {byte_offset} (line {line})"
                )
            }
            Self::UnparseableEntry { line } => write!(f, "ledger line {line} is corrupt"),
            Self::ChainMismatch { line } => write!(f, "ledger hash chain mismatch at line {line}"),
            Self::OrphanAsset { path } => write!(f, "unreferenced archive asset: {path}"),
            Self::RawDirUnreadable { detail } => write!(f, "raw directory is unreadable: {detail}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum AssertionSubject {
    Item,
    Face(RecordId),
}

#[derive(Debug, Clone, Copy)]
enum RevisionSet {
    Geometry,
    Render,
    Assertion,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ExportKey {
    logical_item_id: LogicalItemId,
    destination: DestinationKind,
    target_id: String,
    side_selection: SideSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RevisionScope {
    Geometry(LogicalItemId),
    Assertion(LogicalItemId, FieldName, AssertionSubject),
    Render(LogicalItemId),
    Export(ExportKey),
}

#[derive(Default)]
struct HeadState {
    geometry: BTreeMap<LogicalItemId, (u32, bool)>,
    assertions: BTreeMap<RevisionScope, (u32, AssertionState)>,
    receipts: BTreeMap<RevisionScope, (u32, ReceiptStatus)>,
}

fn keep_head<K: Ord, V>(map: &mut BTreeMap<K, (u32, V)>, key: K, revision: u32, value: V) {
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
    scopes: BTreeMap<RevisionScope, Vec<u32>>,
    supersedes: Vec<(RecordId, RevisionScope, u32)>,
    settled: BTreeSet<ExportKey>,
    render_revisions: BTreeMap<LogicalItemId, BTreeSet<u32>>,
    assertion_revisions: BTreeMap<LogicalItemId, BTreeSet<u32>>,
    geometry_refs: Vec<(RecordId, LogicalItemId, Revision)>,
    item_refs: Vec<(RecordId, LogicalItemId, ItemRevisionRefs)>,
    conflicts: Vec<(RecordId, RecordId)>,
    assets: usize,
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
                self.assets += capture.channel_planes.len();
            }
            LedgerRecord::Geometry(geometry) => {
                let item = geometry.logical_item_id.clone();
                let revision = geometry.revision.get();
                self.observe_revision(
                    &geometry.id,
                    RevisionScope::Geometry(item.clone()),
                    revision,
                    &mut issues,
                );
                self.items.insert(item.clone());
                keep_head(
                    &mut self.heads.geometry,
                    item,
                    revision,
                    geometry.back_association.status == BackStatus::PairedBlank,
                );
            }
            LedgerRecord::Assertion(assertion) => {
                let item = assertion.logical_item_id.clone();
                let scope = RevisionScope::Assertion(
                    item.clone(),
                    assertion.field_name,
                    assertion_subject(assertion),
                );
                let revision = assertion.revision.get();
                self.observe_revision(&assertion.id, scope.clone(), revision, &mut issues);
                if let Some(previous) = assertion.superseded_revision {
                    self.supersedes
                        .push((assertion.id.clone(), scope.clone(), previous.get()));
                }
                self.conflicts.extend(
                    assertion
                        .conflicts_with_assertion_ids
                        .iter()
                        .map(|conflict| (assertion.id.clone(), conflict.clone())),
                );
                self.assertion_ids.insert(assertion.id.clone());
                self.items.insert(item.clone());
                self.assertion_revisions
                    .entry(item)
                    .or_default()
                    .insert(revision);
                keep_head(&mut self.heads.assertions, scope, revision, assertion.state);
            }
            LedgerRecord::Render(render) => {
                let item = render.logical_item_id.clone();
                let revision = render.revision.get();
                self.observe_revision(
                    &render.id,
                    RevisionScope::Render(item.clone()),
                    revision,
                    &mut issues,
                );
                self.items.insert(item.clone());
                self.render_revisions
                    .entry(item.clone())
                    .or_default()
                    .insert(revision);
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
                let revision = receipt.revision.get();
                self.observe_revision(&receipt.id, scope.clone(), revision, &mut issues);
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
                keep_head(&mut self.heads.receipts, scope, revision, receipt.status);
            }
            LedgerRecord::Evaluation(_) => self.evaluation_runs += 1,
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
        revision: u32,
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
        let Some(digest) = reference.sha256 else {
            return;
        };
        let matched = planes
            .iter()
            .any(|(role, digests)| reference.matcher.matches(*role) && digests.contains(digest));
        if !matched {
            issues.push(VerificationIssue::new(
                id.clone(),
                IssueKind::CaptureHashMismatch {
                    capture_id: reference.capture_id.clone(),
                    found: digest.clone(),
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
            if !self.contains(RevisionSet::Geometry, item, revision) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingGeometryRevision {
                        revision: *revision,
                    },
                ));
            }
        }
        for (id, item, refs) in &self.item_refs {
            if !self.contains(RevisionSet::Geometry, item, &refs.geometry_rev) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingGeometryRevision {
                        revision: refs.geometry_rev,
                    },
                ));
            }
            if !self.contains(RevisionSet::Render, item, &refs.render_rev) {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::DanglingRenderRevision {
                        revision: refs.render_rev,
                    },
                ));
            }
            for revision in &refs.assertion_revs {
                if !self.contains(RevisionSet::Assertion, item, revision) {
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

    fn contains(&self, range: RevisionSet, item: &LogicalItemId, revision: &Revision) -> bool {
        match range {
            RevisionSet::Geometry => self
                .scopes
                .get(&RevisionScope::Geometry(item.clone()))
                .is_some_and(|trace| trace.contains(&revision.get())),
            RevisionSet::Render => self
                .render_revisions
                .get(item)
                .is_some_and(|revisions| revisions.contains(&revision.get())),
            RevisionSet::Assertion => self
                .assertion_revisions
                .get(item)
                .is_some_and(|revisions| revisions.contains(&revision.get())),
        }
    }

    pub(crate) fn assets(&self) -> usize {
        self.assets
    }

    pub(crate) fn item_count(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn summary(&self, root: &Path) -> ArchiveSummary {
        let mut assertions_by_state: BTreeMap<AssertionState, usize> = BTreeMap::new();
        for (_, state) in self.heads.assertions.values() {
            *assertions_by_state.entry(*state).or_insert(0) += 1;
        }
        let mut export_receipts_by_status: BTreeMap<ReceiptStatus, usize> = BTreeMap::new();
        for (_, status) in self.heads.receipts.values() {
            *export_receipts_by_status.entry(*status).or_insert(0) += 1;
        }
        ArchiveSummary {
            archive_root: fsx::archive_root(root),
            capture_count: self.capture_count,
            logical_item_count: self.items.len(),
            logical_item_ids: self.items.iter().cloned().collect(),
            assertions_by_state,
            export_receipts_by_status,
            geometry_revisions_by_item: self
                .scopes
                .iter()
                .filter_map(|(scope, revisions)| match scope {
                    RevisionScope::Geometry(item) => Some((item.clone(), revisions.clone())),
                    _ => None,
                })
                .collect(),
            preserved_blank_backs: self
                .heads
                .geometry
                .values()
                .filter(|(_, blank)| *blank)
                .count(),
            evaluation_runs: self.evaluation_runs,
        }
    }
}

fn assertion_subject(record: &AssertionRecord) -> AssertionSubject {
    match (&record.value, &record.subject_key) {
        (AssertionValue::Person { .. }, Some(key)) => AssertionSubject::Face(key.clone()),
        _ => AssertionSubject::Item,
    }
}

pub(crate) fn verify(root: &Path, chain: &Chain) -> Result<VerificationReport, CoreError> {
    let mut audit = LogicalAudit::default();
    let mut issues = Vec::new();
    let mut archive_issues = chain.damage();
    check_manifest(chain, archive_issues.is_empty(), &mut archive_issues);
    let records = parse_records(chain, &mut archive_issues);
    for record in &records {
        if let Err(error) = record.validate() {
            issues.push(VerificationIssue::new(
                record.id().clone(),
                IssueKind::InvalidContract(error),
            ));
        }
        issues.extend(audit.observe(record));
        check_assets(root, record, &mut issues);
    }
    issues.extend(audit.final_issues());
    match orphans(root, &referenced_paths(&records)) {
        Ok(found) => archive_issues.extend(
            found
                .into_iter()
                .map(|path| ArchiveIssue::OrphanAsset { path }),
        ),
        Err(error) => archive_issues.push(ArchiveIssue::RawDirUnreadable {
            detail: error.to_string(),
        }),
    }
    let ok = issues.is_empty() && archive_issues.is_empty();
    Ok(VerificationReport {
        ok,
        records_checked: records.len(),
        assets_checked: audit.assets(),
        logical_items_checked: audit.item_count(),
        archive_issues,
        issues,
    })
}

pub(crate) fn referenced_paths(records: &[LedgerRecord]) -> BTreeSet<RelativeAssetPath> {
    records
        .iter()
        .flat_map(LedgerRecord::channel_planes)
        .map(|plane| plane.path.clone())
        .collect()
}

fn check_manifest(chain: &Chain, chain_valid: bool, archive_issues: &mut Vec<ArchiveIssue>) {
    let manifest = match &chain.manifest {
        ManifestState::Missing => {
            archive_issues.push(ArchiveIssue::ManifestMissing);
            return;
        }
        ManifestState::Unreadable(detail) => {
            archive_issues.push(ArchiveIssue::ManifestUnreadable {
                detail: detail.clone(),
            });
            return;
        }
        ManifestState::UnsupportedVersion { found, expected } => {
            archive_issues.push(ArchiveIssue::ManifestVersionUnsupported {
                found: *found,
                expected: *expected,
            });
            return;
        }
        ManifestState::Parsed(manifest) => manifest,
    };
    let hashes = chain.hashes();
    match manifest.relation(&hashes) {
        ManifestRelation::Current => {}
        ManifestRelation::Behind if chain_valid => {
            archive_issues.push(ArchiveIssue::ManifestBehindLedger {
                manifest_seq: manifest.record_count,
                ledger_seq: hashes.len(),
            });
        }
        ManifestRelation::Behind | ManifestRelation::Mismatch => {
            archive_issues.push(ArchiveIssue::ManifestMismatch {
                expected_head: manifest.head_entry_sha256.clone(),
                found_head: hashes.last().cloned(),
                expected_count: manifest.record_count,
                found_count: hashes.len(),
            });
        }
    }
}

fn parse_records(chain: &Chain, archive_issues: &mut Vec<ArchiveIssue>) -> Vec<LedgerRecord> {
    let mut records = Vec::with_capacity(chain.depth());
    for line in &chain.lines {
        let LineOutcome::Parsed(entry) = &line.outcome else {
            continue;
        };
        match entry.parse() {
            Ok(record) => records.push(record),
            Err(_) => archive_issues.push(ArchiveIssue::UnparseableEntry { line: line.number }),
        }
    }
    records
}

fn check_assets(root: &Path, record: &LedgerRecord, issues: &mut Vec<VerificationIssue>) {
    let capture_id = record.id().clone();
    for plane in record.channel_planes() {
        if let Some(kind) = asset_issue(root, plane) {
            issues.push(VerificationIssue::new(capture_id.clone(), kind));
        }
    }
}

pub(crate) fn asset_issue(root: &Path, plane: &ChannelPlane) -> Option<IssueKind> {
    let candidate = fsx::archive_root(root).join(plane.path.as_str());
    match fsx::hash_file(&candidate) {
        Ok(actual) if actual == plane.sha256 => None,
        Ok(found) => Some(IssueKind::AssetHashMismatch {
            path: plane.path.clone(),
            found,
        }),
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Some(IssueKind::AssetMissing {
                path: plane.path.clone(),
            })
        }
        Err(error) => Some(IssueKind::AssetUnreadable {
            path: plane.path.clone(),
            detail: error.to_string(),
        }),
    }
}

pub(crate) fn orphans(
    root: &Path,
    references: &BTreeSet<RelativeAssetPath>,
) -> Result<Vec<RelativeAssetPath>, CoreError> {
    let raw = fsx::raw_dir(root);
    let listing = match std::fs::read_dir(&raw) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(CoreError::io(&raw, source)),
    };
    let mut found = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|source| CoreError::io(&raw, source))?;
        let path = RelativeAssetPath::new(format!(
            "{}/{}",
            fsx::RAW_DIR,
            fsx::file_name_str(&entry.path())?
        ))
        .map_err(CoreError::Contract)?;
        if !references.contains(&path) {
            found.push(path);
        }
    }
    found.sort_unstable();
    Ok(found)
}
