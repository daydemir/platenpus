use std::path::Path;

use crate::{CoreError, LedgerRecord, fsx};

pub mod bytes;
mod records;

pub use records::{assertion_records, export_records, geometry_records, render_records};

pub const BATCH_ID: &str = "box_demo_003";

pub fn seed(root: &Path) -> Result<(), CoreError> {
    let front = bytes::front_capture();
    let back = bytes::back_capture();
    let front_sha = fsx::hash_bytes(&front)?;
    let back_sha = fsx::hash_bytes(&back)?;
    fsx::write_immutable(&fsx::raw_dir(root).join(bytes::FRONT_FILE), &front)?;
    fsx::write_immutable(&fsx::raw_dir(root).join(bytes::BACK_FILE), &back)?;
    let mut records: Vec<LedgerRecord> = records::capture_records(&front_sha, &back_sha)?
        .into_iter()
        .map(|capture| LedgerRecord::Capture(Box::new(capture)))
        .collect();
    records.extend(
        geometry_records(&front_sha, &back_sha)?
            .into_iter()
            .map(|record| LedgerRecord::Geometry(Box::new(record))),
    );
    records.extend(
        render_records()?
            .into_iter()
            .map(|record| LedgerRecord::Render(Box::new(record))),
    );
    records.extend(
        assertion_records()?
            .into_iter()
            .map(|record| LedgerRecord::Assertion(Box::new(record))),
    );
    records.extend(
        export_records()?
            .into_iter()
            .map(|record| LedgerRecord::Export(Box::new(record))),
    );
    for record in &records {
        crate::store::ArchiveStore::append(root, record)?;
    }
    Ok(())
}
