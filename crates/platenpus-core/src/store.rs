use platenpus_contracts::{
    Contract, ProducerVersion, RecordId, Revision, SchemaVersion, Sha256Digest,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::{CoreError, LedgerRecord, fsx};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestRequest {
    pub source_path: String,
    pub capture_id: String,
    pub batch_id: String,
    pub producer_version: String,
    pub captured_at_utc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveSummary {
    pub archive_root: String,
    pub capture_count: usize,
    pub logical_item_count: usize,
    pub logical_item_ids: Vec<String>,
    pub assertions_by_state: BTreeMap<String, usize>,
    pub export_receipts_by_status: BTreeMap<String, usize>,
    pub geometry_revisions_by_item: BTreeMap<String, Vec<u32>>,
    pub preserved_blank_backs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationIssue {
    pub record_id: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub ok: bool,
    pub records_checked: usize,
    pub assets_checked: usize,
    pub logical_items_checked: usize,
    pub issues: Vec<VerificationIssue>,
}

impl VerificationIssue {
    pub fn new(record_id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            record_id: record_id.into(),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestReceipt {
    pub capture_id: String,
    pub path: String,
    pub sha256: Sha256Digest,
    pub record: String,
}

pub struct ArchiveStore;

impl ArchiveStore {
    pub fn init(root: &std::path::Path) -> Result<ArchiveSummary, CoreError> {
        let archive = fsx::archive_root(root);
        Self::reject_existing(&archive)?;
        fsx::ensure_dir(&fsx::raw_dir(root))?;
        if !fsx::ledger_path(root).is_file() {
            fsx::write_atomic(&fsx::ledger_path(root), b"")?;
        }
        if !fsx::manifest_path(root).is_file() {
            fsx::write_atomic(&fsx::manifest_path(root), b"{}\n")?;
        }
        Self::status(root)
    }

    fn reject_existing(archive: &std::path::Path) -> Result<(), CoreError> {
        let entries = match std::fs::read_dir(archive) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => return Err(CoreError::io(archive, source)),
        };
        for entry in entries {
            let entry = entry.map_err(|source| CoreError::io(archive, source))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let known = matches!(
                name.as_str(),
                fsx::LEDGER_FILE | fsx::MANIFEST_FILE | fsx::RAW_DIR
            );
            if !known {
                return Err(CoreError::DirtyArchive(entry.path()));
            }
        }
        if fsx::manifest_path(archive.parent().unwrap_or(archive)).is_file() {
            return Err(CoreError::AlreadyInitialized(archive.to_path_buf()));
        }
        Ok(())
    }

    pub fn status(root: &std::path::Path) -> Result<ArchiveSummary, CoreError> {
        fsx::require_initialized(root)?;
        let records = Self::read_records(root)?;
        let summary = crate::summary::summarize(root, &records);
        Ok(summary)
    }

    pub fn read_records(root: &std::path::Path) -> Result<Vec<LedgerRecord>, CoreError> {
        fsx::read_lines(&fsx::ledger_path(root))?
            .iter()
            .map(|line| LedgerRecord::from_json(line))
            .collect()
    }

    pub fn append(root: &std::path::Path, record: &LedgerRecord) -> Result<(), CoreError> {
        record.validate()?;
        fsx::append_line(&fsx::ledger_path(root), &record.to_json()?)
    }

    pub fn ingest_file(
        root: &std::path::Path,
        request: IngestRequest,
    ) -> Result<IngestReceipt, CoreError> {
        fsx::require_initialized(root)?;
        let source = std::path::Path::new(&request.source_path);
        let bytes = std::fs::read(source).map_err(|error| CoreError::io(source, error))?;
        let digest = fsx::hash_bytes(&bytes)?;
        let file_name = source
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| CoreError::NotInitialized(source.to_path_buf()))?;
        let target = fsx::raw_dir(root).join(file_name);
        fsx::write_immutable(&target, &bytes)?;
        let capture = crate::capture::file_ingest(&request, &digest)?;
        let record = LedgerRecord::Capture(Box::new(capture));
        Self::append(root, &record)?;
        Ok(IngestReceipt {
            capture_id: request.capture_id,
            path: target.to_string_lossy().into_owned(),
            sha256: digest,
            record: record.to_json()?,
        })
    }

    pub fn verify(root: &std::path::Path) -> Result<VerificationReport, CoreError> {
        fsx::require_initialized(root)?;
        let records = Self::read_records(root)?;
        Ok(crate::verify::verify(root, &records))
    }

    pub fn seed_demo_box(root: &std::path::Path) -> Result<VerificationReport, CoreError> {
        if !fsx::manifest_path(root).is_file() {
            Self::init(root)?;
        }
        crate::demo::seed(root)?;
        Self::verify(root)
    }

    pub fn base_schema() -> SchemaVersion {
        SchemaVersion::of(Contract::CaptureV1)
    }

    pub fn producer(version: &str) -> Result<ProducerVersion, CoreError> {
        ProducerVersion::new(version).map_err(CoreError::Contract)
    }

    pub fn record_id(id: &str) -> Result<RecordId, CoreError> {
        RecordId::new(id).map_err(CoreError::Contract)
    }

    pub fn revision(value: u32) -> Result<Revision, CoreError> {
        Revision::new(value).map_err(CoreError::Contract)
    }
}
