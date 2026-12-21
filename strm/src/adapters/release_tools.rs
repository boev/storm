use std::{
    cmp::Ordering,
    fs::{self, File, Metadata, Permissions},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

use crate::{
    core::{
        config_format,
        release::{check_digest, component, version_cmp},
        yaml::{self, Mapping, Value},
    },
    ports::Files,
};
use rustix::{
    fs::{fsync, mkdirat, renameat_with, Mode, RenameFlags},
    io::Errno,
};

use super::{
    files::{parent as safe_parent, scratch_name, SystemFiles},
    release_source,
};

const TOOL_NAMES: [&str; 3] = ["omp", "rtk", "gitleaks"];
const TOOL_BYTES: u64 = 512 * 1024 * 1024;
const VERSION_OUTPUT_BYTES: usize = 64 * 1024;
const VERSION_TIMEOUT: &str = "30s";
const SOURCE_FILE: &str = ".storm-source.json";
const MANIFEST_FILE: &str = ".storm-manifest.json";

fn platform() -> String {
    format!("linux-{}-musl", std::env::consts::ARCH)
}

pub(super) fn package_lock(package: &Path) -> io::Result<Value> {
    let lock_path = package.join("lock.json");
    let lock_bytes = SystemFiles.read(&lock_path)?;
    let result = native_lock(&lock_bytes)?;
    SystemFiles.replace(
        &lock_path,
        Some(&lock_bytes),
        json(&result).as_bytes(),
        0o600,
    )?;
    Ok(result)
}

fn native_lock(lock_bytes: &[u8]) -> io::Result<Value> {
    let Value::Mapping(mut lock) = yaml::parse_bytes(lock_bytes)
        .map_err(|error| invalid(format!("invalid release lock: {error}")))?
    else {
        return Err(invalid("release lock must be a mapping"));
    };
    let target = platform();
    let Some(Value::Mapping(mut platforms)) = lock.remove("platforms") else {
        return Err(invalid("source lock has no release platforms"));
    };
    let Some(Value::Mapping(mut selected)) = platforms.remove(&target) else {
        return Err(invalid("no tool pins for this Linux target"));
    };
    let mut result = Mapping::default();
    for key in ["schema", "version"] {
        let value = lock
            .remove(key)
            .ok_or_else(|| invalid("invalid source lock"))?;
        result.insert(key.into(), value);
    }
    result.insert("platform".into(), Value::String(target));
    for key in ["tools", "archive_sizes"] {
        let value = selected
            .remove(key)
            .ok_or_else(|| invalid("missing tool pins"))?;
        result.insert(key.into(), value);
    }
    Ok(Value::Mapping(result))
}

// The checkout supplies the runtime. Never let a changed checkout install
// a new executable into the shared dev cache without a rebuild.
pub(super) fn dev_lock(package: &Path) -> io::Result<Vec<u8>> {
    let bytes = SystemFiles.read(&package.join("lock.json"))?;
    if bytes != include_bytes!("../../../controller/lock.json") {
        return Err(invalid(
            "Development tool lock changed; rebuild the dev launcher with STRM_INSTALL_DIR=<install-dir> ./install.sh --dev, then run strm update",
        ));
    }
    Ok(bytes)
}

pub(super) fn tested_omp(lock: &Mapping) -> Option<&Mapping> {
    let targets = mapping(lock.get("platforms"))?;
    let target = mapping(targets.get(&platform()))?;
    mapping(mapping(target.get("tools"))?.get("omp"))
}

pub(super) fn sync_dev_tools(bytes: &[u8], data: &Path) -> io::Result<()> {
    let lock = native_lock(bytes)?;
    validate_tools(&lock)?;
    stage_tools(&lock, data, data)
}

// Archive lengths describe downloads, not installed files. Keep them out of
// the immutable source receipts shared with earlier releases.
fn download_size(lock: &Mapping, name: &str, pin: &Mapping) -> io::Result<u64> {
    let size = if name == "omp" {
        pin.get("size")
    } else {
        mapping(lock.get("archive_sizes")).and_then(|sizes| sizes.get(name))
    };
    integer(size)
        .filter(|&n| n > 0 && n as u64 <= TOOL_BYTES)
        .map(|n| n as u64)
        .ok_or_else(|| invalid(format!("missing or invalid {name} download size")))
}

pub(super) fn validate_tools(lock: &Value) -> io::Result<()> {
    let lock = mapping(Some(lock)).ok_or_else(|| invalid("invalid release lock"))?;
    if required_text(lock, "platform")? != platform() {
        return Err(invalid("release tools target a different platform"));
    }
    let tool_map = mapping(lock.get("tools"))
        .ok_or_else(|| invalid("release lock tools must be a mapping"))?;
    if tool_map.keys().count() != TOOL_NAMES.len()
        || TOOL_NAMES.iter().any(|name| !tool_map.contains_key(name))
    {
        return Err(invalid(
            "release lock must define exactly OMP, RTK and Gitleaks",
        ));
    }

    for name in TOOL_NAMES {
        let source = mapping(tool_map.get(name))
            .ok_or_else(|| invalid(format!("{name} lock entry must be a mapping")))?;
        validate_pin(name, source)?;
        download_size(lock, name, source)?;
    }
    Ok(())
}

pub(super) fn stage_tools(lock: &Value, data: &Path, stage: &Path) -> io::Result<()> {
    ensure_directory(data, true)?;
    ensure_directory(stage, true)?;
    let lock = mapping(Some(lock)).ok_or_else(|| invalid("invalid release lock"))?;
    let tools = mapping(lock.get("tools"))
        .ok_or_else(|| invalid("release lock tools must be a mapping"))?;
    for name in TOOL_NAMES {
        let pin = mapping(tools.get(name))
            .ok_or_else(|| invalid(format!("{name} lock entry must be a mapping")))?;
        stage_tool(name, pin, download_size(lock, name, pin)?, data, stage)?;
    }
    Ok(())
}

pub(super) fn verified_tools(package: &Path, data: &Path) -> io::Result<()> {
    ensure_directory(data, false)?;
    let lock_bytes = SystemFiles.read(&package.join("lock.json"))?;
    let lock = yaml::parse_bytes(&lock_bytes).map_err(|error| invalid(error.to_string()))?;
    validate_tools(&lock)?;
    let lock = mapping(Some(&lock)).ok_or_else(|| invalid("invalid release lock"))?;
    let tools = mapping(lock.get("tools"))
        .ok_or_else(|| invalid("release lock tools must be a mapping"))?;
    for name in TOOL_NAMES {
        let spec = mapping(tools.get(name))
            .ok_or_else(|| invalid(format!("{name} lock entry must be a mapping")))?;
        let version = required_text(spec, "version")?;
        let root = tool_root(data, name, version)?;
        verify_cached(name, spec, &root)?;
    }
    Ok(())
}

fn validate_pin(name: &str, source: &Mapping) -> io::Result<()> {
    let allowed = [
        "version",
        "url",
        "sha256",
        "executable",
        "version_args",
        "strip_components",
        "channel",
        "metadata",
        "size",
        "commit",
    ];
    if source.keys().any(|key| !allowed.contains(&key)) {
        return Err(invalid(format!("{name} pin contains an unsupported field")));
    }
    let version = required_text(source, "version")?;
    validate_version(version)?;
    validate_source_url(required_text(source, "url")?)?;
    validate_sha(required_text(source, "sha256")?)?;
    validate_relative_path(required_text(source, "executable")?)?;
    parse_version_args(source.get("version_args"))?;
    let strip = parse_strip_components(source.get("strip_components"))?;
    if name == "omp" {
        if strip.is_some() {
            return Err(invalid("OMP binary pin cannot strip archive components"));
        }
        if let Some(channel) = source.get("channel") {
            if text(Some(channel)) != Some("stable") {
                return Err(invalid("OMP pin channel must be stable"));
            }
        }
        if let Some(metadata) = source.get("metadata") {
            let metadata = text(Some(metadata))
                .ok_or_else(|| invalid("OMP metadata identity must be text"))?;
            validate_https_url(metadata)?;
            if !metadata.starts_with("https://build.stencil.so/api/products/omp/versions/") {
                return Err(invalid("OMP metadata identity is not official"));
            }
        }
        if let Some(size) = source.get("size") {
            let size =
                integer(Some(size)).ok_or_else(|| invalid("OMP binary size must be an integer"))?;
            if size <= 0 || size as u64 > TOOL_BYTES {
                return Err(invalid("OMP binary size is outside the download limit"));
            }
        }
        if let Some(commit) = source.get("commit") {
            let commit =
                text(Some(commit)).ok_or_else(|| invalid("OMP commit identity must be text"))?;
            if !is_hex(commit, 40) {
                return Err(invalid("OMP commit identity is invalid"));
            }
        }
    } else if source.get("channel").is_some()
        || source.get("metadata").is_some()
        || source.get("size").is_some()
        || source.get("commit").is_some()
    {
        return Err(invalid(format!("{name} pin has OMP-only metadata")));
    }
    Ok(())
}

fn stage_tool(name: &str, spec: &Mapping, size: u64, data: &Path, stage: &Path) -> io::Result<()> {
    let version = required_text(spec, "version")?;
    let destination = tool_root(data, name, version)?;
    ensure_directory(
        destination
            .parent()
            .ok_or_else(|| invalid("tool path has no parent"))?,
        true,
    )?;
    if fs::symlink_metadata(&destination).is_ok() {
        verify_cached(name, spec, &destination)?;
        verify_version(name, spec, &destination)?;
        return Ok(());
    }

    let scratch = ScratchDir::new(stage, name)?;
    let payload = scratch.path.join("payload");
    ensure_directory(&payload, true)?;
    let executable = executable_path(&payload, required_text(spec, "executable")?)?;
    if name == "omp" {
        ensure_directory(
            executable
                .parent()
                .ok_or_else(|| invalid("tool executable has no parent"))?,
            true,
        )?;
        download(spec, &executable, size)?;
        fs::set_permissions(&executable, Permissions::from_mode(0o700))?;
    } else {
        let archive = scratch.path.join("tool.archive");
        download(spec, &archive, size)?;
        let strip = parse_strip_components(spec.get("strip_components"))?.unwrap_or(0);
        release_source::unpack(&archive, &payload, strip)?;
        fs::remove_file(&archive)?;
    }
    normalize_tree(&payload)?;
    SystemFiles::owned_executable(&executable)?;
    verify_version(name, spec, &payload)?;
    let source_json = json(&Value::Mapping(spec.clone()));
    SystemFiles.replace(
        &payload.join(SOURCE_FILE),
        None,
        source_json.as_bytes(),
        0o600,
    )?;
    write_manifest(&payload)?;
    verify_cached(name, spec, &payload)?;
    sync_tree(&payload)?;
    match publish_directory(&payload, &destination) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            verify_cached(name, spec, &destination)?
        }
        Err(error) => return Err(error),
    }
    sync_directory(
        destination
            .parent()
            .ok_or_else(|| invalid("tool path has no parent"))?,
    )?;
    verify_cached(name, spec, &destination)
}

