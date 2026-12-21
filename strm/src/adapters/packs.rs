use std::{
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use rustix::fs::{self as unix, Mode, RenameFlags};

use crate::{
    adapters::{
        files::{self, SystemFiles},
        omp,
    },
    core::pack,
    ports::Files,
    usecases::packs::{self, Checked, File, Intake, MAX_BYTES, MAX_ENTRIES},
};

pub(crate) struct Store {
    root: PathBuf,
}

impl Store {
    pub(crate) fn new(home: &Path) -> Self {
        Self {
            root: omp::data_home(home).join("packs"),
        }
    }

    pub(crate) fn stage_source(&self, source: &str) -> io::Result<(Checked, bool)> {
        if source.starts_with("./") || Path::new(source).is_absolute() {
            let path = Path::new(source);
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()?.join(path)
            };
            return Ok((local_pack(&path)?, true));
        }
        if !pack::name(source) {
            return Err(invalid(
                "Use an explicit ./folder, an absolute folder, or a pack name",
            ));
        }
        if source == "board" {
            return Ok((packs::builtin_board()?, false));
        }
        if self.has_stored(source)? {
            return Ok((Self::load_active(&self.root.join(source), source)?, false));
        }
        Err(invalid(
            "Pack not found; pass an explicit local folder to add it",
        ))
    }

    pub(crate) fn lock(&self) -> io::Result<Box<dyn crate::ports::SettingsLock>> {
        SystemFiles.install_lock(&self.root.join(".pack.lock"))
    }

    pub(crate) fn save(&self, checked: &Checked) -> io::Result<()> {
        if checked.built_in {
            return Ok(());
        }
        let staged = self.root.join(files::scratch_name("pack"));
        let (parent, stage_name) = files::parent(&staged, true)?;
        unix::mkdirat(&parent, stage_name, Mode::from_bits_truncate(0o700))?;
        let result = checked.files.iter().try_for_each(|file| {
            SystemFiles.replace(&staged.join(&file.path), None, &file.contents, 0o600)
        });
        if let Err(error) = result {
            if let Err(cleanup) = remove_tree(&parent, stage_name) {
                return Err(io::Error::other(format!(
                    "{error}; pack staging cleanup failed: {cleanup}"
                )));
            }
            return Err(error);
        }
        let destination = self.root.join(&checked.name);
        let (target, target_name) = files::parent(&destination, true)?;
        if let Err(error) = unix::renameat_with(
            &parent,
            stage_name,
            &target,
            target_name,
            RenameFlags::NOREPLACE,
        ) {
            let error: io::Error = error.into();
            if let Err(cleanup) = remove_tree(&parent, stage_name) {
                return Err(io::Error::other(format!(
                    "{error}; pack staging cleanup failed: {cleanup}"
                )));
            }
            return Err(error);
        }
        unix::fsync(&target)?;
        Ok(())
    }

    pub(crate) fn list(&self) -> io::Result<Vec<Checked>> {
        let mut packs = Vec::new();
        match fs::symlink_metadata(&self.root) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.file_type().is_dir() => {
                return Err(invalid("pack storage is not a directory"));
            }
            Ok(_) => {
                let _ = files::parent(&self.root.join(".pack.lock"), false)?;
                for entry in fs::read_dir(&self.root)? {
                    let entry = entry?;
                    if entry.file_name().to_str().is_some_and(|name| {
                        matches!(name, ".pack.lock" | "board") || name.starts_with(".storm-pack-")
                    }) {
                        continue;
                    }
                    let name = entry
                        .file_name()
                        .into_string()
                        .map_err(|_| invalid("pack storage contains a non-portable name"))?;
                    if !pack::name(&name) || !entry.file_type()?.is_dir() {
                        return Err(invalid("pack storage contains an unsafe entry"));
                    }
                    let checked = Self::read_folder(&entry.path())?;
                    if checked.name != name {
                        return Err(invalid("stored pack name differs from its manifest"));
                    }
                    packs.push(checked);
                }
            }
        }
        packs.push(packs::builtin_board()?);
        packs.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(packs)
    }

    pub(crate) fn check_removal(&self, name: &str) -> io::Result<bool> {
        let destination = self.root.join(name);
        match fs::symlink_metadata(&destination) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.file_type().is_dir() => {
                return Err(invalid("stored pack folder is unsafe"));
            }
            Ok(_) => (),
        }
        let (parent, directory) = files::parent(&destination, false)?;
        crate::adapters::skills::clean_tree(&parent, directory, false)?;
        Ok(true)
    }

    pub(crate) fn remove(&self, name: &str) -> io::Result<()> {
        let destination = self.root.join(name);
        let (parent, directory) = files::parent(&destination, false)?;
        crate::adapters::skills::clean_tree(&parent, directory, true)?;
        unix::fsync(&parent)?;
        Ok(())
    }

    pub(crate) fn read_folder(path: &Path) -> io::Result<Checked> {
        packs::validate(read_tree(path)?)
    }

    pub(crate) fn load_active(path: &Path, name: &str) -> io::Result<Checked> {
        if !pack::name(name) {
            return Err(invalid("Invalid active pack name"));
        }
        if name == "board" {
            return packs::builtin_board();
        }
        match fs::symlink_metadata(path) {
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.file_type().is_dir() => {
                return Err(invalid("active pack folder is unsafe"));
            }
            Ok(_) => (),
        }
        let checked = Self::read_folder(path)?;
        if checked.name != name {
            return Err(invalid("active pack name differs from its manifest"));
        }
        Ok(checked)
    }

    pub(crate) fn has_stored(&self, name: &str) -> io::Result<bool> {
        match fs::symlink_metadata(self.root.join(name)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn local_pack(path: &Path) -> io::Result<Checked> {
    let checked = Store::read_folder(path)?;
    if checked.name == "board" {
        return Err(invalid("The board name is reserved for the built-in pack"));
    }
    Ok(checked)
}

fn remove_tree(parent: &rustix::fd::OwnedFd, name: &std::ffi::OsStr) -> io::Result<()> {
    crate::adapters::skills::clean_tree(parent, name, false)?;
    crate::adapters::skills::clean_tree(parent, name, true)
}

fn read_tree(root: &Path) -> io::Result<Intake> {
    let root = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()?.join(root)
    };
    let metadata = fs::symlink_metadata(&root)?;
    if !metadata.file_type().is_dir() {
        return Err(invalid("pack source must be a real directory"));
    }
    let _ = crate::adapters::files::parent(&root.join("pack.yml"), false)?;
    let mut directories = Vec::new();
    let mut files = Vec::new();
    let mut pending = vec![root.clone()];
    let mut entries = 0usize;
    let mut total = 0usize;
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            entries += 1;
            if entries > MAX_ENTRIES {
                return Err(invalid("pack exceeds its entry limit"));
            }
            let path = entry.path();
            let relative = path
                .strip_prefix(&root)
                .map_err(|_| invalid("pack path escapes its folder"))?;
            let text = relative
                .to_str()
                .filter(|_| crate::core::skill::safe_path(relative))
                .ok_or_else(|| invalid("pack contains an unsafe path"))?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                directories.push(relative.to_path_buf());
                pending.push(path);
                continue;
            }
            if !kind.is_file() {
                return Err(invalid("pack contains a symbolic link or special file"));
            }
            let mut file = SystemFiles::open_regular(&path)?;
            let metadata = file.metadata()?;
            if metadata.len() > MAX_BYTES as u64 {
                return Err(invalid("pack exceeds 5 MiB"));
            }
            let mut contents = Vec::with_capacity(metadata.len() as usize);
            file.by_ref()
                .take((MAX_BYTES - total + 1) as u64)
                .read_to_end(&mut contents)?;
            total = total
                .checked_add(contents.len())
                .filter(|size| *size <= MAX_BYTES)
                .ok_or_else(|| invalid("pack exceeds 5 MiB"))?;
            files.push(File {
                path: PathBuf::from(text),
                contents,
                executable: metadata.mode() & 0o111 != 0,
            });
        }
    }
    if files.len() + directories.len() > MAX_ENTRIES {
        return Err(invalid("pack exceeds its entry limit"));
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    directories.sort();
    Ok(Intake { files, directories })
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::other(message)
}
