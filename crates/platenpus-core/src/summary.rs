use platenpus_contracts::AssertionState;
use std::collections::BTreeMap;
use std::path::Path;

use crate::{ArchiveSummary, LedgerRecord, fsx};

fn state_key(state: AssertionState) -> &'static str {
    match state {
        AssertionState::Suggested => "suggested",
        AssertionState::Confirmed => "confirmed",
        AssertionState::Rejected => "rejected",
    }
}

fn status_key(status: platenpus_contracts::ReceiptStatus) -> &'static str {
    use platenpus_contracts::ReceiptStatus::*;
    match status {
        Queued => "queued",
        Submitted => "submitted",
        Succeeded => "succeeded",
        UncertainLostAck => "uncertain_lost_ack",
        FailedRetryable => "failed_retryable",
        FailedTerminal => "failed_terminal",
        Reconciled => "reconciled",
    }
}

pub fn summarize(root: &Path, records: &[LedgerRecord]) -> ArchiveSummary {
    let mut capture_count = 0usize;
    let mut assertions = BTreeMap::new();
    let mut receipts = BTreeMap::new();
    let mut revisions: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let mut preserved_blank_backs = 0usize;
    for record in records {
        match record {
            LedgerRecord::Capture(_) => capture_count += 1,
            LedgerRecord::Geometry(geometry) => {
                let item = geometry.logical_item_id.as_str().to_owned();
                revisions
                    .entry(item)
                    .or_default()
                    .push(geometry.revision.get());
                if geometry.back_association.blank_back_detected {
                    preserved_blank_backs += 1;
                }
            }
            LedgerRecord::Assertion(assertion) => {
                *assertions
                    .entry(state_key(assertion.state).to_owned())
                    .or_insert(0) += 1;
            }
            LedgerRecord::Export(receipt) => {
                *receipts
                    .entry(status_key(receipt.status).to_owned())
                    .or_insert(0) += 1;
            }
            LedgerRecord::Render(_) | LedgerRecord::Evaluation(_) => {}
        }
    }
    for values in revisions.values_mut() {
        values.sort_unstable();
    }
    ArchiveSummary {
        archive_root: root.to_string_lossy().into_owned(),
        capture_count,
        logical_item_count: revisions.len(),
        logical_item_ids: revisions.keys().cloned().collect(),
        assertions_by_state: assertions,
        export_receipts_by_status: receipts,
        geometry_revisions_by_item: revisions,
        preserved_blank_backs,
    }
}

pub fn raw_files(root: &Path) -> Result<Vec<std::path::PathBuf>, crate::CoreError> {
    let dir = fsx::raw_dir(root);
    let mut paths: Vec<_> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(source) => return Err(crate::CoreError::io(&dir, source)),
    };
    paths.sort();
    Ok(paths)
}
