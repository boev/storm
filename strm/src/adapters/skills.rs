use rustix::{
    fs::{self as unix, Mode, OFlags, RenameFlags},
    process::geteuid,
};
use std::{
    fs,
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::{
    files::{self, scratch_name, SystemFiles},
    launch, omp, skill_server, skill_source,
};
use crate::{
    core::skill,
    ports::Files,
    usecases::skills::{Checked, Intake},
};

pub(crate) struct Store {
    root: PathBuf,
    collections: PathBuf,
    scratch_root: PathBuf,
    package: PathBuf,
    tools: PathBuf,
    connection: PathBuf,
}

pub(crate) fn inventory(location: &super::profile::Location) -> io::Result<serde_json::Value> {
    use crate::{
        core::yaml::Value,
        usecases::{config, dash::safe_label},
    };
    use serde_json::json;
    let home = &location.home;
    let Value::Mapping(profile) =
        config::read(&SystemFiles, &location.profile, home, &location.root)
            .map_err(|_| invalid("Settings unavailable"))?
    else {
        return Err(invalid("Invalid profile"));
    };
    let data = omp::data_home(home);
    let (package, _) = omp::locations(&data)?;
    let catalog = package.join("catalog/skills");
    let index: serde_json::Value =
        serde_json::from_slice(&SystemFiles.read(&package.join("catalog/index.json"))?)?;
    let versions: std::collections::BTreeMap<_, _> = index["skills"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["name"].as_str()?, row["version"].as_str()?)))
        .collect();
    let roots = omp::skill_directories(&profile, home, &data, &package)?;
    let mut rows = Vec::new();
    let mut incomplete = false;
    for root in roots {
        let folder = Path::new(&root);
        let (source, loaded) = if folder == catalog {
            ("STRM catalog", "catalog/skills".to_owned())
        } else if folder == data.join("skills") {
            ("Saved", "skills".to_owned())
        } else if folder == home.join(".claude/skills") {
            ("Claude Code", ".claude/skills".to_owned())
        } else if let Ok(path) = folder.strip_prefix(&data) {
            let source = if path.starts_with("skill-collections") {
                "Collection"
            } else {
                "Pack"
            };
            (source, path.to_string_lossy().into_owned())
        } else {
            ("Built-in pack", "packs/board".to_owned())
        };
        let mut files = Vec::new();
        if matches!(source, "Pack" | "Built-in pack") {
            files.push((String::new(), folder.join("SKILL.md")));
        } else if list_in(folder, &mut files).is_err() {
            incomplete = true;
            continue;
        }
        for (directory, path) in files {
            let mut bytes = Vec::new();
            if SystemFiles::open_regular(&path)
                .and_then(|file| file.take(65536).read_to_end(&mut bytes))
                .is_err()
            {
                incomplete = true;
                continue;
            }
            let Some((name, declared)) = skill::identity(&String::from_utf8_lossy(&bytes)) else {
                incomplete = true;
                continue;
            };
            if !safe_label(&name) {
                continue;
            }
            let version = if folder == catalog && directory == name {
                versions.get(name.as_str()).copied().or(declared.as_deref())
            } else {
                declared.as_deref()
            };
            rows.push(json!({"name":name, "version":version.filter(|s|safe_label(s)),
                "source":source, "loaded":if safe_label(&loaded) { loaded.as_str() } else { "[REDACTED]" }}));
        }
    }
    rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(json!({"skills":rows, "incomplete":incomplete}))
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        if let Ok((parent, name)) = files::parent(&self.0, false) {
            let _ = clean_tree(&parent, name, true);
        }
    }
}

impl Store {
    pub fn new(home: &Path) -> io::Result<Self> {
        let data = omp::data_home(home);
        let (package, tools) = omp::locations(&data)?;
        Ok(Self {
            root: data.join("skills"),
            collections: data.join("skill-collections"),
            scratch_root: data.join(".skill-intake"),
            package,
            tools,
            connection: data.join("skills-server.json"),
        })
    }

    fn scratch(&self) -> io::Result<Scratch> {
        let path = self.scratch_root.join(scratch_name("skill"));
        let (parent, name) = files::parent(&path, true)?;
        unix::mkdirat(&parent, name, Mode::from_bits_truncate(0o700))?;
        Ok(Scratch(path))
    }

