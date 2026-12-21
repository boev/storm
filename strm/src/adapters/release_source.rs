use std::{
    env,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use sha2::{Digest, Sha256};

pub(super) use super::release_bundle::{archive, digest, fetch, latest, unpack};
use super::{
    files::SystemFiles,
    launch::{field, setting},
    release_bundle as bundle,
    release_store::NATIVE_BINARY,
};
use crate::{
    core::{
        release::{self, Candidate, Installed},
        yaml::{self, Value},
    },
    ports::Files,
};

const SUMS_BYTES: u64 = 64 * 1024;
const ASSET_BYTES: u64 = 64 * 1024 * 1024;

enum Source {
    Release { root: String, repo: Option<String> },
    Local(PathBuf),
    Branch { repo: String, branch: String },
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

impl Source {
    fn parse(source: &str, home: &Path) -> io::Result<Self> {
        if source.starts_with('/') {
            return Ok(Self::Local(PathBuf::from(source)));
        }
        if let Some(path) = source.strip_prefix("~/") {
            return Ok(Self::Local(home.join(path)));
        }
        let (repo, branch) = source
            .split_once(" · ")
            .ok_or_else(|| invalid("Invalid STRM update source"))?;
        let (owner, name) = repo
            .split_once('/')
            .ok_or_else(|| invalid("Invalid GitHub source repository"))?;
        if !release::component(owner) || !release::component(name) {
            return Err(invalid("Invalid GitHub source repository"));
        }
        let repo = repo.to_ascii_lowercase();
        if branch == "releases" {
            let root = if repo == env!("STRM_REPOSITORY") {
                bundle::default_root()
            } else {
                format!("https://github.com/{repo}")
            };
            let repo = root
                .strip_prefix("https://github.com/")
                .filter(|github| *github == repo)
                .map(str::to_owned);
            return Ok(Self::Release { root, repo });
        }
        if branch.is_empty()
            || branch.starts_with('-')
            || branch.contains("..")
            || !branch
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/-_.".contains(&c))
        {
            return Err(invalid("Invalid GitHub source branch"));
        }
        Ok(Self::Branch {
            repo,
            branch: branch.into(),
        })
    }
}

pub(super) fn acquire(
    source: &str,
    home: &Path,
    data: &Path,
    stage: &Path,
) -> io::Result<Candidate> {
    prepare(source, home, data, stage, None)?.ok_or_else(|| invalid("No release candidate"))
}

pub(super) fn acquire_changed(
    source: &str,
    home: &Path,
    data: &Path,
    stage: &Path,
    old: &Installed,
) -> io::Result<Option<Candidate>> {
    prepare(source, home, data, stage, Some(old))
}

// Resolve only metadata. A dashboard check must never build or execute a candidate.
pub(super) fn check(
    source: &str,
    home: &Path,
    data: &Path,
    stage: &Path,
    old: &Installed,
) -> io::Result<Option<String>> {
    let source = Source::parse(source, home)?;
    if let Source::Release { root, repo } = source {
        let label = bundle::release_label(&root);
        if label != old.source {
            return Err(invalid("Update source changed"));
        }
        let version = match latest(&root) {
            Ok(version) => version,
            Err(error) => private_metadata(&repo.ok_or(error)?, stage)?.0,
        };
        return Ok(changed(old, &label, &version, None).then_some(version));
    }
    let spec = git_source(&source, data)?;
    let pin = fetch_git(&spec)?;
    let version = git_version(&spec, &pin)?;
    if !changed(old, &spec.label, &version, Some(&pin)) {
        return Ok(None);
    }
    let previous = old
        .commit
        .as_deref()
        .filter(|sha| is_sha(sha))
        .ok_or_else(|| invalid("No installed Git revision"))?;
    if !is_ancestor(&spec, previous, &pin.sha)? {
        return Err(invalid("Update history could not be verified"));
    }
    Ok(Some(format!("{version} · {}", &pin.sha[..10])))
}

fn prepare(
    source: &str,
    home: &Path,
    data: &Path,
    stage: &Path,
    previous: Option<&Installed>,
) -> io::Result<Option<Candidate>> {
    let source = Source::parse(source, home)?;
    if let Source::Release { root, repo } = source {
        let label = bundle::release_label(&root);
        return match latest(&root) {
            Ok(version) => {
                if previous.is_some_and(|old| !changed(old, &label, &version, None)) {
                    return Ok(None);
                }
                bundle::public_release(&root, &label, &version, stage).map(Some)
            }
            Err(error) => match repo {
                Some(repo) => private_release(&repo, &label, stage, previous),
                None => Err(error),
            },
        };
    }
    let spec = git_source(&source, data)?;
    let pinned = fetch_git(&spec)?;
    let version = git_version(&spec, &pinned)?;
    if previous.is_some_and(|old| !changed(old, &spec.label, &version, Some(&pinned))) {
        return Ok(None);
    }
    let package = build_source(&spec.cache, &pinned, &version, home, stage)?;
    Ok(Some(Candidate {
        version,
        source: spec.label,
        commit: Some(pinned.sha),
        package,
    }))
}

fn changed(previous: &Installed, label: &str, version: &str, commit: Option<&Pinned>) -> bool {
    if release::version_cmp(version, &previous.version).is_some_and(|ordering| ordering.is_lt()) {
        return false;
    }
    if previous.source != label {
        return true;
    }
    match commit {
        Some(commit) => previous.commit.as_deref() != Some(&commit.sha),
        None => release::version_cmp(version, &previous.version)
            .is_some_and(|ordering| ordering.is_gt()),
    }
}

fn github(endpoint: &str, output: &Path, cap: u64, asset: bool) -> io::Result<()> {
    let mut command = Command::new("/usr/bin/timeout");
    command.args([
        if asset { "600s" } else { "30s" },
        "gh",
        "api",
        "--hostname",
        "github.com",
    ]);
    if asset {
        command.args(["--header", "Accept: application/octet-stream"]);
    }
    let mut child = command
        .arg(endpoint)
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let stream = child
        .stdout
        .take()
        .ok_or_else(|| invalid("GitHub response unavailable"))?;
    let result = File::create_new(output)
        .and_then(|mut output| io::copy(&mut stream.take(cap + 1), &mut output));
    let status = child.wait()?;
    if result? > cap || !status.success() {
        return Err(invalid("Could not read the selected GitHub release"));
    }
    Ok(())
}

fn private_metadata(repo: &str, stage: &Path) -> io::Result<(String, Value)> {
    let metadata = stage.join("release.json");
    github(
        &format!("repos/{repo}/releases/latest"),
        &metadata,
        1024 * 1024,
        false,
    )?;
    let metadata =
        yaml::parse_bytes(&fs::read(metadata)?).map_err(|error| invalid(error.to_string()))?;
    let version = setting(&metadata, &["tag_name"])
        .and_then(|tag| tag.strip_prefix('v'))
        .filter(|version| release::stable(version))
        .ok_or_else(|| invalid("Release has no stable version tag"))?;
    if !matches!(field(&metadata, "draft"), Some(Value::Bool(false)))
        || !matches!(field(&metadata, "prerelease"), Some(Value::Bool(false)))
    {
        return Err(invalid("Release is not published stable"));
    }
    Ok((version.to_owned(), metadata))
}

fn private_release(
    repo: &str,
    label: &str,
    stage: &Path,
    previous: Option<&Installed>,
) -> io::Result<Option<Candidate>> {
    let (version, metadata) = private_metadata(repo, stage)?;
    let version = version.as_str();
    if previous.is_some_and(|old| !changed(old, label, version, None)) {
        return Ok(None);
    }
    let name = bundle::asset_name(version)?;
    let sums_id = asset_id(&metadata, "SHA256SUMS")?;
    let archive_id = asset_id(&metadata, &name)?;
    let sums = stage.join("SHA256SUMS");
    github(
        &format!("repos/{repo}/releases/assets/{sums_id}"),
        &sums,
        SUMS_BYTES,
        true,
    )?;
    let checksum = release::checksum(&fs::read_to_string(sums)?, &name)?;
    let packed = stage.join(name);
    github(
        &format!("repos/{repo}/releases/assets/{archive_id}"),
        &packed,
        ASSET_BYTES,
        true,
    )?;
    bundle::checked_package(version, &checksum, &packed, stage, label).map(Some)
}

fn asset_id<'a>(metadata: &'a Value, name: &str) -> io::Result<&'a str> {
    let Some(Value::Sequence(assets)) = field(metadata, "assets") else {
        return Err(invalid("Release has no assets"));
    };
    let mut selected = assets
        .iter()
        .filter(|asset| setting(asset, &["name"]) == Some(name));
    match (
        selected.next().and_then(|asset| field(asset, "id")),
        selected.next(),
    ) {
        (Some(Value::Integer(id)), None)
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Ok(id)
        }
        _ => Err(invalid(format!("Expected one release asset {name}"))),
    }
}

