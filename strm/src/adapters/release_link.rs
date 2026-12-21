use std::{
    ffi::{OsStr, OsString},
    io,
    os::{fd::OwnedFd, unix::ffi::OsStringExt},
    path::{Path, PathBuf},
};

use rustix::{
    fs::{self, AtFlags, FileType, RenameFlags},
    io::Errno,
    process::geteuid,
};

use super::files::{parent, scratch_name};

pub(super) struct Link {
    directory: OwnedFd,
    name: OsString,
}

pub(super) struct Change<'a> {
    link: &'a Link,
    displaced: Option<String>,
    new: Option<PathBuf>,
}

impl Link {
    pub(super) fn open(path: &Path, create: bool) -> io::Result<Self> {
        let (directory, name) = parent(path, create)?;
        Ok(Self {
            directory,
            name: name.into(),
        })
    }

    pub(super) fn target(&self) -> io::Result<Option<PathBuf>> {
        self.target_at(&self.name)
    }

    fn target_at(&self, name: &OsStr) -> io::Result<Option<PathBuf>> {
        let info = match fs::statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(info) => info,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if FileType::from_raw_mode(info.st_mode) != FileType::Symlink
            || info.st_uid != geteuid().as_raw()
        {
            return Err(io::Error::other(
                "Unrelated or unowned command or release link; preserved",
            ));
        }
        let value = fs::readlinkat(&self.directory, name, Vec::new())?;
        Ok(Some(OsString::from_vec(value.into_bytes()).into()))
    }

    pub(super) fn change(&self, old: Option<&Path>, new: Option<&Path>) -> io::Result<Change<'_>> {
        if self.target()?.as_deref() != old || (old.is_none() && new.is_none()) {
            return Err(io::Error::other(
                "Release link changed; refusing replacement",
            ));
        }
        let spare = scratch_name("link");
        let staged = new
            .map(|target| fs::symlinkat(target, &self.directory, &spare))
            .transpose()?;
        let moved = match (old, new) {
            (Some(_), Some(_)) => fs::renameat_with(
                &self.directory,
                &spare,
                &self.directory,
                &self.name,
                RenameFlags::EXCHANGE,
            ),
            (None, Some(_)) => fs::renameat_with(
                &self.directory,
                &spare,
                &self.directory,
                &self.name,
                RenameFlags::NOREPLACE,
            ),
            (_, None) => fs::renameat_with(
                &self.directory,
                &self.name,
                &self.directory,
                &spare,
                RenameFlags::NOREPLACE,
            ),
        };
        if let Err(error) = moved {
            if staged.is_some() {
                let _ = fs::unlinkat(&self.directory, &spare, AtFlags::empty());
            }
            return Err(error.into());
        }
        // Return the receipt at the rename; even a directory fsync failure is post-activation.
        Ok(Change {
            link: self,
            displaced: old.map(|_| spare),
            new: new.map(Path::to_path_buf),
        })
    }
}

impl Change<'_> {
    pub(super) fn sync(&self, old: Option<&Path>) -> io::Result<()> {
        if let Some(displaced) = &self.displaced {
            if self.link.target_at(displaced.as_ref())?.as_deref() != old {
                return Err(io::Error::other(
                    "A changed link was displaced; retained for rollback",
                ));
            }
        }
        fs::fsync(&self.link.directory)?;
        Ok(())
    }

    pub(super) fn commit(self, check: impl FnOnce(&Self) -> io::Result<()>) -> io::Result<()> {
        if let Err(failure) = check(&self) {
            return Err(match self.rollback() {
                Ok(()) => failure,
                Err(rollback) => io::Error::other(format!(
                    "{failure}; could not safely finish rollback: {rollback}"
                )),
            });
        }
        self.finish();
        Ok(())
    }

    pub(super) fn finish(self) {
        if let Some(displaced) = self.displaced {
            let _ = fs::unlinkat(&self.link.directory, displaced, AtFlags::empty());
        }
    }

    pub(super) fn rollback(self) -> io::Result<()> {
        let link = self.link;
        if link.target()? != self.new {
            return Err(io::Error::other(
                "Release link changed during rollback; previous link retained",
            ));
        }
        match (&self.displaced, &self.new) {
            (Some(old), Some(_)) => {
                fs::renameat_with(
                    &link.directory,
                    old,
                    &link.directory,
                    &link.name,
                    RenameFlags::EXCHANGE,
                )?;
                self.finish();
            }
            (Some(old), None) => fs::renameat_with(
                &link.directory,
                old,
                &link.directory,
                &link.name,
                RenameFlags::NOREPLACE,
            )?,
            (None, Some(_)) => fs::unlinkat(&link.directory, &link.name, AtFlags::empty())?,
            (None, None) => unreachable!("link receipt without a change"),
        }
        fs::fsync(&link.directory)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_failure_after_rename_restores_previous_release() -> io::Result<()> {
        let root = std::env::temp_dir().join(scratch_name("test-activation"));
        std::fs::create_dir(&root)?;
        let result = (|| {
            let current = root.join("current");
            let old = root.join("old");
            let new = root.join("new");
            std::os::unix::fs::symlink(&old, &current)?;
            let link = Link::open(&current, false)?;
            let failure = link.change(Some(&old), Some(&new))?.commit(|_| {
                assert_eq!(std::fs::read_link(&current)?, new);
                Err(io::Error::from_raw_os_error(5))
            });
            assert_eq!(
                failure.err().and_then(|error| error.raw_os_error()),
                Some(5)
            );
            assert_eq!(std::fs::read_link(&current)?, old);
            Ok(())
        })();
        std::fs::remove_dir_all(&root)?;
        result
    }
}
