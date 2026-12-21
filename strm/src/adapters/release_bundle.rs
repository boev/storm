use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Command, Stdio},
};

use sha2::{Digest, Sha256};

use super::files::{scratch_name, SystemFiles};
use crate::core::release::{self, Candidate};

const DEFAULT_ROOT: &str = "https://github.com/boev/storm";
const PRODUCT_BYTES: u64 = 64 * 1024 * 1024;
const EXPANDED_BYTES: u64 = 256 * 1024 * 1024;
const SUMS_BYTES: u64 = 64 * 1024;
const ARCHIVE_MEMBERS: usize = 10_000;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn protocol(url: &str) -> io::Result<&'static str> {
    let (scheme, address) = url
        .split_once("://")
        .ok_or_else(|| invalid("Invalid release URL"))?;
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || url.contains('\\')
        || url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(invalid("Unsafe release URL"));
    }
    let loopback = ["127.0.0.1", "localhost", "[::1]"].iter().any(|host| {
        authority == *host
            || authority
                .strip_prefix(*host)
                .and_then(|tail| tail.strip_prefix(':'))
                .is_some_and(|port| port.parse::<u16>().is_ok_and(|port| port > 0))
    });
    match scheme {
        "https" => Ok("=https"),
        "http" if loopback => Ok("=http"),
        _ => Err(invalid(
            "Downloads require HTTPS or an HTTP loopback server",
        )),
    }
}

fn curl(url: &str, max: u64, seconds: u32) -> io::Result<Command> {
    let protocol = protocol(url)?;
    let mut command = Command::new("curl");
    command.args([
        "--disable",
        "--silent",
        "--fail",
        "--globoff",
        "--proto",
        protocol,
        "--proto-redir",
        "=https",
        "--tlsv1.2",
        "--connect-timeout",
        "15",
        "--max-time",
        &seconds.to_string(),
        "--max-filesize",
        &max.to_string(),
    ]);
    if protocol == "=http" {
        command.args(["--noproxy", "*"]);
    }
    command.stdin(Stdio::null()).stderr(Stdio::null());
    Ok(command)
}

pub(super) fn fetch(url: &str, dest: &Path, max: u64) -> io::Result<()> {
    let mut command = curl(url, max, 600)?;
    if url.starts_with("https://") {
        command.args(["--location", "--max-redirs", "8"]);
    }
    let file = OpenOptions::new().write(true).create_new(true).open(dest)?;
    if !command.args(["--", url]).stdout(file).status()?.success()
        || fs::metadata(dest)?.len() > max
    {
        return Err(invalid("Could not download verified release input"));
    }
    Ok(())
}

pub(super) fn latest(root: &str) -> io::Result<String> {
    let root = root.trim_end_matches('/');
    let url = format!("{root}/releases/latest");
    let reply = curl(&url, SUMS_BYTES, 30)?
        .args([
            "--output",
            "/dev/null",
            "--write-out",
            "%{redirect_url}",
            "--",
            &url,
        ])
        .output()?;
    let location = std::str::from_utf8(&reply.stdout).unwrap_or_default();
    let tag = location.strip_prefix(&format!("{root}/releases/tag/v"));
    if !reply.status.success() || !tag.is_some_and(release::stable) {
        return Err(invalid("Could not resolve a stable release tag"));
    }
    Ok(tag.unwrap_or_default().into())
}

pub(super) fn digest(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut SystemFiles::open_regular(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn default_root() -> String {
    env::var("STRM_RELEASES_URL")
        .ok()
        .filter(|root| !root.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ROOT.into())
        .trim_end_matches('/')
        .into()
}

pub(super) fn release_label(root: &str) -> String {
    if root == DEFAULT_ROOT {
        "boev/storm · releases".into()
    } else if let Some(repo) = root.strip_prefix("https://github.com/").filter(|repo| {
        repo.split_once('/')
            .is_some_and(|(owner, name)| release::component(owner) && release::component(name))
    }) {
        format!("{} · releases", repo.to_ascii_lowercase())
    } else {
        // Anchor unattended updates to the bootstrap origin without persisting a URL which could contain credentials.
        format!("release server {:x}", Sha256::digest(root.as_bytes()))
    }
}

pub(super) fn asset_name(version: &str) -> io::Result<String> {
    if release::version_cmp(version, version).is_none() {
        return Err(invalid("Invalid STRM release version"));
    }
    let arch = match env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return Err(invalid("No STRM binary for this host architecture")),
    };
    Ok(format!("strm-ai-{version}-linux-{arch}-musl.tar.gz"))
}

pub(super) fn public_release(
    root: &str,
    label: &str,
    version: &str,
    stage: &Path,
) -> io::Result<Candidate> {
    let named = asset_name(version)?;
    let base = format!("{root}/releases/download/v{version}");
    let sums = stage.join("SHA256SUMS");
    fetch(&format!("{base}/SHA256SUMS"), &sums, SUMS_BYTES)?;
    let expected = release::checksum(&fs::read_to_string(sums)?, &named)?;
    let packed = stage.join(&named);
    fetch(&format!("{base}/{named}"), &packed, PRODUCT_BYTES)?;
    checked_package(version, &expected, &packed, stage, label)
}

pub(super) fn archive(
    version: &str,
    sha: &str,
    path: &Path,
    stage: &Path,
) -> io::Result<Candidate> {
    let file = stage.join(asset_name(version)?);
    let bytes = io::copy(
        &mut SystemFiles::open_regular(path)?.take(PRODUCT_BYTES + 1),
        &mut OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)?,
    )?;
    if bytes > PRODUCT_BYTES {
        return Err(invalid("Release archive exceeds download limit"));
    }
    checked_package(version, sha, &file, stage, &release_label(&default_root()))
}