fn download(spec: &Mapping, path: &Path, size: u64) -> io::Result<()> {
    release_source::fetch(required_text(spec, "url")?, path, size)?;
    if file_metadata(path)?.len() != size {
        return Err(invalid("download size differs from release lock"));
    }
    check_digest(
        required_text(spec, "sha256")?,
        &release_source::digest(path)?,
    )
}

pub(super) fn cached_pin(
    name: &str,
    channel: &Mapping,
    data: &Path,
    tested: Option<&Mapping>,
) -> io::Result<Option<Mapping>> {
    let minimum = required_text(channel, "minimum")?;
    let executable = required_text(channel, "executable")?;
    let root = data.join("tools").join(name);
    match fs::symlink_metadata(data) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(_) => ensure_directory(data, false)?,
    }
    match fs::symlink_metadata(&root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(_) => ensure_directory(&root, false)?,
    }
    let mut versions = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Some(version) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if validate_version(&version).is_ok()
            && version_cmp(&version, minimum).is_some_and(|order| order != Ordering::Less)
        {
            versions.push(version);
        }
    }
    versions.sort_by(|left, right| version_cmp(right, left).unwrap_or(Ordering::Equal));
    for version in versions {
        let expected = tested.filter(|pin| text(pin.get("version")) == Some(version.as_str()));
        let path = root.join(&version);
        let source_path = path.join(SOURCE_FILE);
        let candidate = match SystemFiles
            .read(&source_path)
            .and_then(|bytes| yaml::parse_bytes(&bytes).map_err(|error| invalid(error.to_string())))
        {
            Ok(Value::Mapping(candidate)) => candidate,
            _ => continue,
        };
        if required_text(&candidate, "version").ok() != Some(version.as_str())
            || required_text(&candidate, "executable").ok() != Some(executable)
            || expected.is_some_and(|pin| !same_entries(pin, &candidate))
            || validate_pin(name, &candidate).is_err()
            || verify_cached(name, &candidate, &path).is_err()
        {
            continue;
        }
        return Ok(Some(candidate));
    }
    Ok(None)
}

