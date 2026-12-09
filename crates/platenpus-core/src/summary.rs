use platenpus_contracts::{AssertionState, BackStatus, LogicalItemId, ReceiptStatus};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::{ArchiveSummary, CoreError, LedgerEntry, LedgerRecord, fsx};

pub(crate) fn summarize(root: &Path, entries: &[LedgerEntry]) -> Result<ArchiveSummary, CoreError> {
    let mut captures = 0usize;
    let mut evaluation_runs = 0usize;
    let mut logical_items: BTreeSet<LogicalItemId> = BTreeSet::new();
    let mut assertions: BTreeMap<AssertionState, usize> = BTreeMap::new();
    let mut receipts: BTreeMap<ReceiptStatus, usize> = BTreeMap::new();
    let mut revisions: BTreeMap<LogicalItemId, Vec<u32>> = BTreeMap::new();
    let mut preserved_blank_backs: BTreeSet<LogicalItemId> = BTreeSet::new();
    for entry in entries {
        match entry.parse()? {
            LedgerRecord::Capture(_) => captures += 1,
            LedgerRecord::Geometry(geometry) => {
                let item = geometry.logical_item_id;
                revisions
                    .entry(item.clone())
                    .or_default()
                    .push(geometry.revision.get());
                if geometry.back_association.status == BackStatus::PairedBlank {
                    preserved_blank_backs.insert(item.clone());
                }
                logical_items.insert(item);
            }
            LedgerRecord::Assertion(assertion) => {
                *assertions.entry(assertion.state).or_insert(0) += 1;
                logical_items.insert(assertion.logical_item_id);
            }
            LedgerRecord::Render(render) => {
                logical_items.insert(render.logical_item_id);
            }
            LedgerRecord::Export(receipt) => {
                *receipts.entry(receipt.status).or_insert(0) += 1;
                logical_items.insert(receipt.logical_item_id);
            }
            LedgerRecord::Evaluation(_) => evaluation_runs += 1,
        }
    }
    for values in revisions.values_mut() {
        values.sort_unstable();
    }
    Ok(ArchiveSummary {
        archive_root: fsx::archive_root(root),
        capture_count: captures,
        logical_item_count: logical_items.len(),
        logical_item_ids: logical_items.into_iter().collect(),
        assertions_by_state: assertions,
        export_receipts_by_status: receipts,
        geometry_revisions_by_item: revisions,
        preserved_blank_backs: preserved_blank_backs.len(),
        evaluation_runs,
    })
}