pub(super) fn checked_package(
    version: &str,
    sha: &str,
    path: &Path,
    stage: &Path,
    label: &str,
) -> io::Result<Candidate> {
    release::check_digest(sha, &digest(path)?)?;
    let package = stage.join("package");
    unpack(path, &package, 0)
        .map_err(|error| invalid(format!("Could not unpack verified release: {error}")))?;
    Ok(Candidate {
        version: version.into(),
        source: label.into(),
        commit: None,
        package,
    })
}

pub(super) fn unpack(path: &Path, dest: &Path, strip: usize) -> io::Result<()> {
    let mut reader = SystemFiles::open_regular(path)?;
    let mut prefix = [0; 6];
    reader.read_exact(&mut prefix)?;
    reader.rewind()?;
    let expanded = path.with_file_name(scratch_name("archive"));
    let cleanup = CleanFile(&expanded);
    let data = if prefix.starts_with(&[0x1f, 0x8b]) || prefix == *b"\xfd7zXZ\x00" {
        let decoder = if prefix.starts_with(&[0x1f, 0x8b]) {
            "/usr/bin/gzip"
        } else {
            "/usr/bin/xz"
        };
        let mut child = Command::new("/usr/bin/timeout")
            .args(["60s", decoder, "-dc"])
            .env_clear()
            .stdin(reader)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| invalid("Decompressor output unavailable"))?;
        let result = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&expanded)
            .and_then(|mut file| io::copy(&mut output.take(EXPANDED_BYTES + 1), &mut file));
        let status = child.wait()?;
        if result? > EXPANDED_BYTES || !status.success() {
            return Err(invalid("Corrupt or oversized compressed archive"));
        }
        expanded.as_path()
    } else {
        if reader.metadata()?.len() > EXPANDED_BYTES {
            return Err(invalid("Archive exceeds expanded size limit"));
        }
        path
    };
    let mut input = SystemFiles::open_regular(data)?;
    let mut markers = [0; 1024];
    if input.seek(SeekFrom::End(-1024)).is_err()
        || input.read_exact(&mut markers).is_err()
        || markers.iter().any(|byte| *byte != 0)
    {
        return Err(invalid("Archive is interrupted or has no end markers"));
    }
    list_members(data)?;
    if !dest.exists() {
        fs::create_dir(dest)?;
    }
    if fs::read_dir(dest)?.next().is_some() {
        return Err(invalid("Extraction needs an empty staging directory"));
    }
    let status = Command::new("/usr/bin/timeout")
        .args([
            "60s",
            "/usr/bin/bwrap",
            "--unshare-all",
            "--new-session",
            "--die-with-parent",
            "--clearenv",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind-try",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--ro-bind",
        ])
        .arg(data)
        .args(["/stage.tar", "--bind"])
        .arg(dest)
        .args([
            "/out",
            "--chdir",
            "/out",
            "--",
            "/usr/bin/tar",
            "--extract",
            "--file",
            "/stage.tar",
            "--no-same-owner",
            "--no-same-permissions",
            "--keep-old-files",
            "--strip-components",
            &strip.to_string(),
        ])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(invalid(
            "Archive extraction failed; current release preserved",
        ));
    }
    normalize(dest)?;
    drop(cleanup);
    Ok(())
}

fn list_members(data: &Path) -> io::Result<()> {
    let mut child = Command::new("/usr/bin/timeout")
        .args([
            "60s",
            "/usr/bin/tar",
            "--list",
            "--verbose",
            "--numeric-owner",
            "--quoting-style=escape",
            "--ignore-zeros",
            "--file",
        ])
        .arg(data)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| invalid("Archive listing unavailable"))?;
    let result = check_listing(BufReader::new(stdout));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if status.success() {
        Ok(())
    } else {
        Err(invalid("Invalid archive header"))
    }
}

fn check_listing(mut listing: impl BufRead) -> io::Result<()> {
    let mut expanded = 0u64;
    let mut line = Vec::new();
    for count in 0..=ARCHIVE_MEMBERS {
        line.clear();
        // Even when every byte of a Linux path requires an escape, the listing fits this record.
        if (&mut listing).take(16_640).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let record = std::str::from_utf8(&line).map_err(|_| invalid("Non-text archive path"))?;
        if count == ARCHIVE_MEMBERS || !record.starts_with(['-', 'd']) || !record.ends_with('\n') {
            return Err(invalid(
                "Archive has links, special entries or excessive paths or members",
            ));
        }
        let size = record
            .split_whitespace()
            .nth(2)
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| invalid("Invalid archive member size"))?;
        expanded = expanded.saturating_add(size);
        if expanded > EXPANDED_BYTES {
            return Err(invalid("Archive exceeds expanded size limit"));
        }
    }
    unreachable!("listing loop checks the last member")
}

fn normalize(root: &Path) -> io::Result<()> {
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let metadata = fs::symlink_metadata(entry.path())?;
            let desired = if metadata.is_dir() {
                dirs.push(entry.path());
                0o700
            } else if metadata.is_file() && metadata.nlink() == 1 {
                if metadata.mode() & 0o111 != 0 {
                    0o700
                } else {
                    0o600
                }
            } else {
                return Err(invalid("Unsafe file in extracted archive"));
            };
            if metadata.mode() & 0o7777 != desired {
                fs::set_permissions(entry.path(), fs::Permissions::from_mode(desired))?;
            }
        }
    }
    Ok(())
}

struct CleanFile<'a>(&'a Path);
impl Drop for CleanFile<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0);
    }
}
