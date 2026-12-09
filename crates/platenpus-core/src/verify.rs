use platenpus_contracts::{
    AssertionValue, AttemptId, ChannelPlane, DestinationKind, FieldName, LogicalItemId,
    ReceiptStatus, RecordId, RelativeAssetPath, Sha256Digest,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ledger::{Chain, LedgerDamage, LineOutcome, ManifestRelation, ManifestState};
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
    DuplicateReconciledExport {
        attempt_id: AttemptId,
    },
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
        path: String,
    },
    RawDirUnreadable {
        detail: String,
    },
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
enum RevisionScope {
    Geometry(LogicalItemId),
    Assertion(LogicalItemId, FieldName, AssertionSubject),
    Render(LogicalItemId),
    Export(LogicalItemId, DestinationKind),
    Evaluation(RecordId),
}

#[derive(Default)]
struct ScopeTrace {
    revisions: Vec<u32>,
    record_ids: Vec<RecordId>,
}

#[derive(Default)]
struct Tracker {
    issues: Vec<VerificationIssue>,
    archive_issues: Vec<ArchiveIssue>,
    ids: BTreeSet<RecordId>,
    captures: BTreeMap<RecordId, BTreeSet<Sha256Digest>>,
    references: BTreeSet<RelativeAssetPath>,
    items: BTreeSet<LogicalItemId>,
    scopes: BTreeMap<RevisionScope, ScopeTrace>,
    supersedes: Vec<(RecordId, RevisionScope, u32)>,
    assets: usize,
}

impl Tracker {
    fn fail(&mut self, record_id: &RecordId, kind: IssueKind) {
        self.issues
            .push(VerificationIssue::new(record_id.clone(), kind));
    }

    fn fail_line(&mut self, line: usize) {
        self.archive_issues
            .push(ArchiveIssue::UnparseableEntry { line });
    }

    fn track(&mut self, record_id: &RecordId, scope: RevisionScope, revision: u32) {
        let trace = self.scopes.entry(scope).or_default();
        trace.revisions.push(revision);
        trace.record_ids.push(record_id.clone());
    }

    fn resolve(
        &mut self,
        record_id: &RecordId,
        capture_id: &RecordId,
        digest: Option<&Sha256Digest>,
    ) {
        match (self.captures.get(capture_id), digest) {
            (None, _) => self.fail(
                record_id,
                IssueKind::DanglingCapture {
                    capture_id: capture_id.clone(),
                },
            ),
            (Some(found), Some(digest)) if !found.contains(digest) => self.fail(
                record_id,
                IssueKind::CaptureHashMismatch {
                    capture_id: capture_id.clone(),
                    found: digest.clone(),
                },
            ),
            (Some(_), _) => {}
        }
    }
}

pub(crate) fn verify(root: &Path, chain: &Chain) -> Result<VerificationReport, CoreError> {
    let mut tracker = Tracker::default();
    let damage = chain.damage();
    let chain_valid = damage.is_empty();
    report_damage(&damage, &mut tracker);
    check_manifest(chain, chain_valid, &mut tracker);
    let records = parse_records(chain, &mut tracker);
    for record in &records {
        check_record(root, record, &mut tracker);
    }
    check_revisions(&mut tracker);
    check_references(&records, &mut tracker);
    check_export_duplicates(&records, &mut tracker);
    let references = tracker.references.clone();
    match orphans(root, &references) {
        Ok(found) => tracker.archive_issues.extend(
            found
                .into_iter()
                .map(|path| ArchiveIssue::OrphanAsset { path }),
        ),
        Err(error) => tracker.archive_issues.push(ArchiveIssue::RawDirUnreadable {
            detail: error.to_string(),
        }),
    }
    let ok = tracker.issues.is_empty() && tracker.archive_issues.is_empty();
    Ok(VerificationReport {
        ok,
        records_checked: chain.depth(),
        assets_checked: tracker.assets,
        logical_items_checked: tracker.items.len(),
        archive_issues: tracker.archive_issues,
        issues: tracker.issues,
    })
}

