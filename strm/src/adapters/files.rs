use rustix::{
    fs::{self, AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat},
    io::Errno,
    process::geteuid,
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::fd::OwnedFd,
    path::{Component, Path},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::ports::{Files, SettingsLock, PRESERVE_MODE};

#[derive(Debug, Default)]
pub struct SystemFiles;

impl SystemFiles {
    pub(crate) fn owned_executable(path: &Path) -> io::Result<()> {
        let (directory, name) = parent(path, false)?;
        let handle = open_owned(&directory, name, OFlags::RDONLY)?;
        if fs::fstat(&handle)?.st_mode & 0o111 == 0 {
            return Err(io::Error::other("file is not executable"));
        }
        Ok(())
    }

    pub(crate) fn owned_regular(path: &Path) -> io::Result<()> {
        Self::open_regular(path).map(drop)
    }

    pub(crate) fn blocking_lock(path: &Path) -> io::Result<Box<dyn SettingsLock>> {
        let file = Self::open_lock(path)?;
        fs::flock(&file, FlockOperation::LockExclusive)?;
        Ok(Box::new(file))
    }

    pub(super) fn open_lock(path: &Path) -> io::Result<OwnedFd> {
        let (directory, name) = parent(path, true)?;
        open_owned(&directory, name, OFlags::RDWR | OFlags::CREATE)
    }

    pub(super) fn open_regular(path: &Path) -> io::Result<File> {
        let (directory, name) = parent(path, false)?;
        open_owned(&directory, name, OFlags::RDONLY).map(File::from)
    }
}

impl Files for SystemFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let (directory, name) = parent(path, false)?;
        Ok(read_file(&directory, name)?.1)
    }

    fn replace(
        &self,
        path: &Path,
        previous: Option<&[u8]>,
        contents: &[u8],
        mode: u32,
    ) -> io::Result<()> {
        let (directory, name) = parent(path, true)?;
        let before = snapshot(&directory, name, previous)?;
        let mode = if mode == PRESERVE_MODE {
            before.as_ref().map_or(Mode::RUSR | Mode::WUSR, |info| {
                Mode::from_raw_mode(info.st_mode)
            })
        } else {
            Mode::from_bits_truncate(mode as _)
        };
        let mut prepared = Prepared::new(&directory, mode)?;
        prepared.file.write_all(contents)?;
        prepared.file.sync_all()?;
        prepared.publish(name, before.as_ref())?;
        drop(prepared);
        fs::fsync(&directory)?;
        Ok(())
    }

    fn remove_matching(&self, path: &Path, previous: &[u8]) -> io::Result<()> {
        let (directory, name) = parent(path, false)?;
        let before = snapshot(&directory, name, Some(previous))?.ok_or_else(changed)?;
        let mut displaced = Prepared::new(&directory, Mode::RUSR | Mode::WUSR)?;
        verify(&directory, name, &before)?;
        fs::renameat(&directory, name, &directory, &displaced.name)?;
        displaced.keep = true;
        if stat(&directory, displaced.name.as_ref())
            .map_err(|error| displaced.preserved(error))?
            .as_ref()
            .is_none_or(|actual| !same(actual, &before))
        {
            fs::renameat_with(
                &directory,
                &displaced.name,
                &directory,
                name,
                RenameFlags::NOREPLACE,
            )
            .map_err(|error| displaced.preserved(error))?;
            return Err(changed());
        }
        displaced.keep = false;
        drop(displaced);
        fs::fsync(&directory)?;
        Ok(())
    }

    fn settings_lock(&self, profile: &Path) -> io::Result<Box<dyn SettingsLock>> {
        let path = profile.with_file_name(".settings.lock");
        let limit = Instant::now() + Duration::from_millis(750);
        loop {
            match self.install_lock(&path) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= limit {
                        return Err(io::Error::other(
                            "Storm settings are busy; close the other setup and try again",
                        ));
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                result => return result,
            }
        }
    }

    fn install_lock(&self, path: &Path) -> io::Result<Box<dyn SettingsLock>> {
        let file = Self::open_lock(path)?;
        fs::flock(&file, FlockOperation::NonBlockingLockExclusive)?;
        Ok(Box::new(file))
    }
}

impl SettingsLock for OwnedFd {}

pub(super) fn parent(path: &Path, create: bool) -> io::Result<(OwnedFd, &OsStr)> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("expected a file path"))?;
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(io::Error::other("expected an absolute file path"));
    }
    parts.next_back();
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = fs::open("/", flags, Mode::empty())?;
    for part in parts {
        let Component::Normal(part) = part else {
            return Err(io::Error::other(
                "parent traversal is not allowed in Storm paths",
            ));
        };
        directory = descend(&directory, part, flags, create)?;
    }
    if create && fs::fstat(&directory)?.st_uid != geteuid().as_raw() {
        return Err(io::Error::other(
            "parent directory is not owned by this user",
        ));
    }
    Ok((directory, name))
}

