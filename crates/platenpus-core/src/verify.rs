use platenpus_contracts::{
    BackStatus, ChannelPlane, ExportIntentAndReceipt, ReceiptStatus, RecordId, Sha256Digest,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::{
    ArchiveManifest, IssueKind, LedgerEntry, LedgerRecord, VerificationIssue, VerificationReport,
    fsx, store,
};

struct Tracker {
    issues: Vec<VerificationIssue>,
    archive_issues: Vec<IssueKind>,
    ids: BTreeSet<RecordId>,
    captures: BTreeMap<RecordId, Sha256Digest>,
    items: BTreeSet<platenpus_contracts::LogicalItemId>,
    revisions: BTreeMap<(RecordId, String), Vec<u32>>,
    assets: usize,
}

impl Tracker {
    fn fail(&mut self, record_id: &RecordId, kind: IssueKind) {
        self.issues
            .push(VerificationIssue::new(record_id.clone(), kind));
    }

    fn track(&mut self, record_id: &RecordId, scope: &str, revision: u32) {
        let key = (record_id.clone(), scope.to_owned());
        self.revisions.entry(key).or_default().push(revision);
    }

    fn resolve(&mut self, record_id: &RecordId, capture_id: &RecordId, digest: &Sha256Digest) {
        match self.captures.get(capture_id) {
            None => self.fail(
                record_id,
                IssueKind::DanglingCapture {
                    capture_id: capture_id.clone(),
                },
            ),
            Some(found) if found != digest => self.fail(
                record_id,
                IssueKind::CaptureHashMismatch {
                    capture_id: capture_id.clone(),
                    found: found.clone(),
                },
            ),
            Some(_) => {}
        }
    }
}

pub fn verify(root: &Path, entries: &[LedgerEntry]) -> VerificationReport {
    let mut tracker = Tracker {
        issues: Vec::new(),
        archive_issues: Vec::new(),
        ids: BTreeSet::new(),
        captures: BTreeMap::new(),
        items: BTreeSet::new(),
        revisions: BTreeMap::new(),
        assets: 0,
    };
    check_chain(
        entries,
        store::read_manifest(root).ok().as_ref(),
        &mut tracker,
    );
    for entry in entries {
        check_record(root, entry, &mut tracker);
    }
    check_revisions(&mut tracker);
    check_references(entries, &mut tracker);
    check_export_duplicates(entries, &mut tracker);
    VerificationReport {
        ok: tracker.issues.is_empty() && tracker.archive_issues.is_empty(),
        records_checked: entries.len(),
        assets_checked: tracker.assets,
        logical_items_checked: tracker.items.len(),
        archive_issues: tracker.archive_issues,
        issues: tracker.issues,
    }
}

fn check_chain(entries: &[LedgerEntry], manifest: Option<&ArchiveManifest>, tracker: &mut Tracker) {
    let mut previous: Option<Sha256Digest> = None;
    for entry in entries {
        if entry.verify_chain_link(previous.as_ref()).is_err() {
            let id = entry.record.token().clone();
            let sha = entry.entry_sha256.clone();
            tracker.fail(&id, IssueKind::ChainMismatch { entry_sha256: sha });
        }
        previous = Some(entry.entry_sha256.clone());
    }
    let Some(manifest) = manifest else {
        tracker.archive_issues.push(IssueKind::ManifestMissing);
        return;
    };
    let head_matches = manifest.head_entry_sha256 == previous;
    let count_matches = manifest.record_count == entries.len();
    if !head_matches || !count_matches {
        tracker.archive_issues.push(IssueKind::ManifestMismatch {
            expected_head: manifest.head_entry_sha256.clone(),
            found_head: previous,
            expected_count: manifest.record_count,
            found_count: entries.len(),
        });
    }
}

fn check_record(root: &Path, entry: &LedgerEntry, tracker: &mut Tracker) {
    let record = &entry.record;
    let id = record.token().clone();
    if let Err(error) = record.validate() {
        tracker.fail(&id, IssueKind::InvalidContract(error));
    }
    if !tracker.ids.insert(id.clone()) {
        tracker.fail(&id, IssueKind::DuplicateId);
    }
    let item = match record {
        LedgerRecord::Capture(capture) => {
            tracker
                .captures
                .insert(capture.id.clone(), capture.channel_planes[0].sha256.clone());
            for plane in &capture.channel_planes {
                tracker.assets += 1;
                check_asset(root, &capture.id, plane, tracker);
            }
            return;
        }
        LedgerRecord::Geometry(geometry) => {
            let back = &geometry.back_association;
            if !back.preserved_in_archive.is_preserved()
                || (back.status == BackStatus::PairedBlank && !back.blank_back_detected)
            {
                tracker.fail(&geometry.id, IssueKind::BlankBackNotPreserved);
            }
            tracker.track(&geometry.id, "geometry", geometry.revision.get());
            geometry.logical_item_id.clone()
        }
        LedgerRecord::Assertion(assertion) => {
            let scope = format!("assertion:{}", assertion.field_name.key());
            tracker.track(&assertion.id, &scope, assertion.revision.get());
            assertion.logical_item_id.clone()
        }
        LedgerRecord::Render(render) => {
            tracker.track(&render.id, "render", render.revision.get());
            render.logical_item_id.clone()
        }
        LedgerRecord::Export(receipt) => {
            let scope = format!("export:{}", receipt.attempt_id);
            tracker.track(&receipt.id, &scope, receipt.revision.get());
            receipt.logical_item_id.clone()
        }
        LedgerRecord::Evaluation(evaluation) => {
            tracker.track(&evaluation.id, "evaluation", evaluation.revision.get());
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
        Err(_) => IssueKind::AssetMissing {
            path: plane.path.clone(),
        },
    };
    tracker.fail(capture_id, kind);
}

fn check_revisions(tracker: &mut Tracker) {
    for ((record_id, _), revisions) in &tracker.revisions {
        if revisions.windows(2).any(|pair| pair[1] <= pair[0]) {
            tracker.issues.push(VerificationIssue::new(
                record_id.clone(),
                IssueKind::NonMonotonicRevision {
                    revisions: revisions.clone(),
                },
            ));
        }
    }
}

fn check_references(entries: &[LedgerEntry], tracker: &mut Tracker) {
    for entry in entries {
        match &entry.record {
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
                if let Some(evidence) = &assertion.evidence {
                    let found = tracker.captures.get(&evidence.capture_id).cloned();
                    match found {
                        Some(digest) => {
                            tracker.resolve(&assertion.id, &evidence.capture_id, &digest)
                        }
                        None => tracker.fail(
                            &assertion.id,
                            IssueKind::DanglingCapture {
                                capture_id: evidence.capture_id.clone(),
                            },
                        ),
                    }
                }
            }
            LedgerRecord::Capture(_) | LedgerRecord::Export(_) | LedgerRecord::Evaluation(_) => {}
        }
    }
}

fn check_export_duplicates(entries: &[LedgerEntry], tracker: &mut Tracker) {
    let mut reconciled: BTreeSet<(platenpus_contracts::LogicalItemId, String, Sha256Digest)> =
        BTreeSet::new();
    for entry in entries {
        if let LedgerRecord::Export(receipt) = &entry.record {
            if receipt.status == ReceiptStatus::Reconciled
                && !reconciled.insert(duplicate_key(receipt))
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
}

fn duplicate_key(
    receipt: &ExportIntentAndReceipt,
) -> (platenpus_contracts::LogicalItemId, String, Sha256Digest) {
    (
        receipt.logical_item_id.clone(),
        format!("{:?}", receipt.destination.kind),
        receipt.payload_sha256.clone(),
    )
}
