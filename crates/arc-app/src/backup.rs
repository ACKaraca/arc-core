//! Numbered copies of the previously saved file, kept beside it (`<stem>.backup-<n>.<ext>`).

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use arc_doc::package::lock_path;

/// The setting that holds how many backups are kept; zero turns them off.
pub(crate) const COUNT_SETTING: &str = "backup.count";

const MARK: &str = ".backup-";

/// The backups of `path` with their numbers, oldest first.
fn existing(path: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let Some((prefix, suffix)) = affixes(path) else {
        return Ok(Vec::new());
    };
    let folder = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let number = name
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix)?.strip_suffix(&suffix))
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse().ok());
        if let Some(number) = number
            && entry.file_type()?.is_file()
        {
            found.push((number, entry.path()));
        }
    }
    found.sort_unstable();
    Ok(found)
}

/// What the name of a backup of `path` has before and after its number; `None` for a name that
/// is not Unicode and for a file that is itself a backup, which gets none.
fn affixes(path: &Path) -> Option<(String, String)> {
    let stem = path.file_stem()?.to_str()?;
    if stem
        .rsplit_once(MARK)
        .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let extension = match path.extension() {
        Some(e) => format!(".{}", e.to_str()?),
        None => String::new(),
    };
    Some((format!("{stem}{MARK}"), extension))
}

/// A backup written before a save, until the save tells whether it stays.
#[derive(Debug)]
pub(crate) struct Backup {
    copy: PathBuf,
    /// The older ones to remove once the save succeeded.
    excess: Vec<PathBuf>,
}

/// Copies the file at `path` as its next backup, of which `count` are kept. `None` when backups
/// are off, the file is itself a backup or there is no file yet.
pub(crate) fn make(path: &Path, count: usize) -> io::Result<Option<Backup>> {
    let Some((prefix, suffix)) = affixes(path).filter(|_| count > 0) else {
        return Ok(None);
    };
    let mut source = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut older = existing(path)?;
    let next = older.last().map_or(0, |(n, _)| *n).saturating_add(1);
    let copy = path.with_file_name(format!("{prefix}{next}{suffix}"));
    // A new file only: an existing one, or a link put there, is never written through.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&copy)?;
    older.truncate((older.len() + 1).saturating_sub(count));
    let backup = Backup {
        copy,
        excess: older.into_iter().map(|(_, p)| p).collect(),
    };
    let copied = source
        .metadata()
        .and_then(|m| file.set_permissions(m.permissions()))
        .and_then(|()| io::copy(&mut source, &mut file))
        .and_then(|_| file.sync_all());
    drop(file);
    match copied {
        Ok(()) => Ok(Some(backup)),
        Err(e) => {
            backup.settle(false);
            Err(e)
        }
    }
}

impl Backup {
    /// After a save: the oldest backups beyond the count go; after a failed one the new copy
    /// goes, so repeated failures push no older backup out. A backup that is open stays.
    pub(crate) fn settle(self, saved: bool) {
        let gone = if saved { self.excess } else { vec![self.copy] };
        for path in gone {
            if !lock_path(&path).exists()
                && let Err(e) = fs::remove_file(&path)
            {
                tracing::warn!(path = %path.display(), error = %e, "backup not removed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_gets_no_backup_and_only_numbered_names_count() {
        assert!(affixes(Path::new("villa.backup-12.archb")).is_none());
        assert_eq!(
            affixes(Path::new("villa.backup-old.archb")),
            Some(("villa.backup-old.backup-".into(), ".archb".into()))
        );
    }
}