fn verify_cached(name: &str, spec: &Mapping, root: &Path) -> io::Result<()> {
    ensure_directory(root, false)?;
    let source_bytes = SystemFiles.read(&root.join(SOURCE_FILE))?;
    let source = yaml::parse_bytes(&source_bytes).map_err(|error| invalid(error.to_string()))?;
    if !mapping(Some(&source)).is_some_and(|stored| same_entries(spec, stored)) {
        return Err(invalid(format!(
            "{name} immutable tool source identity differs from its lock pin"
        )));
    }
    let manifest_bytes = SystemFiles.read(&root.join(MANIFEST_FILE))?;
    let manifest =
        yaml::parse_bytes(&manifest_bytes).map_err(|error| invalid(error.to_string()))?;
    let Value::Mapping(expected) = manifest else {
        return Err(invalid(format!("{name} tool manifest must be a mapping")));
    };
    let actual = tree_manifest(root)?;
    if !same_entries(&actual, &expected) {
        return Err(invalid(format!(
            "{name} installed files differ from their verified manifest"
        )));
    }
    let relative = required_text(spec, "executable")?;
    let executable = executable_path(root, relative)?;
    SystemFiles::owned_executable(&executable)?;
    if name == "omp" {
        // tree_manifest just hashed the executable. Check that digest against
        // the independent pin without reading the whole engine a second time.
        check_digest(
            required_text(spec, "sha256")?,
            required_text(&actual, relative)?,
        )?;
    }
    Ok(())
}

