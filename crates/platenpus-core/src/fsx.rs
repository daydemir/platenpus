use platenpus_contracts::Sha256Digest;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::CoreError;

pub const RAW_DIR: &str = "raw";
pub const LEDGER_FILE: &str = "ledger.jsonl";
pub const MANIFEST_FILE: &str = "manifest.json";

pub fn archive_root(root: &Path) -> PathBuf {
    root.join("archive")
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

pub fn ensure_dir(path: &Path) -> Result<(), CoreError> {
    fs::create_dir_all(path).map_err(|source| CoreError::io(path, source))
}

fn stage(path: &Path, bytes: &[u8]) -> Result<PathBuf, CoreError> {
    let parent = path
        .parent()
        .ok_or_else(|| CoreError::NotInitialized(path.to_path_buf()))?;
    ensure_dir(parent)?;
    let temp = parent.join(format!(
        ".tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(LEDGER_FILE)
    ));
    let mut file = fs::File::create(&temp).map_err(|source| CoreError::io(&temp, source))?;
    file.write_all(bytes)
        .map_err(|source| CoreError::io(&temp, source))?;
    file.sync_all()
        .map_err(|source| CoreError::io(&temp, source))?;
    Ok(temp)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let temp = stage(path, bytes)?;
    fs::rename(&temp, path).map_err(|source| CoreError::io(path, source))
}

pub fn write_immutable(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let temp = stage(path, bytes)?;
    if path.exists() {
        fs::remove_file(&temp).map_err(|source| CoreError::io(&temp, source))?;
        return Err(CoreError::AssetExists(path.to_path_buf()));
    }
    fs::rename(&temp, path).map_err(|source| CoreError::io(path, source))
}

pub fn append_line(path: &Path, line: &str) -> Result<(), CoreError> {
    let mut buffer = read_lines(path)?.join("\n");
    if !buffer.is_empty() {
        buffer.push('\n');
    }
    buffer.push_str(line);
    buffer.push('\n');
    write_atomic(path, buffer.as_bytes())
}

pub fn read_lines(path: &Path) -> Result<Vec<String>, CoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(CoreError::io(path, source)),
    };
    Ok(text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect())
}

pub fn require_initialized(root: &Path) -> Result<(), CoreError> {
    if manifest_path(root).is_file() && ledger_path(root).is_file() {
        Ok(())
    } else {
        Err(CoreError::NotInitialized(root.to_path_buf()))
    }
}
