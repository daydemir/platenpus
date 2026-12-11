use platenpus_contracts::{BatchId, PhysicalSide, ProducerVersion, RecordId};
use platenpus_core::{IngestRequest, SealedReceipt, archived_digests, hash_file, ingest_file};
use serde::Serialize;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::error::AcquireError;
use crate::{CancelToken, bitdepth};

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
    let mut discovered = archived_digests(root)?;
    let mut report = FolderIngestReport {
        ingested: Vec::new(),
        skipped_existing: Vec::new(),
        rejected: Vec::new(),
    };
    let mut candidates = Vec::new();
    for path in source_files(&request.folder)? {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            report.rejected.push(FolderReject::InvalidName {
                path: path.display().to_string(),
            });
            continue;
        };
        let file_name = file_name.to_owned();
        match snapshot(&path, &file_name) {
            Ok(first) if first.0 == 0 => report.rejected.push(FolderReject::Empty { file_name }),
            Ok(first) => candidates.push((path, file_name, first)),
            Err(reject) => report.rejected.push(reject),
        }
    }
    if !candidates.is_empty() {
        std::thread::sleep(options.stability_window);
    }
    let mut stable = Vec::new();
    for (path, file_name, first) in candidates {
        match snapshot(&path, &file_name) {
            Ok(second) if first == second && second.2 => stable.push((path, file_name)),
            Ok(_) => report.rejected.push(FolderReject::Unstable { file_name }),
            Err(reject) => report.rejected.push(reject),
        }
    }
    for (path, file_name) in stable {
        let candidate = match hash_file(&path) {
            Ok(digest) => digest,
            Err(error) => {
                report.rejected.push(FolderReject::Unreadable {
                    file_name,
                    detail: error.to_string(),
                });
                continue;
            }
        };
        if discovered.contains(&candidate) {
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
        discovered.insert(candidate);
        report.ingested.push(receipt);
    }
    Ok(report)
}

pub fn watch_folder(
    root: &Path,
    request: &FolderIngestRequest,
    options: &WatchOptions,
    poll_interval: Duration,
    max_passes: Option<NonZeroUsize>,
    cancel: &CancelToken,
) -> Result<(), AcquireError> {
    let mut remaining = max_passes.map(NonZeroUsize::get);
    while !cancel.is_cancelled() {
        ingest_folder(root, request, options)?;
        if let Some(passes) = remaining.as_mut() {
            *passes -= 1;
            if *passes == 0 {
                break;
            }
        }
        let started = Instant::now();
        while !cancel.is_cancelled() {
            let remaining = poll_interval.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }
    Ok(())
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
    paths.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    Ok(paths)
}

type Snapshot = (u64, std::time::SystemTime, bool);

fn snapshot(path: &Path, file_name: &str) -> Result<Snapshot, FolderReject> {
    let unreadable = |source: std::io::Error| FolderReject::Unreadable {
        file_name: file_name.to_owned(),
        detail: source.to_string(),
    };
    let metadata = std::fs::metadata(path).map_err(unreadable)?;
    Ok((
        metadata.len(),
        metadata.modified().map_err(unreadable)?,
        metadata.is_file(),
    ))
}
