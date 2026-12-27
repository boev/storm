use std::{
    cell::OnceCell,
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use rustix::{
    fs::{fsync, renameat_with, RenameFlags},
    io::Errno,
};
use sha2::{Digest, Sha256};

use crate::{
    core::{
        config, config_format,
        release::{self, Candidate, Installed},
        yaml::Value,
    },
    ports::{Files, ReleaseHost, SettingsLock},
    ui,
    usecases::install::{Archive, Milestone},
};

use super::{
    files::{parent, scratch_name, SystemFiles},
    launch::{field, setting},
    profile,
    release_link::Link,
    release_source, release_tools,
};

const MANIFEST: &str = "manifest.json";
pub(super) const NATIVE_BINARY: &str = "bin/strm";

pub(crate) struct Store {
    home: PathBuf,
    profile: PathBuf,
    data: PathBuf,
    source: OnceCell<String>,
    startup_mode: OnceCell<String>,
    stage: OnceCell<Stage>,
    tool_lock: OnceCell<Value>,
    _lock: Box<dyn SettingsLock>,
}

struct Stage(PathBuf);

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn data(home: &Path) -> PathBuf {
    profile::data(home).join("storm-next")
}

pub(super) fn native_package() -> io::Result<Option<(PathBuf, PathBuf)>> {
    let executable = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(package) = executable.parent().and_then(Path::parent) else {
        return Ok(None);
    };
    let Some(releases) = package.parent() else {
        return Ok(None);
    };
    let Some(store) = releases.parent() else {
        return Ok(None);
    };
    if executable.parent() != Some(package.join("bin").as_path())
        || !releases.ends_with("storm-next/releases")
    {
        return Ok(None);
    }
    let manifest = SystemFiles.read(&package.join(MANIFEST))?;
    let digest = format!("{:x}", Sha256::digest(&manifest));
    let identity = package
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('-'));
    if !identity.is_some_and(|(version, hash)| {
        release::version_cmp(version, version).is_some() && hash == &digest[..16]
    }) {
        return Err(io::Error::other(
            "Running release does not match its manifest identity",
        ));
    }
    let relative = executable
        .strip_prefix(package)
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(|| io::Error::other("Running release has an invalid executable path"))?;
    let receipt = crate::core::yaml::parse_bytes(&manifest)
        .map_err(|error| io::Error::other(error.to_string()))?;
    if setting(&receipt, &["files", relative]).is_none() {
        return Err(io::Error::other(
            "Running executable is not in the release inventory",
        ));
    }
    SystemFiles::owned_executable(&executable)?;
    Ok(Some((package.to_owned(), store.to_owned())))
}

pub(super) fn is_current_package(home: &Path, package: &Path) -> bool {
    current(&data(home)).is_ok_and(|selected| selected.as_deref() == Some(package))
}

fn current(data: &Path) -> io::Result<Option<PathBuf>> {
    let link = match Link::open(&data.join("current"), false) {
        Ok(link) => link,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let value = link.target()?;
    if let Some(path) = value.as_deref() {
        if path.parent() != Some(&data.join("releases"))
            || !path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(release::component)
        {
            return Err(io::Error::other(
                "Current link does not select an owned STRM release",
            ));
        }
    }
    Ok(value)
}

fn profile_bytes(path: &Path) -> io::Result<Vec<u8>> {
    match SystemFiles.read(path) {
        Ok(data) => Ok(data),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(b"version: 1\n".to_vec()),
        Err(error) => Err(error),
    }
}

fn selected_source(bytes: &[u8], home: &Path) -> io::Result<String> {
    let settings = config::effective(bytes, home, home)
        .map_err(|error| io::Error::other(error.to_string()))?;
    setting(&settings, &["update", "source"])
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("No STRM update source selected"))
}

impl Store {
    pub(crate) fn open(home: PathBuf, profile: PathBuf) -> io::Result<Self> {
        let data = data(&home);
        let lock = SystemFiles.install_lock(&data.join(".install.lock"))?;
        Ok(Self {
            home,
            profile,
            data,
            source: OnceCell::new(),
            startup_mode: OnceCell::new(),
            stage: OnceCell::new(),
            tool_lock: OnceCell::new(),
            _lock: lock,
        })
    }