fn same_entries(a: &Mapping, b: &Mapping) -> bool {
    a.keys().count() == b.keys().count() && a.iter().all(|(key, value)| b.get(key) == Some(value))
}

fn verify_version(name: &str, spec: &Mapping, root: &Path) -> io::Result<()> {
    let executable = executable_path(root, required_text(spec, "executable")?)?;
    let relative = executable
        .strip_prefix(root)
        .map_err(|_| invalid("tool executable escaped its root"))?;
    let guest = Path::new("/tool").join(relative);
    let args = parse_version_args(spec.get("version_args"))?;
    let mut command = Command::new("/usr/bin/timeout");
    command
        .args([
            "--signal=KILL",
            VERSION_TIMEOUT,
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
            "/tmp",
            "--setenv",
            "XDG_DATA_HOME",
            "/tmp",
            "--setenv",
            "XDG_CACHE_HOME",
            "/tmp",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--setenv",
            "LANG",
            "C",
            "--ro-bind",
        ])
        .arg(root)
        .args([
            "/tool",
            "--chdir",
            "/tmp",
            "--",
            "/usr/bin/bash",
            "-c",
            "set -o pipefail; \"$@\" 2>&1 | /usr/bin/head -c 65537",
            "version-check",
        ])
        .arg(guest)
        .args(args.iter().filter_map(|value| text(Some(value))))
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null());
    let output = command.output()?;
    if output.stdout.len() > VERSION_OUTPUT_BYTES || output.stderr.len() > VERSION_OUTPUT_BYTES {
        return Err(invalid(format!(
            "{name} --version output exceeded the limit"
        )));
    }
    if !output.status.success() {
        return Err(invalid(format!(
            "{name} version command exited unsuccessfully"
        )));
    }
    let report = String::from_utf8_lossy(&output.stdout);
    if !contains_version(&report, required_text(spec, "version")?) {
        return Err(invalid(format!(
            "{name} does not report its locked version"
        )));
    }
    Ok(())
}
fn contains_version(output: &str, version: &str) -> bool {
    output.match_indices(version).any(|(start, matched)| {
        let end = start + matched.len();
        let before = output[..start].chars().next_back();
        let after = output[end..].chars().next();
        !before.is_some_and(|ch| ch.is_ascii_digit() || ch == '.')
            && !after.is_some_and(|ch| ch.is_ascii_digit() || ch == '.')
    })
}

