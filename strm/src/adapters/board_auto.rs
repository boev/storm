use std::{
    fs::{self, DirBuilder, Permissions},
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::OwnedFd,
        unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use rustix::{
    fs::{flock, FlockOperation},
    io::Errno,
    time::{clock_gettime, ClockId},
};
use sha2::{Digest, Sha256};

use crate::ports::{Files, PickupAge, PickupHolder, SettingsLock};

use super::{
    files::{parent, SystemFiles},
    profile, sessions,
};

const CURRENT: &str = "current";
type TopicKey = ((String, u32, bool), String);

fn root(home: &Path) -> PathBuf {
    profile::state(home).join("board/auto")
}

fn pickup_path(home: &Path) -> PathBuf {
    // The timer and hand ticks must share an exclusion domain regardless of XDG_STATE_HOME.
    home.join(".local/state/storm/board/auto/.pickup.lock")
}

fn hold_path(home: &Path) -> PathBuf {
    pickup_path(home).with_file_name(".providers-hold")
}

fn read_hold(home: &Path) -> Option<(u64, u32)> {
    let bytes = SystemFiles.read(&hold_path(home)).ok()?;
    let (until, tries) = std::str::from_utf8(&bytes).ok()?.trim().split_once(' ')?;
    Some((until.parse().ok()?, tries.parse().ok()?))
}

fn unix_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// No provider can work. Wait 1, 2, 4, then 8 hours, so a long outage does not fill the card.
pub(super) fn hold(home: &Path) -> io::Result<()> {
    let tries = read_hold(home).map_or(0, |(_, tries)| tries.saturating_add(1).min(3));
    let until = unix_time() + (3600 << tries);
    let _ = fs::remove_file(hold_path(home));
    SystemFiles.replace(
        &hold_path(home),
        None,
        format!("{until} {tries}\n").as_bytes(),
        0o600,
    )
}

pub(super) fn release(home: &Path) {
    let _ = fs::remove_file(hold_path(home));
}

pub(super) fn held_minutes(home: &Path) -> Option<u64> {
    let (until, _) = read_hold(home)?;
    // A clock change must not hold pickup for longer than the longest wait.
    let left = until.saturating_sub(unix_time());
    (1..=8 * 3600).contains(&left).then(|| left.div_ceil(60))
}

// The timer launches strm directly. An inherited value in a child shell does not match.
pub(super) fn from_timer() -> bool {
    std::env::var("SYSTEMD_EXEC_PID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        == Some(std::process::id())
}

// Published in claims, so only a digest leaves the machine. The home is included
// because the pickup lock is per home.
pub(crate) fn machine(home: &Path) -> u32 {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;
    // Zero means unknown, which never counts as this machine.
    let Some(id) = fs::read("/etc/machine-id").ok().filter(|id| id.len() >= 32) else {
        return 0;
    };
    let mut hash = Sha256::new();
    hash.update(b"strm-claim\0");
    hash.update(id);
    hash.update(home.as_os_str().as_bytes());
    let digest = hash.finalize();
    u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]])
}

pub(crate) fn lock(home: &Path) -> io::Result<Box<dyn SettingsLock>> {
    let fd = SystemFiles::open_lock(&pickup_path(home))?;
    match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => (),
        Err(Errno::WOULDBLOCK) => {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "A board pickup is already running",
            ))
        }
        Err(error) => return Err(error.into()),
    }
    let pid = std::process::id();
    let timer = from_timer();
    // A stamp is diagnostic only. Never write through a pre-existing hard link.
    if let Some(start) = process_start(Path::new("/proc/self")) {
        let mut file = fs::File::from(fd);
        if file.metadata().is_ok_and(|info| info.nlink() == 1) {
            let acquired = uptime().as_nanos();
            let _ = file
                .set_len(0)
                .and_then(|()| writeln!(file, "{pid} {start} {acquired} {}", u8::from(timer)));
        }
        return Ok(Box::new(OwnedFd::from(file)));
    }
    Ok(Box::new(fd))
}

