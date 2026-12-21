use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use rustix::{
    fd::OwnedFd,
    fs::{self as sys, FileType, Mode, OFlags},
    process::geteuid,
};
use sha2::{Digest, Sha256};

use super::{
    files::SystemFiles,
    launch::{field, setting},
    profile,
};
use crate::{
    core::{
        config_format,
        launch_config::{split_effort, thinking_level},
        yaml::{self, Value},
    },
    ports::Files,
};

pub(crate) mod dashboard;

pub(crate) const GUARD: &[u8] = include_bytes!("native-resume-guard.mjs");

#[derive(PartialEq, Debug)]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) root: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) modified: SystemTime,
    continuation: Option<String>,
    parent: bool,
    identity: [String; 5],
    timestamp: Option<u64>,
}

fn unsafe_session() -> io::Error {
    io::Error::other("Session or workspace changed or is unsafe; choose a fresh session")
}

pub(super) fn directory(path: &Path) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    if !path.is_absolute() {
        return Err(unsafe_session());
    }
    let mut fd = sys::open("/", flags, Mode::empty())?;
    for component in path.components().skip(1) {
        let Component::Normal(name) = component else {
            return Err(unsafe_session());
        };
        fd = sys::openat(&fd, name, flags, Mode::empty())?;
        let info = sys::fstat(&fd)?;
        if !(info.st_uid == 0 || info.st_uid == geteuid().as_raw())
            || (info.st_mode & 0o022 != 0 && !(info.st_uid == 0 && info.st_mode & 0o1000 != 0))
        {
            return Err(unsafe_session());
        }
    }
    if sys::fstat(&fd)?.st_uid != geteuid().as_raw() {
        return Err(unsafe_session());
    }
    Ok(fd)
}

fn regular(parent: &OwnedFd, name: &std::ffi::OsStr) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let fd = sys::openat(parent, name, flags, Mode::empty())?;
    let info = sys::fstat(&fd)?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_uid != geteuid().as_raw()
        || info.st_mode & 0o022 != 0
    {
        return Err(unsafe_session());
    }
    Ok(File::from(fd))
}

fn fingerprint(meta: &fs::Metadata) -> [String; 5] {
    let ns = |sec: i64, ns: i64| (i128::from(sec) * 1_000_000_000 + i128::from(ns)).to_string();
    [
        meta.dev().to_string(),
        meta.ino().to_string(),
        ns(meta.mtime(), meta.mtime_nsec()),
        meta.size().to_string(),
        ns(meta.ctime(), meta.ctime_nsec()),
    ]
}

// Linux can renumber a Btrfs subvolume's device on remount. Keep the
// live device/inode pair for receipts and use the filesystem ID on disk.
fn dir_identity(
    fd: &impl std::os::fd::AsFd,
    output: &mut Vec<String>,
    stable: &mut Vec<String>,
) -> io::Result<()> {
    let info = sys::fstat(fd)?;
    let device = info.st_dev.to_string();
    let inode = info.st_ino.to_string();
    let fsid = sys::fstatvfs(fd)?.f_fsid;
    stable.extend([
        if fsid == 0 {
            device.clone()
        } else {
            format!("fs:{fsid}")
        },
        inode.clone(),
    ]);
    output.extend([device, inode]);
    Ok(())
}

pub(super) fn agent_directory(home: &Path) -> PathBuf {
    let dir =
        env::var_os("PI_CODING_AGENT_DIR").map_or_else(|| home.join(".omp/agent"), PathBuf::from);
    dir.strip_prefix("~")
        .map_or_else(|_| dir.clone(), |relative| home.join(relative))
}

fn base(home: &Path) -> PathBuf {
    agent_directory(home).join("sessions")
}