    fn source(&self) -> io::Result<&str> {
        if self.source.get().is_none() {
            let _ = self
                .source
                .set(selected_source(&profile_bytes(&self.profile)?, &self.home)?);
        }
        self.source
            .get()
            .map(String::as_str)
            .ok_or_else(|| io::Error::other("No STRM update source selected"))
    }

    fn stage(&self) -> io::Result<&Path> {
        if self.stage.get().is_none() {
            let path = self.data.join(scratch_name("stage"));
            fs::DirBuilder::new().mode(0o700).create(&path)?;
            let _ = self.stage.set(Stage(path));
        }
        self.stage
            .get()
            .map(|stage| stage.0.as_path())
            .ok_or_else(|| io::Error::other("Stage was not created"))
    }

    fn rehearsal(&self, candidate: &Candidate, profile: &[u8]) -> io::Result<()> {
        let input = self.stage()?.join("storm.yml");
        SystemFiles.replace(&input, None, profile, 0o600)?;
        let mut probe = Command::new("/usr/bin/timeout")
            .args([
                "--signal=KILL",
                "10s",
                "/usr/bin/bwrap",
                "--unshare-all",
                "--die-with-parent",
                "--new-session",
                "--clearenv",
                "--cap-drop",
                "ALL",
                "--ro-bind",
                "/usr",
                "/usr",
                "--symlink",
                "/usr/bin",
                "/bin",
                "--ro-bind-try",
                "/lib",
                "/lib",
                "--ro-bind-try",
                "/lib64",
                "/lib64",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--setenv",
                "HOME",
                "/tmp",
                "--setenv",
                "XDG_CONFIG_HOME",
                "/cfg",
                "--ro-bind",
            ])
            .arg(&candidate.package)
            .args(["/release", "--ro-bind"])
            .arg(input)
            .args([
                "/cfg/storm/storm.yml",
                "--chdir",
                "/tmp",
                "--",
                "/usr/bin/bash",
                "-c",
                "/release/bin/strm --version && /release/bin/strm config --json >/dev/null",
            ])
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let group = rustix::process::Pid::from_child(&probe);
        const LIMIT: usize = 4096;
        let mut stdout = [0; LIMIT + 1];
        let read = (|| {
            let mut pipe = probe
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Missing rehearsal stdout"))?;
            let mut len = 0;
            while len < stdout.len() {
                let count = pipe.read(&mut stdout[len..])?;
                if count == 0 {
                    break;
                }
                len += count;
            }
            Ok::<_, io::Error>(len)
        })();
        if !matches!(read, Ok(0..=LIMIT)) {
            // Signal before reaping the leader; Bubblewrap tears down the sandbox
            // on parent death, including children in its new session.
            let stopped = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            if let Err(error) = stopped {
                if error != Errno::SRCH {
                    return Err(io::Error::other("Could not stop installer rehearsal"));
                }
            }
            probe.wait()?;
            read?;
            return Err(io::Error::other(
                "Candidate rehearsal stdout exceeded 4 KiB; current release preserved",
            ));
        }
        let len = read?;
        if !probe.wait()?.success() {
            return Err(io::Error::other("Candidate could not rehearse current Storm settings in isolation; current release preserved"));
        }
        let version = std::str::from_utf8(&stdout[..len])
            .ok()
            .and_then(|output| output.trim_end().strip_prefix("Storm AI "))
            .and_then(|output| output.split_once(" · "))
            .map(|(version, _)| version);
        if version != Some(candidate.version.as_str()) {
            return Err(io::Error::other(
                "Candidate binary reports a different release version; current release preserved",
            ));
        }
        Ok(())
    }

