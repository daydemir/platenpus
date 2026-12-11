use platenpus_contracts::{AssetDigestRef, RelativeAssetPath, Sha256Digest};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::CoreError;
use crate::error::{AssetFault, AssetIssue, UnreadableCause};
use crate::verify::ArchiveIssue;

pub const ARCHIVE_DIR: &str = "archive";
pub const QUARANTINE_DIR: &str = "quarantine";
pub const LEDGER_FILE: &str = "ledger.jsonl";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const LOCK_FILE: &str = ".lock";
pub const BOOKKEEPING: [&str; 3] = [LEDGER_FILE, MANIFEST_FILE, LOCK_FILE];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AssetDir {
    Raw,
    Profiles,
    Preview,
    ExportSpool,
}

impl AssetDir {
    pub const ALL: [Self; 4] = [Self::Raw, Self::Profiles, Self::Preview, Self::ExportSpool];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Profiles => "profiles",
            Self::Preview => "preview",
            Self::ExportSpool => "export_spool",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|dir| dir.name() == name)
    }

    pub fn relative_path(self, digest: &Sha256Digest) -> Result<RelativeAssetPath, CoreError> {
        RelativeAssetPath::new(format!("{}/{}", self.name(), digest.hex()))
            .map_err(CoreError::Contract)
    }
}

const CHUNK: usize = 65536;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn archive_root(root: &Path) -> PathBuf {
    root.join(ARCHIVE_DIR)
}

pub fn raw_dir(root: &Path) -> PathBuf {
    archive_root(root).join(AssetDir::Raw.name())
}

pub fn quarantine_dir(root: &Path) -> PathBuf {
    archive_root(root).join(QUARANTINE_DIR)
}

pub fn quarantine_relative(name: &str) -> Result<RelativeAssetPath, CoreError> {
    RelativeAssetPath::new(format!("{QUARANTINE_DIR}/{name}")).map_err(CoreError::Contract)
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

pub fn hash_bytes(bytes: &[u8]) -> Sha256Digest {
    Sha256Digest::from_bytes(Sha256::digest(bytes).into())
}

pub fn require_regular(path: &Path) -> Result<bool, CoreError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(true),
        Ok(_) => Err(CoreError::Archive(ArchiveIssue::UnexpectedEntry {
            path: RelativeAssetPath::new(file_name_str(path)?).map_err(CoreError::Contract)?,
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(CoreError::io(path, source)),
    }
}

pub fn hash_file(path: &Path) -> std::io::Result<Sha256Digest> {
    let mut reader = BufReader::new(File::open(path)?);
    digest(&mut reader, std::convert::identity, |_: &[u8]| Ok(()))
}

fn regular_asset(path: &Path) -> Result<(), AssetFault> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(AssetFault::NotRegularFile),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(AssetFault::Missing),
        Err(error) => Err(unreadable_asset(&error)),
    }
}

fn unreadable_asset(error: &std::io::Error) -> AssetFault {
    AssetFault::Unreadable {
        cause: UnreadableCause::of(error),
    }
}

pub fn asset_fault(path: &Path, expected: &Sha256Digest) -> Option<AssetFault> {
    if let Err(fault) = regular_asset(path) {
        return Some(fault);
    }
    match hash_file(path) {
        Ok(found) if found == *expected => None,
        Ok(found) => Some(AssetFault::HashMismatch { found }),
        Err(error) => Some(unreadable_asset(&error)),
    }
}

pub fn read_verified_bytes(path: &Path, asset: &AssetDigestRef) -> Result<Vec<u8>, CoreError> {
    let failure = |fault| asset_error(&asset.path, fault);
    regular_asset(path).map_err(failure)?;
    let bytes = fs::read(path).map_err(|error| failure(unreadable_asset(&error)))?;
    let found = hash_bytes(&bytes);
    if found != asset.sha256 {
        return Err(failure(AssetFault::HashMismatch { found }));
    }
    Ok(bytes)
}

fn asset_error(relative: &RelativeAssetPath, fault: AssetFault) -> CoreError {
    CoreError::Asset(AssetIssue {
        path: relative.clone(),
        fault,
    })
}