fn report_damage(damage: &[LedgerDamage], tracker: &mut Tracker) {
    for item in damage {
        tracker.archive_issues.push(match item {
            LedgerDamage::TornTail { line, byte_offset } => ArchiveIssue::TornLedgerTail {
                line: *line,
                byte_offset: *byte_offset,
            },
            LedgerDamage::Unparseable { line, .. } => {
                ArchiveIssue::UnparseableEntry { line: *line }
            }
            LedgerDamage::Unlinked { line } => ArchiveIssue::ChainMismatch { line: *line },
        });
    }
}

fn check_manifest(chain: &Chain, chain_valid: bool, tracker: &mut Tracker) {
    let manifest = match &chain.manifest {
        ManifestState::Missing => {
            tracker.archive_issues.push(ArchiveIssue::ManifestMissing);
            return;
        }
        ManifestState::Unreadable(detail) => {
            tracker
                .archive_issues
                .push(ArchiveIssue::ManifestUnreadable {
                    detail: detail.clone(),
                });
            return;
        }
        ManifestState::UnsupportedVersion { found, expected } => {
            tracker
                .archive_issues
                .push(ArchiveIssue::ManifestVersionUnsupported {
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
            tracker
                .archive_issues
                .push(ArchiveIssue::ManifestBehindLedger {
                    manifest_seq: manifest.record_count,
                    ledger_seq: hashes.len(),
                });
        }
        ManifestRelation::Behind | ManifestRelation::Mismatch => {
            tracker.archive_issues.push(ArchiveIssue::ManifestMismatch {
                expected_head: manifest.head_entry_sha256.clone(),
                found_head: hashes.last().cloned(),
                expected_count: manifest.record_count,
                found_count: hashes.len(),
            });
        }
    }
}

fn assertion_subject(record: &platenpus_contracts::AssertionRecord) -> AssertionSubject {
    match (&record.value, &record.subject_key) {
        (AssertionValue::Person { .. }, Some(key)) => AssertionSubject::Face(key.clone()),
        _ => AssertionSubject::Item,
    }
}

fn parse_records(chain: &Chain, tracker: &mut Tracker) -> Vec<LedgerRecord> {
    let mut records = Vec::with_capacity(chain.depth());
    for line in &chain.lines {
        let LineOutcome::Parsed(entry) = &line.outcome else {
            continue;
        };
        match entry.parse() {
            Ok(record) => records.push(record),
            Err(_) => tracker.fail_line(line.number),
        }
    }
    records
}

fn check_record(root: &Path, record: &LedgerRecord, tracker: &mut Tracker) {
    let id = record.id().clone();
    if let Err(error) = record.validate() {
        tracker.fail(&id, IssueKind::InvalidContract(error));
    }
    if !tracker.ids.insert(id.clone()) {
        tracker.fail(&id, IssueKind::DuplicateId);
    }
    match record {
        LedgerRecord::Capture(capture) => {
            let digests = capture
                .channel_planes
                .iter()
                .map(|plane| plane.sha256.clone())
                .collect();
            tracker.captures.insert(capture.id.clone(), digests);
            for plane in &capture.channel_planes {
                tracker.assets += 1;
                tracker.references.insert(plane.path.clone());
                check_asset(root, &capture.id, plane, tracker);
            }
        }
        LedgerRecord::Geometry(geometry) => {
            tracker.track(
                &geometry.id,
                RevisionScope::Geometry(geometry.logical_item_id.clone()),
                geometry.revision.get(),
            );
            tracker.items.insert(geometry.logical_item_id.clone());
        }
        LedgerRecord::Assertion(assertion) => {
            let scope = RevisionScope::Assertion(
                assertion.logical_item_id.clone(),
                assertion.field_name,
                assertion_subject(assertion),
            );
            tracker.track(&assertion.id, scope.clone(), assertion.revision.get());
            if let Some(previous) = assertion.superseded_revision {
                tracker
                    .supersedes
                    .push((assertion.id.clone(), scope, previous.get()));
            }
            tracker.items.insert(assertion.logical_item_id.clone());
        }
        LedgerRecord::Render(render) => {
            tracker.track(
                &render.id,
                RevisionScope::Render(render.logical_item_id.clone()),
                render.revision.get(),
            );
            tracker.items.insert(render.logical_item_id.clone());
        }
        LedgerRecord::Export(receipt) => {
            tracker.track(
                &receipt.id,
                RevisionScope::Export(receipt.logical_item_id.clone(), receipt.destination.kind),
                receipt.revision.get(),
            );
            tracker.items.insert(receipt.logical_item_id.clone());
        }
        LedgerRecord::Evaluation(evaluation) => {
            tracker.track(
                &evaluation.id,
                RevisionScope::Evaluation(evaluation.id.clone()),
                evaluation.revision.get(),
            );
        }
    }
}

fn check_asset(root: &Path, capture_id: &RecordId, plane: &ChannelPlane, tracker: &mut Tracker) {
    let candidate = fsx::archive_root(root).join(plane.path.as_str());
    let kind = match fsx::hash_file(&candidate) {
        Ok(actual) if actual == plane.sha256 => return,
        Ok(found) => IssueKind::AssetHashMismatch {
            path: plane.path.clone(),
            found,
        },
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            IssueKind::AssetMissing {
                path: plane.path.clone(),
            }
        }
        Err(error) => IssueKind::AssetUnreadable {
            path: plane.path.clone(),
            detail: error.to_string(),
        },
    };
    tracker.fail(capture_id, kind);
}

fn check_revisions(tracker: &mut Tracker) {
    let mut non_monotonic: Vec<(RecordId, IssueKind)> = Vec::new();
    for trace in tracker.scopes.values() {
        if trace.revisions.windows(2).any(|pair| pair[1] <= pair[0])
            && let (Some(record_id), revisions) = (trace.record_ids.last(), trace.revisions.clone())
        {
            non_monotonic.push((
                record_id.clone(),
                IssueKind::NonMonotonicRevision { revisions },
            ));
        }
    }
    for (record_id, kind) in non_monotonic {
        tracker.fail(&record_id, kind);
    }
    let supersedes = std::mem::take(&mut tracker.supersedes);
    let dangling: Vec<(RecordId, u32)> = supersedes
        .into_iter()
        .filter(|(_, scope, previous)| {
            tracker
                .scopes
                .get(scope)
                .is_none_or(|trace| !trace.revisions.contains(previous))
        })
        .map(|(record_id, _, previous)| (record_id, previous))
        .collect();
    for (record_id, previous) in dangling {
        tracker.fail(&record_id, IssueKind::DanglingSupersedes { previous });
    }
}

fn check_references(records: &[LedgerRecord], tracker: &mut Tracker) {
    for record in records {
        for (capture_id, digest) in record.capture_references() {
            tracker.resolve(record.id(), capture_id, digest);
        }
    }
}

fn check_export_duplicates(records: &[LedgerRecord], tracker: &mut Tracker) {
    let mut reconciled: BTreeSet<(LogicalItemId, DestinationKind)> = BTreeSet::new();
    for record in records {
        let LedgerRecord::Export(receipt) = record else {
            continue;
        };
        if receipt.status == ReceiptStatus::Reconciled
            && !reconciled.insert((receipt.logical_item_id.clone(), receipt.destination.kind))
        {
            tracker.fail(
                &receipt.id,
                IssueKind::DuplicateReconciledExport {
                    attempt_id: receipt.attempt_id.clone(),
                },
            );
        }
    }
}

pub(crate) fn orphans(
    root: &Path,
    references: &BTreeSet<RelativeAssetPath>,
) -> Result<Vec<String>, CoreError> {
    let raw = fsx::raw_dir(root);
    let listing = match std::fs::read_dir(&raw) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(CoreError::io(&raw, source)),
    };
    let mut found = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|source| CoreError::io(&raw, source))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = format!("{}/{name}", fsx::RAW_DIR);
        if !references.iter().any(|path| path.as_str() == relative) {
            found.push(relative);
        }
    }
    found.sort_unstable();
    Ok(found)
}

pub(crate) fn referenced_paths(chain: &Chain) -> BTreeSet<RelativeAssetPath> {
    chain
        .entries()
        .filter_map(|entry| match entry.parse() {
            Ok(LedgerRecord::Capture(capture)) => Some(capture),
            _ => None,
        })
        .flat_map(|capture| {
            capture
                .channel_planes
                .into_iter()
                .map(|plane| plane.path)
                .collect::<Vec<_>>()
        })
        .collect()
}