fn bucket(home: &Path, root: &Path, sessions: &Path) -> Option<PathBuf> {
    fn encode(path: &Path) -> Option<String> {
        Some(path.to_str()?.replace(['/', '\\', ':'], "-"))
    }
    let temp = env::temp_dir().canonicalize().ok();
    let home = home.canonicalize().ok()?;
    if let Some(relative) = temp.as_ref().and_then(|temp| root.strip_prefix(temp).ok()) {
        return Some(sessions.join(if relative.as_os_str().is_empty() {
            "-tmp".into()
        } else {
            format!("-tmp-{}", encode(relative)?)
        }));
    }
    if let Ok(relative) = root.strip_prefix(home) {
        return Some(sessions.join(format!("-{}", encode(relative)?)));
    }
    Some(sessions.join(format!("--{}--", encode(root.strip_prefix("/").ok()?)?)))
}

fn id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn header(reader: &mut BufReader<File>) -> Option<Value> {
    let mut line = Vec::new();
    reader.take(65_536).read_until(b'\n', &mut line).ok()?;
    if !line.ends_with(b"\n") {
        return None;
    }
    yaml::parse_bytes(&line).ok()
}

fn valid_session_model(value: &str) -> bool {
    value.len() <= 4096
        && !value.starts_with('-')
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        && split_effort(value)
            .0
            .split_once('/')
            .is_some_and(|(provider, model)| !provider.is_empty() && !model.is_empty())
}

impl Session {
    // Listing, lease checks and receipt validation only need the header. Read
    // model history for visible rows and the selected chat, not every sibling.
    pub(crate) fn saved_model(&self) -> io::Result<Option<String>> {
        let file = SystemFiles::open_regular(&self.path)?;
        if fingerprint(&file.metadata()?) != self.identity {
            return Err(unsafe_session());
        }
        let mut reader = BufReader::with_capacity(65536, file);
        let model = session_model(&mut reader)?;
        if fingerprint(&reader.get_ref().metadata()?) != self.identity {
            return Err(unsafe_session());
        }
        Ok(model)
    }
}

fn selector(event: &serde_json::Value) -> Option<String> {
    let model = event["model"]
        .as_str()
        .or_else(|| event["modelId"].as_str())?;
    let qualified = match event["provider"].as_str() {
        Some(provider)
            if model
                .split_once('/')
                .is_none_or(|(prefix, _)| prefix != provider) =>
        {
            format!("{provider}/{model}")
        }
        _ => model.to_owned(),
    };
    valid_session_model(&qualified).then_some(qualified)
}