fn seal(
    path: &Path,
    expected: &Sha256Digest,
    relative: &RelativeAssetPath,
) -> Result<(), CoreError> {
    match asset_fault(path, expected) {
        Some(fault) => Err(asset_error(relative, fault)),
        None => Ok(()),
    }
}

fn digest<E>(
    reader: &mut impl Read,
    read_error: impl Fn(std::io::Error) -> E,
    mut sink: impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<Sha256Digest, E> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; CHUNK];
    loop {
        let read = reader.read(&mut buffer).map_err(&read_error)?;
        if read == 0 {
            return Ok(Sha256Digest::from_bytes(hasher.finalize().into()));
        }
        hasher.update(&buffer[..read]);
        sink(&buffer[..read])?;
    }
}

pub fn ensure_dir(path: &Path) -> Result<(), CoreError> {
    fs::create_dir_all(path).map_err(|source| CoreError::io(path, source))
}

pub fn file_name_str(path: &Path) -> Result<&str, CoreError> {
    path.file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| CoreError::NonUtf8Path(path.to_path_buf()))
}

pub struct ArchiveLock {
    _file: File,
}

#[derive(Debug, Clone, Copy)]
enum LockAccess {
    Exclusive,
    Shared,
}

fn lock_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    options
}

impl ArchiveLock {
    fn locked(path: &Path, file: File, access: LockAccess) -> Result<Self, CoreError> {
        match access {
            LockAccess::Exclusive => file.lock(),
            LockAccess::Shared => file.lock_shared(),
        }
        .map_err(|source| CoreError::io(path, source))?;
        Ok(Self { _file: file })
    }

    pub fn create_for_init(root: &Path) -> Result<Self, CoreError> {
        ensure_dir(&archive_root(root))?;
        let path = lock_path(root);
        require_regular(&path)?;
        let file = lock_options()
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| CoreError::io(&path, source))?;
        Self::locked(&path, file, LockAccess::Exclusive)
    }

    pub fn acquire(root: &Path) -> Result<Self, CoreError> {
        let path = lock_path(root);
        require_regular(&path)?;
        let file =
            lock_options()
                .create(false)
                .open(&path)
                .map_err(|source| match source.kind() {
                    std::io::ErrorKind::NotFound => CoreError::LockMissing(path.clone()),
                    _ => CoreError::io(&path, source),
                })?;
        Self::locked(&path, file, LockAccess::Exclusive)
    }

    pub fn recreate(root: &Path) -> Result<Self, CoreError> {
        let path = lock_path(root);
        require_regular(&path)?;
        let file = lock_options()
            .create_new(true)
            .open(&path)
            .map_err(|source| CoreError::io(&path, source))?;
        Self::locked(&path, file, LockAccess::Exclusive)
    }

    pub fn shared(root: &Path) -> Result<Option<Self>, CoreError> {
        let path = lock_path(root);
        require_regular(&path)?;
        match File::open(&path) {
            Ok(file) => Self::locked(&path, file, LockAccess::Shared).map(Some),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(CoreError::io(&path, source)),
        }
    }
}

#[cfg(unix)]
pub fn sync_dir(path: &Path) -> Result<(), CoreError> {
    let directory = File::open(path).map_err(|source| CoreError::io(path, source))?;
    directory
        .sync_all()
        .map_err(|source| CoreError::io(path, source))
}

#[cfg(windows)]
pub fn sync_dir(path: &Path) -> Result<(), CoreError> {
    match path.is_dir() {
        true => Ok(()),
        false => Err(CoreError::io(
            path,
            std::io::Error::from(std::io::ErrorKind::NotADirectory),
        )),
    }
}

#[cfg(not(any(unix, windows)))]
compile_error!("platenpus-core supports only unix and windows targets");

fn suffixed(name: &str, index: usize) -> Result<String, CoreError> {
    let path = Path::new(name);
    let file_name = file_name_str(path)?;
    if index == 0 {
        return Ok(file_name.to_owned());
    }
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| CoreError::NonUtf8Path(path.to_path_buf()))?;
    match path.extension().and_then(|value| value.to_str()) {
        Some(extension) => Ok(format!("{stem}-{index}.{extension}")),
        None => Ok(format!("{stem}-{index}")),
    }
}