    fn publish(&self, candidate: Candidate) -> io::Result<Installed> {
        let json = manifest(&candidate)?;
        let digest = format!("{:x}", Sha256::digest(&json));
        let dst =
            self.data
                .join("releases")
                .join(format!("{}-{}", candidate.version, &digest[..16]));
        SystemFiles.replace(&candidate.package.join(MANIFEST), None, &json, 0o600)?;
        let (source, name) = parent(&candidate.package, false)?;
        let (destination, revision) = parent(&dst, true)?;
        match renameat_with(
            &source,
            name,
            &destination,
            revision,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => fsync(&destination)?,
            Err(Errno::EXIST) => {
                if SystemFiles.read(&dst.join(MANIFEST))? != json {
                    return Err(io::Error::other(
                        "Existing release inventory differs; refusing overwrite",
                    ));
                }
            }
            Err(error) => return Err(error.into()),
        }
        let installed = verify(&dst)?;
        release_tools::verified_tools(&installed.path, &self.data)?;
        Ok(installed)
    }

    fn launcher(&self, create: bool) -> io::Result<Link> {
        Link::open(&self.home.join(".local/bin/strm"), create)
    }

    pub(crate) fn rollback(&self, old: &Installed, current: &Installed) -> io::Result<()> {
        let link = Link::open(&self.data.join("current"), false)?;
        let change = link.change(Some(&current.path), Some(&old.path))?;
        change.sync(Some(&current.path))?;
        change.finish();
        Ok(())
    }

    pub(crate) fn startup_due(&self, cadence: Option<&str>) -> io::Result<bool> {
        let source = self.source()?;
        if cadence != Some("daily") || source.starts_with('/') || source.starts_with("~/") {
            return Ok(true);
        }
        super::launch_update::reserve_check(&self.data, source)
    }

    pub(crate) fn check_update(&self) -> io::Result<String> {
        let Some(old) = self.installed()? else {
            return Err(io::Error::other("No verified STRM installation"));
        };
        let next =
            release_source::check(self.source()?, &self.home, &self.data, self.stage()?, &old)?;
        Ok(match next {
            Some(version) => format!("Update available · {version}"),
            None => format!("Up to date · {}", old.version),
        })
    }

    pub(crate) fn discard_stage(&mut self) {
        self.stage.take();
    }

    fn prepare_tools(&self, candidate: &Candidate) -> io::Result<&Value> {
        if let Some(lock) = self.tool_lock.get() {
            return Ok(lock);
        }
        let lock = validate_package(candidate)?;
        release_tools::validate_tools(&lock)?;
        Ok(self.tool_lock.get_or_init(|| lock))
    }

    pub(crate) fn update_mode(&self) -> io::Result<&str> {
        if self.startup_mode.get().is_none() {
            let settings =
                config::effective(&profile_bytes(&self.profile)?, &self.home, &self.home)
                    .map_err(|error| io::Error::other(error.to_string()))?;
            let mode = setting(&settings, &["update", "on_start"]).unwrap_or("off");
            let _ = self.startup_mode.set(mode.into());
        }
        Ok(self.startup_mode.get().map_or("off", String::as_str))
    }
}

impl ReleaseHost for Store {
    fn installed(&self) -> io::Result<Option<Installed>> {
        current(&self.data)?.as_deref().map(verify).transpose()
    }

    fn acquire(&self, archive: Option<&Archive>) -> io::Result<Candidate> {
        let stage = self.stage()?;
        let source = self.source()?;
        if let Some(archive) = archive {
            release_source::archive(&archive.version, &archive.sha256, &archive.path, stage)
        } else {
            release_source::acquire(source, &self.home, &self.data, stage)
        }
    }

    fn acquire_changed(&self, old: &Installed) -> io::Result<Option<Candidate>> {
        release_source::acquire_changed(self.source()?, &self.home, &self.data, self.stage()?, old)
    }

    fn advances(&self, old: &Installed, candidate: &Candidate) -> io::Result<bool> {
        if candidate.commit == old.commit {
            return Ok(false);
        }
        release_source::advances(self.source()?, &self.home, &self.data, old, candidate)
    }

