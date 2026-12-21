use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::core::{skill, yaml};

const MAX_ARCHIVE_BYTES: u64 = 6 * 1024 * 1024;
static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
struct ZipEntry {
    name: String,
    is_dir: bool,
    method: u16,
    crc: u32,
    compressed_size: usize,
    uncompressed_size: usize,
    data_offset: usize,
    executable: bool,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn u16_at(data: &[u8], offset: usize) -> io::Result<u16> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or_else(|| invalid("Truncated ZIP archive"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> io::Result<u32> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| invalid("Truncated ZIP archive"))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Resolve a local skill folder, ZIP archive, or exact GitHub folder URL.
/// Local files and archives are snapshotted before parsing or extraction.
pub(crate) fn stage(source: &str, scratch: &Path) -> io::Result<(PathBuf, Option<String>)> {
    if source.starts_with("https://") {
        let github = parse_github_folder(source)?;
        let stage = make_stage(scratch)?;
        let folder = download_github(&github, &stage)?;
        let name = folder
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned);
        return Ok((folder, name));
    }
    if source.contains("://") {
        return Err(invalid("Skill URLs must be GitHub HTTPS folder URLs"));
    }
    let path = std::path::absolute(source)?;
    let kind = fs::symlink_metadata(&path)?.file_type();
    if kind.is_dir() {
        return snapshot_folder(&path, scratch);
    }
    if !kind.is_file() {
        return Err(invalid("Skill source must be a folder or regular ZIP file"));
    }
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
    {
        let stage = make_stage(scratch)?;
        let input = super::files::SystemFiles::open_regular(&path)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(stage.join("SKILL.md"))?;
        if io::copy(&mut input.take(skill::MAX_BYTES as u64 + 1), &mut output)?
            > skill::MAX_BYTES as u64
        {
            return Err(invalid("Skill file exceeds size limit"));
        }
        return Ok((stage, None));
    }
    let archive = scratch.join("source.zip");
    copy_archive(&path, &archive)?;
    let stage = make_stage(scratch)?;
    extract_zip(&archive, &stage)?;
    let mut roots = fs::read_dir(&stage)?;
    if let Some(entry) = roots.next().transpose()? {
        if roots.next().is_none() && entry.file_type()?.is_dir() {
            let folder = entry.path();
            let name = folder
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned);
            return Ok((folder, name));
        }
    }
    let name = if stage.join("SKILL.md").is_file() {
        None
    } else {
        path.file_stem()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
    };
    Ok((stage, name))
}

fn snapshot_folder(source: &Path, scratch: &Path) -> io::Result<(PathBuf, Option<String>)> {
    super::files::parent(source, false)?;
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("Skill folder needs a name"))?;
    let stage = make_stage(scratch)?;
    copy_tree(source, source, &stage, &mut 0, &mut 0, &mut 0)?;
    Ok((stage, Some(name.to_owned())))
}

fn copy_tree(
    root: &Path,
    folder: &Path,
    destination: &Path,
    entries: &mut usize,
    files: &mut usize,
    total: &mut usize,
) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        *entries += 1;
        let source = entry.path();
        let relative = source
            .strip_prefix(root)
            .map_err(|_| invalid("Invalid source tree"))?;
        if *entries > skill::MAX_ENTRIES || !skill::safe_path(relative) {
            return Err(invalid("Unsafe or oversized skill tree"));
        }
        let target = destination.join(relative);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            fs::create_dir(&target)?;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
            copy_tree(root, &source, destination, entries, files, total)?;
        } else if kind.is_file() {
            *files += 1;
            if *files > skill::MAX_FILES {
                return Err(invalid("Too many skill files"));
            }
            let remaining = skill::MAX_BYTES
                .checked_sub(*total)
                .ok_or_else(|| invalid("Skill tree exceeds size limit"))?;
            let input = super::files::SystemFiles::open_regular(&source)?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(if input.metadata()?.mode() & 0o111 != 0 {
                    0o700
                } else {
                    0o600
                })
                .open(target)?;
            let copied = io::copy(&mut input.take(remaining as u64 + 1), &mut output)? as usize;
            *total += copied;
            if *total > skill::MAX_BYTES {
                return Err(invalid("Skill tree exceeds size limit"));
            }
        } else {
            return Err(invalid("Skill tree contains a symlink or special file"));
        }
    }
    Ok(())
}