fn write_manifest(root: &Path) -> io::Result<()> {
    let manifest = Value::Mapping(tree_manifest(root)?);
    SystemFiles.replace(
        &root.join(MANIFEST_FILE),
        None,
        json(&manifest).as_bytes(),
        0o600,
    )
}

fn tree_manifest(root: &Path) -> io::Result<Mapping> {
    let mut files = Mapping::default();
    collect_files(root, root, &mut files, true)?;
    Ok(files)
}

fn collect_files(
    root: &Path,
    directory: &Path,
    files: &mut Mapping,
    skip_manifest: bool,
) -> io::Result<()> {
    ensure_directory(directory, false)?;
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return Err(invalid("tool archives may not contain symbolic links"));
        }
        if metadata.is_dir() {
            ensure_directory(&path, false)?;
            collect_files(root, &path, files, skip_manifest)?;
        } else if metadata.is_file() {
            SystemFiles::owned_regular(&path)?;
            let relative = path
                .strip_prefix(root)
                .map_err(|_| invalid("tool path escaped its root"))?;
            let relative = relative
                .to_str()
                .ok_or_else(|| invalid("tool archive path is not UTF-8"))?;
            if skip_manifest && relative == MANIFEST_FILE {
                continue;
            }
            validate_relative_path(relative)?;
            files.insert(
                relative.into(),
                Value::String(release_source::digest(&path)?),
            );
        } else {
            return Err(invalid("tool archive contains a special file"));
        }
    }
    Ok(())
}

fn normalize_tree(root: &Path) -> io::Result<()> {
    ensure_directory(root, false)?;
    fs::set_permissions(root, Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return Err(invalid("tool archives may not contain symbolic links"));
        }
        if metadata.is_dir() {
            ensure_directory(&path, false)?;
            normalize_tree(&path)?;
        } else if metadata.is_file() {
            SystemFiles::owned_regular(&path)?;
            let mode = if metadata.mode() & 0o111 != 0 {
                0o700
            } else {
                0o600
            };
            fs::set_permissions(path, Permissions::from_mode(mode))?;
        } else {
            return Err(invalid("tool archive contains a special file"));
        }
    }
    Ok(())
}

fn sync_tree(root: &Path) -> io::Result<()> {
    ensure_directory(root, false)?;
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return Err(invalid("tool tree changed before publication"));
        }
        if metadata.is_dir() {
            sync_tree(&path)?;
        } else if metadata.is_file() {
            SystemFiles::owned_regular(&path)?;
            File::open(&path)?.sync_all()?;
        } else {
            return Err(invalid("tool tree changed before publication"));
        }
    }
    sync_directory(root)
}