fn session_model(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut native = None;
    let mut marker = None;
    let mut assistant = None;
    let mut effort = None;
    let mut line = Vec::new();
    loop {
        // Native OMP puts the event type first. Never allocate a whole tool
        // result or parse message bodies once we have explicit model metadata.
        let prefix = reader.fill_buf()?;
        if prefix.is_empty() {
            break;
        }
        if (native.is_some() && prefix.starts_with(b"{\"type\":\"message\""))
            || prefix.starts_with(b"{\"type\":\"compaction\"")
        {
            reader.skip_until(b'\n')?;
            continue;
        }
        line.clear();
        reader.by_ref().take(262144).read_until(b'\n', &mut line)?;
        if line.len() == 262144 && !line.ends_with(b"\n") {
            reader.skip_until(b'\n')?;
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<serde_json::Value>(&line) else {
            continue;
        };
        match entry["type"].as_str() {
            Some("model_change") => {
                if let Some(model) = selector(&entry) {
                    let (name, level) = split_effort(&model);
                    native = Some(name.to_owned());
                    if let Some(level) = level {
                        effort = Some(level.to_owned());
                    }
                }
            }
            Some("thinking_level_change") => {
                if let Some(level) = entry["thinkingLevel"]
                    .as_str()
                    .filter(|s| thinking_level(s))
                {
                    effort = Some(level.to_owned());
                }
            }
            Some("custom") if entry["customType"] == "storm-session-model" => {
                marker = entry["data"]["model"]
                    .as_str()
                    .filter(|s| valid_session_model(s))
                    .map(str::to_owned);
            }
            Some("message") if native.is_none() && entry["message"]["role"] == "assistant" => {
                let message = &entry["message"];
                if let Some(selector) = selector(message) {
                    let level = message["thinkingLevel"]
                        .as_str()
                        .or_else(|| message["effort"].as_str())
                        .filter(|s| thinking_level(s));
                    assistant = Some(match level {
                        Some(level) => format!("{}:{level}", split_effort(&selector).0),
                        None => selector,
                    });
                }
            }
            _ => {}
        }
    }
    let Some(model) = native
        .as_deref()
        .or(assistant.as_deref())
        .or(marker.as_deref())
    else {
        return Ok(None);
    };
    let (name, suffix) = split_effort(model);
    let saved = marker.as_deref().map(split_effort);
    let level = effort.as_deref().or(suffix).or_else(|| {
        saved.and_then(|(original, level)| (original == name).then_some(level).flatten())
    });
    Ok(Some(match level {
        Some(level) => format!("{name}:{level}"),
        None => name.to_owned(),
    }))
}

fn read_session(parent: &OwnedFd, path: PathBuf) -> io::Result<Option<Session>> {
    let mut reader = BufReader::new(regular(
        parent,
        path.file_name().ok_or_else(unsafe_session)?,
    )?);
    let before = reader.get_ref().metadata()?;
    let outer = (|| {
        let first = header(&mut reader)?;
        let header = if setting(&first, &["type"]) == Some("title") {
            if !matches!(field(&first,"v"), Some(Value::Integer(version)) if version == "1")
                || ["title", "updatedAt", "pad"]
                    .iter()
                    .any(|key| setting(&first, &[*key]).is_none())
            {
                return None;
            }
            self::header(&mut reader)?
        } else {
            first.clone()
        };
        if setting(&header, &["type"]) != Some("session") {
            return None;
        }
        if !matches!(
            field(&header, "isSubagent"),
            None | Some(Value::Bool(false) | Value::Null)
        ) || !matches!(field(&header, "agentId"), None | Some(Value::Null))
        {
            return None;
        }
        let sid = setting(&header, &["id"])
            .filter(|value| id(value))?
            .to_owned();
        let cwd = PathBuf::from(setting(&header, &["cwd"])?);
        if !cwd.is_absolute() {
            return None;
        }
        let continuation = match field(&header, "continuationOf") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) if id(value) => Some(value.clone()),
            _ => return None,
        };
        let parent = ["parentSession", "parentSessionId", "parentId"]
            .iter()
            .any(|key| !matches!(field(&header, key), None | Some(Value::Null)));
        let title = setting(&first, &["title"])
            .unwrap_or("")
            .chars()
            .filter(|ch| !ch.is_control())
            .take(80)
            .collect();
        let timestamp = setting(&header, &["timestamp"]).and_then(unix_millis);
        Some(Session {
            id: sid,
            title,
            root: cwd,
            path,
            modified: before.modified().ok()?,
            continuation,
            parent,
            identity: fingerprint(&before),
            timestamp,
        })
    })();
    if outer.is_some() && fingerprint(&before) != fingerprint(&reader.get_ref().metadata()?) {
        return Err(unsafe_session());
    }
    Ok(outer)
}

// Native OMP serializes timestamps as UTC ISO-8601 with milliseconds.
pub(super) fn unix_millis(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() != 24
        || bytes[23] != b'Z'
        || [4, 7, 10, 13, 16, 19].map(|i| bytes[i]) != *b"--T::."
    {
        return None;
    }
    let number = |a, b| text.get(a..b)?.parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second, millis) = (
        number(11, 13)?,
        number(14, 16)?,
        number(17, 19)?,
        number(20, 23)?,
    );
    if year < 1970 || !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let months = [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let month = usize::try_from(month - 1).ok()?;
    if day == 0 || day > months[month] {
        return None;
    }
    let days = (1970..year)
        .map(|year| 365 + u64::from(leap(year)))
        .sum::<u64>()
        + months[..month].iter().sum::<u64>()
        + day
        - 1;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + millis)
}