struct GitSource {
    cache: PathBuf,
    remote: String,
    branch: String,
    label: String,
    rust_root: String,
    object_format: String,
}

struct Pinned {
    sha: String,
    product: String,
}

fn git_source(source: &Source, data: &Path) -> io::Result<GitSource> {
    match source {
        Source::Local(path) => {
            let path = path
                .canonicalize()
                .map_err(|_| invalid("Local update checkout is unavailable"))?;
            let root = PathBuf::from(git_text(&path, &["rev-parse", "--show-toplevel"])?);
            let prefix = git_text(&path, &["rev-parse", "--show-prefix"])?;
            let raw = git_text(&path, &["remote", "get-url", "origin"])?;
            let origin = if raw.contains(':') || raw.starts_with('/') {
                raw
            } else {
                root.join(raw).to_string_lossy().into_owned()
            };
            validate_origin(&origin, true)?;
            let algorithm = git_text(&path, &["rev-parse", "--show-object-format"])?;
            if !matches!(algorithm.as_str(), "sha1" | "sha256") {
                return Err(invalid("Unsupported Git object format"));
            }
            let label = path
                .to_str()
                .ok_or_else(|| invalid("Non-text update path"))?
                .to_owned();
            let key = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
            Ok(GitSource {
                cache: data.join("update-sources").join(key),
                remote: origin,
                branch: "main".into(),
                label,
                rust_root: prefix.trim_end_matches('/').into(),
                object_format: algorithm,
            })
        }
        Source::Branch { repo, branch } => {
            let label = format!("{repo} · {branch}");
            let key = format!("{:x}", Sha256::digest(label.as_bytes()));
            Ok(GitSource {
                cache: data.join("update-sources").join(key),
                remote: format!("https://github.com/{repo}.git"),
                branch: branch.clone(),
                label,
                rust_root: String::new(),
                object_format: "sha1".into(),
            })
        }
        Source::Release { .. } => Err(invalid("Expected a Git update source")),
    }
}

