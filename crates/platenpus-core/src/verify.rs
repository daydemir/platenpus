use platenpus_contracts::{
    AssertionValue, ChannelPlane, DestinationKind, FieldName, LogicalItemId, ReceiptStatus,
    RecordId, Sha256Digest,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ledger::{MANIFEST_FORMAT_VERSION, ManifestRelation};
use crate::{
    ArchiveIssue, CoreError, IssueKind, LedgerEntry, LedgerRecord, VerificationIssue,
    VerificationReport, fsx, store,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum AssertionSubject {
    Item,
    Face([u64; 4]),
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

struct Tracker {
    issues: Vec<VerificationIssue>,
    archive_issues: Vec<ArchiveIssue>,
    ids: BTreeSet<RecordId>,
    captures: BTreeMap<RecordId, BTreeSet<Sha256Digest>>,
    references: BTreeSet<String>,
    items: BTreeSet<LogicalItemId>,
    scopes: BTreeMap<RevisionScope, ScopeTrace>,
    supersedes: Vec<(RecordId, RevisionScope, u32)>,
    assets: usize,
}

impl Tracker {
    fn new() -> Self {
        Self {
            issues: Vec::new(),
            archive_issues: Vec::new(),
            ids: BTreeSet::new(),
            captures: BTreeMap::new(),
            references: BTreeSet::new(),
            items: BTreeSet::new(),
            scopes: BTreeMap::new(),
            supersedes: Vec::new(),
            assets: 0,
        }
    }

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

    fn resolve(&mut self, record_id: &RecordId, capture_id: &RecordId, digest: &Sha256Digest) {
        match self.captures.get(capture_id) {
            None => self.fail(
                record_id,
                IssueKind::DanglingCapture {
                    capture_id: capture_id.clone(),
                },
            ),
            Some(found) if !found.contains(digest) => self.fail(
                record_id,
                IssueKind::CaptureHashMismatch {
                    capture_id: capture_id.clone(),
                    found: digest.clone(),
                },
            ),
            Some(_) => {}
        }
    }
}

pub fn verify(root: &Path, scan: &store::LedgerScan) -> Result<VerificationReport, CoreError> {
    let mut tracker = Tracker::new();
    if let Some((line, byte_offset)) = scan.torn_tail() {
        tracker
            .archive_issues
            .push(ArchiveIssue::TornLedgerTail { line, byte_offset });
    }
    let decoded = decode(scan, &mut tracker);
    let chain_valid = check_chain(&decoded, &mut tracker)?;
    let chain = chain_entries(&decoded);
    check_manifest(root, &chain, chain_valid, &mut tracker);
    let records = parse_records(&decoded, &mut tracker);
    for record in &records {
        check_record(root, record, &mut tracker);
    }
    check_revisions(&mut tracker);
    check_references(&records, &mut tracker);
    check_export_duplicates(&records, &mut tracker);
    let references = tracker.references.clone();
    check_orphans(root, &references, &mut tracker);
    let ok = tracker.issues.is_empty() && tracker.archive_issues.is_empty();
    Ok(VerificationReport {
        ok,
        records_checked: scan.depth(),
        assets_checked: tracker.assets,
        logical_items_checked: tracker.items.len(),
        archive_issues: tracker.archive_issues,
        issues: tracker.issues,
    })
}

fn decode(scan: &store::LedgerScan, tracker: &mut Tracker) -> Vec<Option<LedgerEntry>> {
    scan.lines_with_depth()
        .map(
            |(line, text)| match serde_json::from_str::<LedgerEntry>(text) {
                Ok(entry) => Some(entry),
                Err(_) => {
                    tracker.fail_line(line);
                    None
                }
            },
        )
        .collect()
}

fn check_chain(decoded: &[Option<LedgerEntry>], tracker: &mut Tracker) -> Result<bool, CoreError> {
    let mut previous: Option<Sha256Digest> = None;
    let mut anchored = true;
    let mut valid = true;
    for (index, entry) in decoded.iter().enumerate() {
        let Some(entry) = entry else {
            valid = false;
            anchored = false;
            continue;
        };
        if anchored && !entry.links_to(previous.as_ref())? {
            valid = false;
            tracker
                .archive_issues
                .push(ArchiveIssue::ChainMismatch { line: index + 1 });
        }
        anchored = true;
        previous = Some(entry.entry_sha256.clone());
    }
    Ok(valid)
}

fn chain_entries(decoded: &[Option<LedgerEntry>]) -> Vec<&LedgerEntry> {
    decoded.iter().filter_map(Option::as_ref).collect()
}

fn parse_records(decoded: &[Option<LedgerEntry>], tracker: &mut Tracker) -> Vec<LedgerRecord> {
    decoded
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| match entry.as_ref()?.parse() {
            Ok(record) => Some(record),
            Err(_) => {
                tracker.fail_line(index + 1);
                None
            }
        })
        .collect()
}

fn check_manifest(root: &Path, chain: &[&LedgerEntry], chain_valid: bool, tracker: &mut Tracker) {
    let manifest = match store::read_manifest(root) {
        Ok(manifest) => manifest,
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            tracker.archive_issues.push(ArchiveIssue::ManifestMissing);
            return;
        }
        Err(error) => {
            tracker
                .archive_issues
                .push(ArchiveIssue::ManifestUnreadable {
                    detail: error.to_string(),
                });
            return;
        }
    };
    if manifest.format_version != MANIFEST_FORMAT_VERSION {
        tracker
            .archive_issues
            .push(ArchiveIssue::ManifestVersionUnsupported {
                found: manifest.format_version,
                expected: MANIFEST_FORMAT_VERSION,
            });
        return;
    }
    match manifest.relation(chain.len(), |index| {
        chain.get(index).map(|entry| &entry.entry_sha256)
    }) {
        ManifestRelation::Current => {}
        ManifestRelation::Behind if chain_valid => {
            tracker
                .archive_issues
                .push(ArchiveIssue::ManifestBehindLedger {
                    manifest_seq: manifest.record_count,
                    ledger_seq: chain.len(),
                });
        }
        ManifestRelation::Behind | ManifestRelation::Mismatch => {
            tracker.archive_issues.push(ArchiveIssue::ManifestMismatch {
                expected_head: manifest.head_entry_sha256.clone(),
                found_head: chain.last().map(|entry| entry.entry_sha256.clone()),
                expected_count: manifest.record_count,
                found_count: chain.len(),
            });
        }
    }
}

fn assertion_subject(value: &AssertionValue) -> AssertionSubject {
    match value {
        AssertionValue::Person { box_px, .. } => AssertionSubject::Face(box_px.map(f64::to_bits)),
        _ => AssertionSubject::Item,
    }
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
                tracker.references.insert(plane.path.as_str().to_owned());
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
                assertion_subject(&assertion.value),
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
                .map(|trace| !trace.revisions.contains(previous))
                .unwrap_or(true)
        })
        .map(|(record_id, _, previous)| (record_id, previous))
        .collect();
    for (record_id, previous) in dangling {
        tracker.fail(&record_id, IssueKind::DanglingSupersedes { previous });
    }
}

