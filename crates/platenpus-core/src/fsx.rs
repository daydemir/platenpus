use platenpus_contracts::{RelativeAssetPath, Sha256Digest};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::CoreError;

pub const ARCHIVE_DIR: &str = "archive";
pub const RAW_DIR: &str = "raw";
pub const LEDGER_FILE: &str = "ledger.jsonl";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const LOCK_FILE: &str = ".lock";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn archive_root(root: &Path) -> PathBuf {
    root.join(ARCHIVE_DIR)
}

pub fn raw_dir(root: &Path) -> PathBuf {
    archive_root(root).join(RAW_DIR)
}

pub fn ledger_path(root: &Path) -> PathBuf {
    archive_root(root).join(LEDGER_FILE)
}

pub fn manifest_path(root: &Path) -> PathBuf {
    archive_root(root).join(MANIFEST_FILE)
}

pub fn lock_path(root: &Path) -> PathBuf {
    archive_root(root).join(LOCK_FILE)
}

pub fn hash_bytes(bytes: &[u8]) -> Result<Sha256Digest, CoreError> {
    Sha256Digest::from_hex(&hex::encode(Sha256::digest(bytes))).map_err(CoreError::Contract)
}

pub fn hash_file(path: &Path) -> Result<Sha256Digest, CoreError> {
    let bytes = fs::read(path).map_err(|source| CoreError::io(path, source))?;
    hash_bytes(&bytes)
}

pub fn ensure_dir(path: &Path) -> Result<(), CoreError> {
    fs::create_dir_all(path).map_err(|source| CoreError::io(path, source))
}

pub fn ensure_root(root: &Path) -> Result<(), CoreError> {
    ensure_dir(&archive_root(root))?;
    ensure_dir(&raw_dir(root))
}

pub fn raw_asset_path(
    digest: &Sha256Digest,
    extension: &str,
) -> Result<RelativeAssetPath, CoreError> {
    RelativeAssetPath::new(format!("{RAW_DIR}/{}.{extension}", digest.hex()))
        .map_err(CoreError::Contract)
}

pub struct ArchiveLock {
    file: File,
}

impl ArchiveLock {
    pub fn acquire(root: &Path) -> Result<Self, CoreError> {
        ensure_dir(&archive_root(root))?;
        let path = lock_path(root);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| CoreError::io(&path, source))?;
        file.lock().map_err(|source| CoreError::io(&path, source))?;
        Ok(Self { file })
    }
}

impl Drop for ArchiveLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub fn sync_dir(path: &Path) -> Result<(), CoreError> {
    let directory = File::open(path).map_err(|source| CoreError::io(path, source))?;
    directory
        .sync_all()
        .map_err(|source| CoreError::io(path, source))
}

fn temp_path(path: &Path) -> Result<PathBuf, CoreError> {
    let parent = parent_of(path)?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| CoreError::NonUtf8Path(path.to_path_buf()))?;
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(".{name}.{}.{counter}.tmp", std::process::id())))
}

fn discard(path: &Path) {
    let _ = fs::remove_file(path);
}

fn parent_of(path: &Path) -> Result<&Path, CoreError> {
    path.parent()
        .ok_or_else(|| CoreError::io(path, std::io::Error::from(std::io::ErrorKind::InvalidInput)))
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let parent = parent_of(path)?;
    ensure_dir(parent)?;
    let temp = temp_path(path)?;
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|source| CoreError::io(&temp, source))
        .and_then(|mut file| {
            file.write_all(bytes)
                .map_err(|source| CoreError::io(&temp, source))?;
            file.sync_all()
                .map_err(|source| CoreError::io(&temp, source))
        })
        .and_then(|()| fs::rename(&temp, path).map_err(|source| CoreError::io(path, source)));
    if written.is_err() {
        discard(&temp);
        return written;
    }
    sync_dir(parent)
}

pub fn staged_asset(path: &Path, bytes: &[u8], digest: &Sha256Digest) -> Result<bool, CoreError> {
    match hash_file(path) {
        Ok(found) if &found == digest => return Ok(false),
        Ok(_) => return Err(CoreError::CorruptAsset(path.to_path_buf())),
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let parent = parent_of(path)?;
    ensure_dir(parent)?;
    let temp = temp_path(path)?;
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|source| CoreError::io(&temp, source))
        .and_then(|mut file| {
            file.write_all(bytes)
                .map_err(|source| CoreError::io(&temp, source))?;
            file.sync_all()
                .map_err(|source| CoreError::io(&temp, source))
        })
        .and_then(|()| fs::rename(&temp, path).map_err(|source| CoreError::io(path, source)));
    if let Err(error) = written {
        discard(&temp);
        return Err(error);
    }
    sync_dir(parent)?;
    Ok(true)
}

pub fn append_line(path: &Path, line: &str) -> Result<(), CoreError> {
    let parent = parent_of(path)?;
    ensure_dir(parent)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|source| CoreError::io(path, source))?;
    file.write_all(format!("{line}\n").as_bytes())
        .map_err(|source| CoreError::io(path, source))?;
    file.sync_data()
        .map_err(|source| CoreError::io(path, source))?;
    sync_dir(parent)
}

pub fn read_lines(path: &Path) -> Result<Vec<String>, CoreError> {
    let text = fs::read_to_string(path).map_err(|source| CoreError::io(path, source))?;
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            if line.trim().is_empty() {
                Err(CoreError::EmptyLedgerLine(index + 1))
            } else {
                Ok(line.to_owned())
            }
        })
        .collect()
}

pub fn read_bytes(path: &Path) -> Result<Vec<u8>, CoreError> {
    fs::read(path).map_err(|source| CoreError::io(path, source))
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, CoreError> {
    let bytes = read_bytes(path)?;
    serde_json::from_slice(&bytes).map_err(CoreError::Json)
}

pub fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), CoreError> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(CoreError::Json)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

pub fn remove_file(path: &Path) -> Result<(), CoreError> {
    fs::remove_file(path).map_err(|source| CoreError::io(path, source))
}

pub fn require_initialized(root: &Path) -> Result<(), CoreError> {
    if manifest_path(root).is_file() && ledger_path(root).is_file() {
        Ok(())
    } else {
        Err(CoreError::NotInitialized(root.to_path_buf()))
    }
}

pub fn require_ledger(root: &Path) -> Result<(), CoreError> {
    if ledger_path(root).is_file() {
        Ok(())
    } else {
        Err(CoreError::NotInitialized(root.to_path_buf()))
    }
}
