use platenpus_contracts::{RelativeAssetPath, Sha256Digest};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::CoreError;

pub const ARCHIVE_DIR: &str = "archive";
pub const RAW_DIR: &str = "raw";
pub const LEDGER_FILE: &str = "ledger.jsonl";
pub const MANIFEST_FILE: &str = "manifest.json";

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

pub fn hash_bytes(bytes: &[u8]) -> Result<Sha256Digest, CoreError> {
    Sha256Digest::from_hex(&hex::encode(Sha256::digest(bytes))).map_err(CoreError::Contract)
}

pub fn hash_file(path: &Path) -> Result<Sha256Digest, CoreError> {
    let bytes = fs::read(path).map_err(|source| CoreError::io(path, source))?;
    hash_bytes(&bytes)
}

pub fn hash_str(text: &str) -> Result<Sha256Digest, CoreError> {
    hash_bytes(text.as_bytes())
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

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let parent = parent_of(path)?;
    ensure_dir(parent)?;
    let temp = parent.join(format!(".{}.tmp", file_stem(path)?));
    write_create_new(&temp, bytes)?;
    fs::rename(&temp, path).map_err(|source| CoreError::io(path, source))
}

pub fn write_immutable(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let parent = parent_of(path)?;
    ensure_dir(parent)?;
    write_create_new(path, bytes)
}

fn write_create_new(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|source| match source.kind() {
            std::io::ErrorKind::AlreadyExists => CoreError::AssetExists(path.to_path_buf()),
            _ => CoreError::io(path, source),
        })?;
    file.write_all(bytes)
        .map_err(|source| CoreError::io(path, source))?;
    file.sync_all()
        .map_err(|source| CoreError::io(path, source))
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
        .map_err(|source| CoreError::io(path, source))
}

pub fn read_lines(path: &Path) -> Result<Vec<String>, CoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(CoreError::io(path, source)),
    };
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

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, CoreError> {
    let bytes = fs::read(path).map_err(|source| CoreError::io(path, source))?;
    serde_json::from_slice(&bytes).map_err(CoreError::Json)
}

pub fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), CoreError> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

pub fn require_initialized(root: &Path) -> Result<(), CoreError> {
    if manifest_path(root).is_file() && ledger_path(root).is_file() {
        Ok(())
    } else {
        Err(CoreError::NotInitialized(root.to_path_buf()))
    }
}

fn file_stem(path: &Path) -> Result<String, CoreError> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| CoreError::NonUtf8Path(path.to_path_buf()))
}

fn parent_of(path: &Path) -> Result<&Path, CoreError> {
    path.parent()
        .ok_or_else(|| CoreError::io(path, std::io::Error::from(std::io::ErrorKind::InvalidInput)))
}