struct GithubFolder {
    owner: String,
    repository: String,
    reference: String,
    folder: String,
}

fn parse_github_folder(url: &str) -> io::Result<GithubFolder> {
    if !url.starts_with("https://github.com/")
        || url.contains(['?', '#', '\\'])
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid("Use an HTTPS GitHub folder URL"));
    }
    let parts: Vec<_> = url["https://github.com/".len()..].split('/').collect();
    if parts.len() < 5 || parts[2] != "tree" {
        return Err(invalid(
            "GitHub source must name owner, repository, ref, and folder",
        ));
    }
    let safe_segment = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.len() <= 255
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !safe_segment(parts[0]) || !safe_segment(parts[1]) || !safe_segment(parts[3]) {
        return Err(invalid("GitHub owner, repository, or ref is invalid"));
    }
    let folder_parts = &parts[4..];
    if folder_parts.is_empty()
        || folder_parts.len() > MAX_GITHUB_DEPTH
        || folder_parts.iter().any(|part| !safe_segment(part))
    {
        return Err(invalid("GitHub folder path is invalid"));
    }
    Ok(GithubFolder {
        owner: parts[0].to_owned(),
        repository: parts[1].to_owned(),
        reference: parts[3].to_owned(),
        folder: folder_parts.join("/"),
    })
}

const MAX_GITHUB_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_GITHUB_TRANSFER_BYTES: usize = skill::MAX_BYTES + 6 * 1024 * 1024;
const MAX_GITHUB_DEPTH: usize = 12;

fn download_github(source: &GithubFolder, destination: &Path) -> io::Result<PathBuf> {
    github_subtree_with(source, destination, curl_github)
}

fn curl_github(url: &str, limit: usize) -> io::Result<Vec<u8>> {
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--location",
            "--proto-redir",
            "=https",
            "--globoff",
            "--proto",
            "=https",
            "--max-time",
            "45",
            "--max-filesize",
            &limit.to_string(),
            "--header",
            "Accept: application/vnd.github+json",
            "--header",
            "User-Agent: strm-skill-import",
            "--",
            url,
        ])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut response = Vec::new();
    let output = child
        .stdout
        .take()
        .ok_or_else(|| invalid("GitHub request has no output"))?;
    let copied = output.take(limit as u64 + 1).read_to_end(&mut response);
    if copied.is_err() || response.len() > limit {
        let _ = child.kill();
        let _ = child.wait();
        copied?;
        return Err(invalid("GitHub response exceeds size limit"));
    }
    if !child.wait()?.success() {
        return Err(invalid("Could not retrieve public GitHub skill content"));
    }
    Ok(response)
}

fn github_subtree_with(
    source: &GithubFolder,
    destination: &Path,
    mut request: impl FnMut(&str, usize) -> io::Result<Vec<u8>>,
) -> io::Result<PathBuf> {
    let base = format!(
        "https://api.github.com/repos/{}/{}/",
        source.owner, source.repository
    );
    let mut remaining_transfer = MAX_GITHUB_TRANSFER_BYTES;
    let mut fetch = |url: &str, limit: usize| {
        let limit = limit.min(remaining_transfer);
        let response = request(url, limit)?;
        if response.len() > limit {
            return Err(invalid("GitHub response exceeds size limit"));
        }
        remaining_transfer -= response.len();
        Ok(response)
    };
    let commit_bytes = fetch(
        &format!("{base}commits/{}", source.reference),
        MAX_GITHUB_RESPONSE_BYTES,
    )?;
    let commit = github_json(&commit_bytes)?;
    let commit_sha = json_string_field(&commit, "sha")?;
    let commit_data = json_field(&commit, "commit")?;
    let commit_tree = json_field(commit_data, "tree")?;
    let tree_sha = json_string_field(commit_tree, "sha")?;
    if !valid_sha(&commit_sha) || !valid_sha(&tree_sha) {
        return Err(invalid("GitHub returned an invalid commit or tree id"));
    }

    let mut selected_tree = tree_sha;
    for component in source.folder.split('/') {
        let selected = github_tree(&base, &selected_tree, &mut fetch)?
            .into_iter()
            .find(|entry| entry.path == component)
            .ok_or_else(|| invalid("GitHub folder is missing from its tree"))?;
        if selected.kind != "tree" || selected.mode != "040000" || !valid_sha(&selected.sha) {
            return Err(invalid("GitHub folder path does not name a directory"));
        }
        selected_tree = selected.sha;
    }

    let folder = destination.join(
        Path::new(&source.folder)
            .file_name()
            .ok_or_else(|| invalid("GitHub folder path is invalid"))?,
    );
    fs::create_dir(&folder)?;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    let mut entries = 0usize;
    let mut files = 0usize;
    let mut total = 0usize;
    fetch_tree(
        &base,
        &source.owner,
        &source.repository,
        &commit_sha,
        &source.folder,
        &selected_tree,
        &folder,
        &mut fetch,
        &mut entries,
        &mut files,
        &mut total,
        0,
    )?;
    Ok(folder)
}

