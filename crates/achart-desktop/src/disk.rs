//! The file operations that change a workspace's folder. They are in one place so that tests can
//! stop a save before each of them (ADR 0096).

use std::fs;
use std::io;
use std::path::Path;

use crate::storage::write_synced;

/// Changes files for a save. Reads don't go through it, since stopping at one changes nothing.
#[derive(Debug, Default)]
pub(crate) struct Disk {
    #[cfg(test)]
    pub(crate) fault: std::cell::RefCell<fault::Fault>,
}

impl Disk {
    /// Creates `folder` and the folders above it that are missing, and syncs each new entry.
    pub(crate) fn create_dir_all(&self, folder: &Path) -> io::Result<()> {
        let missing: Vec<&Path> = folder
            .ancestors()
            .take_while(|path| !path.as_os_str().is_empty() && !path.exists())
            .collect();
        for path in missing.iter().rev() {
            match self.create_dir(path) {
                // Another process made it, or it ends in `..` below a folder made just now.
                Err(_) if path.is_dir() => {}
                created => created?,
            }
            self.sync_dir(parent_of(path))?;
        }
        Ok(())
    }

    pub(crate) fn create_dir(&self, path: &Path) -> io::Result<()> {
        self.step("create", path)?;
        fs::create_dir(path)
    }

    /// Writes `bytes` to the file at `path` and waits until they're on disk.
    pub(crate) fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.step("write", path).inspect_err(|_| {
            // Leaves half the file, as a crash partway through the write would.
            #[cfg(test)]
            fault::write_half(path, bytes);
        })?;
        write_synced(path, bytes)
    }

    pub(crate) fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.step("rename", to).inspect_err(|_| {
            #[cfg(test)]
            self.fault.borrow().rename_anyway(from, to);
        })?;
        fs::rename(from, to)
    }

    pub(crate) fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.step("remove", path)?;
        fs::remove_file(path)
    }

    /// Removes the folder at `path` if it is empty.
    pub(crate) fn remove_dir(&self, path: &Path) -> io::Result<()> {
        self.step("remove", path)?;
        fs::remove_dir(path)
    }

    /// Waits until the names of the files in `folder` are on disk: those created, renamed and
    /// removed.
    ///
    /// Windows has no documented way to do this. NTFS journals changes to names in the order
    /// they were made, so after a power cut a later one never holds without the earlier ones,
    /// which is all a save needs. A file system that can't sync a folder, as some network
    /// shares can't, is left to its own order too.
    pub(crate) fn sync_dir(&self, folder: &Path) -> io::Result<()> {
        self.step("sync", folder)?;
        #[cfg(unix)]
        {
            let synced = fs::File::open(folder).and_then(|folder| folder.sync_all());
            if let Err(error) = synced
                && !cannot_sync_folders(&error)
            {
                return Err(error);
            }
        }
        Ok(())
    }

    #[cfg(not(test))]
    #[expect(
        clippy::unused_self,
        clippy::unnecessary_wraps,
        reason = "tests stop a save here"
    )]
    const fn step(&self, _operation: &str, _path: &Path) -> io::Result<()> {
        Ok(())
    }

    #[cfg(test)]
    fn step(&self, operation: &str, path: &Path) -> io::Result<()> {
        self.fault.borrow_mut().step(operation, path)
    }
}

/// Whether `error`, from syncing a folder, says that its file system never can.
#[cfg(unix)]
fn cannot_sync_folders(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
    )
}

/// The folder that holds `path`, which for a bare name is the current one.
pub(crate) fn parent_of(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        Some(_) | None => Path::new("."),
    }
}

#[cfg(test)]
pub(crate) mod fault {
    use std::{fs, io, path::Path};

    /// Which operation fails, and what happens to those after it.
    #[derive(Debug, Default)]
    pub(crate) struct Fault {
        /// The operation that fails, counted from 0. `None` fails none.
        pub(crate) at: Option<usize>,
        /// Whether every operation after it fails too, as if the process had ended there.
        pub(crate) crash: bool,
        /// Whether a rename that fails is made all the same, as a network share may do.
        pub(crate) renames_anyway: bool,
        /// Each operation asked for, as its name and the last part of its path.
        pub(crate) log: Vec<String>,
    }

    impl Fault {
        pub(super) fn step(&mut self, operation: &str, path: &Path) -> io::Result<()> {
            let now = self.log.len();
            let name = path.file_name().unwrap_or(path.as_os_str());
            self.log
                .push(format!("{operation} {}", name.to_string_lossy()));
            let fails = self
                .at
                .is_some_and(|at| now == at || (self.crash && now > at));
            if fails {
                return Err(io::Error::other(format!("stopped at {operation}")));
            }
            Ok(())
        }

        pub(super) fn rename_anyway(&self, from: &Path, to: &Path) {
            if self.renames_anyway {
                fs::rename(from, to).unwrap();
            }
        }
    }

    pub(super) fn write_half(path: &Path, bytes: &[u8]) {
        let half = bytes.get(..bytes.len() / 2).unwrap_or_default();
        let _ignored = fs::write(path, half);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Disk, parent_of};
    use crate::tests::empty_folder;

    #[test]
    fn each_folder_made_is_synced_into_its_parent() {
        let folder = empty_folder("disk-folders");
        fs::create_dir_all(&folder).unwrap();
        let disk = Disk::default();
        disk.create_dir_all(&folder.join("a").join("b")).unwrap();
        let own = folder.file_name().unwrap().display();
        assert_eq!(
            disk.fault.take().log,
            ["create a", &format!("sync {own}"), "create b", "sync a"]
        );
        assert!(folder.join("a").join("b").is_dir());
        disk.create_dir_all(&folder).unwrap();
        assert!(disk.fault.take().log.is_empty(), "it is there");
        disk.create_dir_all(&folder.join("new").join("..").join("w"))
            .unwrap();
        assert!(folder.join("w").is_dir(), "past a `..`");
        fs::write(folder.join("file"), b"").unwrap();
        assert!(disk.create_dir_all(&folder.join("file").join("w")).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_bare_name_is_in_the_current_folder() {
        assert_eq!(parent_of(Path::new("plugins")), Path::new("."));
        assert_eq!(parent_of(Path::new("w/plugins")), Path::new("w"));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_fails_to_sync_fails_unless_no_folder_can() {
        use std::io;

        for (kind, never) in [
            (io::ErrorKind::InvalidInput, true),
            (io::ErrorKind::Unsupported, true),
            (io::ErrorKind::StorageFull, false),
        ] {
            assert_eq!(super::cannot_sync_folders(&kind.into()), never, "{kind}");
        }
        let missing = empty_folder("disk-missing");
        assert!(Disk::default().sync_dir(&missing).is_err());
    }
}