    pub fn connect(&self, address: &str, key: Option<&str>, replace: bool) -> io::Result<()> {
        let address = skill_server::address(address)?;
        if let Some(key) = key {
            if !skill_server::valid_key(key) {
                return Err(invalid("Invalid API key"));
            }
        }
        let previous = self.connection_file()?;
        // A damaged file is replaced; only the key entered now is used.
        let existing = previous
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<(String, Option<String>)>(bytes).ok());
        if existing.as_ref().is_some_and(|(old, _)| old != &address) && !replace {
            return Err(invalid(
                "A different skills server is already connected; use --replace",
            ));
        }
        skill_server::catalogue(&address)?;
        if let Some(key) = key {
            skill_server::check_key(&address, key)?;
        }
        let bytes = serde_json::to_vec(&(address, key)).map_err(invalid)?;
        SystemFiles.replace(&self.connection, previous.as_deref(), &bytes, 0o600)
    }

    fn connection_file(&self) -> io::Result<Option<Vec<u8>>> {
        match SystemFiles.read(&self.connection) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(invalid(format!(
                "Cannot read {}: {error}",
                self.connection.display()
            ))),
        }
    }

    fn connection(&self) -> io::Result<Option<(String, Option<String>)>> {
        let Some(bytes) = self.connection_file()? else {
            return Ok(None);
        };
        // Never show the parser's own message: it can quote the key.
        serde_json::from_slice::<(String, Option<String>)>(&bytes)
            .ok()
            .filter(|(address, key)| {
                skill_server::address(address).is_ok_and(|valid| valid == *address)
                    && key.as_deref().is_none_or(skill_server::valid_key)
            })
            .map(Some)
            .ok_or_else(|| {
                invalid("The skills server connection is damaged; run strm skills connect URL")
            })
    }

    pub fn disconnect(&self) -> io::Result<()> {
        if let Some(bytes) = self.connection_file()? {
            SystemFiles.remove_matching(&self.connection, &bytes)?;
        }
        Ok(())
    }

    pub fn available(&self) -> io::Result<Vec<skill_server::Skill>> {
        let (address, _) = self
            .connection()?
            .ok_or_else(|| invalid("No skills server connected; run strm skills connect URL"))?;
        skill_server::catalogue(&address)
    }

    fn server_source(&self, name: &str, scratch: &Path) -> io::Result<Option<PathBuf>> {
        let Some((address, key)) = self.connection()? else {
            return Ok(None);
        };
        let skill = skill_server::catalogue(&address)?
            .into_iter()
            .find(|skill| skill.name == name)
            .ok_or_else(|| invalid("No such skill"))?;
        let archive = scratch.join("server.zip");
        skill_server::package(&address, &skill, key.as_deref(), &archive)?;
        Ok(Some(archive))
    }

    pub fn stage(&self, source: &str) -> io::Result<Intake> {
        let scanner = SystemFiles
            .read(&self.package.join("lock.json"))
            .ok()
            .and_then(|bytes| crate::core::yaml::parse_bytes(&bytes).ok())
            .and_then(|lock| launch::auxiliary(&lock, &self.tools, "gitleaks"));
        let scratch = self.scratch()?;
        let local = Path::new(source);
        let remote = if skill_server::valid_name(source) && !local.exists() {
            let remote = self.server_source(source, &scratch.0)?;
            if remote.is_none() {
                return Err(invalid(
                    "No such local skill; run strm skills connect URL to use a skills server",
                ));
            }
            remote
        } else {
            None
        };
        let (path, name) = skill_source::stage(
            remote
                .as_ref()
                .map_or(source, |path| path.to_str().unwrap_or(source)),
            &scratch.0,
        )?;
        if let Some(scanner) = scanner {
            let config = scratch.0.join("scan.toml");
            SystemFiles.replace(&config, None, b"[extend]\nuseDefault = true\n", 0o600)?;
            let status = Command::new(scanner)
                .args([
                    "dir",
                    "--redact=100",
                    "--ignore-gitleaks-allow",
                    "--no-banner",
                    "--log-level",
                    "error",
                    "--exit-code",
                    "3",
                    "--config",
                ])
                .arg(config)
                .arg("--gitleaks-ignore-path")
                .arg(&scratch.0)
                .arg(&path)
                .current_dir(&scratch.0)
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if !status.success() {
                return Err(invalid(if status.code() == Some(3) {
                    "potential secret detected"
                } else {
                    "skill secret scan did not complete"
                }));
            }
        }
        if path.join("SKILL.md").is_file() {
            let checked = checked(&path)?;
            if name.is_some_and(|name| name != checked.metadata.name) {
                return Err(invalid("Skill folder name must match frontmatter name"));
            }
            if remote.is_some() && checked.metadata.name != source {
                return Err(invalid("The server sent a different skill, nothing saved"));
            }
            return Ok(Intake {
                skills: vec![checked],
                collection: None,
                from_server: remote.is_some(),
            });
        }
        if remote.is_some() {
            return Err(invalid("The server sent a different skill, nothing saved"));
        }
        let mut skills = Vec::new();
        let mut entries = 0;
        let mut total_bytes = 0;
        let mut total_files = 0;
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            entries += 1;
            if entries > skill::MAX_ENTRIES {
                return Err(invalid("Skill collection has too many entries"));
            }
            if entry.file_type()?.is_dir() && entry.path().join("SKILL.md").is_file() {
                let skill = checked(&entry.path())?;
                if entry.file_name() != std::ffi::OsStr::new(&skill.metadata.name) {
                    return Err(invalid("Skill folder name must match frontmatter name"));
                }
                total_files += skill.files.len();
                total_bytes += skill
                    .files
                    .iter()
                    .map(|(_, data)| data.len())
                    .sum::<usize>();
                if total_files > skill::MAX_FILES || total_bytes > skill::MAX_BYTES {
                    return Err(invalid("Skill collection exceeds intake limits"));
                }
                skills.push(skill);
            }
        }
        if skills.is_empty() {
            return Err(invalid("No SKILL.md found in the selected folder"));
        }
        skills.sort_by(|a, b| a.metadata.name.cmp(&b.metadata.name));
        if skills
            .windows(2)
            .any(|pair| pair[0].metadata.name == pair[1].metadata.name)
        {
            return Err(invalid("Duplicate skill name in collection"));
        }
        let collection = name
            .filter(|name| skill::name(name))
            .ok_or_else(|| invalid("Skill collection needs a valid folder name"))?;
        Ok(Intake {
            skills,
            collection: Some(collection),
            from_server: false,
        })
    }

    pub fn save(&self, intake: &Intake, replace: bool) -> io::Result<PathBuf> {
        let _lock = SystemFiles.install_lock(&self.root.join(".intake.lock"))?;
        let saved = self.list()?;
        let destination = if let Some(name) = &intake.collection {
            self.collections.join(name)
        } else {
            self.root.join(&intake.skills[0].metadata.name)
        };
        if intake.collection.as_ref().is_some_and(|collection| {
            saved.iter().any(|(name, _)| name == collection)
                || intake
                    .skills
                    .iter()
                    .any(|skill| &skill.metadata.name == collection)
        }) {
            return Err(invalid("A skill already uses that collection name"));
        }
        let existing = match valid_saved_directory(&destination) {
            Ok(()) if replace => {
                if intake.collection.is_none()
                    && !saved
                        .iter()
                        .any(|(_, file)| *file == destination.join("SKILL.md"))
                {
                    return Err(invalid(
                        "Cannot replace a directory that is not a saved skill",
                    ));
                }
                let (parent, name) = files::parent(&destination, false)?;
                clean_tree(&parent, name, false)?;
                true
            }
            Ok(()) => return Err(invalid("That skill or collection is already saved")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        for member in &intake.skills {
            let name = &member.metadata.name;
            match valid_saved_directory(&self.collections.join(name)) {
                Ok(()) => return Err(invalid("A saved collection already uses that skill name")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            if self.package.join("catalog/skills").join(name).exists() {
                return Err(invalid("A shipped skill already uses that name"));
            }
            if saved.iter().any(|(loaded, file)| {
                loaded == name && !(existing && file.starts_with(&destination))
            }) {
                return Err(invalid("A saved skill already uses that name"));
            }
        }
        let scratch = self.scratch()?;
        let staged = scratch.0.join("ready");
        fs::DirBuilder::new().mode(0o700).create(&staged)?;
        for skill in &intake.skills {
            let directory = if intake.collection.is_some() {
                staged.join(&skill.metadata.name)
            } else {
                staged.clone()
            };
            for (relative, bytes) in &skill.files {
                let mode = if skill.executables.contains(relative) {
                    0o700
                } else {
                    0o600
                };
                SystemFiles.replace(&directory.join(relative), None, bytes, mode)?;
            }
        }
        // The collection root is separate: the Python CLI indexes every directory in skills/.
        let (parent, name) = files::parent(&destination, true)?;
        let (from, ready) = files::parent(&staged, false)?;
        let flags = if existing {
            RenameFlags::EXCHANGE
        } else {
            RenameFlags::NOREPLACE
        };
        unix::renameat_with(&from, ready, &parent, name, flags)?;
        unix::fsync(&parent)?;
        Ok(destination)
    }

    pub fn remove(&self, selector: &str) -> io::Result<()> {
        let (kind, name) = selector.split_once(':').unwrap_or(("", selector));
        let (container, name) = match (kind, name.split_once('/')) {
            ("skill", Some((container, name))) if skill::name(container) => (Some(container), name),
            ("" | "skill" | "collection", None) => (None, name),
            _ => return Err(invalid("Invalid saved skill or collection selector")),
        };
        if !skill::name(name) {
            return Err(invalid("Invalid saved skill name"));
        }
        let _lock = SystemFiles.install_lock(&self.root.join(".intake.lock"))?;
        let saved = self.list()?;
        let scope = match (kind, container) {
            ("skill", Some(container)) => Some(self.collections.join(container)),
            ("skill", None) => Some(self.root.clone()),
            _ => None,
        };
        let mut skills = saved.iter().filter(|(found, path)| {
            kind != "collection"
                && found == name
                && scope.as_ref().is_none_or(|scope| path.starts_with(scope))
        });
        let skill = skills.next().and_then(|(_, file)| file.parent());
        let collection = self.collections.join(name);
        let collection = if kind == "skill" {
            None
        } else {
            match valid_saved_directory(&collection) {
                Ok(()) => Some(collection.as_path()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            }
        };
        if skills.next().is_some() || (skill.is_some() && collection.is_some()) {
            return Err(invalid(
                "Ambiguous saved name; no skill or collection was removed. Use collection:NAME or skill:NAME (skill:COLLECTION/NAME for a member)",
            ));
        }
        let directory = skill
            .or(collection)
            .ok_or_else(|| invalid("That skill or collection is not saved by this user"))?;
        let (source, name) = files::parent(directory, false)?;
        clean_tree(&source, name, false)?;
        let scratch = self.scratch()?;
        let tomb = scratch.0.join("removed");
        let (target, gone) = files::parent(&tomb, false)?;
        unix::renameat_with(&source, name, &target, gone, RenameFlags::NOREPLACE)?;
        unix::fsync(&source)?;
        Ok(())
    }

    pub fn list(&self) -> io::Result<Vec<(String, PathBuf)>> {
        let mut found = Vec::new();
        list_in(&self.root, &mut found)?;
        let packs = &self.collections;
        if valid_saved_directory(packs).is_ok() {
            for pack in fs::read_dir(packs)? {
                let entry = pack?;
                if valid_saved_directory(&entry.path()).is_ok() {
                    list_in(&entry.path(), &mut found)?;
                }
            }
        }
        found.sort();
        Ok(found)
    }
}

pub(super) fn clean_tree(
    parent: &rustix::fd::OwnedFd,
    name: &std::ffi::OsStr,
    remove: bool,
) -> io::Result<()> {
    let directory = cleanup_directory(parent, name)?;
    for item in unix::Dir::read_from(&directory)? {
        let item = item?;
        let child = item.file_name();
        if matches!(child.to_bytes(), b"." | b"..") {
            continue;
        }
        let stat = unix::statat(&directory, child, unix::AtFlags::SYMLINK_NOFOLLOW)?;
        if unix::FileType::from_raw_mode(stat.st_mode) == unix::FileType::Directory {
            clean_tree(
                &directory,
                std::ffi::OsStr::from_bytes(child.to_bytes()),
                remove,
            )?;
        } else {
            #[cfg(target_os = "linux")]
            unix::openat2(
                &directory,
                child,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
                unix::ResolveFlags::NO_XDEV | unix::ResolveFlags::NO_SYMLINKS,
            )
            .map_err(cleanup_error)?;
            if remove {
                unix::unlinkat(&directory, child, unix::AtFlags::empty())?;
            }
        }
    }
    if remove {
        unix::unlinkat(parent, name, unix::AtFlags::REMOVEDIR)?;
    }
    Ok(())
}

fn cleanup_directory(
    parent: &rustix::fd::OwnedFd,
    name: &std::ffi::OsStr,
) -> io::Result<rustix::fd::OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    #[cfg(target_os = "linux")]
    let directory = unix::openat2(
        parent,
        name,
        flags,
        Mode::empty(),
        unix::ResolveFlags::NO_XDEV | unix::ResolveFlags::NO_SYMLINKS,
    )
    .map_err(cleanup_error)?;
    #[cfg(not(target_os = "linux"))]
    let directory = {
        let directory = unix::openat(parent, name, flags, Mode::empty())?;
        if unix::fstatfs(parent)?.f_mntonname != unix::fstatfs(&directory)?.f_mntonname {
            return Err(invalid(
                "Refusing to remove a skill tree containing a mount",
            ));
        }
        directory
    };
    Ok(directory)
}

#[cfg(target_os = "linux")]
fn cleanup_error(error: rustix::io::Errno) -> io::Error {
    if error == rustix::io::Errno::XDEV {
        invalid("Refusing to remove a skill tree containing a mount")
    } else {
        error.into()
    }
}

fn list_in(root: &Path, found: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    match valid_saved_directory(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let Some(name) = entry
            .file_name()
            .into_string()
            .ok()
            .filter(|name| skill::name(name))
        else {
            continue;
        };
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path().join("SKILL.md");
        if SystemFiles::owned_regular(&path).is_ok() {
            found.push((name, path));
        }
    }
    Ok(())
}

fn valid_saved_directory(path: &Path) -> io::Result<()> {
    let (parent, name) = files::parent(path, false)?;
    let fd = unix::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let stat = unix::fstat(&fd)?;
    if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o022 != 0 {
        return Err(invalid("Unsafe skill directory"));
    }
    Ok(())
}

fn checked(path: &Path) -> io::Result<Checked> {
    valid_saved_directory(path)?;
    let mut files = Vec::new();
    collect(path, path, &mut files, &mut 0, &mut 0)?;
    let mut metadata = skill::inspect(&files)?;
    let mut executables = Vec::new();
    for (relative, _) in &files {
        if fs::symlink_metadata(path.join(relative))?.mode() & 0o111 != 0 {
            executables.push(relative.clone());
            if !metadata.scripts.contains(relative) {
                metadata.scripts.push(relative.clone());
            }
        }
    }
    Ok(Checked {
        metadata,
        files,
        executables,
    })
}

fn collect(
    root: &Path,
    folder: &Path,
    files: &mut Vec<(PathBuf, Vec<u8>)>,
    entries: &mut usize,
    bytes: &mut usize,
) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        *entries += 1;
        let path = entry.path();
        let relative = path.strip_prefix(root).map_err(invalid)?;
        if *entries > skill::MAX_ENTRIES || !skill::safe_path(relative) {
            return Err(invalid("Unsafe or oversized skill tree"));
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            valid_saved_directory(&path)?;
            collect(root, &path, files, entries, bytes)?;
        } else if kind.is_file() && files.len() < skill::MAX_FILES {
            let mut data = Vec::new();
            SystemFiles::open_regular(&path)?
                .take((skill::MAX_BYTES - *bytes + 1) as u64)
                .read_to_end(&mut data)?;
            *bytes += data.len();
            if *bytes > skill::MAX_BYTES {
                return Err(invalid("Skill exceeds the allowed size"));
            }
            files.push((relative.into(), data));
        } else {
            return Err(invalid(
                "Skill contains too many files, a symlink, or a special file",
            ));
        }
    }
    Ok(())
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}