pub fn temp_name(name: &str, pid: u32, counter: u64) -> String {
    format!(".{name}.{pid}.{counter}.tmp")
}

pub fn temp_original_name(name: &str) -> Option<&str> {
    let inner = name.strip_prefix('.')?.strip_suffix(".tmp")?;
    let (stem, counter) = inner.rsplit_once('.')?;
    let (original, pid) = stem.rsplit_once('.')?;
    let numeric =
        |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    match numeric(pid) && numeric(counter) && !original.is_empty() {
        true => Some(original),
        false => None,
    }
}

pub fn sanitized_name(name: &str) -> &str {
    let mut candidate = name;
    while let Some(original) = temp_original_name(candidate) {
        candidate = original;
    }
    candidate
}

fn publish(dir: &Path, temp: &Path, name: &str) -> Result<PathBuf, CoreError> {
    ensure_dir(dir)?;
    let mut index = 0;
    loop {
        let candidate = dir.join(suffixed(name, index)?);
        index += 1;
        if fs::symlink_metadata(&candidate).is_ok() {
            continue;
        }
        fs::rename(temp, &candidate).map_err(|source| CoreError::io(&candidate, source))?;
        return Ok(candidate);
    }
}

fn stage_into_quarantine(
    dir: &Path,
    temp: &Path,
    name: &str,
    digest: &Sha256Digest,
    discard_on_error: bool,
) -> Result<PathBuf, CoreError> {
    let sealed = seal_temp(temp, digest).and_then(|()| publish(dir, temp, name));
    match sealed {
        Ok(candidate) => {
            set_read_only(&candidate, true)?;
            sync_dir(dir)?;
            Ok(candidate)
        }
        Err(error) => {
            if discard_on_error {
                discard(temp);
            }
            Err(error)
        }
    }
}

fn seal_temp(temp: &Path, digest: &Sha256Digest) -> Result<(), CoreError> {
    let relative = quarantine_relative(file_name_str(temp)?)?;
    seal(temp, digest, &relative)
}

pub fn publish_recovered(temp: &Path, original: &str) -> Result<AssetDigestRef, CoreError> {
    let dir = parent_of(temp)?;
    let digest = hash_file(temp).map_err(|error| CoreError::io(temp, error))?;
    let candidate = stage_into_quarantine(dir, temp, original, &digest, false)?;
    Ok(AssetDigestRef {
        path: quarantine_relative(file_name_str(&candidate)?)?,
        sha256: digest,
    })
}

pub fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, CoreError> {
    ensure_dir(dir)?;
    let (temp, mut file) = create_temp(&dir.join(name))?;
    let digest = hash_bytes(bytes);
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|source| CoreError::io(&temp, source));
    drop(file);
    match written {
        Ok(()) => stage_into_quarantine(dir, &temp, name, &digest, true),
        Err(error) => {
            discard(&temp);
            Err(error)
        }
    }
}

pub fn move_new(root: &Path, source: &Path) -> Result<AssetDigestRef, CoreError> {
    let dir = quarantine_dir(root);
    ensure_dir(&dir)?;
    let name = sanitized_name(file_name_str(source)?).to_owned();
    let (temp, mut output) = create_temp(&dir.join(&name))?;
    let written = stream_hash(source, &temp, &mut output);
    drop(output);
    let digest = match written {
        Ok(digest) => digest,
        Err(error) => {
            discard(&temp);
            return Err(error);
        }
    };
    let candidate = stage_into_quarantine(&dir, &temp, &name, &digest, true)?;
    remove_file_clearing_readonly(source)?;
    sync_dir(parent_of(source)?)?;
    Ok(AssetDigestRef {
        path: quarantine_relative(file_name_str(&candidate)?)?,
        sha256: digest,
    })
}