fn validate_origin(origin: &str, allow_file: bool) -> io::Result<()> {
    let local = origin.starts_with('/') || origin.starts_with("file:///");
    let https = origin
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|host| !host.is_empty() && !host.contains('@'));
    let ssh = origin.starts_with("ssh://")
        || origin.split_once(':').is_some_and(|(host, path)| {
            host.contains('@') && !host.contains('/') && !path.starts_with(':')
        });
    if origin.is_empty()
        || origin.chars().any(|c| c.is_control())
        || !(ssh || https || (allow_file && local))
    {
        return Err(invalid("Unsupported Git update origin"));
    }
    Ok(())
}

pub(super) fn git(path: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("/usr/bin/timeout");
    command
        .args([
            "60s",
            "git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "credential.https://github.com.helper=!gh auth git-credential",
        ])
        .args(args)
        .current_dir(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for (key, _) in env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_")) {
        command.env_remove(key);
    }
    command.envs([
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_ALLOW_PROTOCOL", "file:https:ssh"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("LC_ALL", "C"),
    ]);
    command
}

fn git_text(path: &Path, args: &[&str]) -> io::Result<String> {
    let output = git(path, args).output()?;
    if !output.status.success() {
        return Err(invalid("Could not resolve the selected Git update source"));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim_end_matches('\n').into())
        .map_err(|_| invalid("Git returned a non-text source identity"))
}

