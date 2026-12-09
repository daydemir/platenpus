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
        path: RelativeAssetPath,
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
}

#[derive(Default)]
struct ScopeTrace {
    revisions: Vec<u32>,
}

#[derive(Default)]
pub(crate) struct LogicalAudit {
    ids: BTreeSet<RecordId>,
    captures: BTreeMap<RecordId, BTreeSet<Sha256Digest>>,
    items: BTreeSet<LogicalItemId>,
    scopes: BTreeMap<RevisionScope, ScopeTrace>,
    supersedes: Vec<(RecordId, RevisionScope, u32)>,
    reconciled: BTreeSet<(LogicalItemId, DestinationKind)>,
    assets: usize,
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
                self.captures.insert(
                    capture.id.clone(),
                    capture
                        .channel_planes
                        .iter()
                        .map(|plane| plane.sha256.clone())
                        .collect(),
                );
                self.assets += capture.channel_planes.len();
            }
            LedgerRecord::Geometry(geometry) => {
                self.observe_revision(
                    &geometry.id,
                    RevisionScope::Geometry(geometry.logical_item_id.clone()),
                    geometry.revision.get(),
                    &mut issues,
                );
                self.items.insert(geometry.logical_item_id.clone());
            }
            LedgerRecord::Assertion(assertion) => {
                let scope = RevisionScope::Assertion(
                    assertion.logical_item_id.clone(),
                    assertion.field_name,
                    assertion_subject(assertion),
                );
                self.observe_revision(
                    &assertion.id,
                    scope.clone(),
                    assertion.revision.get(),
                    &mut issues,
                );
                if let Some(previous) = assertion.superseded_revision {
                    self.supersedes
                        .push((assertion.id.clone(), scope, previous.get()));
                }
                self.items.insert(assertion.logical_item_id.clone());
            }
            LedgerRecord::Render(render) => {
                self.observe_revision(
                    &render.id,
                    RevisionScope::Render(render.logical_item_id.clone()),
                    render.revision.get(),
                    &mut issues,
                );
                self.items.insert(render.logical_item_id.clone());
            }
            LedgerRecord::Export(receipt) => {
                self.observe_revision(
                    &receipt.id,
                    RevisionScope::Export(
                        receipt.logical_item_id.clone(),
                        receipt.destination.kind,
                    ),
                    receipt.revision.get(),
                    &mut issues,
                );
                self.items.insert(receipt.logical_item_id.clone());
                if receipt.status == ReceiptStatus::Reconciled
                    && !self
                        .reconciled
                        .insert((receipt.logical_item_id.clone(), receipt.destination.kind))
                {
                    issues.push(VerificationIssue::new(
                        id.clone(),
                        IssueKind::DuplicateReconciledExport {
                            attempt_id: receipt.attempt_id.clone(),
                        },
                    ));
                }
            }
            LedgerRecord::Evaluation(_) => {}
        }
        for (capture_id, digest) in record.capture_references() {
            self.resolve(&id, capture_id, digest, &mut issues);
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
        if trace.revisions.last().is_some_and(|last| *last >= revision) {
            let mut revisions = trace.revisions.clone();
            revisions.push(revision);
            issues.push(VerificationIssue::new(
                id.clone(),
                IssueKind::NonMonotonicRevision { revisions },
            ));
        }
        trace.revisions.push(revision);
    }

    fn resolve(
        &mut self,
        id: &RecordId,
        capture_id: &RecordId,
        digest: Option<&Sha256Digest>,
        issues: &mut Vec<VerificationIssue>,
    ) {
        match (self.captures.get(capture_id), digest) {
            (None, _) => issues.push(VerificationIssue::new(
                id.clone(),
                IssueKind::DanglingCapture {
                    capture_id: capture_id.clone(),
                },
            )),
            (Some(found), Some(digest)) if !found.contains(digest) => {
                issues.push(VerificationIssue::new(
                    id.clone(),
                    IssueKind::CaptureHashMismatch {
                        capture_id: capture_id.clone(),
                        found: digest.clone(),
                    },
                ));
            }
            (Some(_), _) => {}
        }
    }

    pub(crate) fn dangling_supersedes(&self) -> Vec<VerificationIssue> {
        self.supersedes
            .iter()
            .filter(|(_, scope, previous)| {
                self.scopes
                    .get(scope)
                    .is_none_or(|trace| !trace.revisions.contains(previous))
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

    pub(crate) fn assets(&self) -> usize {
        self.assets
    }

    pub(crate) fn item_count(&self) -> usize {
        self.items.len()
    }
}

fn assertion_subject(record: &platenpus_contracts::AssertionRecord) -> AssertionSubject {
    match (&record.value, &record.subject_key) {
        (AssertionValue::Person { .. }, Some(key)) => AssertionSubject::Face(key.clone()),
        _ => AssertionSubject::Item,
    }
}

pub(crate) fn verify(root: &Path, chain: &Chain) -> Result<VerificationReport, CoreError> {
    let mut audit = LogicalAudit::default();
    let mut issues = Vec::new();
    let mut archive_issues = Vec::new();
    let damage = chain.damage();
    report_damage(&damage, &mut archive_issues);
    check_manifest(chain, damage.is_empty(), &mut archive_issues);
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
    issues.extend(audit.dangling_supersedes());
    match chain
        .referenced_paths()
        .and_then(|references| orphans(root, &references))
    {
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

fn report_damage(damage: &[LedgerDamage], archive_issues: &mut Vec<ArchiveIssue>) {
    for item in damage {
        archive_issues.push(match item {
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

fn asset_issue(root: &Path, plane: &ChannelPlane) -> Option<IssueKind> {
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