pub fn remove_file_clearing_readonly(path: &Path) -> Result<(), CoreError> {
    #[cfg(windows)]
    if is_read_only(path) {
        set_read_only(path, false)?;
    }
    fs::remove_file(path).map_err(|error| CoreError::io(path, error))
}

#[cfg(windows)]
fn is_read_only(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.permissions().readonly())
}

fn temp_candidate(path: &Path) -> Result<PathBuf, CoreError> {
    let parent = parent_of(path)?;
    let name = file_name_str(path)?;
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(temp_name(name, std::process::id(), counter)))
}

fn create_temp(path: &Path) -> Result<(PathBuf, File), CoreError> {
    let parent = parent_of(path)?;
    ensure_dir(parent)?;
    loop {
        let candidate = temp_candidate(path)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(CoreError::io(&candidate, source)),
        }
    }
}

fn discard(path: &Path) {
    let _ = remove_file_clearing_readonly(path);
}

fn parent_of(path: &Path) -> Result<&Path, CoreError> {
    path.parent()
        .ok_or_else(|| CoreError::io(path, std::io::Error::from(std::io::ErrorKind::InvalidInput)))
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let parent = parent_of(path)?;
    let (temp, mut file) = create_temp(path)?;
    let staged = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let written = staged
        .map_err(|source| CoreError::io(&temp, source))
        .and_then(|()| fs::rename(&temp, path).map_err(|source| CoreError::io(path, source)));
    if written.is_err() {
        discard(&temp);
        return written;
    }
    sync_dir(parent)
}

#[derive(Debug)]
pub struct StagedBytes {
    temp: PathBuf,
    digest: Sha256Digest,
    destination: PathBuf,
    relative: RelativeAssetPath,
    installed: bool,
}

impl StagedBytes {
    pub fn digest(&self) -> &Sha256Digest {
        &self.digest
    }

    pub fn digest_ref(&self) -> AssetDigestRef {
        AssetDigestRef {
            path: self.relative.clone(),
            sha256: self.digest.clone(),
        }
    }

    pub fn relative(&self) -> &RelativeAssetPath {
        &self.relative
    }

    pub fn install(mut self) -> Result<(), CoreError> {
        match asset_fault(&self.destination, &self.digest) {
            None => {
                remove_file_clearing_readonly(&self.temp)?;
                self.installed = true;
                Ok(())
            }
            Some(AssetFault::Missing) => self.seal_into_place(),
            Some(fault) => Err(asset_error(&self.relative, fault)),
        }
    }

    pub fn preflight(&self) -> Result<(), CoreError> {
        match asset_fault(&self.destination, &self.digest) {
            None | Some(AssetFault::Missing) => Ok(()),
            Some(fault) => Err(asset_error(&self.relative, fault)),
        }
    }

    fn seal_into_place(mut self) -> Result<(), CoreError> {
        seal(&self.temp, &self.digest, &self.relative)?;
        set_read_only(&self.temp, true)?;
        fs::rename(&self.temp, &self.destination)
            .map_err(|source| CoreError::io(&self.destination, source))?;
        self.installed = true;
        sync_dir(parent_of(&self.destination)?)?;
        Ok(())
    }
}

impl Drop for StagedBytes {
    fn drop(&mut self) {
        if !self.installed {
            let _ = remove_file_clearing_readonly(&self.temp);
        }
    }
}

pub fn stage(root: &Path, directory: AssetDir, source: &Path) -> Result<StagedBytes, CoreError> {
    let asset_dir = archive_root(root).join(directory.name());
    ensure_dir(&asset_dir)?;
    let (temp, mut output) = create_temp(&asset_dir.join("staged"))?;
    let hashed = stream_hash(source, &temp, &mut output);
    drop(output);
    match hashed {
        Ok(digest) => staged_bytes(root, directory, temp, digest),
        Err(error) => {
            let _ = remove_file_clearing_readonly(&temp);
            Err(error)
        }
    }
}