fn publish_directory(source: &Path, destination: &Path) -> io::Result<()> {
    let (source_dir, source_name) = safe_parent(source, false)?;
    let (destination_dir, destination_name) = safe_parent(destination, true)?;
    match renameat_with(
        &source_dir,
        source_name,
        &destination_dir,
        destination_name,
        RenameFlags::NOREPLACE,
    ) {
        Ok(()) => (),
        Err(Errno::EXIST) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "tool version already exists",
            ))
        }
        Err(error) => return Err(error.into()),
    }
    fsync(&source_dir)?;
    fsync(&destination_dir)?;
    Ok(())
}

fn tool_root(data: &Path, name: &str, version: &str) -> io::Result<PathBuf> {
    if !TOOL_NAMES.contains(&name) || !component(name) {
        return Err(invalid("unknown tool name"));
    }
    validate_version(version)?;
    Ok(data.join("tools").join(name).join(version))
}

fn executable_path(root: &Path, executable: &str) -> io::Result<PathBuf> {
    validate_relative_path(executable)?;
    Ok(root.join(executable))
}

fn validate_relative_path(value: &str) -> io::Result<()> {
    if value.is_empty() || value.contains('\\') || value.starts_with('/') {
        return Err(invalid("tool path must be a non-empty relative path"));
    }
    let mut count = 0;
    for path_component in Path::new(value).components() {
        let Component::Normal(part) = path_component else {
            return Err(invalid(
                "tool path contains traversal or a non-normal component",
            ));
        };
        let Some(part) = part.to_str() else {
            return Err(invalid("tool path component is not UTF-8"));
        };
        if part.chars().any(char::is_control) {
            return Err(invalid("tool path contains an unsafe component"));
        }
        count += 1;
    }
    if count == 0 {
        return Err(invalid("tool path has no components"));
    }
    Ok(())
}

fn validate_version(version: &str) -> io::Result<()> {
    if !component(version) || version.split('.').count() != 3 {
        return Err(invalid("tool version must be a stable X.Y.Z component"));
    }
    for part in version.split('.') {
        if part.is_empty()
            || (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(invalid("tool version must be a stable X.Y.Z component"));
        }
    }
    Ok(())
}

fn validate_sha(value: &str) -> io::Result<()> {
    if is_hex(value, 64) {
        Ok(())
    } else {
        Err(invalid(
            "tool SHA-256 must be 64 lowercase hexadecimal characters",
        ))
    }
}

fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn validate_source_url(url: &str) -> io::Result<()> {
    let (scheme, address) = url
        .split_once("://")
        .ok_or_else(|| invalid("invalid release URL"))?;
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || url.contains('\\')
        || url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(invalid("unsafe release URL"));
    }
    let loopback = ["127.0.0.1", "localhost", "[::1]"].iter().any(|host| {
        authority == *host
            || authority
                .strip_prefix(*host)
                .and_then(|tail| tail.strip_prefix(':'))
                .is_some_and(|port| port.parse::<u16>().is_ok_and(|port| port > 0))
    });
    match scheme {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        _ => Err(invalid("release URL must use HTTPS or exact loopback HTTP")),
    }
}

fn validate_https_url(url: &str) -> io::Result<()> {
    validate_source_url(url)?;
    if url.starts_with("https://") {
        Ok(())
    } else {
        Err(invalid("release URL must use HTTPS"))
    }
}

fn parse_version_args(value: Option<&Value>) -> io::Result<&[Value]> {
    let Some(Value::Sequence(args)) = value else {
        return Err(invalid("version_args must be a sequence"));
    };
    if args.len() > 16
        || args.iter().any(|arg| {
            !matches!(arg, Value::String(value) if value.len() <= 1024 && !value.is_empty() && !value.bytes().any(|byte| byte < 32 || byte == 127))
        })
    {
        return Err(invalid("version_args contains an invalid argument"));
    }
    Ok(args)
}

