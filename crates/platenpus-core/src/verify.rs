use platenpus_contracts::{
    AssertionRecord, AssertionState, AttemptId, BackStatus, ChannelPlane, DestinationKind,
    FieldName, ItemRevisionRefs, LogicalItemId, PlaneRole, ReceiptStatus, RecordId,
    RelativeAssetPath, Revision, Sha256Digest, SideSelection, SubjectKind,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ledger::{CaptureReference, Chain, LineOutcome};
use crate::{CoreError, LedgerRecord, fsx};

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
        revisions: Vec<Revision>,
    },
    DanglingSupersedes {
        previous: Revision,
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
                write!(f, "dangling superseded revision: {}", previous.get())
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
    UnterminatedLedgerTail {
        line: usize,
    },
    UnparseableEntry {
        line: usize,
    },
    ChainMismatch {
        line: usize,
    },
    AnchorMissing {
        anchor: Sha256Digest,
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
            Self::UnterminatedLedgerTail { line } => {
                write!(f, "ledger line {line} is not newline-terminated")
            }
            Self::UnparseableEntry { line } => write!(f, "ledger line {line} is corrupt"),
            Self::ChainMismatch { line } => write!(f, "ledger hash chain mismatch at line {line}"),
            Self::AnchorMissing { anchor } => {
                write!(f, "external anchor is not present in the ledger: {anchor}")
            }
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

    pub(crate) fn assets(&self) -> usize {
        self.assets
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
        let mut found: BTreeMap<AssertionState, usize> = BTreeMap::new();
        for (_, state) in self.heads.assertions.values() {
            *found.entry(*state).or_insert(0) += 1;
        }
        found
    }

    pub(crate) fn receipts_by_status(&self) -> BTreeMap<ReceiptStatus, usize> {
        let mut found: BTreeMap<ReceiptStatus, usize> = BTreeMap::new();
        for (_, status) in self.heads.receipts.values() {
            *found.entry(*status).or_insert(0) += 1;
        }
        found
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

fn assertion_subject(record: &AssertionRecord) -> AssertionSubject {
    match (record.subject_kind, &record.subject_key) {
        (SubjectKind::FaceRegion, Some(key)) => AssertionSubject::Face(key.clone()),
        _ => AssertionSubject::Item,
    }
}

pub(crate) fn verify(
    root: &Path,
    chain: &Chain,
    anchor: Option<Sha256Digest>,
) -> Result<VerificationReport, CoreError> {
    let mut audit = LogicalAudit::default();
    let mut issues = Vec::new();
    let mut archive_issues = chain.damage();
    if let Some(issue) = chain.manifest_issue(archive_issues.is_empty()) {
        archive_issues.push(issue);
    }
    if let Some(anchor) = anchor
        && !chain.hashes().contains(&anchor)
    {
        archive_issues.push(ArchiveIssue::AnchorMissing { anchor });
    }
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
    records.iter().flat_map(record_paths).collect()
}

fn record_paths(record: &LedgerRecord) -> Vec<RelativeAssetPath> {
    let mut paths: Vec<RelativeAssetPath> = record
        .channel_planes()
        .iter()
        .map(|plane| plane.path.clone())
        .collect();
    match record {
        LedgerRecord::Capture(capture) => paths.extend(capture.icc_profile_ref.clone()),
        LedgerRecord::Render(render) => paths.extend(render.preview_path.clone()),
        LedgerRecord::Export(receipt) => paths.extend(receipt.retained_payload_path.clone()),
        LedgerRecord::Geometry(_) | LedgerRecord::Assertion(_) | LedgerRecord::Evaluation(_) => {}
    }
    paths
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
    let record_id = record.id().clone();
    let mut push = |kind: Option<IssueKind>| {
        if let Some(kind) = kind {
            issues.push(VerificationIssue::new(record_id.clone(), kind));
        }
    };
    for plane in record.channel_planes() {
        push(asset_issue(root, plane));
    }
    match record {
        LedgerRecord::Capture(capture) => push(profile_issue(root, capture)),
        LedgerRecord::Render(render) => {
            if let Some(path) = &render.preview_path {
                push(path_issue(root, path));
            }
        }
        LedgerRecord::Export(receipt) => {
            if let Some(path) = &receipt.retained_payload_path {
                push(digest_issue(root, path, &receipt.payload_sha256));
            }
        }
        LedgerRecord::Geometry(_) | LedgerRecord::Assertion(_) | LedgerRecord::Evaluation(_) => {}
    }
}

fn asset_issue(root: &Path, plane: &ChannelPlane) -> Option<IssueKind> {
    digest_issue(root, &plane.path, &plane.sha256)
}

pub(crate) fn capture_assets_issue(
    root: &Path,
    capture: &platenpus_contracts::CaptureRecord,
) -> Option<IssueKind> {
    capture
        .channel_planes
        .iter()
        .find_map(|plane| asset_issue(root, plane))
        .or_else(|| profile_issue(root, capture))
}

fn profile_issue(root: &Path, capture: &platenpus_contracts::CaptureRecord) -> Option<IssueKind> {
    capture
        .icc_profile_ref
        .as_ref()
        .and_then(|path| path_issue(root, path))
}

fn digest_issue(
    root: &Path,
    path: &RelativeAssetPath,
    expected: &Sha256Digest,
) -> Option<IssueKind> {
    let candidate = fsx::archive_root(root).join(path.as_str());
    match fsx::hash_file(&candidate) {
        Ok(actual) if actual == *expected => None,
        Ok(found) => Some(IssueKind::AssetHashMismatch {
            path: path.clone(),
            found,
        }),
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Some(IssueKind::AssetMissing { path: path.clone() })
        }
        Err(error) => Some(IssueKind::AssetUnreadable {
            path: path.clone(),
            detail: error.to_string(),
        }),
    }
}

fn path_issue(root: &Path, path: &RelativeAssetPath) -> Option<IssueKind> {
    let candidate = fsx::archive_root(root).join(path.as_str());
    match std::fs::metadata(&candidate) {
        Ok(metadata) if metadata.is_file() => None,
        Ok(_) => Some(IssueKind::AssetUnreadable {
            path: path.clone(),
            detail: "not a regular file".to_owned(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Some(IssueKind::AssetMissing { path: path.clone() })
        }
        Err(error) => Some(IssueKind::AssetUnreadable {
            path: path.clone(),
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
