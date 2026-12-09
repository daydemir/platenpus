use platenpus_contracts::{AssetDigestRef, RelativeAssetPath};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::error::UnreadableCause;
use crate::fsx;
use crate::verify::ArchiveIssue;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ArchiveScan {
    pub orphans: Vec<RelativeAssetPath>,
    pub recoverable_temps: Vec<QuarantineTemp>,
    pub blocking: Vec<ArchiveIssue>,
    pub inventory: Vec<AssetDigestRef>,
}

impl ArchiveScan {
    pub(crate) fn issues(&self) -> Vec<ArchiveIssue> {
        self.orphans
            .iter()
            .cloned()
            .map(|path| ArchiveIssue::OrphanAsset { path })
            .chain(self.blocking.iter().cloned())
            .chain(self.recoverable_temps.iter().map(QuarantineTemp::issue))
            .collect()
    }

    pub(crate) fn found_bytes(&self) -> bool {
        !self.orphans.is_empty() || !self.blocking.is_empty() || !self.recoverable_temps.is_empty()
    }
}

pub(crate) fn scan(
    root: &Path,
    references: &BTreeSet<RelativeAssetPath>,
) -> std::io::Result<ArchiveScan> {
    let archive = fsx::archive_root(root);
    let mut strays = Vec::new();
    walk_archive(&archive, &archive, references, &mut strays)?;
    strays.sort();
    let (inventory, recoverable_temps, quarantine_blocking) = quarantine(root);
    let mut orphans = Vec::new();
    let mut blocking = Vec::new();
    for stray in strays {
        match stray {
            Stray::Orphan(path) => orphans.push(path),
            stray => blocking.push(ArchiveIssue::from(stray)),
        }
    }
    blocking.extend(quarantine_blocking);
    Ok(ArchiveScan {
        orphans,
        recoverable_temps,
        blocking,
        inventory,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuarantineTemp {
    pub path: RelativeAssetPath,
    pub source: PathBuf,
    pub original: String,
}

impl QuarantineTemp {
    pub(crate) fn issue(&self) -> ArchiveIssue {
        ArchiveIssue::CrashedQuarantineTemp {
            path: self.path.clone(),
            original: self.original.clone(),
        }
    }
}

pub(crate) fn quarantine(
    root: &Path,
) -> (Vec<AssetDigestRef>, Vec<QuarantineTemp>, Vec<ArchiveIssue>) {
    let directory = fsx::quarantine_dir(root);
    let mut entries = match std::fs::read_dir(&directory) {
        Ok(listing) => match listing.collect::<Result<Vec<_>, _>>() {
            Ok(entries) => entries,
            Err(error) => return unreadable(&error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        Err(error) => return unreadable(&error),
    };
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut audit = QuarantineAudit::default();
    for entry in entries {
        audit.observe(&entry);
    }
    audit.finish()
}

fn unreadable(
    error: &std::io::Error,
) -> (Vec<AssetDigestRef>, Vec<QuarantineTemp>, Vec<ArchiveIssue>) {
    (
        Vec::new(),
        Vec::new(),
        vec![ArchiveIssue::ArchiveUnreadable {
            cause: UnreadableCause::of(error),
        }],
    )
}

#[derive(Default)]
struct QuarantineAudit {
    inventory: Vec<AssetDigestRef>,
    temps: Vec<QuarantineTemp>,
    blocking: Vec<ArchiveIssue>,
}

impl QuarantineAudit {
    fn observe(&mut self, entry: &std::fs::DirEntry) {
        let name = match entry.file_name().to_str() {
            Some(name) => name.to_owned(),
            None => {
                return self.issue(ArchiveIssue::NonPortableEntry {
                    path_lossy: entry.file_name().to_string_lossy().into_owned(),
                });
            }
        };
        let relative = match fsx::quarantine_relative(&name) {
            Ok(relative) => relative,
            Err(_) => return self.issue(ArchiveIssue::NonPortableEntry { path_lossy: name }),
        };
        match entry.file_type() {
            Err(error) => self.issue(ArchiveIssue::ArchiveUnreadable {
                cause: UnreadableCause::of(&error),
            }),
            Ok(file_type) if file_type.is_dir() => {
                self.issue(ArchiveIssue::UnexpectedDirectory { path: relative });
            }
            Ok(file_type) if !file_type.is_file() => {
                self.issue(ArchiveIssue::UnexpectedEntry { path: relative });
            }
            Ok(_) => match fsx::temp_original_name(&name) {
                Some(original) => self.temps.push(QuarantineTemp {
                    path: relative,
                    source: entry.path(),
                    original: original.to_owned(),
                }),
                None => match fsx::hash_file(&entry.path()) {
                    Ok(sha256) => self.inventory.push(AssetDigestRef {
                        path: relative,
                        sha256,
                    }),
                    Err(error) => self.issue(ArchiveIssue::ArchiveUnreadable {
                        cause: UnreadableCause::of(&error),
                    }),
                },
            },
        }
    }

    fn issue(&mut self, issue: ArchiveIssue) {
        self.blocking.push(issue);
    }

    fn finish(mut self) -> (Vec<AssetDigestRef>, Vec<QuarantineTemp>, Vec<ArchiveIssue>) {
        self.inventory
            .sort_by(|left, right| left.path.cmp(&right.path));
        (self.inventory, self.temps, self.blocking)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Stray {
    Orphan(RelativeAssetPath),
    Directory(RelativeAssetPath),
    Entry(RelativeAssetPath),
    NonPortable(String),
}

impl From<Stray> for ArchiveIssue {
    fn from(stray: Stray) -> Self {
        match stray {
            Stray::Orphan(path) => Self::OrphanAsset { path },
            Stray::Directory(path) => Self::UnexpectedDirectory { path },
            Stray::Entry(path) => Self::UnexpectedEntry { path },
            Stray::NonPortable(path_lossy) => Self::NonPortableEntry { path_lossy },
        }
    }
}

fn walk_archive(
    archive: &Path,
    directory: &Path,
    references: &BTreeSet<RelativeAssetPath>,
    strays: &mut Vec<Stray>,
) -> std::io::Result<()> {
    let listing = match std::fs::read_dir(directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in listing {
        let entry = entry?;
        let path = entry.path();
        let relative = match relative_path(archive, &path) {
            Ok(relative) => relative,
            Err(lossy) => {
                strays.push(Stray::NonPortable(lossy));
                continue;
            }
        };
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if relative.as_str() == fsx::QUARANTINE_DIR {
                continue;
            }
            if classify_directory(&relative) {
                strays.push(Stray::Directory(relative));
            } else {
                walk_archive(archive, &path, references, strays)?;
            }
        } else if !file_type.is_file() {
            strays.push(Stray::Entry(relative));
        } else if !references.contains(&relative) && !fsx::BOOKKEEPING.contains(&relative.as_str())
        {
            strays.push(Stray::Orphan(relative));
        }
    }
    Ok(())
}

fn classify_directory(relative: &RelativeAssetPath) -> bool {
    let text = relative.as_str();
    text.contains('/') || fsx::AssetDir::from_name(text).is_none()
}

fn relative_path(archive: &Path, path: &Path) -> Result<RelativeAssetPath, String> {
    let relative = path
        .strip_prefix(archive)
        .map_err(|_| path.to_string_lossy().into_owned())?;
    let lossy = || relative.to_string_lossy().replace('\\', "/");
    let segments = relative
        .iter()
        .map(|segment| segment.to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(lossy)?;
    RelativeAssetPath::new(segments.join("/")).map_err(|_| lossy())
}
