use platenpus_contracts::{ChannelPlane, ExportIntentAndReceipt, ReceiptStatus};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::{LedgerRecord, VerificationIssue, VerificationReport, fsx};

struct Tracker {
    issues: Vec<VerificationIssue>,
    ids: BTreeSet<String>,
    captures: BTreeSet<String>,
    items: BTreeSet<String>,
    revisions: BTreeMap<String, Vec<u32>>,
    assets: usize,
}

impl Tracker {
    fn insert_id(&mut self, id: &str) {
        if !self.ids.insert(id.to_owned()) {
            self.fail(id, "duplicate record id");
        }
    }

    fn fail(&mut self, id: &str, detail: impl Into<String>) {
        self.issues.push(VerificationIssue::new(id, detail));
    }

    fn track_revision(&mut self, scope: String, revision: u32) {
        self.revisions.entry(scope).or_default().push(revision);
    }
}

pub fn verify(root: &Path, records: &[LedgerRecord]) -> VerificationReport {
    let mut tracker = Tracker {
        issues: Vec::new(),
        ids: BTreeSet::new(),
        captures: BTreeSet::new(),
        items: BTreeSet::new(),
        revisions: BTreeMap::new(),
        assets: 0,
    };
    for record in records {
        check_record(root, record, &mut tracker);
    }
    let non_monotonic: Vec<(String, Vec<u32>)> = tracker
        .revisions
        .iter()
        .filter(|(_, values)| values.windows(2).any(|pair| pair[1] <= pair[0]))
        .map(|(scope, values)| (scope.clone(), values.clone()))
        .collect();
    for (scope, values) in non_monotonic {
        tracker.fail(&scope, format!("non-monotonic revisions: {values:?}"));
    }
    check_export_duplicates(records, &mut tracker);
    VerificationReport {
        ok: tracker.issues.is_empty(),
        records_checked: records.len(),
        assets_checked: tracker.assets,
        logical_items_checked: tracker.items.len(),
        issues: std::mem::take(&mut tracker.issues),
    }
}

fn check_record(root: &Path, record: &LedgerRecord, tracker: &mut Tracker) {
    match record.validate() {
        Ok(()) => {}
        Err(error) => tracker.fail(record.token(), error.to_string()),
    }
    tracker.insert_id(record.token());
    match record {
        LedgerRecord::Capture(capture) => {
            tracker.captures.insert(capture.id.as_str().to_owned());
            for plane in &capture.channel_planes {
                tracker.assets += 1;
                check_asset(root, plane, tracker);
            }
        }
        LedgerRecord::Geometry(geometry) => {
            let item = geometry.logical_item_id.as_str().to_owned();
            tracker.items.insert(item.clone());
            tracker.track_revision(format!("geometry:{item}"), geometry.revision.get());
            if !geometry
                .back_association
                .preserved_in_archive
                .is_preserved()
            {
                tracker.fail(geometry.id.as_str(), "blank or captured back not preserved");
            }
        }
        LedgerRecord::Assertion(assertion) => {
            let item = assertion.logical_item_id.as_str().to_owned();
            tracker.items.insert(item.clone());
            tracker.track_revision(
                format!("assertion:{item}:{}", assertion.field_name.key()),
                assertion.revision.get(),
            );
            if let Some(evidence) = &assertion.evidence {
                if !tracker.captures.contains(evidence.capture_id.as_str()) {
                    tracker.fail(assertion.id.as_str(), "evidence capture not found");
                }
            }
        }
        LedgerRecord::Render(render) => {
            let item = render.logical_item_id.as_str().to_owned();
            tracker.items.insert(item.clone());
            tracker.track_revision(format!("render:{item}"), render.revision.get());
        }
        LedgerRecord::Export(receipt) => {
            let item = receipt.logical_item_id.as_str().to_owned();
            tracker.items.insert(item.clone());
            tracker.track_revision(
                format!("export:{item}:{}", receipt.attempt_id),
                receipt.revision.get(),
            );
        }
        LedgerRecord::Evaluation(evaluation) => {
            tracker.track_revision(
                format!("evaluation:{}", evaluation.corpus_id),
                evaluation.revision.get(),
            );
        }
    }
}

fn check_asset(root: &Path, plane: &ChannelPlane, tracker: &mut Tracker) {
    let candidate = root.join(&plane.path);
    if !candidate.is_file() {
        tracker.fail(
            plane.sha256.as_str(),
            format!("asset missing: {}", plane.path),
        );
        return;
    }
    match fsx::hash_file(&candidate) {
        Ok(actual) if actual == plane.sha256 => {}
        Ok(actual) => tracker.fail(
            plane.sha256.as_str(),
            format!("hash mismatch for {}: found {}", plane.path, actual),
        ),
        Err(error) => tracker.fail(plane.sha256.as_str(), error.to_string()),
    }
}

fn check_export_duplicates(records: &[LedgerRecord], tracker: &mut Tracker) {
    let mut reconciled: BTreeSet<(String, String, String)> = BTreeSet::new();
    for record in records {
        if let LedgerRecord::Export(receipt) = record {
            if receipt.status == ReceiptStatus::Reconciled {
                let key = duplicate_key(receipt);
                if !reconciled.insert(key) {
                    tracker.fail(receipt.id.as_str(), "duplicate reconciled export");
                }
            }
        }
    }
}

fn duplicate_key(receipt: &ExportIntentAndReceipt) -> (String, String, String) {
    (
        receipt.logical_item_id.as_str().to_owned(),
        format!("{:?}", receipt.destination.kind),
        receipt.payload_sha256.as_str().to_owned(),
    )
}