pub fn stage_bytes(
    root: &Path,
    directory: AssetDir,
    bytes: &[u8],
) -> Result<StagedBytes, CoreError> {
    let asset_dir = archive_root(root).join(directory.name());
    ensure_dir(&asset_dir)?;
    let (temp, mut output) = create_temp(&asset_dir.join("staged"))?;
    let digest = hash_bytes(bytes);
    let written = output
        .write_all(bytes)
        .and_then(|()| output.sync_all())
        .map_err(|source| CoreError::io(&temp, source));
    drop(output);
    match written {
        Ok(()) => staged_bytes(root, directory, temp, digest),
        Err(error) => {
            let _ = remove_file_clearing_readonly(&temp);
            Err(error)
        }
    }
}

fn staged_bytes(
    root: &Path,
    directory: AssetDir,
    temp: PathBuf,
    digest: Sha256Digest,
) -> Result<StagedBytes, CoreError> {
    let relative = directory.relative_path(&digest)?;
    Ok(StagedBytes {
        destination: archive_root(root).join(relative.as_str()),
        relative,
        temp,
        digest,
        installed: false,
    })
}

fn set_read_only(path: &Path, readonly: bool) -> Result<(), CoreError> {
    let mut permissions = fs::metadata(path)
        .map_err(|error| CoreError::io(path, error))?
        .permissions();
    permissions.set_readonly(readonly);
    fs::set_permissions(path, permissions).map_err(|error| CoreError::io(path, error))
}

fn stream_hash(source: &Path, temp: &Path, output: &mut File) -> Result<Sha256Digest, CoreError> {
    let mut input =
        BufReader::new(File::open(source).map_err(|error| CoreError::io(source, error))?);
    let digest = digest(
        &mut input,
        |error| CoreError::io(source, error),
        |chunk| {
            output
                .write_all(chunk)
                .map_err(|error| CoreError::io(temp, error))
        },
    )?;
    output
        .sync_all()
        .map_err(|error| CoreError::io(temp, error))?;
    Ok(digest)
}

pub fn append_line(path: &Path, line: &str) -> Result<(), CoreError> {
    append_bytes(path, format!("{line}\n").as_bytes())
}

pub fn append_bytes(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    require_regular(path)?;
    let parent = parent_of(path)?;
    ensure_dir(parent)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|source| CoreError::io(path, source))?;
    file.write_all(bytes)
        .map_err(|source| CoreError::io(path, source))?;
    file.sync_all()
        .map_err(|source| CoreError::io(path, source))?;
    sync_dir(parent)
}

pub fn truncate_file(path: &Path, length: u64) -> Result<(), CoreError> {
    require_regular(path)?;
    let parent = parent_of(path)?;
    let file = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|source| CoreError::io(path, source))?;
    file.set_len(length)
        .map_err(|source| CoreError::io(path, source))?;
    file.sync_all()
        .map_err(|source| CoreError::io(path, source))?;
    sync_dir(parent)
}

pub fn read_bytes(path: &Path) -> Result<Vec<u8>, CoreError> {
    require_regular(path)?;
    fs::read(path).map_err(|source| CoreError::io(path, source))
}

pub fn read_tail(path: &Path, byte_offset: u64) -> Result<Vec<u8>, CoreError> {
    require_regular(path)?;
    let mut file = File::open(path).map_err(|source| CoreError::io(path, source))?;
    let length = file
        .metadata()
        .map_err(|source| CoreError::io(path, source))?
        .len();
    if byte_offset > length {
        return Err(CoreError::OffsetOutOfRange {
            path: path.to_path_buf(),
            offset: byte_offset,
            length,
        });
    }
    file.seek(SeekFrom::Start(byte_offset))
        .map_err(|source| CoreError::io(path, source))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)
        .map_err(|source| CoreError::io(path, source))?;
    Ok(tail)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerLine {
    pub number: usize,
    pub byte_offset: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LedgerText {
    pub lines: Vec<LedgerLine>,
    pub fragment: Option<LedgerLine>,
}

pub fn read_ledger_text(path: &Path) -> Result<LedgerText, CoreError> {
    let bytes = read_bytes(path)?;
    let mut ledger = LedgerText::default();
    let mut cursor = 0usize;
    let mut offset = 0u64;
    while let Some(relative) = bytes[cursor..].iter().position(|byte| *byte == b'\n') {
        let end = cursor + relative;
        ledger.lines.push(LedgerLine {
            number: ledger.lines.len() + 1,
            byte_offset: offset,
            bytes: bytes[cursor..end].to_vec(),
        });
        offset += (relative + 1) as u64;
        cursor = end + 1;
    }
    if cursor < bytes.len() {
        ledger.fragment = Some(LedgerLine {
            number: ledger.lines.len() + 1,
            byte_offset: offset,
            bytes: bytes[cursor..].to_vec(),
        });
    }
    Ok(ledger)
}

pub fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), CoreError> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(CoreError::Json)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