fn check_references(records: &[LedgerRecord], tracker: &mut Tracker) {
    for record in records {
        match record {
            LedgerRecord::Geometry(geometry) => {
                if let Some(region) = &geometry.front_region {
                    tracker.resolve(&geometry.id, &region.capture_id, &region.capture_sha256);
                }
                let back = &geometry.back_association;
                if let (Some(capture_id), Some(digest)) = (&back.capture_id, &back.capture_sha256) {
                    tracker.resolve(&geometry.id, capture_id, digest);
                }
            }
            LedgerRecord::Render(render) => {
                let reference = &render.immutable_original_ref;
                tracker.resolve(&render.id, &reference.capture_id, &reference.rgb_sha256);
            }
            LedgerRecord::Assertion(assertion) => {
                if let Some(evidence) = &assertion.evidence
                    && !tracker.captures.contains_key(&evidence.capture_id)
                {
                    tracker.fail(
                        &assertion.id,
                        IssueKind::DanglingCapture {
                            capture_id: evidence.capture_id.clone(),
                        },
                    );
                }
            }
            LedgerRecord::Capture(_) | LedgerRecord::Export(_) | LedgerRecord::Evaluation(_) => {}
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

fn check_orphans(root: &Path, references: &BTreeSet<String>, tracker: &mut Tracker) {
    let raw = fsx::raw_dir(root);
    let listing = match std::fs::read_dir(&raw) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            tracker.archive_issues.push(ArchiveIssue::RawDirUnreadable {
                detail: error.to_string(),
            });
            return;
        }
    };
    for entry in listing {
        let name = match entry {
            Ok(entry) => entry.file_name().to_string_lossy().into_owned(),
            Err(error) => {
                tracker.archive_issues.push(ArchiveIssue::RawDirUnreadable {
                    detail: error.to_string(),
                });
                continue;
            }
        };
        let relative = format!("{}/{name}", fsx::RAW_DIR);
        if !references.contains(&relative) {
            tracker
                .archive_issues
                .push(ArchiveIssue::OrphanAsset { path: relative });
        }
    }
}
