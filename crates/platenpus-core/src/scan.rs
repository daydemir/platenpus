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
    let mut walked = Vec::new();
    walk_archive(&archive, &archive, references, &mut walked)?;
    walked.sort_by(|left, right| walk_order(left).cmp(&walk_order(right)));
    let quarantined = quarantine(root);
    let mut orphans = Vec::new();
    let mut blocking = Vec::new();
    for issue in walked {
        match issue {
            ArchiveIssue::OrphanAsset { path } => orphans.push(path),
            issue => blocking.push(issue),
        }
    }
    blocking.extend(quarantined.blocking);
    Ok(ArchiveScan {
        orphans,
        recoverable_temps: quarantined.temps,
        blocking,
        inventory: quarantined.inventory,
    })
}

fn walk_order(issue: &ArchiveIssue) -> (u8, &str) {
    match issue {
        ArchiveIssue::OrphanAsset { path } => (0, path.as_str()),
        ArchiveIssue::UnexpectedDirectory { path } => (1, path.as_str()),
        ArchiveIssue::UnexpectedEntry { path } => (2, path.as_str()),
        ArchiveIssue::NonPortableEntry { path_lossy } => (3, path_lossy.as_str()),
        _ => (4, ""),
    }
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

pub(crate) fn quarantine(root: &Path) -> QuarantineAudit {
    let directory = fsx::quarantine_dir(root);
    let mut entries = match std::fs::read_dir(&directory) {
        Ok(listing) => match listing.collect::<Result<Vec<_>, _>>() {
            Ok(entries) => entries,
            Err(error) => return unreadable(&error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return QuarantineAudit::default();
        }
        Err(error) => return unreadable(&error),
    };
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut audit = QuarantineAudit::default();
    for entry in entries {
        audit.observe(&entry);
    }
    audit
        .inventory
        .sort_by(|left, right| left.path.cmp(&right.path));
    audit
}

fn unreadable(error: &std::io::Error) -> QuarantineAudit {
    QuarantineAudit {
        blocking: vec![ArchiveIssue::ArchiveUnreadable {
            cause: UnreadableCause::of(error),
        }],
        ..QuarantineAudit::default()
    }
}

#[derive(Default)]
pub(crate) struct QuarantineAudit {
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
}

fn walk_archive(
    archive: &Path,
    directory: &Path,
    references: &BTreeSet<RelativeAssetPath>,
    found: &mut Vec<ArchiveIssue>,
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
            Err(path_lossy) => {
                found.push(ArchiveIssue::NonPortableEntry { path_lossy });
                continue;
            }
        };
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if relative.as_str() == fsx::QUARANTINE_DIR {
                continue;
            }
            if classify_directory(&relative) {
                found.push(ArchiveIssue::UnexpectedDirectory { path: relative });
            } else {
                walk_archive(archive, &path, references, found)?;
            }
        } else if !file_type.is_file() {
            found.push(ArchiveIssue::UnexpectedEntry { path: relative });
        } else if !references.contains(&relative) && !fsx::BOOKKEEPING.contains(&relative.as_str())
        {
            found.push(ArchiveIssue::OrphanAsset { path: relative });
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