pub fn archive_entries(root: &Path) -> Result<Vec<PathBuf>, CoreError> {
    let archive = archive_root(root);
    let mut entries = match fs::read_dir(&archive) {
        Ok(listing) => listing
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| CoreError::io(&archive, source))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(CoreError::io(&archive, source)),
    };
    entries.retain(|path| path.file_name().is_none_or(|name| name != LOCK_FILE));
    entries.sort();
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AssetFault;

    static TEMP_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn scratch(label: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("platenpus-fsx-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("scratch");
        path
    }

    fn seed_stale_temps(dir: &Path, name: &str) -> Vec<PathBuf> {
        let pid = std::process::id();
        let start = TEMP_COUNTER.load(Ordering::Relaxed);
        let mut seeded = Vec::new();
        for counter in start..start + 4 {
            let path = dir.join(temp_name(name, pid, counter));
            fs::write(&path, b"{stale").expect("stale");
            seeded.push(path);
        }
        seeded
    }

    fn assert_stale_temps_are_intact(seeded: &[PathBuf]) {
        assert!(!seeded.is_empty());
        for path in seeded {
            assert!(path.is_file(), "stale temp must survive: {path:?}");
            assert_eq!(fs::read(path).expect("stale"), b"{stale");
        }
    }

    #[test]
    fn write_atomic_retries_past_a_stale_temp_with_its_own_pid() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("atomic");
        let target = dir.join("value.json");
        let seeded = seed_stale_temps(&dir, "value.json");
        write_atomic(&target, b"fresh").expect("atomic write");
        assert_eq!(fs::read(&target).expect("target"), b"fresh");
        assert_stale_temps_are_intact(&seeded);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_streams_one_measured_copy_and_installs_it() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("asset");
        let source = dir.join("source.tif");
        fs::write(&source, b"payload").expect("source");
        let assets = dir.join("archive");
        fs::create_dir_all(assets.join("raw")).expect("raw dir");
        let seeded = seed_stale_temps(&assets.join("raw"), "staged");
        let staged = stage(&dir, AssetDir::Raw, &source).expect("staged");
        let digest = hash_bytes(b"payload");
        assert_eq!(staged.digest(), &digest);
        assert_eq!(
            staged.relative(),
            &AssetDir::Raw.relative_path(&digest).expect("path")
        );
        staged.install().expect("install");
        let destination = assets.join("raw").join(digest.hex());
        assert_eq!(fs::read(&destination).expect("destination"), b"payload");
        assert_stale_temps_are_intact(&seeded);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_new_relocates_one_file_into_quarantine() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("move");
        let source = dir.join("ledger-tail.bin");
        fs::write(&source, b"tail-bytes").expect("source");
        let moved = move_new(&dir, &source).expect("move");
        assert_eq!(
            moved,
            AssetDigestRef {
                path: quarantine_relative("ledger-tail.bin").expect("path"),
                sha256: hash_bytes(b"tail-bytes"),
            }
        );
        let destination = quarantine_dir(&dir).join("ledger-tail.bin");
        assert_eq!(fs::read(&destination).expect("moved"), b"tail-bytes");
        assert!(
            fs::metadata(&destination)
                .expect("meta")
                .permissions()
                .readonly()
        );
        assert!(!source.exists());
        assert_eq!(hidden_temps(&quarantine_dir(&dir)), Vec::<String>::new());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_new_publishes_its_bytes_read_only() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("write-new");
        let published = write_new(&dir, "manifest.json", b"fresh-bytes").expect("write new");
        assert_eq!(fs::read(&published).expect("published"), b"fresh-bytes");
        assert!(
            fs::metadata(&published)
                .expect("meta")
                .permissions()
                .readonly()
        );
        assert_eq!(hidden_temps(&dir), Vec::<String>::new());
        let _ = fs::remove_dir_all(&dir);
    }

    fn hidden_temps(dir: &Path) -> Vec<String> {
        match fs::read_dir(dir) {
            Ok(listing) => listing
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .filter(|name| name.starts_with('.'))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    #[test]
    fn temp_names_round_trip_and_never_hide_a_final_name() {
        for (name, pid, counter) in [
            ("orphan.tif", 4242u32, 0u64),
            ("ledger-tail-0.bin", 1, 99),
            ("no-extension", 7, 12),
        ] {
            let temp = temp_name(name, pid, counter);
            assert!(temp.starts_with('.') && temp.ends_with(".tmp"), "{temp}");
            assert_eq!(temp_original_name(&temp), Some(name), "{temp}");
            assert_eq!(sanitized_name(&temp), name);
        }
        for final_name in ["orphan.tif", ".hidden-orphan", "a.b.c", "..", ".tmp"] {
            assert_eq!(temp_original_name(final_name), None, "{final_name}");
            assert_eq!(sanitized_name(final_name), final_name);
        }
    }

    #[test]
    fn a_squatted_final_name_is_skipped_without_leaving_a_temp() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("quarantine-temp-cleanup");
        let source = dir.join("orphan.tif");
        fs::write(&source, b"orphan bytes").expect("source");
        let quarantine = quarantine_dir(&dir);
        fs::create_dir_all(quarantine.join("orphan.tif")).expect("blocking directory");
        let moved = move_new(&dir, &source).expect("a directory squatter is renamed past");
        assert_eq!(
            moved.path,
            quarantine_relative("orphan-1.tif").expect("path")
        );
        assert_eq!(
            fs::read(quarantine.join("orphan-1.tif")).expect("published"),
            b"orphan bytes"
        );
        assert!(!source.exists());
        assert_eq!(hidden_temps(&quarantine), Vec::<String>::new());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_recovery_never_discards_the_crashed_temp() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("recover-refused");
        let quarantine = quarantine_dir(&dir);
        fs::create_dir_all(&quarantine).expect("quarantine");
        let temp = quarantine.join(temp_name("orphan.tif", 4242, 0));
        fs::write(&temp, b"crashed bytes").expect("crashed temp");
        let unbindable = "n".repeat(300);
        assert!(publish_recovered(&temp, &unbindable).is_err());
        assert_eq!(
            fs::read(&temp).expect("crashed temp"),
            b"crashed bytes",
            "a failed recovery must leave the crashed temp byte-intact"
        );
        let recovered = publish_recovered(&temp, "orphan.tif").expect("retry recovers");
        assert_eq!(recovered.sha256, hash_bytes(b"crashed bytes"));
        let published = quarantine.join("orphan.tif");
        assert_eq!(fs::read(&published).expect("published"), b"crashed bytes");
        assert!(
            fs::metadata(&published)
                .expect("meta")
                .permissions()
                .readonly()
        );
        assert!(!temp.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_tail_refuses_an_offset_past_the_end_of_the_file() {
        let dir = scratch("tail");
        let ledger = dir.join("ledger.jsonl");
        fs::write(&ledger, b"first\nsecond\n").expect("ledger");
        assert_eq!(read_tail(&ledger, 0).expect("start"), b"first\nsecond\n");
        assert_eq!(read_tail(&ledger, 6).expect("middle"), b"second\n");
        assert_eq!(read_tail(&ledger, 13).expect("end"), b"");
        assert!(matches!(
            read_tail(&ledger, 14),
            Err(CoreError::OffsetOutOfRange {
                offset: 14,
                length: 13,
                ..
            })
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_discards_its_temp_when_it_is_dropped_uninstalled() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("stage-drop");
        let source = dir.join("source.tif");
        fs::write(&source, b"payload").expect("source");
        let staged = stage(&dir, AssetDir::Raw, &source).expect("staged");
        drop(staged);
        let entries: Vec<_> = fs::read_dir(dir.join("archive/raw"))
            .expect("dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
            .collect();
        assert_eq!(entries.len(), 0, "{entries:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stage_rejects_a_symlinked_destination() {
        use std::os::unix::fs::symlink;

        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("asset-symlink");
        let source = dir.join("source.tif");
        fs::write(&source, b"payload").expect("source");
        let external = dir.join("external.tif");
        fs::write(&external, b"payload").expect("external");
        let destination = dir.join("archive/raw").join(hash_bytes(b"payload").hex());
        fs::create_dir_all(destination.parent().expect("raw dir")).expect("raw dir");
        symlink(&external, &destination).expect("symlink");
        let staged = stage(&dir, AssetDir::Raw, &source).expect("staged");
        assert!(matches!(
            staged.install(),
            Err(CoreError::Asset(AssetIssue {
                fault: AssetFault::NotRegularFile,
                ..
            }))
        ));
        assert_eq!(fs::read(&external).expect("external"), b"payload");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_marks_the_stored_original_read_only() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("asset-readonly");
        let source = dir.join("source.tif");
        fs::write(&source, b"payload").expect("source");
        stage(&dir, AssetDir::Raw, &source)
            .expect("staged")
            .install()
            .expect("install");
        let destination = dir.join("archive/raw").join(hash_bytes(b"payload").hex());
        assert!(
            fs::metadata(&destination)
                .expect("meta")
                .permissions()
                .readonly()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_refuses_a_destination_that_disagrees_with_the_staged_bytes() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("install-conflict");
        let source = dir.join("source.tif");
        fs::write(&source, b"payload").expect("source");
        let destination = dir.join("archive/raw").join(hash_bytes(b"payload").hex());
        fs::create_dir_all(destination.parent().expect("raw")).expect("raw");
        fs::write(&destination, b"different").expect("squatter");
        let mut permissions = fs::metadata(&destination).expect("meta").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&destination, permissions).expect("readonly");
        let staged = stage(&dir, AssetDir::Raw, &source).expect("staged");
        assert!(matches!(
            staged.install(),
            Err(CoreError::Asset(AssetIssue {
                fault: AssetFault::HashMismatch { .. },
                ..
            }))
        ));
        assert_eq!(fs::read(&destination).expect("destination"), b"different");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn asset_fault_names_every_squatter_shape() {
        let dir = scratch("fault-shapes");
        let expected = hash_bytes(b"expected");
        let missing = dir.join("missing");
        assert_eq!(asset_fault(&missing, &expected), Some(AssetFault::Missing));
        let directory = dir.join("directory");
        fs::create_dir_all(&directory).expect("directory");
        assert_eq!(
            asset_fault(&directory, &expected),
            Some(AssetFault::NotRegularFile)
        );
        let mismatched = dir.join("mismatched");
        fs::write(&mismatched, b"other").expect("mismatched");
        assert_eq!(
            asset_fault(&mismatched, &expected),
            Some(AssetFault::HashMismatch {
                found: hash_bytes(b"other"),
            })
        );
        let matching = dir.join("matching");
        fs::write(&matching, b"expected").expect("matching");
        assert_eq!(asset_fault(&matching, &expected), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_new_relocates_a_read_only_source() {
        let _guard = TEMP_TEST_LOCK.lock().expect("lock");
        let dir = scratch("move-readonly");
        let source = dir.join("ledger-tail.bin");
        fs::write(&source, b"tail-bytes").expect("source");
        let mut permissions = fs::metadata(&source).expect("meta").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&source, permissions).expect("readonly");
        let moved = move_new(&dir, &source).expect("move");
        assert_eq!(
            fs::read(quarantine_dir(&dir).join("ledger-tail.bin")).expect("moved"),
            b"tail-bytes"
        );
        assert_eq!(
            moved,
            AssetDigestRef {
                path: quarantine_relative("ledger-tail.bin").expect("path"),
                sha256: hash_bytes(b"tail-bytes"),
            }
        );
        assert!(!source.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
