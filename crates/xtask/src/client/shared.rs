//! Clones a Wine prefix without a new copy of its large files each time.
//!
//! The first clone copies them to a folder that every checkout shares. After that,
//! each clone has hard links to those copies. Nobody can write to them, and the game
//! only reads them, like all that's large. So your own files are never used directly.

use std::collections::BTreeSet;
use std::fs::{self, File, Metadata};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Smaller files are copied. That's 1% of the prefix, and has all that's written.
const LARGE: u64 = 64 * 1024;

pub struct SharedFiles {
    folder: PathBuf,
    used: BTreeSet<PathBuf>,
    /// Whether the clone is on the same disk, as links have to be
    can_link: bool,
    /// Others wait for this, so they never see half a file, or lose one that they're
    /// about to link to.
    _lock: File,
}

impl SharedFiles {
    pub fn open(folder: &Path) -> Result<Self> {
        Ok(Self {
            folder: folder.to_owned(),
            used: BTreeSet::new(),
            can_link: false,
            _lock: super::lock(&folder.with_extension("lock"))?,
        })
    }

    pub fn clone_prefix(mut self, source: &Path, prefix: &Path) -> Result<()> {
        fs::create_dir_all(&self.folder)?;
        let parent = prefix.parent().context("the clone needs a folder")?;
        self.can_link = fs::metadata(&self.folder)?.dev() == fs::metadata(parent)?.dev();
        self.clone_folder(source, prefix, source)?;
        self.tidy()
    }