struct GithubTreeEntry {
    path: String,
    kind: String,
    sha: String,
    mode: String,
}

fn github_tree(
    base: &str,
    sha: &str,
    request: &mut impl FnMut(&str, usize) -> io::Result<Vec<u8>>,
) -> io::Result<Vec<GithubTreeEntry>> {
    let response = request(&format!("{base}git/trees/{sha}"), MAX_GITHUB_RESPONSE_BYTES)?;
    if response.len() > MAX_GITHUB_RESPONSE_BYTES {
        return Err(invalid("GitHub tree response exceeds size limit"));
    }
    let response = github_json(&response)?;
    if json_bool_field(&response, "truncated")? {
        return Err(invalid("GitHub subtree listing is truncated"));
    }
    let tree = json_field(&response, "tree")?;
    json_array(tree)?
        .iter()
        .map(|object| {
            Ok(GithubTreeEntry {
                path: json_string_field(object, "path")?,
                kind: json_string_field(object, "type")?,
                sha: json_string_field(object, "sha")?,
                mode: json_string_field(object, "mode")?,
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn fetch_tree(
    base: &str,
    owner: &str,
    repository: &str,
    commit: &str,
    root_path: &str,
    sha: &str,
    folder: &Path,
    request: &mut impl FnMut(&str, usize) -> io::Result<Vec<u8>>,
    entries: &mut usize,
    files: &mut usize,
    total: &mut usize,
    depth: usize,
) -> io::Result<()> {
    if depth > MAX_GITHUB_DEPTH {
        return Err(invalid("GitHub skill folder exceeds depth limit"));
    }
    for entry in github_tree(base, sha, request)? {
        *entries += 1;
        let relative = Path::new(&entry.path);
        if *entries > skill::MAX_ENTRIES
            || relative.components().count() != 1
            || !skill::safe_path(relative)
        {
            return Err(invalid("Unsafe or oversized GitHub skill tree"));
        }
        let target = folder.join(relative);
        match entry.kind.as_str() {
            "tree" if entry.mode == "040000" && valid_sha(&entry.sha) => {
                fs::create_dir(&target)?;
                fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
                let child_path = format!("{root_path}/{}", entry.path);
                fetch_tree(
                    base,
                    owner,
                    repository,
                    commit,
                    &child_path,
                    &entry.sha,
                    &target,
                    request,
                    entries,
                    files,
                    total,
                    depth + 1,
                )?;
            }
            "blob"
                if matches!(entry.mode.as_str(), "100644" | "100755") && valid_sha(&entry.sha) =>
            {
                *files += 1;
                if *files > skill::MAX_FILES {
                    return Err(invalid("Too many GitHub skill files"));
                }
                let remaining = skill::MAX_BYTES
                    .checked_sub(*total)
                    .ok_or_else(|| invalid("GitHub skill tree exceeds size limit"))?;
                let raw_path = format!("{root_path}/{}", entry.path);
                let raw_url = format!(
                    "https://raw.githubusercontent.com/{owner}/{repository}/{commit}/{}",
                    url_path(&raw_path)
                );
                let content = request(&raw_url, remaining)?;
                if content.len() > remaining {
                    return Err(invalid("GitHub skill tree exceeds size limit"));
                }
                *total += content.len();
                if *total > skill::MAX_BYTES {
                    return Err(invalid("GitHub skill tree exceeds size limit"));
                }
                let mut output = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(if entry.mode == "100755" { 0o700 } else { 0o600 })
                    .open(target)?;
                output.write_all(&content)?;
            }
            _ => return Err(invalid("GitHub skill tree contains an unsafe entry")),
        }
    }
    Ok(())
}

fn valid_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn url_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn github_json(data: &[u8]) -> io::Result<yaml::Value> {
    let first = data
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace());
    if first != Some(b'{') {
        return Err(invalid("Malformed GitHub response"));
    }
    yaml::parse_bytes(data).map_err(|error| invalid(error.to_string()))
}

fn json_field<'a>(data: &'a yaml::Value, key: &str) -> io::Result<&'a yaml::Value> {
    match data {
        yaml::Value::Mapping(mapping) => mapping
            .get(key)
            .ok_or_else(|| invalid("Malformed GitHub response")),
        _ => Err(invalid("Malformed GitHub response")),
    }
}

fn json_string(value: &yaml::Value) -> io::Result<String> {
    match value {
        yaml::Value::String(value) => Ok(value.clone()),
        _ => Err(invalid("Malformed GitHub response")),
    }
}

fn json_string_field(data: &yaml::Value, key: &str) -> io::Result<String> {
    json_string(json_field(data, key)?)
}

fn json_bool_field(data: &yaml::Value, key: &str) -> io::Result<bool> {
    match json_field(data, key)? {
        yaml::Value::Bool(value) => Ok(*value),
        _ => Err(invalid("Malformed GitHub response")),
    }
}

fn json_array(data: &yaml::Value) -> io::Result<&[yaml::Value]> {
    match data {
        yaml::Value::Sequence(values) => Ok(values),
        _ => Err(invalid("Malformed GitHub response")),
    }
}

fn copy_archive(source: &Path, destination: &Path) -> io::Result<()> {
    let input = super::files::SystemFiles::open_regular(source)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)?;
    let copied = io::copy(&mut input.take(MAX_ARCHIVE_BYTES + 1), &mut output)?;
    if copied > MAX_ARCHIVE_BYTES {
        return Err(invalid("Skill archive exceeds compressed size limit"));
    }
    Ok(())
}

fn make_stage(scratch: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(scratch)?;
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for _ in 0..32 {
        let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let path = scratch.join(format!("skill-{}-{time}-{sequence}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(invalid(
        "Could not allocate private skill staging directory",
    ))
}

fn zip_entries(data: &[u8]) -> io::Result<Vec<ZipEntry>> {
    if data.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(invalid("Skill archive exceeds compressed size limit"));
    }
    let search_start = data.len().saturating_sub(65_557);
    let eocd = (search_start..data.len().saturating_sub(21))
        .rev()
        .find(|&at| {
            data.get(at..at + 4) == Some(b"PK\x05\x06")
                && u16_at(data, at + 20)
                    .ok()
                    .is_some_and(|comment| at + 22 + comment as usize == data.len())
        })
        .ok_or_else(|| invalid("ZIP central directory is missing"))?;
    if eocd + 22 > data.len() {
        return Err(invalid("Truncated ZIP end record"));
    }
    let disk = u16_at(data, eocd + 4)?;
    let central_disk = u16_at(data, eocd + 6)?;
    let disk_entries = u16_at(data, eocd + 8)?;
    let entry_count = u16_at(data, eocd + 10)?;
    let central_size = u32_at(data, eocd + 12)? as usize;
    let central_offset = u32_at(data, eocd + 16)? as usize;
    let comment_len = u16_at(data, eocd + 20)? as usize;
    if disk != 0
        || central_disk != 0
        || disk_entries != entry_count
        || entry_count == u16::MAX
        || entry_count as usize > skill::MAX_ENTRIES
        || eocd + 22 + comment_len != data.len()
        || central_offset.checked_add(central_size) != Some(eocd)
    {
        return Err(invalid("Unsupported or malformed ZIP directory"));
    }
    let mut entries = Vec::with_capacity(entry_count as usize);
    let mut seen = HashSet::new();
    let mut spellings = HashMap::<String, String>::new();
    let mut kinds = HashMap::<String, bool>::new();
    let mut files = 0usize;
    let mut total = 0usize;
    let mut offset = central_offset;
    let mut ranges = Vec::<(usize, usize)>::with_capacity(entry_count as usize);
    for _ in 0..entry_count {
        if u32_at(data, offset)? != 0x02014b50 {
            return Err(invalid("Malformed ZIP central entry"));
        }
        let made_by = u16_at(data, offset + 4)?;
        let flags = u16_at(data, offset + 8)?;
        let method = u16_at(data, offset + 10)?;
        let crc = u32_at(data, offset + 16)?;
        let compressed_size = u32_at(data, offset + 20)? as usize;
        let uncompressed_size = u32_at(data, offset + 24)? as usize;
        let name_len = u16_at(data, offset + 28)? as usize;
        let extra_len = u16_at(data, offset + 30)? as usize;
        let comment_len = u16_at(data, offset + 32)? as usize;
        let disk_start = u16_at(data, offset + 34)?;
        let external = u32_at(data, offset + 38)?;
        let local_offset = u32_at(data, offset + 42)? as usize;
        let end = offset
            .checked_add(46 + name_len + extra_len + comment_len)
            .ok_or_else(|| invalid("ZIP entry overflow"))?;
        let raw_name = data
            .get(offset + 46..offset + 46 + name_len)
            .ok_or_else(|| invalid("Truncated ZIP entry"))?;
        let name = std::str::from_utf8(raw_name)
            .map_err(|_| invalid("ZIP paths must be UTF-8"))?
            .to_owned();
        if end > data.len()
            || disk_start != 0
            || flags & !(0x080e) != 0
            || flags & 1 != 0
            || !matches!(method, 0 | 8)
            || (method == 0 && flags & 6 != 0)
        {
            return Err(invalid("Unsupported or encrypted ZIP entry"));
        }
        let is_dir = name.ends_with('/');
        let path_text = if is_dir {
            &name[..name.len() - 1]
        } else {
            &name
        };
        let path = Path::new(path_text);
        if !skill::safe_path(path) {
            return Err(invalid("Unsafe ZIP path"));
        }
        let key = path_text.to_lowercase();
        if !seen.insert(key.clone()) {
            return Err(invalid("Duplicate ZIP path"));
        }
        let unix_mode = if made_by >> 8 == 3 { external >> 16 } else { 0 };
        let kind = unix_mode & 0o170000;
        if (kind != 0 && kind != 0o100000 && kind != 0o040000)
            || (is_dir && kind == 0o100000)
            || (!is_dir && kind == 0o040000)
        {
            return Err(invalid("ZIP contains a link or special file"));
        }
        if !is_dir {
            files += 1;
            total = total
                .checked_add(uncompressed_size)
                .filter(|n| *n <= skill::MAX_BYTES)
                .ok_or_else(|| invalid("ZIP exceeds uncompressed size limit"))?;
            if files > skill::MAX_FILES {
                return Err(invalid("ZIP contains too many files"));
            }
        } else if uncompressed_size != 0 || compressed_size != 0 {
            return Err(invalid("Invalid ZIP directory entry"));
        }
        let components: Vec<_> = path_text.split('/').collect();
        for i in 1..=components.len() {
            let spelling = components[..i].join("/");
            let folded = spelling.to_lowercase();
            if spellings
                .get(&folded)
                .is_some_and(|found| found != &spelling)
            {
                return Err(invalid("Case-insensitive duplicate ZIP path"));
            }
            spellings.insert(folded, spelling);
        }
        kinds.insert(key, is_dir);
        if local_offset >= central_offset {
            return Err(invalid("ZIP local header overlaps directory"));
        }
        let local_name_len = u16_at(data, local_offset + 26)? as usize;
        let local_extra_len = u16_at(data, local_offset + 28)? as usize;
        if u32_at(data, local_offset)? != 0x04034b50
            || u16_at(data, local_offset + 6)? != flags
            || u16_at(data, local_offset + 8)? != method
        {
            return Err(invalid("ZIP local and central headers disagree"));
        }
        let local_name = data
            .get(local_offset + 30..local_offset + 30 + local_name_len)
            .ok_or_else(|| invalid("Truncated ZIP local header"))?;
        if local_name != raw_name {
            return Err(invalid("ZIP local path mismatch"));
        }
        let local_crc = u32_at(data, local_offset + 14)?;
        let local_compressed = u32_at(data, local_offset + 18)?;
        let local_uncompressed = u32_at(data, local_offset + 22)?;
        if flags & 8 == 0
            && (local_crc != crc
                || local_compressed as usize != compressed_size
                || local_uncompressed as usize != uncompressed_size)
        {
            return Err(invalid("ZIP local sizes disagree"));
        }
        if flags & 8 != 0
            && ((local_crc != 0 && local_crc != crc)
                || (local_compressed != 0 && local_compressed as usize != compressed_size)
                || (local_uncompressed != 0 && local_uncompressed as usize != uncompressed_size))
        {
            return Err(invalid("Invalid ZIP data descriptor headers"));
        }
        let data_offset = local_offset
            .checked_add(30 + local_name_len + local_extra_len)
            .ok_or_else(|| invalid("ZIP offset overflow"))?;
        let data_end = data_offset
            .checked_add(compressed_size)
            .ok_or_else(|| invalid("ZIP size overflow"))?;
        let mut record_end = data_end;
        if flags & 8 != 0 {
            let descriptor = if u32_at(data, data_end)? == 0x08074b50 {
                data_end + 4
            } else {
                data_end
            };
            if u32_at(data, descriptor)? != crc
                || u32_at(data, descriptor + 4)? as usize != compressed_size
                || u32_at(data, descriptor + 8)? as usize != uncompressed_size
            {
                return Err(invalid("ZIP data descriptor mismatch"));
            }
            record_end = descriptor + 12;
        }
        if record_end > central_offset {
            return Err(invalid("ZIP payload overlaps directory"));
        }
        ranges.push((local_offset, record_end));
        entries.push(ZipEntry {
            name: path_text.to_owned(),
            is_dir,
            method,
            crc,
            compressed_size,
            uncompressed_size,
            data_offset,
            executable: unix_mode & 0o111 != 0,
        });
        offset = end;
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(invalid("Overlapping ZIP entries"));
    }
    if offset != central_offset + central_size {
        return Err(invalid("ZIP central directory size mismatch"));
    }
    for entry in &entries {
        let key = entry.name.to_lowercase();
        let parts: Vec<_> = entry.name.split('/').collect();
        for i in 1..parts.len() {
            if kinds.get(&parts[..i].join("/").to_lowercase()) == Some(&false) {
                return Err(invalid("ZIP file is used as a directory"));
            }
        }
        if !entry.is_dir
            && kinds
                .keys()
                .any(|candidate| candidate.starts_with(&(key.clone() + "/")))
        {
            return Err(invalid("ZIP file is a parent path"));
        }
    }
    Ok(entries)
}

fn decode_entry(archive: &[u8], entry: &ZipEntry) -> io::Result<Vec<u8>> {
    let compressed = archive
        .get(entry.data_offset..entry.data_offset + entry.compressed_size)
        .ok_or_else(|| invalid("Truncated ZIP payload"))?;
    let mut result = Vec::with_capacity(entry.uncompressed_size.min(skill::MAX_BYTES));
    if entry.method == 0 {
        result.extend_from_slice(compressed);
    } else {
        let decoder = flate2::read::DeflateDecoder::new(compressed);
        decoder
            .take(entry.uncompressed_size as u64 + 1)
            .read_to_end(&mut result)?;
    }
    if result.len() != entry.uncompressed_size || crc32fast::hash(&result) != entry.crc {
        return Err(invalid("ZIP size or CRC mismatch"));
    }
    Ok(result)
}

fn extract_zip(archive: &Path, destination: &Path) -> io::Result<()> {
    let input = super::files::SystemFiles::open_regular(archive)?;
    let mut bytes = Vec::new();
    input.take(MAX_ARCHIVE_BYTES + 1).read_to_end(&mut bytes)?;
    let entries = zip_entries(&bytes)?;
    let contents = entries
        .iter()
        .map(|entry| {
            if entry.is_dir {
                Ok(Vec::new())
            } else {
                decode_entry(&bytes, entry)
            }
        })
        .collect::<io::Result<Vec<_>>>()?;
    for (entry, contents) in entries.iter().zip(contents) {
        let target = destination.join(&entry.name);
        if entry.is_dir {
            private_zip_directories(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                private_zip_directories(parent)?;
            }
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(if entry.executable { 0o700 } else { 0o600 })
                .open(target)?;
            output.write_all(&contents)?;
        }
    }
    Ok(())
}

fn private_zip_directories(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u16(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn archive(name: &str, content: &[u8], method: u16) -> Vec<u8> {
        let compressed = if method == 0 {
            content.to_vec()
        } else {
            use flate2::write::DeflateEncoder;
            let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            if let Err(error) = encoder.write_all(content) {
                panic!("deflate fixture error: {error}");
            }
            match encoder.finish() {
                Ok(compressed) => compressed,
                Err(error) => panic!("deflate fixture error: {error}"),
            }
        };
        let crc = crc32fast::hash(content);
        let mut bytes = Vec::new();
        push_u32(&mut bytes, 0x04034b50);
        push_u16(&mut bytes, 20);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, method);
        bytes.extend_from_slice(&[0; 4]);
        push_u32(&mut bytes, crc);
        push_u32(&mut bytes, compressed.len() as u32);
        push_u32(&mut bytes, content.len() as u32);
        push_u16(&mut bytes, name.len() as u16);
        push_u16(&mut bytes, 0);
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&compressed);
        let central_offset = bytes.len() as u32;
        push_u32(&mut bytes, 0x02014b50);
        push_u16(&mut bytes, 0x0314);
        push_u16(&mut bytes, 20);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, method);
        bytes.extend_from_slice(&[0; 4]);
        push_u32(&mut bytes, crc);
        push_u32(&mut bytes, compressed.len() as u32);
        push_u32(&mut bytes, content.len() as u32);
        push_u16(&mut bytes, name.len() as u16);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        bytes.extend_from_slice(name.as_bytes());
        let central_size = bytes.len() as u32 - central_offset;
        push_u32(&mut bytes, 0x06054b50);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 1);
        push_u16(&mut bytes, 1);
        push_u32(&mut bytes, central_size);
        push_u32(&mut bytes, central_offset);
        push_u16(&mut bytes, 0);
        bytes
    }

    #[test]
    fn decodes_stored_and_deflated_entries_with_crc_validation() {
        for method in [0, 8] {
            let bytes = archive("SKILL.md", b"bounded skill", method);
            let entries = match zip_entries(&bytes) {
                Ok(entries) => entries,
                Err(error) => panic!("valid fixture rejected: {error}"),
            };
            match decode_entry(&bytes, &entries[0]) {
                Ok(decoded) => assert_eq!(decoded, b"bounded skill"),
                Err(error) => panic!("valid fixture rejected: {error}"),
            }
            let mut corrupt = bytes;
            let payload_byte = entries[0].data_offset;
            corrupt[payload_byte] ^= 1;
            assert!(decode_entry(&corrupt, &entries[0]).is_err());
        }
    }

    #[test]
    fn rejects_traversal_paths_before_extraction() {
        assert!(zip_entries(&archive("../outside", b"no", 0)).is_err());
    }
    const ROOT_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SKILLS_SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SELECTED_SHA: &str = "cccccccccccccccccccccccccccccccccccccccc";
    const NESTED_SHA: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    const BLOB_SHA: &str = "dddddddddddddddddddddddddddddddddddddddd";

    fn tree_response(entries: &str) -> Vec<u8> {
        format!(r#"{{"truncated":false,"tree":[{entries}]}}"#).into_bytes()
    }

    fn github_fixture(unsafe_selected: bool) -> impl FnMut(&str, usize) -> io::Result<Vec<u8>> {
        move |url, limit| {
            let response = if url.ends_with("/commits/main") {
                format!(r#"{{"sha":"{ROOT_SHA}","commit":{{"tree":{{"sha":"{ROOT_SHA}"}}}}}}"#)
                    .into_bytes()
            } else if url.ends_with(&format!("/git/trees/{ROOT_SHA}")) {
                tree_response(&format!(
                    r#"{{"path":"skills","mode":"040000","type":"tree","sha":"{SKILLS_SHA}"}},{{"path":"unrelated.zip","mode":"120000","type":"blob","sha":"{BLOB_SHA}","size":999999999}}"#
                ))
            } else if url.ends_with(&format!("/git/trees/{SKILLS_SHA}")) {
                tree_response(&format!(
                    r#"{{"path":"my-skill","mode":"040000","type":"tree","sha":"{SELECTED_SHA}"}}"#
                ))
            } else if url.ends_with(&format!("/git/trees/{SELECTED_SHA}")) {
                let mode = if unsafe_selected { "120000" } else { "100644" };
                tree_response(&format!(
                    r#"{{"path":"SKILL.md","mode":"{mode}","type":"blob","sha":"{BLOB_SHA}","size":500000000}},{{"path":"docs","mode":"040000","type":"tree","sha":"{NESTED_SHA}"}}"#
                ))
            } else if url.ends_with(&format!("/git/trees/{NESTED_SHA}")) {
                tree_response(&format!(
                    r#"{{"path":"README.md","mode":"100644","type":"blob","sha":"{BLOB_SHA}","size":500000000}}"#
                ))
            } else if url.ends_with(&format!("/{ROOT_SHA}/skills/my-skill/SKILL.md")) {
                b"---\nname: my-skill\ndescription: fixture\nlicense: MIT\n---\n\nLocal fixture.\n"
                    .to_vec()
            } else if url.ends_with(&format!("/{ROOT_SHA}/skills/my-skill/docs/README.md")) {
                b"Nested file fixture.\n".to_vec()
            } else {
                return Err(invalid("Unexpected fixture request"));
            };
            if response.len() > limit {
                return Err(invalid("Fixture response exceeds requested bound"));
            }
            Ok(response)
        }
    }

    #[test]
    fn imports_only_selected_subtree_from_commit_snapshot() {
        let source = match parse_github_folder(
            "https://github.com/example/repo/tree/main/skills/my-skill",
        ) {
            Ok(source) => source,
            Err(error) => panic!("valid URL rejected: {error}"),
        };
        let destination = match make_stage(&std::env::temp_dir()) {
            Ok(path) => path,
            Err(error) => panic!("temporary folder failed: {error}"),
        };
        let selected = match github_subtree_with(&source, &destination, github_fixture(false)) {
            Ok(path) => path,
            Err(error) => panic!("offline fixture rejected: {error}"),
        };
        assert_eq!(
            fs::read(selected.join("SKILL.md")).unwrap_or_default(),
            b"---\nname: my-skill\ndescription: fixture\nlicense: MIT\n---\n\nLocal fixture.\n"
        );
        assert_eq!(
            fs::read(selected.join("docs/README.md")).unwrap_or_default(),
            b"Nested file fixture.\n"
        );
        assert!(!selected.join("unrelated.zip").exists());
        let _ = fs::remove_dir_all(destination);
    }

    #[test]
    fn rejects_unsafe_entry_inside_selected_subtree() {
        let source = match parse_github_folder(
            "https://github.com/example/repo/tree/main/skills/my-skill",
        ) {
            Ok(source) => source,
            Err(error) => panic!("valid URL rejected: {error}"),
        };
        let destination = match make_stage(&std::env::temp_dir()) {
            Ok(path) => path,
            Err(error) => panic!("temporary folder failed: {error}"),
        };
        assert!(github_subtree_with(&source, &destination, github_fixture(true)).is_err());
        let _ = fs::remove_dir_all(destination);
    }
}
