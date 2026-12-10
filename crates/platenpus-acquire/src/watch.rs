use platenpus_contracts::{BatchId, PhysicalSide, ProducerVersion, RecordId, Sha256Digest};
use platenpus_core::{IngestRequest, SealedReceipt, archived_digests, ingest_file};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::AcquireError;

const STABILITY_WINDOW: Duration = Duration::from_millis(40);
const SUPPORTED_EXTENSIONS: [&str; 5] = ["png", "tif", "tiff", "jpg", "jpeg"];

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
}

impl FolderReject {
    pub fn file_name(&self) -> &str {
        match self {
            Self::Empty { file_name }
            | Self::Unstable { file_name }
            | Self::Unreadable { file_name, .. } => file_name,
        }
    }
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
) -> Result<FolderIngestReport, AcquireError> {
    let existing = archived_digests(root)?;
    let mut discovered = existing.clone();
    let mut report = FolderIngestReport {
        ingested: Vec::new(),
        skipped_existing: Vec::new(),
        rejected: Vec::new(),
    };
    for path in source_files(&request.folder)? {
        let file_name = match path.file_name().and_then(|name| name.to_str()) {
            Some(name) => name.to_owned(),
            None => continue,
        };
        let candidate = match stable_candidate(&path, &file_name) {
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

fn stable_candidate(path: &Path, file_name: &str) -> Result<Sha256Digest, FolderReject> {
    let first = std::fs::metadata(path).map_err(|source| FolderReject::Unreadable {
        file_name: file_name.to_owned(),
        detail: source.to_string(),
    })?;
    if first.len() == 0 {
        return Err(FolderReject::Empty {
            file_name: file_name.to_owned(),
        });
    }
    std::thread::sleep(STABILITY_WINDOW);
    let second = std::fs::metadata(path).map_err(|source| FolderReject::Unreadable {
        file_name: file_name.to_owned(),
        detail: source.to_string(),
    })?;
    if second.len() != first.len() || second.is_dir() {
        return Err(FolderReject::Unstable {
            file_name: file_name.to_owned(),
        });
    }
    hash_file(path).map_err(|source| FolderReject::Unreadable {
        file_name: file_name.to_owned(),
        detail: source.to_string(),
    })
}

fn hash_file(path: &Path) -> Result<Sha256Digest, AcquireError> {
    let mut file = std::fs::File::open(path).map_err(|source| AcquireError::io(path, source))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|source| AcquireError::io(path, source))?;
        if read == 0 {
            return Ok(Sha256Digest::from_bytes(hasher.finalize().into()));
        }
        hasher.update(&buffer[..read]);
    }
}
