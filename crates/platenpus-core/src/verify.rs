use platenpus_contracts::{
    BackStatus, ChannelPlane, DestinationKind, FieldName, LogicalItemId, ReceiptStatus, RecordId,
    Sha256Digest,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ledger::MANIFEST_FORMAT_VERSION;
use crate::{
    ArchiveIssue, ArchiveManifest, CoreError, IssueKind, LedgerEntry, LedgerRecord,
    VerificationIssue, VerificationReport, fsx, store,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RevisionScope {
    Geometry(LogicalItemId),
    Assertion(LogicalItemId, FieldName),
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

    fn fail_unparsed(&mut self, digest: &Sha256Digest, kind: IssueKind) {
        if let Ok(record_id) = RecordId::new(digest.as_str()) {
            self.fail(&record_id, kind);
        }
    }

    fn track(&mut self, record_id: &RecordId, scope: RevisionScope, revision: u32) {
        let trace = self.scopes.entry(scope).or_default();
        trace.revisions.push(revision);
        trace.record_ids.push(record_id.clone());
    }

    fn track_supersede(
        &mut self,
        record_id: &RecordId,
        scope: RevisionScope,
        previous: Option<u32>,
    ) {
        if let Some(previous) = previous {
            self.supersedes.push((record_id.clone(), scope, previous));
        }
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

pub fn verify(root: &Path, entries: &[LedgerEntry]) -> VerificationReport {
    let mut tracker = Tracker::new();
    let chain_valid = check_chain(entries, &mut tracker);
    check_manifest(root, entries, chain_valid, &mut tracker);
    for entry in entries {
        check_record(root, entry, &mut tracker);
    }
    check_revisions(&mut tracker);
    check_references(entries, &mut tracker);
    check_export_duplicates(entries, &mut tracker);
    let references = tracker.references.clone();
    check_orphans(root, &references, &mut tracker);
    let ok = tracker.issues.is_empty() && tracker.archive_issues.is_empty();
    VerificationReport {
        ok,
        records_checked: entries.len(),
        assets_checked: tracker.assets,
        logical_items_checked: tracker.items.len(),
        archive_issues: tracker.archive_issues,
        issues: tracker.issues,
    }
}

fn check_chain(entries: &[LedgerEntry], tracker: &mut Tracker) -> bool {
    let mut previous: Option<Sha256Digest> = None;
    let mut valid = true;
    for entry in entries {
        if entry.verify_chain_link(previous.as_ref()).is_err() {
            valid = false;
            let kind = IssueKind::ChainMismatch {
                entry_sha256: entry.entry_sha256.clone(),
            };
            match entry.parse() {
                Ok(record) => tracker.fail(record.id(), kind),
                Err(_) => tracker.fail_unparsed(&entry.entry_sha256, kind),
            }
        }
        previous = Some(entry.entry_sha256.clone());
    }
    valid
}

fn check_manifest(root: &Path, entries: &[LedgerEntry], chain_valid: bool, tracker: &mut Tracker) {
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
    if manifest.matches(entries) {
        return;
    }
    if chain_valid && manifest_is_prefix(&manifest, entries) {
        tracker
            .archive_issues
            .push(ArchiveIssue::ManifestBehindLedger {
                manifest_seq: manifest.record_count,
                ledger_seq: entries.len(),
            });
        return;
    }
    tracker.archive_issues.push(ArchiveIssue::ManifestMismatch {
        expected_head: manifest.head_entry_sha256.clone(),
        found_head: entries.last().map(|entry| entry.entry_sha256.clone()),
        expected_count: manifest.record_count,
        found_count: entries.len(),
    });
}

fn manifest_is_prefix(manifest: &ArchiveManifest, entries: &[LedgerEntry]) -> bool {
    if manifest.record_count >= entries.len() {
        return false;
    }
    match manifest.head_entry_sha256.as_ref() {
        None => manifest.record_count == 0,
        Some(head) => {
            entries
                .get(manifest.record_count.wrapping_sub(1))
                .map(|entry| &entry.entry_sha256 == head)
                == Some(true)
        }
    }
}

fn check_record(root: &Path, entry: &LedgerEntry, tracker: &mut Tracker) {
    let Ok(record) = entry.parse() else {
        return;
    };
    let id = record.id().clone();
    if let Err(error) = record.validate() {
        tracker.fail(&id, IssueKind::InvalidContract(error));
    }
    if !tracker.ids.insert(id.clone()) {
        tracker.fail(&id, IssueKind::DuplicateId);
    }
    let item = match &record {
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
            return;
        }
        LedgerRecord::Geometry(geometry) => {
            let back = &geometry.back_association;
            if back.status == BackStatus::PairedBlank && !back.blank_back_detected {
                tracker.fail(&geometry.id, IssueKind::BlankBackNotRecorded);
            }
            tracker.track(
                &geometry.id,
                RevisionScope::Geometry(geometry.logical_item_id.clone()),
                geometry.revision.get(),
            );
            geometry.logical_item_id.clone()
        }
        LedgerRecord::Assertion(assertion) => {
            let scope =
                RevisionScope::Assertion(assertion.logical_item_id.clone(), assertion.field_name);
            tracker.track(&assertion.id, scope.clone(), assertion.revision.get());
            tracker.track_supersede(
                &assertion.id,
                scope,
                assertion.superseded_revision.map(|revision| revision.get()),
            );
            assertion.logical_item_id.clone()
        }
        LedgerRecord::Render(render) => {
            tracker.track(
                &render.id,
                RevisionScope::Render(render.logical_item_id.clone()),
                render.revision.get(),
            );
            render.logical_item_id.clone()
        }
        LedgerRecord::Export(receipt) => {
            tracker.track(
                &receipt.id,
                RevisionScope::Export(receipt.logical_item_id.clone(), receipt.destination.kind),
                receipt.revision.get(),
            );
            receipt.logical_item_id.clone()
        }
        LedgerRecord::Evaluation(evaluation) => {
            tracker.track(
                &evaluation.id,
                RevisionScope::Evaluation(evaluation.id.clone()),
                evaluation.revision.get(),
            );
            return;
        }
    };
    tracker.items.insert(item);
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

fn check_references(entries: &[LedgerEntry], tracker: &mut Tracker) {
    for entry in entries {
        let Ok(record) = entry.parse() else {
            continue;
        };
        match &record {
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

fn check_export_duplicates(entries: &[LedgerEntry], tracker: &mut Tracker) {
    let mut reconciled: BTreeSet<(LogicalItemId, DestinationKind)> = BTreeSet::new();
    for entry in entries {
        let Ok(LedgerRecord::Export(receipt)) = entry.parse() else {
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
            tracker
                .archive_issues
                .push(ArchiveIssue::ManifestUnreadable {
                    detail: error.to_string(),
                });
            return;
        }
    };
    for entry in listing.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let relative = format!("{}/{name}", fsx::RAW_DIR);
        if references.contains(&relative) {
            continue;
        }
        let Ok(path) = platenpus_contracts::RelativeAssetPath::new(relative) else {
            continue;
        };
        if let Ok(record_id) = RecordId::new(name) {
            tracker.fail(&record_id, IssueKind::OrphanAsset { path });
        }
    }
}