fn descend(parent: &OwnedFd, name: &OsStr, flags: OFlags, create: bool) -> io::Result<OwnedFd> {
    let open = || fs::openat(parent, name, flags, Mode::empty());
    let child = match open() {
        Err(Errno::NOENT) if create => {
            match fs::mkdirat(parent, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                Ok(()) | Err(Errno::EXIST) => (),
                Err(error) => return Err(error.into()),
            }
            open()?
        }
        Err(Errno::LOOP | Errno::NOTDIR) => {
            return Err(io::Error::other(
                "symlink or non-directory ancestor refused",
            ))
        }
        other => other?,
    };
    let info = fs::fstat(&child)?;
    let sticky_root = info.st_uid == 0 && info.st_mode & 0o1000 != 0;
    if (info.st_uid != 0 && info.st_uid != geteuid().as_raw())
        || (info.st_mode & 0o022 != 0 && !sticky_root)
    {
        return Err(io::Error::other(
            "unsafe writable or foreign-owned directory refused",
        ));
    }
    Ok(child)
}

fn open_owned(directory: &OwnedFd, name: &OsStr, flags: OFlags) -> io::Result<OwnedFd> {
    let handle = fs::openat(
        directory,
        name,
        flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|error| match error {
        Errno::LOOP => io::Error::other("symlink or non-regular file refused"),
        other => other.into(),
    })?;
    let info = fs::fstat(&handle)?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_uid != geteuid().as_raw()
        || info.st_mode & 0o022 != 0
    {
        return Err(io::Error::other(
            "unsafe/non-regular file refused; require ownership and no shared write",
        ));
    }
    Ok(handle)
}

fn read_file(directory: &OwnedFd, name: &OsStr) -> io::Result<(Stat, Vec<u8>)> {
    let mut file = File::from(open_owned(directory, name, OFlags::RDONLY)?);
    let before = fs::fstat(&file)?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    let after = fs::fstat(&file)?;
    if !same(&before, &after)
        || (before.st_ctime, before.st_ctime_nsec) != (after.st_ctime, after.st_ctime_nsec)
    {
        return Err(changed());
    }
    Ok((after, data))
}

fn stat(directory: &OwnedFd, name: &OsStr) -> io::Result<Option<Stat>> {
    match fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(info) => Ok(Some(info)),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn snapshot(
    directory: &OwnedFd,
    name: &OsStr,
    previous: Option<&[u8]>,
) -> io::Result<Option<Stat>> {
    match previous {
        Some(previous) => {
            let (info, actual) = read_file(directory, name)?;
            if actual != previous {
                return Err(changed());
            }
            Ok(Some(info))
        }
        None if stat(directory, name)?.is_none() => Ok(None),
        None => Err(changed()),
    }
}

fn same(a: &Stat, b: &Stat) -> bool {
    // Exchanging names updates ctime, not the identity or contents of the displaced file.
    (
        a.st_dev,
        a.st_ino,
        a.st_size,
        a.st_mtime,
        a.st_mtime_nsec,
        a.st_mode,
        a.st_uid,
        a.st_gid,
    ) == (
        b.st_dev,
        b.st_ino,
        b.st_size,
        b.st_mtime,
        b.st_mtime_nsec,
        b.st_mode,
        b.st_uid,
        b.st_gid,
    )
}

fn changed() -> io::Error {
    io::Error::other("file changed before publication")
}

pub(super) fn scratch_name(label: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(".storm-{label}-{}-{}", std::process::id(), now.as_nanos())
}

fn verify(directory: &OwnedFd, name: &OsStr, expected: &Stat) -> io::Result<()> {
    if stat(directory, name)?.is_some_and(|actual| {
        same(&actual, expected)
            && (actual.st_ctime, actual.st_ctime_nsec)
                == (expected.st_ctime, expected.st_ctime_nsec)
    }) {
        return Ok(());
    }
    Err(changed())
}

struct Prepared<'a> {
    directory: &'a OwnedFd,
    name: String,
    file: File,
    keep: bool,
}

impl<'a> Prepared<'a> {
    fn new(directory: &'a OwnedFd, mode: Mode) -> io::Result<Self> {
        let name = scratch_name("write");
        let file = fs::openat(
            directory,
            &name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            mode,
        )?;
        let prepared = Self {
            directory,
            name,
            file: file.into(),
            keep: false,
        };
        fs::fchmod(&prepared.file, mode)?;
        Ok(prepared)
    }

    fn publish(&mut self, name: &OsStr, before: Option<&Stat>) -> io::Result<()> {
        let flags = match before {
            Some(expected) => {
                verify(self.directory, name, expected)?;
                RenameFlags::EXCHANGE
            }
            None => RenameFlags::NOREPLACE,
        };
        fs::renameat_with(self.directory, &self.name, self.directory, name, flags)?;
        if let Some(expected) = before {
            self.keep = true;
            let after =
                stat(self.directory, self.name.as_ref()).map_err(|error| self.preserved(error))?;
            if after.as_ref().is_none_or(|actual| !same(actual, expected)) {
                return Err(self.preserved(changed()));
            }
            self.keep = false;
        }
        Ok(())
    }

    fn preserved(&self, error: impl std::fmt::Display) -> io::Error {
        io::Error::other(format!(
            "{error}; displaced edit preserved next to the file as {}",
            self.name
        ))
    }
}

impl Drop for Prepared<'_> {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::unlinkat(self.directory, &self.name, AtFlags::empty());
        }
    }
}