    fn clone_folder(&mut self, from: &Path, to: &Path, source: &Path) -> Result<()> {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let (from, to) = (entry.path(), to.join(entry.file_name()));
            let kind = entry.file_type()?;
            if kind.is_dir() {
                self.clone_folder(&from, &to, source)?;
            } else if kind.is_symlink() {
                symlink(fs::read_link(&from)?, &to)?;
            } else if kind.is_file() {
                let about = entry.metadata()?;
                // Programs keep their settings with the user, and Wine beside drive_c.
                let read_only = from.starts_with(source.join("drive_c"))
                    && !from.starts_with(source.join("drive_c/users"));
                if self.can_link && read_only && about.len() >= LARGE {
                    self.link(&from, &about, &to)
                } else {
                    fs::copy(&from, &to).map(drop).map_err(Into::into)
                }
                .with_context(|| format!("couldn't clone {}", from.display()))?;
            }
        }
        Ok(())
    }

    fn link(&mut self, from: &Path, about: &Metadata, to: &Path) -> Result<()> {
        let mut hasher = DefaultHasher::new();
        from.hash(&mut hasher);
        let shared = self.folder.join(format!("{:016x}", hasher.finish()));
        // It's also replaced if something changed it after all.
        let is_same = fs::metadata(&shared).is_ok_and(|shared| {
            shared.permissions().readonly()
                && shared.len() == about.len()
                && (shared.mtime(), shared.mtime_nsec()) == (about.mtime(), about.mtime_nsec())
        });
        if !is_same {
            let new = shared.with_extension("new");
            let _ = fs::remove_file(&new);
            fs::copy(from, &new)?;
            let file = File::options().write(true).open(&new);
            // Some files in a prefix can't be written to in the first place.
            let file = file.or_else(|_| File::open(&new))?;
            file.set_modified(about.modified()?)?;
            let mut permissions = file.metadata()?.permissions();
            permissions.set_readonly(true);
            file.set_permissions(permissions)?;
            fs::rename(&new, &shared)?;
        }
        match fs::hard_link(&shared, to) {
            // Some mounts of the same disk refuse links.
            Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                fs::copy(from, to)?;
            }
            linked => linked?,
        }
        self.used.insert(shared);
        Ok(())
    }

    /// Deletes files that neither this clone nor any other one has.
    fn tidy(&self) -> Result<()> {
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            if !self.used.contains(&entry.path()) && entry.metadata()?.nlink() == 1 {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, SystemTime};

    use super::*;

    const DAT: &str = "drive_c/Game/portal.dat";
    const LOG: &str = "drive_c/Game/client.log";
    const USER: &str = "drive_c/users/me/large.ini";

    struct Folders(PathBuf);

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Folders {
        fn new(tag: &str) -> Self {
            let name = format!("gromnie-shared-{tag}-{}", std::process::id());
            let folders = Self(std::env::temp_dir().join(name));
            let _ = fs::remove_dir_all(&folders.0);
            for folder in ["own/drive_c/Game", "own/drive_c/users/me"] {
                fs::create_dir_all(folders.0.join(folder)).unwrap();
            }
            let large = vec![1; LARGE as usize];
            for file in [DAT, USER, "system.reg"] {
                fs::write(folders.own(file), &large).unwrap();
            }
            fs::write(folders.own(LOG), "small").unwrap();
            folders
        }

        fn own(&self, file: &str) -> PathBuf {
            self.0.join("own").join(file)
        }

        /// Clones it, and returns the clone.
        fn clone(&self, name: &str) -> PathBuf {
            let to = self.0.join(name);
            let shared = SharedFiles::open(&self.0.join("shared")).unwrap();
            shared.clone_prefix(&self.0.join("own"), &to).unwrap();
            to
        }

        fn shared(&self) -> usize {
            fs::read_dir(self.0.join("shared")).unwrap().count()
        }
    }

    fn inode(path: &Path) -> u64 {
        fs::metadata(path).unwrap().ino()
    }

    #[test]
    fn clones_share_what_is_only_read_but_not_with_the_original() {
        let folders = Folders::new("share");
        let [a, b] = ["a", "b"].map(|name| folders.clone(name));
        assert_eq!(inode(&a.join(DAT)), inode(&b.join(DAT)));
        assert_ne!(inode(&a.join(DAT)), inode(&folders.own(DAT)));
        assert!(File::options().write(true).open(a.join(DAT)).is_err());
        assert_eq!(
            fs::read(a.join(DAT)).unwrap(),
            fs::read(folders.own(DAT)).unwrap()
        );

        for file in [LOG, USER, "system.reg"] {
            fs::write(a.join(file), "changed").unwrap();
            for other in [b.join(file), folders.own(file)] {
                assert_ne!(fs::read(other).unwrap(), b"changed", "{file}");
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn nothing_is_shared_with_another_disk() {
        let folders = Folders::new("disks");
        // Not the name of the source, which can be in the same place.
        let name = folders.0.file_name().unwrap().to_str().unwrap();
        let other = Folders(Path::new("/dev/shm").join(format!("{name}-clone")));
        let shared = SharedFiles::open(&folders.0.join("shared")).unwrap();
        // The same disk, on computers that keep temporary files in memory too.
        let is_other = fs::metadata("/dev/shm").unwrap().dev()
            != fs::metadata(std::env::temp_dir()).unwrap().dev();
        shared
            .clone_prefix(&folders.0.join("own"), &other.0)
            .unwrap();
        assert_eq!(fs::read(other.0.join(DAT)).unwrap().len(), LARGE as usize);
        assert_eq!(folders.shared(), usize::from(!is_other));
    }

    #[test]
    fn a_new_version_does_not_change_older_clones() {
        let folders = Folders::new("update");
        let old = folders.clone("old");
        let own = folders.own(DAT);
        fs::write(&own, vec![2; LARGE as usize]).unwrap();
        // It could have the same time as before otherwise.
        let later = SystemTime::now() + Duration::from_secs(1);
        let own = File::options().write(true).open(own).unwrap();
        own.set_modified(later).unwrap();
        let new = folders.clone("new");
        assert_eq!(fs::read(old.join(DAT)).unwrap()[0], 1);
        assert_eq!(fs::read(new.join(DAT)).unwrap()[0], 2);
    }

    #[test]
    fn a_damaged_shared_file_is_replaced() {
        let folders = Folders::new("damage");
        let dat = folders.clone("a").join(DAT);
        fs::set_permissions(&dat, Permissions::from_mode(0o600)).unwrap();
        fs::write(&dat, "damaged").unwrap();
        let dat = folders.clone("b").join(DAT);
        assert_eq!(fs::read(dat).unwrap().len(), LARGE as usize);
    }

    #[test]
    fn files_that_no_clone_has_are_deleted() {
        let folders = Folders::new("tidy");
        let old = folders.clone("old");
        fs::rename(folders.own(DAT), folders.own("drive_c/Game/cell.dat")).unwrap();
        folders.clone("new");
        assert_eq!(folders.shared(), 2);
        fs::remove_dir_all(old).unwrap();
        folders.clone("newer");
        assert_eq!(folders.shared(), 1);
    }
}
