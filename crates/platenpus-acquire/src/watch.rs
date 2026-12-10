use platenpus_contracts::{BatchId, PhysicalSide, ProducerVersion, RecordId, Sha256Digest};
use platenpus_core::{IngestRequest, SealedReceipt, archived_digests, hash_file, ingest_file};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::bitdepth;
use crate::error::AcquireError;

const DEFAULT_STABILITY_WINDOW: Duration = Duration::from_millis(40);
const SUPPORTED_EXTENSIONS: [&str; 5] = ["png", "tif", "tiff", "jpg", "jpeg"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchOptions {
    pub stability_window: Duration,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            stability_window: DEFAULT_STABILITY_WINDOW,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderIngestRequest {
    pub folder: PathBuf,
    pub batch_id: BatchId,
    pub side: PhysicalSide,
    pub producer_version: ProducerVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum FolderReject {
    Empty { file_name: String },
    Unstable { file_name: String },
    Unreadable { file_name: String, detail: String },
    Corrupt { file_name: String, detail: String },
    InvalidName { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FolderIngestReport {
    pub ingested: Vec<SealedReceipt>,
    pub skipped_existing: Vec<String>,
    pub rejected: Vec<FolderReject>,
}

pub fn ingest_folder(
    root: &Path,
    request: &FolderIngestRequest,
    options: &WatchOptions,
) -> Result<FolderIngestReport, AcquireError> {
    let existing = archived_digests(root)?;
    let mut discovered = existing.clone();
    let mut report = FolderIngestReport {
        ingested: Vec::new(),
        skipped_existing: Vec::new(),
        rejected: Vec::new(),
    };
    for path in source_files(&request.folder)? {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            report.rejected.push(FolderReject::InvalidName {
                path: path.display().to_string(),
            });
            continue;
        };
        let file_name = file_name.to_owned();
        let candidate = match stable_candidate(&path, &file_name, options) {
            Ok(candidate) => candidate,
            Err(reject) => {
                report.rejected.push(reject);
                continue;
            }
        };
        if existing.contains(&candidate) {
            report.skipped_existing.push(file_name);
            continue;
        }
        if !discovered.insert(candidate.clone()) {
            report.skipped_existing.push(file_name);
            continue;
        }
        if let Err(error) = bitdepth::inspect_file(&path) {
            report.rejected.push(FolderReject::Corrupt {
                file_name,
                detail: error.to_string(),
            });
            continue;
        }
        let capture_id = RecordId::new(format!("cap_{}", candidate.hex()))?;
        let receipt = ingest_file(
            root,
            IngestRequest {
                source_path: path,
                icc_profile: None,
                ir_plane: None,
                capture_id,
                batch_id: request.batch_id.clone(),
                side: request.side,
                producer_version: request.producer_version.clone(),
            },
        )?;
        report.ingested.push(receipt);
    }
    Ok(report)
}

fn source_files(folder: &Path) -> Result<Vec<PathBuf>, AcquireError> {
    let entries = std::fs::read_dir(folder).map_err(|source| AcquireError::io(folder, source))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| AcquireError::io(folder, source))?;
        let path = entry.path();
        let supported = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                SUPPORTED_EXTENSIONS
                    .iter()
                    .any(|supported| supported.eq_ignore_ascii_case(extension))
            });
        let regular = entry
            .file_type()
            .map_err(|source| AcquireError::io(&path, source))?
            .is_file();
        if supported && regular {
            paths.push(path);
        }
    }
    paths.sort_by_key(|path| file_sort_key(path));
    Ok(paths)
}

fn file_sort_key(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .unwrap_or_default()
}

fn stable_candidate(
    path: &Path,
    file_name: &str,
    options: &WatchOptions,
) -> Result<Sha256Digest, FolderReject> {
    let first = metadata(path, file_name)?;
    if first.len() == 0 {
        return Err(FolderReject::Empty {
            file_name: file_name.to_owned(),
        });
    }
    std::thread::sleep(options.stability_window);
    let second = metadata(path, file_name)?;
    if second.len() != first.len()
        || second.modified().ok() != first.modified().ok()
        || !second.is_file()
    {
        return Err(FolderReject::Unstable {
            file_name: file_name.to_owned(),
        });
    }
    hash_file(path).map_err(|source| FolderReject::Unreadable {
        file_name: file_name.to_owned(),
        detail: source.to_string(),
    })
}

fn metadata(path: &Path, file_name: &str) -> Result<std::fs::Metadata, FolderReject> {
    std::fs::metadata(path).map_err(|source| FolderReject::Unreadable {
        file_name: file_name.to_owned(),
        detail: source.to_string(),
    })
}