pub(crate) fn hand_pickup_holder(home: &Path) -> Option<PickupHolder> {
    let file = SystemFiles::open_regular(&pickup_path(home)).ok()?;
    let pid = flock_owner(&file).ok()??;
    let process = PathBuf::from(format!("/proc/{pid}"));
    let now = uptime();
    let mut age = None;
    if let Some(start) = process_start(&process) {
        if let Some((acquired, timer)) = pickup_stamp(file, pid, start) {
            if let Some(held) = now.checked_sub(acquired) {
                if timer {
                    return None;
                }
                age = Some(PickupAge::Held(held));
            }
        }
        if age.is_none() {
            // Linux does not expose when a flock was taken. For other programs the
            // process age only bounds the hold time; the hint must be conditional.
            let ticks = rustix::param::clock_ticks_per_second();
            age = now
                .checked_sub(Duration::from_secs(start / ticks))
                .map(PickupAge::Process);
        }
    }
    let name = fs::read_to_string(process.join("comm"))
        .ok()
        .and_then(|mut name| {
            name.truncate(name.strip_suffix('\n')?.len());
            (!name.is_empty() && !name.chars().any(char::is_control)).then_some(name)
        });
    Some(PickupHolder { pid, name, age })
}

pub(super) fn pickup_owner(home: &Path) -> io::Result<Option<u32>> {
    match SystemFiles::open_regular(&pickup_path(home)) {
        Ok(file) => flock_owner(&file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

// Match the actual open file: on btrfs the device printed by /proc/locks
// can differ from the subvolume device returned by stat.
fn has_descriptor(
    pid: u32,
    file: &fs::Metadata,
    matches: impl Fn(&str) -> bool,
) -> io::Result<bool> {
    let process = PathBuf::from(format!("/proc/{pid}"));
    for entry in fs::read_dir(process.join("fd"))? {
        let entry = entry?;
        if fs::metadata(entry.path())
            .is_ok_and(|info| info.dev() == file.dev() && info.ino() == file.ino())
        {
            let info = fs::read_to_string(process.join("fdinfo").join(entry.file_name()))?;
            if matches(&info) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

// A stale control socket or a reader watching events is not a running card.
pub(super) fn live_writer(pid: u32, log: &fs::Metadata) -> Option<bool> {
    has_descriptor(pid, log, |info| {
        info.lines()
            .find_map(|line| line.strip_prefix("flags:"))
            .and_then(|mode| u32::from_str_radix(mode.trim(), 8).ok())
            .is_some_and(|mode| mode & 3 != 0)
    })
    .ok()
}

pub(super) fn card_number(line: &str) -> Option<u32> {
    let number = line.strip_prefix("waiting: board run #").or_else(|| {
        line.strip_suffix(" · starting")?
            .rsplit_once(" #")
            .map(|(_, n)| n)
    })?;
    number.parse::<u32>().ok().filter(|n| *n > 0)
}

fn flock_owner(file: &fs::File) -> io::Result<Option<u32>> {
    let info = file.metadata()?;
    let inode = info.ino().to_string();
    let mut locks = BufReader::new(fs::File::open("/proc/locks")?);
    let mut line = String::new();
    while locks.read_line(&mut line)? != 0 {
        let mut fields = line.split_ascii_whitespace().skip(1);
        if fields.next() == Some("FLOCK") {
            let pid = fields.nth(2);
            if fields.next().and_then(|key| key.rsplit(':').next()) == Some(inode.as_str()) {
                let pid = pid
                    .and_then(|pid| pid.parse::<u32>().ok())
                    .filter(|&pid| pid != 0)
                    .ok_or_else(|| io::Error::other("Pickup owner unavailable"))?;
                if has_descriptor(pid, &info, |data| {
                    data.lines()
                        .any(|row| row.starts_with("lock:") && row.contains("FLOCK"))
                })? {
                    return Ok(Some(pid));
                }
            }
        }
        line.clear();
    }
    Ok(None)
}

fn process_start(process: &Path) -> Option<u64> {
    let stat = fs::read_to_string(process.join("stat")).ok()?;
    // The process name can itself contain spaces and closing parentheses.
    stat.rsplit_once(')')?
        .1
        .split_ascii_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

fn uptime() -> Duration {
    let now = clock_gettime(ClockId::Boottime);
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

fn pickup_stamp(file: fs::File, pid: u32, start: u64) -> Option<(Duration, bool)> {
    if file.metadata().ok()?.nlink() != 1 {
        return None;
    }
    let mut stamp = String::new();
    file.take(128).read_to_string(&mut stamp).ok()?;
    let mut fields = stamp.strip_suffix('\n')?.split_ascii_whitespace();
    if fields.next()?.parse::<u32>().ok()? != pid || fields.next()?.parse::<u64>().ok()? != start {
        return None;
    }
    let acquired = Duration::from_nanos(fields.next()?.parse().ok()?);
    match fields.next()? {
        "0" => Some((acquired, false)),
        "1" => Some((acquired, true)),
        _ => None,
    }
}

pub(crate) fn current(home: &Path) -> io::Result<Option<PathBuf>> {
    let root = root(home);
    let file = match SystemFiles::open_regular(&root.join(CURRENT)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.mode() & 0o077 != 0 {
        return Err(io::Error::other("Auto session pointer is not private"));
    }
    let mut id = String::new();
    file.take(38).read_to_string(&mut id)?;
    let id = id
        .strip_suffix('\n')
        .filter(|value| valid_id(value))
        .ok_or_else(|| io::Error::other("Auto session pointer is invalid"))?;
    let path = root.join(id);
    private_directory(&path)?;
    Ok(Some(path))
}

fn topic_key(requested: (&str, u32, bool), identity: &str) -> io::Result<TopicKey> {
    let (repo, number, is_epic) = requested;
    if number == 0
        || !super::board_launch::valid_repo(repo)
        || identity.is_empty()
        || identity.len() > 255
    {
        return Err(io::Error::other("Auto session topic is invalid"));
    }
    Ok((
        (repo.to_ascii_lowercase(), number, is_epic),
        identity_digest(identity),
    ))
}

fn matching(home: &Path, key: &TopicKey) -> io::Result<Option<PathBuf>> {
    let mut found = None;
    for path in generations(&root(home))? {
        if topic_record(&path)?.as_ref() == Some(key) && !archived(&path)? {
            if found.is_some() {
                return Err(io::Error::other("Multiple active sessions for this topic"));
            }
            found = Some(path);
        }
    }
    Ok(found)
}

pub(super) fn preflight(
    home: &Path,
    requested: (&str, u32, bool),
    identity: &str,
) -> io::Result<()> {
    current(home)?;
    if let Some(path) = matching(home, &topic_key(requested, identity)?)? {
        workspace(&path)?;
        transcript(&path)?;
        session_model(&path)?;
    }
    Ok(())
}

pub(super) fn ensure(
    home: &Path,
    model: &str,
    requested: (&str, u32, bool),
    identity: &str,
) -> io::Result<PathBuf> {
    let requested = topic_key(requested, identity)?;
    let active = current(home)?;
    if let Some(path) = matching(home, &requested)? {
        if archiving(&path)? {
            archive(&path)?;
        } else {
            match session_model(&path)? {
                Some(current) if current == model => {
                    activate(home, active.as_deref(), &path)?;
                    return Ok(path);
                }
                None if unused(&path)? => {
                    write_model(&path, model)?;
                    activate(home, active.as_deref(), &path)?;
                    return Ok(path);
                }
                _ => (),
            }
            archive(&path)?;
        }
    }

    if let Some(path) = active.as_deref() {
        if topic(path)?.is_none() && !archived(path)? && !archiving(path)? && unused(path)? {
            match session_model(path)? {
                Some(current) if current == model => {
                    write_topic(path, &requested.0, &requested.1)?;
                    return Ok(path.to_owned());
                }
                None => {
                    write_model(path, model)?;
                    write_topic(path, &requested.0, &requested.1)?;
                    return Ok(path.to_owned());
                }
                _ => archive(path)?,
            }
        }
    }

    publish(home, active.as_deref(), Some(model), Some(&requested))
}

fn activate(home: &Path, previous: Option<&Path>, path: &Path) -> io::Result<()> {
    if previous == Some(path) {
        return Ok(());
    }
    let id = path
        .file_name()
        .and_then(|id| id.to_str())
        .filter(|id| valid_id(id))
        .ok_or_else(|| io::Error::other("Auto session identity is invalid"))?;
    let previous = previous
        .and_then(Path::file_name)
        .map(|name| format!("{}\n", name.to_string_lossy()));
    SystemFiles.replace(
        &root(home).join(CURRENT),
        previous.as_deref().map(str::as_bytes),
        format!("{id}\n").as_bytes(),
        0o600,
    )
}

pub(super) fn begin_archive(path: &Path) -> io::Result<()> {
    private_directory(path)?;
    if !archiving(path)? && !archived(path)? {
        SystemFiles.replace(&path.join("archiving"), None, b"archiving\n", 0o400)?;
    }
    Ok(())
}

pub(super) fn archive_generation(path: &Path) -> io::Result<()> {
    begin_archive(path)?;
    archive(path)
}

fn unused(path: &Path) -> io::Result<bool> {
    if transcript(path)?.is_some() {
        return Ok(false);
    }
    match private_file(&path.join("events.log")) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

pub(crate) fn rotate(home: &Path, expected: &Path) -> io::Result<()> {
    let _lock = lock(home)?;
    let previous = current(home)?;
    if previous.as_deref() != Some(expected) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Auto session changed before rotation",
        ));
    }
    if let Some(path) = previous.as_deref() {
        archive_generation(path)?;
    }
    let previous_topic = previous.as_deref().map(topic_record).transpose()?.flatten();
    publish(home, previous.as_deref(), None, previous_topic.as_ref()).map(drop)
}

pub(crate) fn history(home: &Path) -> io::Result<Vec<PathBuf>> {
    let active = current(home)?;
    Ok(generations(&root(home))?
        .into_iter()
        .filter(|path| active.as_ref() != Some(path))
        .collect())
}

fn generations(root: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    sessions::directory(root)?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_str().is_some_and(valid_id) {
            continue;
        }
        let path = entry.path();
        private_directory(&path)?;
        paths.push(path);
    }
    paths.sort_unstable();
    Ok(paths)
}

pub(super) fn workspace(path: &Path) -> io::Result<PathBuf> {
    let workspace = path.join("workspace");
    private_directory(&workspace)?;
    if fs::read_dir(&workspace)?.next().is_some() {
        return Err(io::Error::other("Auto session workspace is not empty"));
    }
    Ok(workspace)
}

pub(crate) fn topic(path: &Path) -> io::Result<Option<(String, u32, bool)>> {
    Ok(topic_record(path)?.map(|(topic, _)| topic))
}

fn topic_record(path: &Path) -> io::Result<Option<TopicKey>> {
    private_directory(path)?;
    if !path
        .file_name()
        .and_then(|id| id.to_str())
        .is_some_and(valid_id)
    {
        return Err(io::Error::other("Auto session identity is invalid"));
    }
    let file = match private_file(&path.join("topic")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.mode() & 0o077 != 0 {
        return Err(io::Error::other("Auto session topic record is not private"));
    }
    let mut value = String::new();
    file.take(512).read_to_string(&mut value)?;
    let mut lines = value.split('\n');
    let valid = lines.next() == Some("v1");
    let repo = lines.next().unwrap_or_default();
    let number = lines.next().and_then(|value| value.parse::<u32>().ok());
    let is_epic = match lines.next() {
        Some("0") => Some(false),
        Some("1") => Some(true),
        _ => None,
    };
    let digest = lines.next().unwrap_or_default();
    if !valid
        || value.len() > 511
        || !value.ends_with('\n')
        || lines.next() != Some("")
        || lines.next().is_some()
        || !super::board_launch::valid_repo(repo)
        || repo != repo.to_ascii_lowercase()
        || !valid_digest(digest)
    {
        return Err(io::Error::other("Auto session topic record is invalid"));
    }
    let number = number
        .filter(|number| *number > 0)
        .ok_or_else(|| io::Error::other("Auto session topic record is invalid"))?;
    let is_epic =
        is_epic.ok_or_else(|| io::Error::other("Auto session topic record is invalid"))?;
    Ok(Some((
        (repo.to_owned(), number, is_epic),
        digest.to_owned(),
    )))
}

fn write_topic(path: &Path, topic: &(String, u32, bool), digest: &str) -> io::Result<()> {
    if !super::board_launch::valid_repo(&topic.0) || topic.1 == 0 || !valid_digest(digest) {
        return Err(io::Error::other("Auto session topic is invalid"));
    }
    SystemFiles.replace(
        &path.join("topic"),
        None,
        format!(
            "v1\n{}\n{}\n{}\n{}\n",
            topic.0,
            topic.1,
            u8::from(topic.2),
            digest
        )
        .as_bytes(),
        0o600,
    )
}

fn identity_digest(identity: &str) -> String {
    format!("{:x}", Sha256::digest(identity.as_bytes()))
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn transcript(path: &Path) -> io::Result<Option<PathBuf>> {
    let directory = path.join("transcripts");
    private_directory(&directory)?;
    let id = path
        .file_name()
        .and_then(|id| id.to_str())
        .filter(|id| valid_id(id))
        .ok_or_else(|| io::Error::other("Auto session identity is invalid"))?;
    let suffix = format!("_{id}.jsonl");
    let mut found = None;
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_str().is_some_and(|name| name.ends_with(".jsonl")) {
            continue;
        }
        if !name.to_str().is_some_and(|name| name.ends_with(&suffix)) || found.is_some() {
            return Err(io::Error::other("Unexpected auto session transcript"));
        }
        let path = entry.path();
        private_file(&path)?;
        found = Some(path);
    }
    Ok(found)
}

pub(super) fn private_file(path: &Path) -> io::Result<fs::File> {
    let file = SystemFiles::open_regular(path)?;
    let metadata = file.metadata()?;
    if metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
        return Err(io::Error::other("Auto history file is not private"));
    }
    Ok(file)
}

pub(super) fn session_model(path: &Path) -> io::Result<Option<String>> {
    let file = match private_file(&path.join("model")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.mode() & 0o077 != 0 {
        return Err(io::Error::other("Auto session model record is not private"));
    }
    let mut value = String::new();
    file.take(4097).read_to_string(&mut value)?;
    let value = value
        .strip_suffix('\n')
        .filter(|value| {
            !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| io::Error::other("Auto session model record is invalid"))?;
    Ok(Some(value.to_owned()))
}

fn write_model(path: &Path, model: &str) -> io::Result<()> {
    if model.is_empty() || model.len() > 4096 || model.chars().any(char::is_control) {
        return Err(io::Error::other("Auto session model selector is invalid"));
    }
    SystemFiles.replace(
        &path.join("model"),
        None,
        format!("{model}\n").as_bytes(),
        0o600,
    )
}

fn publish(
    home: &Path,
    previous: Option<&Path>,
    model: Option<&str>,
    topic: Option<&TopicKey>,
) -> io::Result<PathBuf> {
    let mut entropy = [0; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut entropy)?;
    entropy[6] = (entropy[6] & 15) | 0x40;
    entropy[8] = (entropy[8] & 63) | 0x80;
    let mut id = String::with_capacity(36);
    for (index, byte) in entropy.into_iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        use std::fmt::Write as _;
        write!(id, "{byte:02x}").map_err(io::Error::other)?;
    }
    let root = root(home);
    let path = root.join(&id);
    parent(&path, true)?;
    DirBuilder::new().mode(0o700).create(&path)?;
    for name in ["transcripts", "workspace"] {
        DirBuilder::new().mode(0o700).create(path.join(name))?;
    }
    if let Some(model) = model {
        write_model(&path, model)?;
    }
    if let Some(topic) = topic {
        write_topic(&path, &topic.0, &topic.1)?;
    }
    let data = format!("{id}\n");
    let previous = previous
        .and_then(Path::file_name)
        .map(|name| format!("{}\n", name.to_string_lossy()));
    SystemFiles.replace(
        &root.join(CURRENT),
        previous.as_deref().map(str::as_bytes),
        data.as_bytes(),
        0o600,
    )?;
    Ok(path)
}

fn archive(path: &Path) -> io::Result<()> {
    if archived(path)? {
        return Ok(());
    }
    if let Some(transcript) = transcript(path)? {
        private_file(&transcript)?.set_permissions(Permissions::from_mode(0o400))?;
    }
    match private_file(&path.join("model")) {
        Ok(file) => file.set_permissions(Permissions::from_mode(0o400))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let events = path.join("events.log");
    match private_file(&path.join("topic")) {
        Ok(file) => file.set_permissions(Permissions::from_mode(0o400))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    match private_file(&events) {
        Ok(file) => file.set_permissions(Permissions::from_mode(0o400))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    SystemFiles.replace(&path.join("archived"), None, b"archived\n", 0o400)
}

fn archived(path: &Path) -> io::Result<bool> {
    match SystemFiles::open_regular(&path.join("archived")) {
        Ok(file) if file.metadata()?.mode() & 0o777 == 0o400 => Ok(true),
        Ok(_) => Err(io::Error::other("Auto history marker is not read-only")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn archiving(path: &Path) -> io::Result<bool> {
    match SystemFiles::open_regular(&path.join("archiving")) {
        Ok(file) if file.metadata()?.mode() & 0o777 == 0o400 => Ok(true),
        Ok(_) => Err(io::Error::other("Auto rotation marker is not read-only")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn private_directory(path: &Path) -> io::Result<()> {
    let directory = sessions::directory(path)?;
    if rustix::fs::fstat(&directory)?.st_mode & 0o077 != 0 {
        return Err(io::Error::other("Auto session directory is not private"));
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

#[cfg(test)]
mod tests {
    use super::{archived, current, ensure, history, publish, rotate, session_model, topic};
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn reuses_auto_session_for_same_model_and_archives_it_on_change() -> std::io::Result<()> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos();
        let home =
            std::env::temp_dir().join(format!("strm-auto-model-{}-{nonce}", std::process::id()));
        fs::create_dir(&home)?;
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700))?;

        let first = ensure(
            &home,
            "openai-codex/sol:high",
            ("fixture/board", 42, true),
            "node-42",
        )?;
        assert_eq!(
            ensure(
                &home,
                "openai-codex/sol:high",
                ("fixture/board", 42, true),
                "node-42",
            )?,
            first
        );
        let second = ensure(
            &home,
            "openai-codex/sol:medium",
            ("fixture/board", 42, true),
            "node-42",
        )?;
        assert_ne!(second, first);
        assert!(archived(&first)?);
        assert_eq!(
            session_model(&second)?.as_deref(),
            Some("openai-codex/sol:medium")
        );

        fs::remove_dir_all(home)
    }

    #[test]
    fn epic_sessions_survive_topic_switches_and_rotate_per_topic() -> std::io::Result<()> {
        let home = test_home("strm-auto-topics")?;
        let first = ensure(&home, "model-a", ("fixture/board", 42, true), "node-42")?;
        let other_issue = ensure(&home, "model-a", ("fixture/board", 43, true), "node-43")?;
        let other_repo = ensure(&home, "model-a", ("fixture/other", 42, true), "other-42")?;
        let ordinary = ensure(&home, "model-a", ("fixture/board", 42, false), "node-42")?;
        assert_ne!(first, other_issue);
        assert_ne!(first, other_repo);
        assert_ne!(first, ordinary);
        assert_eq!(topic(&first)?, Some(("fixture/board".into(), 42, true)));

        assert_eq!(
            ensure(&home, "model-a", ("fixture/board", 42, true), "node-42")?,
            first
        );
        assert_eq!(current(&home)?.as_ref(), Some(&first));
        let history_paths = history(&home)?;
        assert!(history_paths.contains(&other_issue));
        assert!(history_paths.contains(&other_repo));
        assert!(history_paths.contains(&ordinary));

        let rotated = ensure(&home, "model-b", ("fixture/board", 42, true), "node-42")?;
        assert_ne!(rotated, first);
        assert!(archived(&first)?);
        assert_eq!(topic(&rotated)?, Some(("fixture/board".into(), 42, true)));
        assert_eq!(
            ensure(&home, "model-a", ("fixture/board", 43, true), "node-43")?,
            other_issue
        );
        assert_eq!(current(&home)?.as_ref(), Some(&other_issue));
        let previous = history(&home)?;
        assert!(previous.contains(&rotated));
        assert!(previous.contains(&first));

        fs::remove_dir_all(home)
    }

    #[test]
    fn interrupted_takeover_retires_only_the_steered_epic() -> std::io::Result<()> {
        let home = test_home("strm-auto-interrupted")?;
        let a = ("fixture/board", 42, true);
        let b = ("fixture/board", 43, true);
        let stayed = ensure(&home, "model", b, "node-43")?;
        let steered = ensure(&home, "model", a, "node-42")?;
        super::begin_archive(&steered)?;
        assert_eq!(ensure(&home, "model", b, "node-43")?, stayed);
        super::preflight(&home, a, "node-42")?;
        assert_eq!(current(&home)?.as_ref(), Some(&stayed));
        assert_ne!(ensure(&home, "model", a, "node-42")?, steered);
        assert!(archived(&steered)?);
        fs::remove_dir_all(home)
    }

    #[test]
    fn legacy_context_is_not_reused_for_a_topic() -> std::io::Result<()> {
        let home = test_home("strm-auto-legacy")?;
        let legacy = publish(&home, None, Some("model-a"), None)?;
        fs::write(legacy.join("events.log"), "fixture run\\n")?;
        fs::set_permissions(legacy.join("events.log"), fs::Permissions::from_mode(0o600))?;

        let topic_session = ensure(&home, "model-a", ("fixture/board", 42, true), "node-42")?;
        assert_ne!(topic_session, legacy);
        assert_eq!(topic(&legacy)?, None);
        assert_eq!(
            topic(&topic_session)?,
            Some(("fixture/board".into(), 42, true))
        );
        assert!(history(&home)?.contains(&legacy));

        fs::remove_dir_all(home)
    }

    #[test]
    fn rotation_requires_the_selected_current_generation() -> std::io::Result<()> {
        let home = test_home("strm-auto-rotate")?;
        let first = ensure(&home, "model-a", ("fixture/board", 42, true), "node-42")?;
        rotate(&home, &first)?;
        let second = current(&home)?.ok_or_else(|| std::io::Error::other("missing current"))?;
        assert_ne!(first, second);
        assert!(archived(&first)?);
        assert_eq!(topic(&second)?, Some(("fixture/board".into(), 42, true)));

        let error = rotate(&home, &first).expect_err("stale generation must not rotate");
        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(current(&home)?.as_ref(), Some(&second));

        fs::remove_dir_all(home)
    }

    #[test]
    fn stable_card_identity_prevents_reusing_replaced_issue_context() -> std::io::Result<()> {
        let home = test_home("strm-auto-replaced-issue")?;
        let old = ensure(&home, "model-a", ("fixture/board", 42, true), "old-node")?;
        let metadata = fs::read_to_string(old.join("topic"))?;
        assert!(!metadata.contains("old-node"));
        assert_eq!(metadata.lines().nth(4).map(str::len), Some(64));
        let replacement = ensure(&home, "model-a", ("fixture/board", 42, true), "new-node")?;
        assert_ne!(old, replacement);
        assert_eq!(topic(&old)?, Some(("fixture/board".into(), 42, true)));
        assert_eq!(
            ensure(&home, "model-a", ("fixture/board", 42, true), "old-node")?,
            old
        );

        fs::remove_dir_all(home)
    }

    fn test_home(label: &str) -> std::io::Result<std::path::PathBuf> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos();
        let home = std::env::temp_dir().join(format!("{label}-{}-{nonce}", std::process::id()));
        fs::create_dir(&home)?;
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700))?;
        Ok(home)
    }
}