    fn confirm(&self, question: &str) -> io::Result<bool> {
        use io::{BufRead, IsTerminal};
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Ok(false);
        }
        let mut output = io::stderr().lock();
        write!(output, "{question} [y/N] ")?;
        output.flush()?;
        drop(output);
        let mut answer = String::new();
        io::stdin().lock().read_line(&mut answer)?;
        Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "Yes"))
    }

    fn confirm_update(&self, old: &Installed, candidate: &Candidate) -> io::Result<bool> {
        if !super::prompt::terminal() {
            return Ok(false);
        }
        let lock = self.prepare_tools(candidate)?;
        let omp = setting(lock, &["tools", "omp", "version"])
            .ok_or_else(|| io::Error::other("Release lock has no OMP version"))?;
        super::prompt::confirm_update(&ui::release::changes(
            Some(old),
            &candidate.version,
            omp,
            candidate.commit.as_deref(),
        ))
    }

    fn activate(&self, candidate: Candidate, old: Option<&Installed>) -> io::Result<Installed> {
        let expected = old.map(|installed| installed.path.as_path());
        let current_path = self.data.join("current");
        let current = Link::open(&current_path, false)?;
        let launcher = self.launcher(true)?;
        let launcher_path = current_path.join(NATIVE_BINARY);
        let shim = launcher.target()?;
        if shim
            .as_deref()
            .is_some_and(|target| target != launcher_path)
        {
            return Err(io::Error::other("Unrelated strm launcher; preserved"));
        }
        release_tools::stage_tools(self.prepare_tools(&candidate)?, &self.data, self.stage()?)?;
        let _settings = SystemFiles.settings_lock(&self.profile)?;
        let settings = profile_bytes(&self.profile)?;
        if selected_source(&settings, &self.home)? != self.source()? {
            return Err(io::Error::other("Update source changed; nothing activated"));
        }
        if let Some(expected) = self.startup_mode.get() {
            let current = config::effective(&settings, &self.home, &self.home)
                .map_err(|error| io::Error::other(error.to_string()))?;
            if setting(&current, &["update", "on_start"]) != Some(expected) {
                return Err(io::Error::other(
                    "Startup update preference changed; nothing activated",
                ));
            }
        }
        self.rehearsal(&candidate, &settings)?;
        let installed = self.publish(candidate)?;
        if expected == Some(installed.path.as_path()) && shim.is_some() {
            return Ok(installed);
        }
        self.progress(Milestone::Activate)?;
        let install_shim = || {
            if shim.is_none() {
                launcher
                    .change(None, Some(&launcher_path))?
                    .commit(|change| change.sync(None))?;
            }
            Ok(())
        };
        if expected == Some(installed.path.as_path()) {
            install_shim()?;
        } else {
            current
                .change(expected, Some(&installed.path))?
                .commit(|receipt| {
                    receipt.sync(expected)?;
                    install_shim()
                })?;
        }
        Ok(installed)
    }

    fn detach(&self, old: &Installed) -> io::Result<()> {
        let current_path = self.data.join("current");
        let current = Link::open(&current_path, false)?;
        current.change(Some(&old.path), None)?.commit(|active| {
            active.sync(Some(&old.path))?;
            if let Ok(launcher) = self.launcher(false) {
                let expected = current_path.join(NATIVE_BINARY);
                if launcher
                    .target()
                    .is_ok_and(|target| target.as_deref() == Some(&expected))
                {
                    launcher
                        .change(Some(&expected), None)?
                        .commit(|change| change.sync(Some(&expected)))?;
                }
            }
            Ok(())
        })
    }

    fn progress(&self, step: Milestone) -> io::Result<()> {
        let mut output = io::stdout().lock();
        writeln!(output, "{}", ui::release::milestone(step))?;
        output.flush()
    }
}

fn value(path: &Path) -> io::Result<Value> {
    crate::core::yaml::parse_bytes(&SystemFiles.read(path)?)
        .map_err(|error| io::Error::other(error.to_string()))
}