fn scan(path: &Path, strict: bool) -> io::Result<Vec<Session>> {
    let dir = directory(path)?;
    let mut out = Vec::new();
    for entry in sys::Dir::read_from(&dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().ok() else {
            continue;
        };
        if !name.ends_with(".jsonl") || name.ends_with(".decisions.jsonl") {
            continue;
        }
        match read_session(&dir, path.join(name)) {
            Ok(Some(session)) => out.push(session),
            Ok(None) if strict => return Err(unsafe_session()),
            Err(error) if strict => return Err(error),
            _ => {}
        }
    }
    Ok(out)
}

#[derive(PartialEq)]
struct Workspace {
    identity: Vec<String>,
    config: Option<[String; 5]>,
    generation: Option<u64>,
    recovery: Option<Recovery>,
}

#[derive(Clone, Copy)]
enum Binding {
    Current,
    Fresh,
    PreviousDevice,
}

fn workspace(home: &Path, root: &Path, mode: Binding) -> io::Result<Workspace> {
    let home = home.canonicalize()?;
    if (root != home && home.starts_with(root)) || root.canonicalize()? != root {
        return Err(unsafe_session());
    }
    let dir = directory(root)?;
    let mut identity = Vec::new();
    let mut stable = Vec::new();
    dir_identity(&dir, &mut identity, &mut stable)?;
    let marker = root.join(".git");
    match marker.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {
            dir_identity(&directory(&marker)?, &mut identity, &mut stable)?
        }
        Ok(meta) if meta.is_file() => {
            let file = regular(&dir, ".git".as_ref())?;
            dir_identity(&file, &mut identity, &mut stable)?;
            let mut raw = String::new();
            file.take(4097).read_to_string(&mut raw)?;
            let target = raw
                .strip_prefix("gitdir: ")
                .map(str::trim_end)
                .filter(|value| {
                    !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
                })
                .ok_or_else(unsafe_session)?;
            let target = root.join(target);
            let gitdir = directory(&target)?;
            dir_identity(&gitdir, &mut identity, &mut stable)?;
        }
        Ok(_) => return Err(unsafe_session()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if root
                .ancestors()
                .skip(1)
                .take_while(|ancestor| !home.starts_with(ancestor))
                .any(|p| p.join(".git").symlink_metadata().is_ok())
            {
                return Err(unsafe_session());
            }
        }
        Err(error) => return Err(error),
    }
    let config = match directory(&root.join(".omp"))
        .and_then(|parent| regular(&parent, "config.yml".as_ref()))
    {
        Ok(file) => Some(fingerprint(&file.metadata()?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let state = workspace_state(&home, root);
    let mut recovery = None;
    let generation = match SystemFiles.read(&state.with_extension("json")) {
        Ok(seed) if matches!(mode, Binding::PreviousDevice) => {
            let cutoff = previous_generation(&seed, root, &identity).ok_or_else(unsafe_session)?;
            let prior = read_binding(&state)?;
            if let Some(bytes) = &prior {
                let current =
                    binding_generation(bytes, &identity, &stable).ok_or_else(unsafe_session)?;
                if cutoff >= current {
                    return Err(unsafe_session());
                }
            }
            recovery = Some(Recovery {
                seed,
                prior,
                stable,
            });
            Some(cutoff)
        }
        Ok(seed) => Some(match seed_generation(&seed, &identity) {
            Some(cutoff) => cutoff,
            None => unbound_generation(&state, &identity, &stable, matches!(mode, Binding::Fresh))?,
        }),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && !matches!(mode, Binding::PreviousDevice) =>
        {
            None
        }
        Err(error) => return Err(error),
    };
    Ok(Workspace {
        identity,
        config,
        generation,
        recovery,
    })
}

fn workspace_state(home: &Path, root: &Path) -> PathBuf {
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    profile::state(home)
        .join("workspaces")
        .join(format!("{hash:x}"))
}

#[derive(PartialEq)]
struct Recovery {
    seed: Vec<u8>,
    prior: Option<Vec<u8>>,
    stable: Vec<String>,
}

fn read_binding(state: &Path) -> io::Result<Option<Vec<u8>>> {
    match SystemFiles.read(&state.join("binding.json")) {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn binding_generation(bytes: &[u8], identity: &[String], stable: &[String]) -> Option<u64> {
    let binding = yaml::parse_bytes(bytes).ok()?;
    if matches!(field(&binding, "unbound"), Some(Value::Bool(true)))
        && (same_identity(&binding, stable) || same_identity(&binding, identity))
    {
        generation(&binding)
    } else {
        None
    }
}

fn unbound_generation(
    state: &Path,
    identity: &[String],
    stable: &[String],
    fresh: bool,
) -> io::Result<u64> {
    let _lock = fresh
        .then(|| SystemFiles.install_lock(&state.join(".binding.lock")))
        .transpose()?;
    let previous = read_binding(state)?;
    if let Some(bytes) = previous.as_deref() {
        if let Some(cutoff) = binding_generation(bytes, identity, stable) {
            if fresh
                && identity != stable
                && yaml::parse_bytes(bytes).is_ok_and(|v| same_identity(&v, identity))
            {
                write_binding(state, stable, previous.as_deref(), cutoff)?;
            }
            return Ok(cutoff);
        }
    }
    if !fresh {
        return Err(unsafe_session());
    }
    let cutoff = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis(),
    )
    .map_err(io::Error::other)?;
    write_binding(state, stable, previous.as_deref(), cutoff)?;
    Ok(cutoff)
}

fn write_binding(
    state: &Path,
    identity: &[String],
    previous: Option<&[u8]>,
    cutoff: u64,
) -> io::Result<()> {
    let record = Value::Mapping(
        [
            ("unbound".into(), Value::Bool(true)),
            ("identity".into(), string_list(identity.iter().cloned())),
            ("generation_ms".into(), Value::Integer(cutoff.to_string())),
        ]
        .into_iter()
        .collect(),
    );
    SystemFiles.replace(
        &state.join("binding.json"),
        previous,
        config_format::flow(&record, true).as_bytes(),
        0o600,
    )
}

pub(crate) fn prepare_fresh(home: &Path, root: &Path) -> io::Result<()> {
    workspace(home, root, Binding::Fresh)?;
    Ok(())
}

// A device number can change on remount. Inodes alone are not proof that
// this is the same checkout: offer guarded interactive recovery
// only for the exact seeded path and matching workspace and .git inodes.
fn previous_generation(bytes: &[u8], root: &Path, identity: &[String]) -> Option<u64> {
    let seed = yaml::parse_bytes(bytes).ok()?;
    if identity.len() != 4 || setting(&seed, &["root"])? != root.to_str()? {
        return None;
    }
    let Value::Sequence(old) = field(&seed, "identity")? else {
        return None;
    };
    let Value::String(device) = old.first()? else {
        return None;
    };
    device.parse::<u64>().ok()?;
    if device == &identity[0] || identity[0] != identity[2] {
        return None;
    }
    let previous = [
        device.clone(),
        identity[1].clone(),
        device.clone(),
        identity[3].clone(),
    ];
    seed_generation(bytes, &previous)
}

fn seed_generation(bytes: &[u8], identity: &[String]) -> Option<u64> {
    let seed = yaml::parse_bytes(bytes).ok()?;
    let hash = setting(&seed, &["seed_hash"])?;
    let revision = setting(&seed, &["revision"])?;
    let files = field(&seed, "files")?;
    if revision.is_empty() || !matches!(files, Value::Mapping(_)) || !same_identity(&seed, identity)
    {
        return None;
    }
    let fields = ["files", "generation_ms", "identity", "revision"]
        .into_iter()
        .map(|key| Some((key.to_owned(), field(&seed, key)?.clone())))
        .collect::<Option<crate::core::yaml::Mapping>>()?;
    let json = config_format::flow(&Value::Mapping(fields), true);
    let mut quoted = false;
    let mut escaped = false;
    let compact: String = json
        .chars()
        .filter(|&ch| {
            if escaped {
                escaped = false;
                return true;
            }
            if ch == '"' {
                quoted = !quoted;
            }
            escaped = quoted && ch == '\\';
            quoted || !ch.is_ascii_whitespace()
        })
        .collect();
    if format!("{:x}", Sha256::digest(compact)) != hash {
        return None;
    }
    generation(&seed)
}

fn generation(value: &Value) -> Option<u64> {
    let Value::Integer(ms) = field(value, "generation_ms")? else {
        return None;
    };
    ms.parse().ok()
}

fn same_identity(value: &Value, expected: &[String]) -> bool {
    let Some(Value::Sequence(values)) = field(value, "identity") else {
        return false;
    };
    values.len() == expected.len()
        && values
            .iter()
            .zip(expected)
            .all(|(value, item)| matches!(value, Value::String(value) if value == item))
}

fn eligible(session: &Session, workspace: &Workspace) -> bool {
    workspace.generation.is_none_or(|minimum| {
        session.timestamp.is_some_and(|time| {
            time >= minimum
                && SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .is_ok_and(|now| u128::from(time) <= now.as_millis())
        })
    })
}

pub(crate) fn list(home: &Path) -> Vec<Session> {
    choices(home, false)
        .into_iter()
        .map(|(session, _)| session)
        .collect()
}

pub(crate) fn choices(home: &Path, interactive: bool) -> Vec<(Session, bool)> {
    let base = base(home);
    let Ok(parent) = directory(&base) else {
        return Vec::new();
    };
    let Ok(entries) = sys::Dir::read_from(&parent) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut current = BTreeMap::new();
    let mut previous = BTreeMap::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if matches!(name, "." | "..") {
            continue;
        }
        let path = base.join(name);
        let Ok(sessions) = scan(&path, false) else {
            continue;
        };
        for session in sessions {
            if session.parent || bucket(home, &session.root, &base).as_ref() != Some(&path) {
                continue;
            }
            let valid = |binding: &Workspace| eligible(&session, binding);
            let root = &session.root;
            if current
                .entry(root.clone())
                .or_insert_with(|| workspace(home, root, Binding::Current).ok())
                .as_ref()
                .is_some_and(valid)
            {
                found.push((session, false));
            } else if interactive
                && previous
                    .entry(root.clone())
                    .or_insert_with(|| workspace(home, root, Binding::PreviousDevice).ok())
                    .as_ref()
                    .is_some_and(valid)
            {
                found.push((session, true));
            }
        }
    }
    found.sort_unstable_by(|(a, _), (b, _)| {
        (&b.modified, &b.id, &b.path).cmp(&(&a.modified, &a.id, &a.path))
    });
    found
}

fn record(item: &Session) -> io::Result<Value> {
    Ok(Value::Mapping(
        [
            ("id".into(), Value::String(item.id.clone())),
            (
                "path".into(),
                Value::String(item.path.to_str().ok_or_else(unsafe_session)?.into()),
            ),
            (
                "identity".into(),
                string_list(item.identity.iter().cloned()),
            ),
        ]
        .into_iter()
        .collect(),
    ))
}

fn string_list(values: impl IntoIterator<Item = String>) -> Value {
    Value::Sequence(values.into_iter().map(Value::String).collect())
}

pub(crate) fn restore_workspace(
    home: &Path,
    selected: &Session,
    confirm: impl FnOnce() -> io::Result<bool>,
) -> io::Result<bool> {
    let root = &selected.root;
    let shown = workspace(home, root, Binding::PreviousDevice)?;
    if !eligible(selected, &shown) {
        return Err(unsafe_session());
    }
    if !confirm()? {
        return Ok(false);
    }
    let state = workspace_state(&home.canonicalize()?, root);
    let _lock = SystemFiles.install_lock(&state.join(".binding.lock"))?;
    if workspace(home, root, Binding::PreviousDevice)? != shown {
        return Err(unsafe_session());
    }
    let recovery = shown.recovery.ok_or_else(unsafe_session)?;
    write_binding(
        &state,
        &recovery.stable,
        recovery.prior.as_deref(),
        shown.generation.ok_or_else(unsafe_session)?,
    )?;
    Ok(true)
}

fn receipt(home: &Path, selected: &Session, omp: Option<&Path>) -> io::Result<Value> {
    if selected.parent {
        return Err(unsafe_session());
    }
    let binding = workspace(home, &selected.root, Binding::Current)?;
    let path = bucket(home, &selected.root, &base(home)).ok_or_else(unsafe_session)?;
    if selected.path.parent() != Some(&path) || !eligible(selected, &binding) {
        return Err(unsafe_session());
    }
    let sessions = scan(&path, true)?;
    if !sessions.contains(selected) {
        return Err(unsafe_session());
    }
    let mut family = BTreeSet::from([selected.id.as_str()]);
    loop {
        let before = family.len();
        for session in &sessions {
            if family.contains(session.id.as_str())
                || session
                    .continuation
                    .as_deref()
                    .is_some_and(|id| family.contains(id))
            {
                family.insert(&session.id);
                family.extend(session.continuation.as_deref());
            }
        }
        if before == family.len() {
            break;
        }
    }
    let mut records = Vec::new();
    let mut seen = BTreeSet::new();
    let mut members = sessions
        .iter()
        .filter(|session| family.contains(session.id.as_str()))
        .collect::<Vec<_>>();
    members.sort_unstable_by(|a, b| (&a.id, &a.path).cmp(&(&b.id, &b.path)));
    for session in members {
        if session.root != selected.root
            || session.parent
            || !seen.insert(&session.id)
            || !eligible(session, &binding)
        {
            return Err(unsafe_session());
        }
        if let Some(omp) = omp {
            require_free(omp, home, &session.id)?;
        }
        records.push(record(session)?);
    }
    let Workspace {
        identity,
        config,
        generation,
        ..
    } = binding;
    let root = selected.root.to_str().ok_or_else(unsafe_session)?;
    Ok(Value::Mapping(
        [
            ("root".into(), Value::String(root.into())),
            ("selected".into(), record(selected)?),
            ("family".into(), Value::Sequence(records)),
            ("workspace".into(), string_list(identity)),
            ("config".into(), config.map_or(Value::Null, string_list)),
            (
                "generation".into(),
                generation.map_or(Value::Null, |stamp| Value::Integer(stamp.to_string())),
            ),
        ]
        .into_iter()
        .collect(),
    ))
}

fn require_free(omp: &Path, home: &Path, id: &str) -> io::Result<()> {
    let output = Command::new(omp)
        .args(["session", "lease", "--json", "--", id])
        .current_dir(home)
        .stdin(Stdio::null())
        .output()?;
    let value = yaml::parse_bytes(&output.stdout).map_err(|_| unsafe_session())?;
    let Some(Value::Sequence(held)) = field(&value, "held") else {
        return Err(unsafe_session());
    };
    let unknown = match field(&value, "unknown") {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::Sequence(items)) => !items.is_empty(),
        _ => true,
    };
    if !output.status.success() || unknown {
        return Err(unsafe_session());
    }
    if held
        .iter()
        .any(|claim| matches!(claim, Value::String(value) if value == id))
    {
        return Err(io::Error::other(
            "Session or continuation is busy; choose another session",
        ));
    }
    Ok(())
}

pub(crate) fn prepare_resume(home: &Path, omp: &Path, selected: &Session) -> io::Result<String> {
    Ok(config_format::flow(
        &receipt(home, selected, Some(omp))?,
        true,
    ))
}

pub(crate) fn verify_resume(home: &Path, bytes: &[u8]) -> io::Result<()> {
    let expected = yaml::parse_bytes(bytes).map_err(|_| unsafe_session())?;
    let root = Path::new(setting(&expected, &["root"]).ok_or_else(unsafe_session)?);
    let path = PathBuf::from(setting(&expected, &["selected", "path"]).ok_or_else(unsafe_session)?);
    let bucket = bucket(home, root, &base(home)).ok_or_else(unsafe_session)?;
    if path.parent() != Some(&bucket) {
        return Err(unsafe_session());
    }
    let selected = read_session(&directory(&bucket)?, path)?.ok_or_else(unsafe_session)?;
    if config_format::flow(&receipt(home, &selected, None)?, true)
        != config_format::flow(&expected, true)
    {
        return Err(unsafe_session());
    }
    Ok(())
}