fn fetch_git(spec: &GitSource) -> io::Result<Pinned> {
    let pin = spec.cache.join("storm-origin");
    let expected = format!("{:x}", Sha256::digest(spec.remote.as_bytes()));
    match SystemFiles.read(&pin) {
        Ok(record) if record == expected.as_bytes() => fetch_into(spec, &spec.cache),
        Ok(_) => Err(invalid(
            "Local update origin changed; select another source explicitly",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !spec.cache.exists() => {
            let (directory, name) = super::files::parent(&spec.cache, true)?;
            let scratch = super::files::scratch_name("git");
            let staging = spec.cache.with_file_name(&scratch);
            fs::create_dir(&staging)?;
            let result = (|| {
                git_text(
                    &staging,
                    &[
                        "init",
                        "--bare",
                        "--template=",
                        &format!("--object-format={}", spec.object_format),
                    ],
                )?;
                let pinned = fetch_into(spec, &staging)?;
                SystemFiles.replace(
                    &staging.join("storm-origin"),
                    None,
                    expected.as_bytes(),
                    0o600,
                )?;
                rustix::fs::renameat_with(
                    &directory,
                    &scratch,
                    &directory,
                    name,
                    rustix::fs::RenameFlags::NOREPLACE,
                )?;
                rustix::fs::fsync(&directory)?;
                Ok(pinned)
            })();
            if result.is_err() {
                let _ = fs::remove_dir_all(&staging);
            }
            result
        }
        Err(error) => Err(error),
    }
}

fn fetch_into(spec: &GitSource, cache: &Path) -> io::Result<Pinned> {
    let refspec = format!("+refs/heads/{}:refs/storm/update", spec.branch);
    git_text(
        cache,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-auto-gc",
            "--no-write-fetch-head",
            "--",
            &spec.remote,
            &refspec,
        ],
    )?;
    let sha = git_text(
        cache,
        &["rev-parse", "--verify", "refs/storm/update^{commit}"],
    )?;
    if !is_sha(&sha) {
        return Err(invalid("Invalid Git commit identity"));
    }
    let product = if spec.rust_root.is_empty()
        && git_text(
            cache,
            &["cat-file", "-t", &format!("{sha}:strm-ai/strm/Cargo.toml")],
        )
        .is_ok()
    {
        "strm-ai".into()
    } else {
        spec.rust_root.clone()
    };
    Ok(Pinned { sha, product })
}

fn is_sha(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn git_version(spec: &GitSource, pin: &Pinned) -> io::Result<String> {
    let prefix = if pin.product.is_empty() {
        String::new()
    } else {
        format!("{}/", pin.product)
    };
    let file = git_text(
        &spec.cache,
        &["show", &format!("{}:{prefix}controller/lock.json", pin.sha)],
    )?;
    let lock = yaml::parse_bytes(file.as_bytes()).map_err(|error| invalid(error.to_string()))?;
    setting(&lock, &["version"])
        .filter(|v| release::version_cmp(v, v).is_some())
        .map(str::to_owned)
        .ok_or_else(|| invalid("Pinned Git source has no valid STRM version"))
}

pub(super) fn advances(
    source: &str,
    home: &Path,
    data: &Path,
    old: &Installed,
    candidate: &Candidate,
) -> io::Result<bool> {
    let (Some(previous), Some(next)) = (old.commit.as_deref(), candidate.commit.as_deref()) else {
        return Ok(false);
    };
    if !is_sha(previous) || !is_sha(next) || previous == next {
        return Ok(false);
    }
    let spec = git_source(&Source::parse(source, home)?, data)?;
    is_ancestor(&spec, previous, next)
}

fn is_ancestor(spec: &GitSource, previous: &str, next: &str) -> io::Result<bool> {
    Ok(git(
        &spec.cache,
        &["merge-base", "--is-ancestor", previous, next],
    )
    .stdout(Stdio::null())
    .status()?
    .success())
}

fn build_source(
    cache: &Path,
    pinned: &Pinned,
    version: &str,
    home: &Path,
    stage: &Path,
) -> io::Result<PathBuf> {
    let object = if pinned.product.is_empty() {
        pinned.sha.clone()
    } else {
        format!("{}:{}", pinned.sha, pinned.product)
    };
    let archive = stage.join("source.tar");
    let file = File::create_new(&archive)?;
    let built = git(cache, &["archive", "--format=tar", &object])
        .stdout(file)
        .status()?;
    if !built.success() {
        return Err(invalid("Could not archive pinned STRM commit"));
    }
    let source = stage.join("source");
    unpack(&archive, &source, 0)?;
    let target = stage.join("build");
    fs::create_dir(&target)?;
    cargo_build(home, &source, &target)?;
    package_source(&source, &target, version, stage)
}

fn cargo_build(home: &Path, source: &Path, output: &Path) -> io::Result<()> {
    let mut command = Command::new("/usr/bin/timeout");
    command
        .args([
            "600s",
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
            "--ro-bind-try",
            "/etc/alternatives/ld",
            "/etc/alternatives/ld",
            "--ro-bind-try",
            "/etc/alternatives/cc",
            "/etc/alternatives/cc",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/cargo",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "CARGO_HOME",
            "/cargo",
            "--setenv",
            "CARGO_TARGET_DIR",
            "/build",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--symlink",
            "/usr/bin",
            "/bin",
            "--ro-bind",
        ])
        .arg(source)
        .args(["/source", "--bind"])
        .arg(output)
        .arg("/build");
    let cargo = env::var_os("CARGO_HOME")
        .map_or_else(|| home.join(".cargo"), PathBuf::from)
        .join("registry");
    for kind in ["index", "cache", "src"] {
        if let Ok(entries) = fs::read_dir(cargo.join(kind)) {
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str().filter(|name| {
                    name.starts_with("index.crates.io-") && release::component(name)
                }) else {
                    continue;
                };
                if entry.file_type()?.is_dir() {
                    command
                        .arg("--ro-bind")
                        .arg(entry.path())
                        .arg(format!("/cargo/registry/{kind}/{name}"));
                }
            }
        }
    }
    let success = command
        .args([
            "--chdir",
            "/source/strm",
            "--",
            "/usr/bin/cargo",
            "build",
            "--offline",
            "--locked",
            "--release",
            "--bin",
            "strm",
        ])
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !success.success() {
        return Err(invalid(
            "Could not build pinned Rust source in isolation (check offline Cargo cache)",
        ));
    }
    Ok(())
}

fn package_source(
    source: &Path,
    target: &Path,
    version: &str,
    stage: &Path,
) -> io::Result<PathBuf> {
    let package = stage.join("package");
    fs::create_dir_all(package.join("bin"))?;
    let binary = target.join("release/strm");
    SystemFiles::owned_executable(&binary)?;
    fs::rename(binary, package.join(NATIVE_BINARY))?;
    let product = source.join("controller");
    for name in [
        "catalog",
        "lib",
        "policies",
        "specialists",
        "templates",
        "lock.json",
        "CHANGELOG.md",
    ] {
        let path = product.join(name);
        if path.exists() {
            fs::rename(path, package.join(name))?;
        }
    }
    fs::create_dir(package.join("themes"))?;
    for name in [
        "themes/dusk.json",
        "themes/progress.palette.json",
        "themes/Archivo-OFL.txt",
    ] {
        fs::rename(product.join(name), package.join(name))?;
    }
    for name in ["LICENSE", "LICENSE-MIT"] {
        fs::rename(source.join(name), package.join(name))?;
    }
    let board_skill = source.join("packs/board/SKILL.md");
    SystemFiles::owned_regular(&board_skill)?;
    fs::create_dir_all(package.join("packs/board"))?;
    fs::rename(board_skill, package.join("packs/board/SKILL.md"))?;
    for name in [
        "strm-board.service",
        "strm-board.timer",
        "strm-tmux.service",
    ] {
        let path = source.join("strm/systemd").join(name);
        if path.exists() {
            fs::rename(path, package.join(name))?;
        }
    }
    let lock = super::release_tools::package_lock(&package)?;
    if setting(&lock, &["version"]) != Some(version) {
        return Err(invalid("Git snapshot version changed"));
    }
    Ok(package)
}