fn validate_package(candidate: &Candidate) -> io::Result<Value> {
    let lock = value(&candidate.package.join("lock.json"))?;
    if !matches!(field(&lock, "schema"), Some(Value::Integer(schema)) if schema == "1")
        || setting(&lock, &["version"]) != Some(&candidate.version)
        || release::version_cmp(&candidate.version, &candidate.version).is_none()
    {
        return Err(io::Error::other("Release version or package lock differs"));
    }
    for path in [
        "templates/AGENTS.md",
        "templates/STARTUP.md",
        "templates/board/coding-skills.txt",
        "templates/board/skills/autonomous-execution/SKILL.md",
        "catalog/skills/strm-playbook/SKILL.md",
        "catalog/skills/trunk-based-dev/SKILL.md",
        "packs/board/SKILL.md",
        "lib/storm.js",
        "lib/storm-decisions.mjs",
        "lib/storm-web.mjs",
        "lib/storm-dictation.mjs",
        "policies/normal.md",
        "policies/humanless.md",
        "themes/dusk.json",
        "themes/progress.palette.json",
        "lib/rtk.mjs",
        "lib/storm-board-tool.mjs",
        "lib/storm-board-mcp.mjs",
        "specialists/agents/advisor.md",
        "specialists/agents/coder.md",
        "specialists/agents/reviewer.md",
        "specialists/agents/reviewer-b.md",
        "specialists/agents/researcher.md",
    ] {
        SystemFiles::owned_regular(&candidate.package.join(path)).map_err(|_| {
            io::Error::other(format!("Missing or unsafe STRM release asset: {path}"))
        })?;
    }
    SystemFiles::owned_executable(&candidate.package.join(NATIVE_BINARY))?;
    Ok(lock)
}

fn inventory(path: &Path, flush: bool) -> io::Result<BTreeMap<String, Value>> {
    let mut result = BTreeMap::new();
    let mut pending = vec![path.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let file = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(file);
            } else if kind.is_file() {
                let relative = file
                    .strip_prefix(path)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or_else(|| io::Error::other("Invalid file name in release inventory"))?;
                if relative == MANIFEST {
                    continue;
                }
                SystemFiles::owned_regular(&file)?;
                result.insert(
                    relative.to_owned(),
                    Value::String(release_source::digest(&file)?),
                );
                if flush {
                    fs::File::open(&file)?.sync_all()?;
                }
            } else {
                return Err(io::Error::other(
                    "Link or special file in release inventory",
                ));
            }
        }
        if flush {
            fs::File::open(&dir)?.sync_all()?;
        }
    }
    Ok(result)
}

fn manifest(candidate: &Candidate) -> io::Result<Vec<u8>> {
    let fields = [
        ("version".into(), Value::String(candidate.version.clone())),
        ("source".into(), Value::String(candidate.source.clone())),
        (
            "commit".into(),
            candidate.commit.clone().map_or(Value::Null, Value::String),
        ),
        (
            "files".into(),
            Value::Mapping(inventory(&candidate.package, true)?.into_iter().collect()),
        ),
    ];
    Ok(config_format::flow(&Value::Mapping(fields.into_iter().collect()), true).into_bytes())
}

fn verify(path: &Path) -> io::Result<Installed> {
    let receipt = value(&path.join(MANIFEST))?;
    let version = setting(&receipt, &["version"])
        .ok_or_else(|| io::Error::other("Release manifest is missing its version"))?;
    let source = setting(&receipt, &["source"])
        .ok_or_else(|| io::Error::other("Release manifest is missing its source"))?;
    let commit = setting(&receipt, &["commit"]).map(str::to_owned);
    let Some(Value::Mapping(files)) = field(&receipt, "files") else {
        return Err(io::Error::other("Release manifest has no inventory"));
    };
    let actual = inventory(path, false)?;
    if files.keys().count() != actual.len()
        || actual
            .iter()
            .any(|(path, digest)| files.get(path) != Some(digest))
    {
        return Err(io::Error::other(
            "Release files differ from recorded checksums",
        ));
    }
    SystemFiles::owned_executable(&path.join(NATIVE_BINARY))?;
    let lock = value(&path.join("lock.json"))?;
    let omp = setting(&lock, &["tools", "omp", "version"])
        .ok_or_else(|| io::Error::other("Release lock has no OMP version"))?;
    Ok(Installed {
        version: version.into(),
        omp: omp.into(),
        source: source.into(),
        commit,
        path: path.into(),
    })
}