fn parse_strip_components(value: Option<&Value>) -> io::Result<Option<usize>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let count = integer(Some(value))
        .ok_or_else(|| invalid("strip_components must be a non-negative integer"))?;
    if !(0..=32).contains(&count) {
        return Err(invalid("strip_components is outside the safe range"));
    }
    Ok(Some(count as usize))
}

fn required_text<'a>(mapping: &'a Mapping, key: &str) -> io::Result<&'a str> {
    text(mapping.get(key)).ok_or_else(|| invalid(format!("tool lock field {key} must be text")))
}

fn text(value: Option<&Value>) -> Option<&str> {
    match value {
        Some(Value::String(value)) => Some(value),
        _ => None,
    }
}

fn mapping(value: Option<&Value>) -> Option<&Mapping> {
    match value {
        Some(Value::Mapping(value)) => Some(value),
        _ => None,
    }
}

fn integer(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Integer(value)) => value.parse().ok(),
        _ => None,
    }
}

fn json(value: &Value) -> String {
    config_format::flow(value, true)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(parent: &Path, label: &str) -> io::Result<Self> {
        ensure_directory(parent, true)?;
        let label = if component(label) { label } else { "tool" };
        for _ in 0..32 {
            let path = parent.join(scratch_name(label));
            let (directory, name) = safe_parent(&path, false)?;
            match mkdirat(&directory, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                Ok(()) => {
                    fs::set_permissions(&path, Permissions::from_mode(0o700))?;
                    ensure_directory(&path, false)?;
                    fsync(&directory)?;
                    return Ok(Self { path });
                }
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(invalid("could not reserve a private staging directory"))
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn ensure_directory(path: &Path, create: bool) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(invalid("tool path must be absolute"));
    }
    let anchor = path.join(".storm-dir-check");
    safe_parent(&anchor, create).map(drop)
}

fn file_metadata(path: &Path) -> io::Result<Metadata> {
    SystemFiles::owned_regular(path)?;
    fs::symlink_metadata(path)
}

fn sync_directory(path: &Path) -> io::Result<()> {
    let anchor = path.join(".storm-dir-sync");
    let (directory, _) = safe_parent(&anchor, false)?;
    fsync(&directory).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::{
        contains_version, validate_https_url, validate_relative_path, validate_source_url,
        validate_version,
    };

    #[test]
    fn accepts_only_stable_versions_as_directory_names() {
        assert!(validate_version("19.4.3").is_ok());
        assert!(validate_version("01.4.3").is_err());
        assert!(validate_version("19.4.3-rc.1").is_err());
        assert!(validate_version("../19.4.3").is_err());
    }

    #[test]
    fn executable_paths_cannot_escape_tool_root() {
        assert!(validate_relative_path("bin/rtk").is_ok());
        assert!(validate_relative_path("../rtk").is_err());
        assert!(validate_relative_path("bin/../../rtk").is_err());
        assert!(validate_relative_path("/tmp/rtk").is_err());
        assert!(validate_relative_path("bin\\rtk").is_err());
    }

    #[test]
    fn version_output_requires_exact_numeric_boundary() {
        assert!(contains_version("omp 19.4.3 (stable)", "19.4.3"));
        assert!(!contains_version("omp 119.4.30", "19.4.3"));
    }
    #[test]
    fn allows_http_only_for_exact_loopback_hosts() {
        assert!(validate_source_url("http://localhost:8123/asset").is_ok());
        assert!(validate_source_url("http://127.0.0.1/asset").is_ok());
        assert!(validate_source_url("http://[::1]:8123/asset").is_ok());
        assert!(validate_https_url("http://localhost/asset").is_err());
        assert!(validate_source_url("http://localhost.example/asset").is_err());
        assert!(validate_source_url("http://192.0.2.1/asset").is_err());
        assert!(validate_source_url("http://localhost@evil.example/asset").is_err());
    }
}
