use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};

use super::{files, profile, sessions};

pub(super) fn prepare(
    home: &Path,
    repo: &str,
    work: &Path,
    deadline: Instant,
) -> io::Result<Option<PathBuf>> {
    let cache = profile::xdg(home, "XDG_CACHE_HOME", ".cache")
        .join("storm/board-cargo")
        .join(repo.to_ascii_lowercase());
    if cache.starts_with(home.join(".cargo")) {
        return Err(io::Error::other(
            "Board Cargo cache must be separate from your Cargo home",
        ));
    }
    prepare_cache(cache, work, deadline, &[])
}

pub(super) fn prepare_cache(
    cache: PathBuf,
    work: &Path,
    deadline: Instant,
    registry_args: &[&str],
) -> io::Result<Option<PathBuf>> {
    if !has_locked_project(work)? {
        if cache.try_exists()? {
            checked(&cache)?;
            return Ok(Some(cache));
        }
        return Ok(None);
    }
    files::parent(&cache.join("registry"), true)?;
    checked(&cache)?;
    fetch(work, &cache, deadline, registry_args)?;
    if deadline.saturating_duration_since(Instant::now()).as_secs() == 0 {
        return Err(expired());
    }
    Ok(Some(cache))
}

fn has_locked_project(root: &Path) -> io::Result<bool> {
    if root.join("Cargo.lock").is_file() && root.join("Cargo.toml").is_file() {
        return Ok(true);
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && has_locked_project(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn checked(cache: &Path) -> io::Result<()> {
    sessions::directory(cache)?;
    for entry in fs::read_dir(cache)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let allowed = match entry.file_name().to_str() {
            Some("registry") => kind.is_dir(),
            Some(
                ".package-cache"
                | ".package-cache-mutate"
                | ".global-cache"
                | ".global-cache-journal",
            ) => kind.is_file(),
            _ => false,
        };
        if !allowed {
            return Err(io::Error::other(
                "Board Cargo cache contains non-registry files",
            ));
        }
    }
    Ok(())
}

fn fetch(work: &Path, cache: &Path, deadline: Instant, registry_args: &[&str]) -> io::Result<()> {
    let ca = if registry_args.is_empty() {
        Some(
            [
                "/etc/ssl/certs/ca-certificates.crt",
                "/etc/pki/tls/certs/ca-bundle.crt",
                "/etc/ssl/cert.pem",
            ]
            .into_iter()
            .find(|path| Path::new(path).is_file())
            .ok_or_else(|| io::Error::other("Locked board crate fetch requires a system CA bundle"))
            .and_then(fs::canonicalize)?,
        )
    } else {
        None
    };
    // Only the fixed fetch operation gets network access. The card worker never
    // enters this namespace and cannot modify its inputs or the resulting cache.
    let mut command = Command::new("/usr/bin/timeout");
    let millis = deadline
        .saturating_duration_since(Instant::now())
        .as_millis();
    if millis == 0 {
        return Err(expired());
    }
    command
        .args([
            "--signal=KILL",
            &format!("{}.{:03}s", millis / 1000, millis % 1000),
        ])
        .args([
            "/usr/bin/bwrap",
            "--unshare-all",
            "--share-net",
            "--die-with-parent",
            "--clearenv",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
        ]);
    if let Some(ca) = ca.as_deref() {
        command
            .args([
                "--ro-bind",
                "/etc/resolv.conf",
                "/etc/resolv.conf",
                "--ro-bind",
            ])
            .arg(ca)
            .arg(ca)
            .args(["--setenv", "CARGO_HTTP_SSL_CAINFO"])
            .arg(ca);
    }
    let status = command
        .args([
            "--tmpfs",
            "/tmp",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--setenv",
            "CARGO_NET_RETRY",
            "0",
            "--setenv",
            "CARGO_REGISTRIES_CRATES_IO_PROTOCOL",
            "sparse",
            "--setenv",
            "CARGO_HOME",
            "/cargo",
            "--ro-bind",
        ])
        .arg(work)
        .args(["/work", "--bind"])
        .arg(cache)
        .args([
            "/cargo",
            "--chdir",
            "/tmp",
            "--",
            "/usr/bin/python3",
            "-I",
            "-c",
            FETCH,
        ])
        .args(registry_args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() && Instant::now() >= deadline {
        return Err(expired());
    }
    if !status.success() {
        return Err(io::Error::other(
            "Could not fetch locked board crates (crates.io and local workspace dependencies only)",
        ));
    }
    Ok(())
}

fn expired() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "The board safety ceiling expired during Cargo cache preparation",
    )
}

// Parse TOML with the system stdlib; do not load scripts or config from the card.
// Cargo runs from /tmp, so it never discovers a checkout's .cargo config.
const FETCH: &str = r#"
import glob, pathlib, subprocess, sys, tomllib

root = pathlib.Path('/work')
registry = 'registry+https://github.com/rust-lang/crates.io-index'
dep_tables = ('dependencies', 'build-dependencies', 'dev-dependencies',
              'build_dependencies', 'dev_dependencies')

def local(parent, path):
    resolved = (parent / path).resolve()
    if not resolved.is_relative_to(root):
        raise ValueError('path dependency outside checkout')
    return resolved / 'Cargo.toml'

def load(manifest):
    with manifest.open('rb') as stream:
        return tomllib.load(stream)

seen = set()
def visit(manifest):
    if manifest in seen:
        return
    seen.add(manifest)
    doc = load(manifest)
    if 'patch' in doc or 'replace' in doc:
        raise ValueError('alternate Cargo sources are not allowed')
    workspace = doc.get('workspace', {})
    package_workspace = doc.get('package', {}).get('workspace')
    if package_workspace is not None:
        visit(local(manifest.parent, package_workspace))
    elif 'workspace' not in doc and manifest.parent != root:
        for parent in manifest.parent.parents:
            if not parent.is_relative_to(root):
                break
            ancestor = parent / 'Cargo.toml'
            if ancestor.is_file() and 'workspace' in load(ancestor):
                visit(ancestor)
                break
    for member in workspace.get('members', []):
        local(manifest.parent, member)
        for path in glob.iglob(str(manifest.parent / member), recursive=True):
            manifest_path = local(manifest.parent, path)
            if manifest_path.is_file():
                visit(manifest_path)
    for table in (doc, workspace, *doc.get('target', {}).values()):
        for name in dep_tables:
            for spec in table.get(name, {}).values():
                if isinstance(spec, dict):
                    if spec.keys() & {'git', 'registry', 'registry-index'}:
                        raise ValueError('alternate Cargo sources are not allowed')
                    if 'path' in spec:
                        visit(local(manifest.parent, spec['path']))

projects = []
for lock in sorted(root.rglob('Cargo.lock')):
    manifest = lock.with_name('Cargo.toml')
    if manifest.is_file():
        if any(pkg.get('source') not in (None, registry)
               for pkg in load(lock).get('package', [])):
            raise ValueError('unexpected Cargo lock source')
        visit(manifest)
        projects.append(manifest)

for manifest in projects:
    subprocess.run(['/usr/bin/cargo', 'fetch', '--locked', '--manifest-path', str(manifest),
                    *sys.argv[1:]], check=True)
"#;
