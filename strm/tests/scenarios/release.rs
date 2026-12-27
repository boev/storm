use std::{
    collections::HashMap,
    fs, io,
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use sha2::{Digest, Sha256};

use super::{fixture_command, TempHome};

const VERSION_1: &str = "1.0.0";
const VERSION_BAD_CHECKSUM: &str = "2.0.0";
const VERSION_BAD_ARCHIVE: &str = "3.0.0";
const VERSION_2: &str = "4.0.0";
const VERSION_BAD_PROFILE: &str = "5.0.0";
const VERSION_DUPLICATE_CHECKSUM: &str = "6.0.0";
const VERSION_LATEST: &str = "7.0.0";
const VERSION_INTERRUPTED: &str = "8.0.0";
const VERSION_STARTUP_UPDATE: &str = "9.0.0";
const VERSION_BAD_BINARY: &str = "10.0.0";
const VERSION_ENDLESS: &str = "11.0.0";
const VERSION_MISSING_POLICY: &str = "12.0.0";

struct ReleaseServer {
    address: SocketAddr,
    routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ReleaseServer {
    fn start() -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let routes = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_routes = Arc::clone(&routes);
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("strm-release-fixture".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => serve(stream, &thread_routes),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            address,
            routes,
            stop,
            thread: Some(thread),
        })
    }

    fn root(&self) -> String {
        format!("http://{}", self.address)
    }

    fn insert(&self, path: String, contents: Vec<u8>) -> io::Result<()> {
        self.routes
            .lock()
            .map_err(|error| io::Error::other(error.to_string()))?
            .insert(path, contents);
        Ok(())
    }
}

impl Drop for ReleaseServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.address);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut stream: TcpStream, routes: &Mutex<HashMap<String, Vec<u8>>>) {
    let mut request = String::new();
    let (path, host) = {
        let mut reader = BufReader::new(&mut stream);
        if reader.read_line(&mut request).is_err() {
            return;
        }
        let mut host = String::new();
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) if line == "\r\n" || line == "\n" => break,
                Ok(_) => {
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("host") {
                            host = value.trim().to_owned();
                        }
                    }
                }
            }
        }
        let path = request
            .split_whitespace()
            .nth(1)
            .map(str::to_owned)
            .unwrap_or_default();
        (path, host)
    };
    if path == "/releases/latest" {
        let tag = routes
            .lock()
            .ok()
            .and_then(|routes| routes.get("/__latest_tag").cloned())
            .and_then(|value| String::from_utf8(value).ok())
            .unwrap_or_default();
        let location = format!("http://{host}/releases/tag/{tag}");
        let header = format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(header.as_bytes());
        return;
    }
    let response = routes
        .lock()
        .ok()
        .and_then(|routes| routes.get(&path).cloned());
    let (status, body) = response
        .as_ref()
        .map_or(("404 Not Found", &[][..]), |body| {
            ("200 OK", body.as_slice())
        });
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn executable(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}
struct ToolArtifact {
    version: &'static str,
    executable: &'static str,
    args: &'static str,
    url: String,
    sha256: String,
    size: usize,
}

type ToolSet = HashMap<&'static str, ToolArtifact>;

fn native_arch() -> io::Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64"),
        "aarch64" => Ok("aarch64"),
        other => Err(io::Error::other(format!(
            "unsupported test architecture: {other}"
        ))),
    }
}

fn tool_archive(
    home: &TempHome,
    name: &str,
    executable_name: &str,
    script: &[u8],
) -> io::Result<Vec<u8>> {
    let root = home.path().join(format!("tool-{name}"));
    fs::create_dir_all(&root)?;
    executable(&root.join(executable_name), script)?;
    if name == "omp" {
        return fs::read(root.join(executable_name));
    }
    let archive_path = home.path().join(format!("tool-{name}.tar.gz"));
    let output = Command::new("tar")
        .args(["--format=gnu", "--mtime=@0", "-czf"])
        .arg(&archive_path)
        .arg("-C")
        .arg(&root)
        .arg(executable_name)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "GNU tar tool fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    fs::read(archive_path)
}

fn tool_artifacts(home: &TempHome, server: &ReleaseServer) -> io::Result<ToolSet> {
    tool_artifacts_with_omp(home, server, "19.4.8")
}

fn tool_artifacts_with_omp(
    home: &TempHome,
    server: &ReleaseServer,
    omp_version: &'static str,
) -> io::Result<ToolSet> {
    let specs = [
        ("omp", omp_version, "omp", "--version"),
        ("rtk", "1.2.1", "rtk", "--version"),
        ("gitleaks", "8.30.1", "gitleaks", "version"),
    ];
    let mut result = HashMap::new();
    for (name, version, executable_name, argument) in specs {
        let launch = if name == "omp" {
            "case \"$1\" in\n config) echo '{\"value\":null}'; exit 0;;\n models) echo '{\"models\":[]}'; exit 0;;\n --cwd) echo \"OMP session from ${0%/*}\"; exit 0;;\nesac\n"
        } else {
            ""
        };
        let script = format!(
            "#!/bin/sh\n{launch}[ \"$#\" -eq 1 ] && [ \"$1\" = '{argument}' ] || exit 2\nprintf '%s\\n' '{name} {version}'\n"
        );
        let bytes = tool_archive(home, name, executable_name, script.as_bytes())?;
        let url = format!("{}/tools/{name}", server.root());
        server.insert(format!("/tools/{name}"), bytes.clone())?;
        result.insert(
            name,
            ToolArtifact {
                version,
                executable: executable_name,
                args: argument,
                url,
                sha256: digest(&bytes),
                size: bytes.len(),
            },
        );
    }
    Ok(result)
}

fn archive(home: &TempHome, version: &str, tools: &ToolSet) -> io::Result<Vec<u8>> {
    let root = home.path().join(format!("fixture-{version}"));
    fs::create_dir_all(root.join("bin"))?;
    let binary = env!("CARGO_BIN_EXE_strm");
    if matches!(version, VERSION_BAD_BINARY | env!("CARGO_PKG_VERSION")) {
        fs::copy(binary, root.join("bin/strm"))?;
    } else if version == VERSION_ENDLESS {
        let binary = binary.replace('\'', "'\\''");
        executable(
            &root.join("bin/strm"),
            format!("#!/bin/sh\nif [ \"$1\" = --version ]; then\ntrap '' PIPE TERM\nprintf 'Storm AI 11.0.0 \\302\\267 fixture\\n'\nexec /usr/bin/yes fixture\nfi\nexec '{binary}' \"$@\"\n").as_bytes(),
        )?;
    } else {
        fs::copy(binary, root.join("bin/strm-contract-fixture"))?;
        let escaped = binary.replace('\'', "'\\''");
        let launcher = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then printf '%s\\n' 'Storm AI {version} · fixture'; exit 0; fi\nlocal=\"${{0%/*}}/strm-contract-fixture\"\nif [ -x \"$local\" ]; then exec \"$local\" \"$@\"; fi\nexec '{escaped}' \"$@\"\n"
        );
        executable(&root.join("bin/strm"), launcher.as_bytes())?;
    }
    for (relative, contents) in [
        ("templates/AGENTS.md", "# Synthetic release fixture\n"),
        ("templates/STARTUP.md", "Synthetic startup fixture.\n"),
        ("lib/rtk.mjs", "// Synthetic release fixture.\n"),
        ("specialists/agents/advisor.md", "# Synthetic fixture\n"),
        ("specialists/agents/coder.md", "# Synthetic fixture\n"),
        ("specialists/agents/reviewer.md", "# Synthetic fixture\n"),
        ("specialists/agents/reviewer-b.md", "# Synthetic fixture\n"),
        ("specialists/agents/researcher.md", "# Synthetic fixture\n"),
    ] {
        let path = root.join(relative);
        fs::create_dir_all(
            path.parent()
                .ok_or_else(|| io::Error::other("fixture path has no parent"))?,
        )?;
        fs::write(path, contents)?;
    }
    let product = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for relative in [
        "controller/templates/board/coding-skills.txt",
        "controller/templates/board/skills/autonomous-execution/SKILL.md",
        "controller/catalog/skills/strm-playbook/SKILL.md",
        "controller/catalog/skills/trunk-based-dev/SKILL.md",
        "controller/lib/storm.js",
        "controller/lib/storm-decisions.mjs",
        "controller/lib/storm-web.mjs",
        "controller/lib/storm-dictation.mjs",
        "controller/policies/normal.md",
        "controller/policies/humanless.md",
        "controller/themes/dusk.json",
        "controller/themes/progress.palette.json",
        "controller/lib/storm-board-tool.mjs",
        "controller/lib/storm-board-mcp.mjs",
        "packs/board/SKILL.md",
    ] {
        let destination = root.join(relative.strip_prefix("controller/").unwrap_or(relative));
        fs::create_dir_all(
            destination
                .parent()
                .ok_or_else(|| io::Error::other("package asset has no parent"))?,
        )?;
        fs::copy(product.join(relative), destination)?;
    }
    if version == VERSION_MISSING_POLICY {
        fs::remove_file(root.join("policies/humanless.md"))?;
    }
    let pin = |name: &str, channel: bool| -> io::Result<String> {
        let artifact = tools
            .get(name)
            .ok_or_else(|| io::Error::other(format!("missing {name} fixture pin")))?;
        let channel = if channel {
            format!(r#","channel":"stable","size":{}"#, artifact.size)
        } else {
            String::new()
        };
        Ok(format!(
            r#""{name}":{{"version":"{}","url":"{}","sha256":"{}","executable":"{}","version_args":["{}"]{channel}}}"#,
            artifact.version, artifact.url, artifact.sha256, artifact.executable, artifact.args
        ))
    };
    let lock = format!(
        "{{\n  \"schema\": 1,\n  \"version\": \"{version}\",\n  \"platform\": \"linux-{}-musl\",\n  \"archive_sizes\": {{\"rtk\": {}, \"gitleaks\": {}}},\n  \"tools\": {{{}, {}, {}}}\n}}\n",
        native_arch()?,
        tools["rtk"].size,
        tools["gitleaks"].size,
        pin("rtk", false)?,
        pin("gitleaks", false)?,
        pin("omp", true)?
    );
    fs::write(root.join("lock.json"), lock)?;
    let archive_path = home.path().join(format!("fixture-{version}.tar.gz"));
    let output = Command::new("tar")
        .args(["--format=gnu", "-czf"])
        .arg(&archive_path)
        .arg("-C")
        .arg(&root)
        .args([
            "bin",
            "lock.json",
            "templates",
            "lib",
            "policies",
            "themes",
            "specialists",
            "catalog",
            "packs",
        ])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "GNU tar fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    fs::read(archive_path)
}

fn publish(
    server: &ReleaseServer,
    home: &TempHome,
    version: &str,
    checksum_ok: bool,
    tools: &ToolSet,
) -> io::Result<()> {
    let bytes = archive(home, version, tools)?;
    let name = format!("strm-ai-{version}-linux-{}-musl.tar.gz", native_arch()?);
    let sha = digest(&bytes);
    let listed = if checksum_ok {
        sha
    } else if let Some(tail) = sha.strip_prefix('0') {
        format!("1{tail}")
    } else {
        format!("0{}", &sha[1..])
    };
    let base = format!("/releases/download/v{version}");
    server.insert("/__latest_tag".into(), format!("v{version}").into_bytes())?;
    server.insert(
        format!("{base}/SHA256SUMS"),
        format!("{listed}  {name}\n").into_bytes(),
    )?;
    server.insert(format!("{base}/{name}"), bytes)
}
fn publish_duplicate_checksum(
    server: &ReleaseServer,
    home: &TempHome,
    version: &str,
    tools: &ToolSet,
) -> io::Result<()> {
    let bytes = archive(home, version, tools)?;
    let name = format!("strm-ai-{version}-linux-{}-musl.tar.gz", native_arch()?);
    let sha = digest(&bytes);
    let base = format!("/releases/download/v{version}");
    server.insert(
        format!("{base}/SHA256SUMS"),
        format!("{sha}  {name}\n{sha} *{name}\n").into_bytes(),
    )?;
    server.insert(format!("{base}/{name}"), bytes)
}

fn publish_corrupt_archive(server: &ReleaseServer, version: &str) -> io::Result<()> {
    let name = format!("strm-ai-{version}-linux-{}-musl.tar.gz", native_arch()?);
    let bytes = b"not a gzip archive".to_vec();
    let base = format!("/releases/download/v{version}");
    server.insert(
        format!("{base}/SHA256SUMS"),
        format!("{}  {name}\n", digest(&bytes)).into_bytes(),
    )?;
    server.insert(format!("{base}/{name}"), bytes)
}
fn publish_truncated_archive(
    server: &ReleaseServer,
    home: &TempHome,
    version: &str,
    tools: &ToolSet,
) -> io::Result<()> {
    let mut bytes = archive(home, version, tools)?;
    let length = bytes
        .len()
        .checked_sub(8)
        .ok_or_else(|| io::Error::other("fixture gzip archive is too short"))?;
    bytes.truncate(length);
    let name = format!("strm-ai-{version}-linux-{}-musl.tar.gz", native_arch()?);
    let base = format!("/releases/download/v{version}");
    server.insert(
        format!("{base}/SHA256SUMS"),
        format!("{}  {name}\n", digest(&bytes)).into_bytes(),
    )?;
    server.insert(format!("{base}/{name}"), bytes)
}

fn get_output(home: &TempHome, server: &ReleaseServer, version: &str) -> io::Result<Output> {
    let temporary = home.path().join("private-temp");
    fs::create_dir_all(&temporary)?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../get.sh");
    fixture_command("bash", home)
        .arg(script)
        .args(["--yes", "--no-setup", "--system-deps"])
        .env("TMPDIR", temporary)
        .env("STRM_RELEASES_URL", server.root())
        .env("STRM_VERSION", version)
        .output()
}
fn get_latest_output(home: &TempHome, server: &ReleaseServer) -> io::Result<Output> {
    let temporary = home.path().join("private-temp");
    fs::create_dir_all(&temporary)?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../get.sh");
    fixture_command("bash", home)
        .arg(script)
        .args(["--yes", "--no-setup"])
        .env("TMPDIR", temporary)
        .env("STRM_RELEASES_URL", server.root())
        .env_remove("STRM_VERSION")
        .output()
}

fn current_target(home: &TempHome) -> io::Result<PathBuf> {
    let current = home.path().join("data/storm-next/current");
    fs::read_link(current)
}

fn assert_unchanged(home: &TempHome, target: &Path) -> io::Result<()> {
    assert_eq!(current_target(home)?, target);
    assert!(target.join("bin/strm").is_file());
    Ok(())
}

#[test]
fn managed_tools_ignore_newer_caches_and_refuse_invalid_upgrades() -> io::Result<()> {
    let warm = TempHome::new();
    let cold = TempHome::new();
    let server = ReleaseServer::start()?;
    let newer = tool_artifacts_with_omp(&warm, &server, "19.4.12")?;
    publish(&server, &warm, VERSION_1, true, &newer)?;
    assert!(get_output(&warm, &server, VERSION_1)?.status.success());

    let pinned = tool_artifacts(&cold, &server)?;
    for home in [&warm, &cold] {
        install_startup_fixture(home, &server, &pinned)?;
        let run = fixture_command(home.path().join(".local/bin/strm"), home)
            .args(["ai", "--new"])
            .output()?;
        assert!(run.status.success(), "{run:?}");
        assert!(String::from_utf8_lossy(&run.stdout).contains("/omp/19.4.8"));
        for (name, pin) in &pinned {
            let dir = home
                .path()
                .join("data/storm-next/tools")
                .join(name)
                .join(pin.version);
            let source: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.join(".storm-source.json"))?)?;
            assert_eq!(source["sha256"], pin.sha256);
        }
    }

    let old = current_target(&warm)?;
    for failure in ["latest", "size", "digest", "version"] {
        let mut bad = tool_artifacts_with_omp(&warm, &server, "19.4.15")?;
        let pin = bad.get_mut("omp").expect("fixture OMP");
        match failure {
            "latest" => pin.version = "latest",
            "size" => pin.size += 1,
            "digest" => pin.sha256 = "0".repeat(64),
            _ => pin.version = "19.4.16",
        }
        publish(&server, &warm, VERSION_LATEST, true, &bad)?;
        let rejected = get_output(&warm, &server, VERSION_LATEST)?;
        assert!(!rejected.status.success(), "{failure}: {rejected:?}");
        assert_unchanged(&warm, &old)?;
    }
    Ok(())
}

#[test]
fn verified_release_install_upgrade_failures_and_uninstall_preserve_user_state() -> io::Result<()> {
    let home = TempHome::new();
    let server = ReleaseServer::start()?;
    let tools = tool_artifacts(&home, &server)?;
    publish(&server, &home, VERSION_1, true, &tools)?;
    publish(&server, &home, VERSION_BAD_CHECKSUM, false, &tools)?;
    publish_corrupt_archive(&server, VERSION_BAD_ARCHIVE)?;
    publish(&server, &home, VERSION_2, true, &tools)?;
    publish(&server, &home, VERSION_BAD_PROFILE, true, &tools)?;
    publish(&server, &home, VERSION_BAD_BINARY, true, &tools)?;
    publish(&server, &home, VERSION_ENDLESS, true, &tools)?;
    publish(&server, &home, VERSION_MISSING_POLICY, true, &tools)?;
    publish_duplicate_checksum(&server, &home, VERSION_DUPLICATE_CHECKSUM, &tools)?;
    publish(&server, &home, VERSION_LATEST, true, &tools)?;

    let bin = home.path().join(".local/bin");
    executable(&bin.join("strm"), b"#!/bin/sh\nexit 0\n")?;
    executable(&bin.join("user-command"), b"#!/bin/sh\nexit 0\n")?;
    let python_root = home.path().join("data/storm/current");
    fs::create_dir_all(&python_root)?;
    fs::write(python_root.join("lock.json"), b"python storm fixture\n")?;
    let profile = home.path().join("config/storm/storm.yml");
    fs::create_dir_all(
        profile
            .parent()
            .ok_or_else(|| io::Error::other("profile has no parent"))?,
    )?;
    let user_profile = b"version: 1\n";
    fs::write(&profile, user_profile)?;

    let unmanaged = get_output(&home, &server, VERSION_1)?;
    assert!(!unmanaged.status.success());
    assert!(String::from_utf8_lossy(&unmanaged.stderr).contains("preserved"));
    assert_eq!(fs::read(bin.join("strm"))?, b"#!/bin/sh\nexit 0\n");
    fs::rename(bin.join("strm"), bin.join("strm.python"))?;

    let first = get_output(&home, &server, VERSION_1)?;
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let old = current_target(&home)?;
    assert!(old.join("bin/strm").is_file());
    let first_stdout = String::from_utf8_lossy(&first.stdout);
    for milestone in [
        "Check",
        "Download",
        "Verify",
        "Activate",
        "STRM — → 1.0.0",
        "OMP — → 19.4.8",
    ] {
        assert!(
            first_stdout.contains(milestone),
            "missing {milestone:?}: {first_stdout}"
        );
    }
    assert_eq!(
        fs::read_link(bin.join("strm"))?,
        home.path().join("data/storm-next/current/bin/strm")
    );
    for (name, version, executable_name) in [
        ("omp", "19.4.8", "omp"),
        ("rtk", "1.2.1", "rtk"),
        ("gitleaks", "8.30.1", "gitleaks"),
    ] {
        assert!(home
            .path()
            .join(format!(
                "data/storm-next/tools/{name}/{version}/{executable_name}"
            ))
            .is_file());
    }
    let first_config = fixture_command(old.join("bin/strm"), &home)
        .args(["config", "--json"])
        .output()?;
    assert!(first_config.status.success());
    assert!(String::from_utf8_lossy(&first_config.stdout).contains("\"version\": 1"));

    let checksum_failure = get_output(&home, &server, VERSION_BAD_CHECKSUM)?;
    assert!(!checksum_failure.status.success());
    assert!(String::from_utf8_lossy(&checksum_failure.stderr).contains("SHA-256"));
    assert_unchanged(&home, &old)?;
    let duplicate_failure = get_output(&home, &server, VERSION_DUPLICATE_CHECKSUM)?;
    assert!(!duplicate_failure.status.success());
    assert!(String::from_utf8_lossy(&duplicate_failure.stderr).contains("exactly one entry"));
    assert_unchanged(&home, &old)?;

    let unpack_failure = get_output(&home, &server, VERSION_BAD_ARCHIVE)?;
    assert!(!unpack_failure.status.success());
    assert_unchanged(&home, &old)?;

    let upgrade = get_output(&home, &server, VERSION_2)?;
    assert!(
        upgrade.status.success(),
        "{}",
        String::from_utf8_lossy(&upgrade.stderr)
    );
    let active = current_target(&home)?;
    assert_ne!(active, old);
    assert!(old.join("bin/strm").is_file());
    let upgrade_stdout = String::from_utf8_lossy(&upgrade.stdout);
    assert!(
        upgrade_stdout.contains("STRM 1.0.0 → 4.0.0"),
        "{upgrade_stdout}"
    );
    let upgraded_config = fixture_command(active.join("bin/strm"), &home)
        .args(["config", "--json"])
        .output()?;
    assert!(upgraded_config.status.success());
    assert!(String::from_utf8_lossy(&upgraded_config.stdout).contains("\"version\": 1"));
    let latest = get_latest_output(&home, &server)?;
    assert!(
        latest.status.success(),
        "{}",
        String::from_utf8_lossy(&latest.stderr)
    );
    let latest_active = current_target(&home)?;
    assert_ne!(latest_active, active);
    assert!(String::from_utf8_lossy(&latest.stdout).contains("STRM 4.0.0 → 7.0.0"));

    let incomplete = get_output(&home, &server, VERSION_MISSING_POLICY)?;
    assert!(!incomplete.status.success());
    assert!(String::from_utf8_lossy(&incomplete.stderr).contains("policies/humanless.md"));
    assert_unchanged(&home, &latest_active)?;

    let wrong_binary = get_output(&home, &server, VERSION_BAD_BINARY)?;
    assert!(!wrong_binary.status.success());
    assert!(String::from_utf8_lossy(&wrong_binary.stderr).contains("different release version"));
    assert_unchanged(&home, &latest_active)?;

    let start = std::time::Instant::now();
    let endless = get_output(&home, &server, VERSION_ENDLESS)?;
    assert!(!endless.status.success());
    assert!(
        String::from_utf8_lossy(&endless.stderr).contains("stdout exceeded 4 KiB"),
        "{endless:?}"
    );
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_unchanged(&home, &latest_active)?;

    let malformed_profile = b"version: [invalid\n";
    fs::write(&profile, malformed_profile)?;
    let rejected = get_output(&home, &server, VERSION_BAD_PROFILE)?;
    assert!(!rejected.status.success());
    assert_unchanged(&home, &latest_active)?;
    fs::write(&profile, user_profile)?;

    let uninstall = fixture_command(latest_active.join("bin/strm"), &home)
        .arg("uninstall")
        .output()?;
    assert!(
        uninstall.status.success(),
        "{}",
        String::from_utf8_lossy(&uninstall.stderr)
    );
    assert!(String::from_utf8_lossy(&uninstall.stdout).contains("Uninstalled"));
    assert!(fs::symlink_metadata(home.path().join("data/storm-next/current")).is_err());
    assert!(fs::symlink_metadata(bin.join("strm")).is_err());
    assert_eq!(fs::read(bin.join("strm.python"))?, b"#!/bin/sh\nexit 0\n");
    assert_eq!(fs::read(bin.join("user-command"))?, b"#!/bin/sh\nexit 0\n");
    assert_eq!(
        fs::read(python_root.join("lock.json"))?,
        b"python storm fixture\n"
    );
    assert_eq!(fs::read(&profile)?, user_profile);
    for (name, version, executable_name) in [
        ("omp", "19.4.8", "omp"),
        ("rtk", "1.2.1", "rtk"),
        ("gitleaks", "8.30.1", "gitleaks"),
    ] {
        assert!(home
            .path()
            .join(format!(
                "data/storm-next/tools/{name}/{version}/{executable_name}"
            ))
            .is_file());
    }
    assert!(latest_active.join("bin/strm").is_file());
    Ok(())
}
#[test]
fn update_unpack_interruption_preserves_old_release_and_before_claim_activates() -> io::Result<()> {
    let home = TempHome::new();
    let server = ReleaseServer::start()?;
    let tools = tool_artifacts(&home, &server)?;
    publish(&server, &home, VERSION_1, true, &tools)?;
    publish_truncated_archive(&server, &home, VERSION_INTERRUPTED, &tools)?;
    publish(&server, &home, VERSION_STARTUP_UPDATE, true, &tools)?;

    let profile = home.path().join("config/storm/storm.yml");
    fs::create_dir_all(
        profile
            .parent()
            .ok_or_else(|| io::Error::other("profile has no parent"))?,
    )?;
    let settings = b"version: 1\nupdate: {on_start: ask}\n";
    fs::write(&profile, settings)?;
    let installed = get_output(&home, &server, VERSION_1)?;
    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );
    let old = current_target(&home)?;

    server.insert(
        "/__latest_tag".into(),
        format!("v{VERSION_INTERRUPTED}").into_bytes(),
    )?;
    // Even a truncated archive has readable metadata. Check must not unpack or install it.
    let check = fixture_command(home.path().join(".local/bin/strm"), &home)
        .args(["update", "--check"])
        .env("STRM_RELEASES_URL", server.root())
        .env_remove("STRM_VERSION")
        .output()?;
    assert!(check.status.success());
    assert!(String::from_utf8_lossy(&check.stdout)
        .contains(&format!("Update available · {VERSION_INTERRUPTED}")));
    assert_unchanged(&home, &old)?;
    let failed_update = fixture_command(home.path().join(".local/bin/strm"), &home)
        .arg("update")
        .env("STRM_RELEASES_URL", server.root())
        .env_remove("STRM_VERSION")
        .output()?;
    assert!(!failed_update.status.success());
    assert_unchanged(&home, &old)?;
    let old_still_runs = fixture_command(old.join("bin/strm"), &home)
        .args(["config", "--json"])
        .output()?;
    assert!(old_still_runs.status.success());
    assert!(String::from_utf8_lossy(&old_still_runs.stdout).contains("\"version\": 1"));

    server.insert(
        "/__latest_tag".into(),
        format!("v{VERSION_STARTUP_UPDATE}").into_bytes(),
    )?;
    let startup_update = fixture_command(home.path().join(".local/bin/strm"), &home)
        .arg("__update-before-claim")
        .env("STRM_RELEASES_URL", server.root())
        .env_remove("STRM_VERSION")
        .output()?;
    assert!(
        startup_update.status.success(),
        "{}",
        String::from_utf8_lossy(&startup_update.stderr)
    );
    let active = current_target(&home)?;
    assert_ne!(active, old);
    assert!(String::from_utf8_lossy(&startup_update.stdout).contains("STRM 1.0.0 → 9.0.0"));
    assert_eq!(fs::read(&profile)?, settings);
    assert!(old.join("bin/strm").is_file());
    let active_runs = fixture_command(active.join("bin/strm"), &home)
        .args(["config", "--json"])
        .output()?;
    assert!(active_runs.status.success());
    Ok(())
}

fn startup_menu(
    home: &TempHome,
    server: &ReleaseServer,
    launcher: impl AsRef<Path>,
    answer: &str,
) -> io::Result<String> {
    startup_menu_from(home, server, launcher, answer, home.path())
}

fn startup_menu_from(
    home: &TempHome,
    server: &ReleaseServer,
    launcher: impl AsRef<Path>,
    answer: &str,
    cwd: &Path,
) -> io::Result<String> {
    let output = fixture_command("python3", home)
        .current_dir(cwd)
        .args([
            "-c",
            r#"
import errno, fcntl, os, pty, select, signal, struct, sys, termios, time

launcher, answer = sys.argv[1:]
child, terminal = pty.fork()
if child == 0:
    if answer == "wide":
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 120, 0, 0))
        os.environ.pop("NO_COLOR", None)
    if answer == "direct":
        os.execv(launcher, [launcher, "ai", "--new"])
    os.execv(launcher, [launcher, "ai"])

if answer == "wide":
    answer = "none"

transcript = bytearray()
deadline = time.monotonic() + 90
reaped = False
selected = False
try:
    while select.select([terminal], [], [], max(0, deadline - time.monotonic()))[0]:
        try:
            data = os.read(terminal, 4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            data = b""
        if not data:
            _, status = os.waitpid(child, 0)
            reaped = True
            sys.exit(os.waitstatus_to_exitcode(status))
        transcript.extend(data)
        if answer != "none" and b"Update now? [y/N] " in transcript:
            os.write(terminal, (answer + "\n").encode())
            answer = "none"
        if not selected and b"Choice [1]: " in transcript:
            os.write(terminal, b"1\n")
            selected = True
    sys.exit("startup menu timed out")
finally:
    if not reaped:
        os.kill(child, signal.SIGKILL)
        os.waitpid(child, 0)
    os.close(terminal)
    sys.stdout.buffer.write(transcript)
"#,
        ])
        .arg(launcher.as_ref())
        .arg(answer)
        .env("STRM_RELEASES_URL", server.root())
        .env("NO_COLOR", "1")
        .env_remove("STRM_VERSION")
        .env_remove("STORM_UPDATE_REEXEC")
        .output()?;
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

fn setup_over_pty(
    home: &TempHome,
    launcher: impl AsRef<Path>,
    existing: bool,
) -> io::Result<String> {
    let output = fixture_command("python3", home)
        .args([
            "-c",
            r#"
import errno, os, pty, select, signal, sys, time

launcher, existing = sys.argv[1:]
child, terminal = pty.fork()
if child == 0:
    os.execv(launcher, [launcher, "setup"])

transcript = bytearray()
captured = bytearray()
deadline = time.monotonic() + 20
answers = iter([b"2\n", b"\n", b"\n", b"\n", b"\n"] if existing == "yes"
               else [b"2\n", b"\n", b"\n", b"\n"])
approved = False
reaped = False
try:
    while select.select([terminal], [], [], max(0, deadline - time.monotonic()))[0]:
        try:
            data = os.read(terminal, 4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            data = b""
        if not data:
            _, status = os.waitpid(child, 0)
            reaped = True
            sys.exit(os.waitstatus_to_exitcode(status))
        captured.extend(data)
        transcript.extend(data)
        if b"Choice [1]: " in transcript:
            os.write(terminal, next(answers))
            transcript.clear()
        if b"Apply this setup plan? [y/N]: " in transcript and not approved:
            os.write(terminal, b"y\n")
            approved = True
            transcript.clear()
    sys.exit("setup PTY timed out")
finally:
    if not reaped:
        os.kill(child, signal.SIGKILL)
        os.waitpid(child, 0)
    os.close(terminal)
    sys.stdout.buffer.write(captured)
"#,
        ])
        .arg(launcher.as_ref())
        .arg(if existing { "yes" } else { "no" })
        .env_remove("SSH_CONNECTION")
        .env("NO_COLOR", "1")
        .output()?;
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

#[test]
fn whole_flow_fresh_managed_install_setup_login_and_pty_ai_startup() -> io::Result<()> {
    let home = TempHome::new();
    let server = ReleaseServer::start()?;
    let tools = flow_tool_artifacts(&home, &server)?;
    publish(&server, &home, env!("CARGO_PKG_VERSION"), true, &tools)?;

    let install = get_output(&home, &server, env!("CARGO_PKG_VERSION"))?;
    assert!(
        install.status.success(),
        "{}",
        String::from_utf8_lossy(&install.stderr)
    );
    let launcher = home.path().join(".local/bin/strm");
    let setup = setup_over_pty(&home, &launcher, false)?;
    assert!(setup.contains("Sign in to ChatGPT"), "{setup}");
    assert!(
        setup.contains("Signed in to OpenAI Codex (fixture)"),
        "{setup}"
    );
    assert!(home.path().join(".omp/openai-codex-signed-in").is_file());

    fs::write(
        home.path().join("config/storm/storm.yml"),
        "version: 1\nproviders: all\nupdate: {on_start: off}\nmodels: {coder: anthropic/sonnet, reviewer: anthropic/opus, researcher: '@coder'}\n",
    )?;
    let screen = startup_menu(&home, &server, &launcher, "wide")?;
    assert!(screen.contains("╔"), "{screen}");
    assert!(screen.contains("◆ Storm AI"), "{screen}");
    assert!(screen.contains("✔ OMP") && !screen.contains("Up to date"));
    assert_eq!(
        screen.matches("Claude not signed in").count(),
        1,
        "{screen}"
    );
    for role in ["coder", "reviewer", "researcher"] {
        assert!(screen.contains(role), "{screen}");
    }
    Ok(())
}

#[test]
fn whole_flow_board_preflight_uses_dev_and_release_assets_not_python_current() -> io::Result<()> {
    for managed in [false, true] {
        let home = TempHome::new();
        let legacy = home.path().join("data/storm/current");
        fs::create_dir_all(&legacy)?;
        fs::write(legacy.join("manifest.json"), b"{\"revision\":\"python\"}")?;
        fs::write(legacy.join("lock.json"), b"not a Rust package")?;
        let profile = home.path().join("config/storm/storm.yml");
        fs::create_dir_all(profile.parent().expect("profile has a parent"))?;
        fs::write(
            &profile,
            format!(
                "version: 1\nupdate: {{on_start: off}}\n{}",
                super::board::REVIEW_SETTINGS
            ),
        )?;
        let launcher = home.path().join(".local/bin/strm");
        if managed {
            let server = ReleaseServer::start()?;
            let tools = flow_tool_artifacts(&home, &server)?;
            publish(&server, &home, env!("CARGO_PKG_VERSION"), true, &tools)?;
            let install = get_output(&home, &server, env!("CARGO_PKG_VERSION"))?;
            assert!(install.status.success(), "{install:?}");
        } else {
            fs::create_dir_all(launcher.parent().expect("launcher has a parent"))?;
            fs::copy(env!("CARGO_BIN_EXE_strm"), &launcher)?;
        }
        fs::write(home.path().join("use-bundled-skills"), [])?;
        super::board::ready_review_fixture_with_binary(&home, &launcher)?;
        assert_eq!(fs::read(legacy.join("lock.json"))?, b"not a Rust package");
        if managed {
            let alias = home.path().join("data-alias");
            std::os::unix::fs::symlink(home.path().join("data"), &alias)?;
            let output = fixture_command(&launcher, &home)
                .env("XDG_DATA_HOME", &alias)
                .arg("__reconcile")
                .output()?;
            assert!(output.status.success(), "{output:?}");
            for data in [alias, home.path().join("different-data")] {
                let output = fixture_command(&launcher, &home)
                    .env("XDG_DATA_HOME", data)
                    .args(["doctor", "--json"])
                    .output()?;
                let report: serde_json::Value =
                    serde_json::from_slice(&output.stdout).map_err(io::Error::other)?;
                assert!(
                    report["checks"].as_array().is_some_and(|checks| checks
                        .iter()
                        .any(|check| check["name"] == "Pinned OMP" && check["status"] == "ok")),
                    "{output:?}"
                );
            }
            let target = current_target(&home)?;
            fs::remove_file(target.join("manifest.json"))?;
            let output = fixture_command(&launcher, &home)
                .args(["skills", "--json"])
                .output()?;
            assert!(
                !output.status.success(),
                "invalid managed package fell back to the checkout"
            );
        }
    }
    Ok(())
}
#[test]
fn whole_flow_old_managed_update_ignores_dirty_source_and_preserves_board_settings(
) -> io::Result<()> {
    if std::env::var("STRM_BOARD_SANDBOX").as_deref() == Ok("1") {
        eprintln!("SKIP: the pinned-source update scenario needs an isolated Cargo build; runs on the host and in CI");
        return Ok(());
    }
    let home = TempHome::new();
    let server = ReleaseServer::start()?;
    let tools = flow_tool_artifacts(&home, &server)?;
    publish(&server, &home, VERSION_1, true, &tools)?;
    let (checkout, dirty, origin) = local_source_fixture(&home)?;
    let profile = home.path().join("config/storm/storm.yml");
    fs::create_dir_all(profile.parent().expect("profile has parent"))?;
    let settings = format!(
        "version: 1\nupdate: {{source: {:?}, on_start: ask}}\nworkspace_commands: {{board: scripts/board}}\nomp: {{modelRoles: {{coder: openai-codex/fixture}}}}\n{}",
        checkout.to_str().expect("fixture path is UTF-8"),
        super::board::REVIEW_SETTINGS,
    );
    fs::write(&profile, &settings)?;
    let legacy = home.path().join("data/storm");
    let previous_python = legacy.join("releases/0.8.0-0123456789abcdef");
    let old_entry = previous_python.join("bin/strm");
    fs::create_dir_all(previous_python.join("bin"))?;
    let legacy_bytes = b"#!/bin/sh\nprintf '%s\\n' 'Storm AI 0.8.0 (legacy fixture)'\n";
    executable(&old_entry, legacy_bytes)?;
    let receipt = serde_json::json!({
        "revision": "0.8.0-0123456789abcdef",
        "files": {"bin/strm": digest(legacy_bytes)}
    });
    fs::write(
        previous_python.join("manifest.json"),
        serde_json::to_vec(&receipt)?,
    )?;
    std::os::unix::fs::symlink(&previous_python, legacy.join("current"))?;
    let launcher = home.path().join(".local/bin/strm");
    fs::create_dir_all(launcher.parent().expect("launcher has parent"))?;
    std::os::unix::fs::symlink(legacy.join("current/bin/strm"), &launcher)?;
    let install_native = || {
        fixture_command(env!("CARGO_BIN_EXE_strm"), &home)
            .args(["install", "--yes", "--no-setup"])
            .output()
    };
    // The documented Python handoff is an explicit backup, not an automatic switch.
    let protected = install_native()?;
    assert!(!protected.status.success(), "{protected:?}");
    assert!(
        String::from_utf8_lossy(&protected.stderr).contains("Unrelated strm launcher"),
        "{protected:?}"
    );
    assert_eq!(fs::read_link(&launcher)?, legacy.join("current/bin/strm"));
    let backup = launcher.with_file_name("strm.python");
    fs::rename(&launcher, &backup)?;
    let install = install_native()?;
    assert!(install.status.success(), "{install:?}");
    let previous = current_target(&home)?;
    fs::write(checkout.join("strm/src/main.rs"), dirty)?;
    let git = |args: &[&str]| {
        fixture_command("git", &home)
            .current_dir(&origin)
            .args(args)
            .output()
    };
    for path in ["controller/lock.json", "strm/Cargo.toml", "strm/Cargo.lock"] {
        let file = origin.join("strm-ai").join(path);
        let text = fs::read_to_string(&file)?
            .replace("\"1.0.0\"", concat!("\"", env!("CARGO_PKG_VERSION"), "\""));
        fs::write(file, text)?;
    }
    let advance = git(&["commit", "-qam", "Advance fixture"])?;
    assert!(advance.status.success(), "{advance:?}");
    let head = git(&["rev-parse", "HEAD"])?;
    assert!(head.status.success(), "{head:?}");
    let head = String::from_utf8_lossy(&head.stdout);

    fs::create_dir_all(home.path().join(".omp"))?;
    fs::write(home.path().join(".omp/openai-codex-signed-in"), [])?;
    let screen = startup_menu_from(&home, &server, &launcher, "y", &checkout)?;
    assert!(
        screen.contains(concat!("STRM 1.0.0 → ", env!("CARGO_PKG_VERSION"))),
        "{screen}"
    );
    assert!(screen.contains("New session"), "{screen}");
    let active = current_target(&home)?;
    assert_ne!(active, previous);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(active.join("manifest.json"))?)?;
    assert_eq!(manifest["commit"], head.trim());
    assert_eq!(fs::read(checkout.join("strm/src/main.rs"))?, dirty);
    let setup = setup_over_pty(&home, &launcher, true)?;
    assert!(
        setup.contains("Reuse existing ChatGPT sign-in") && !setup.contains("Traceback"),
        "{setup}"
    );
    assert_eq!(fs::read_to_string(&profile)?, settings);
    super::board::ready_review_fixture_with_binary(&home, &launcher)?;
    assert_eq!(fs::read_to_string(&profile)?, settings);
    assert_eq!(fs::read(&backup)?, legacy_bytes);
    assert_eq!(fs::read_link(legacy.join("current"))?, previous_python);
    Ok(())
}

const STARTUP_SETTINGS: &[u8] = b"version: 1\nproviders: all\nmodels: {}\n";

fn install_startup_fixture(
    home: &TempHome,
    server: &ReleaseServer,
    tools: &ToolSet,
) -> io::Result<PathBuf> {
    let version = env!("CARGO_PKG_VERSION");
    publish(server, home, version, true, tools)?;
    fs::create_dir_all(home.path().join("config/storm"))?;
    fs::write(home.path().join("config/storm/storm.yml"), STARTUP_SETTINGS)?;
    let installed = get_output(home, server, version)?;
    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );
    current_target(home)
}

#[test]
fn startup_menu_shows_only_available_changes_and_updates_only_on_yes() -> io::Result<()> {
    let home = TempHome::new();
    let server = ReleaseServer::start()?;
    let version = env!("CARGO_PKG_VERSION");
    let tools = tool_artifacts(&home, &server)?;
    let old = install_startup_fixture(&home, &server, &tools)?;
    let launcher = home.path().join(".local/bin/strm");

    let current = startup_menu(&home, &server, &launcher, "none")?;
    assert!(
        current.contains("New session") && current.contains("/19.4.8"),
        "{current}"
    );
    for row in [
        "✔ OMP       19.4.8",
        "✔ RTK       1.2.1",
        "✔ Gitleaks  8.30.1",
    ] {
        assert!(current.contains(row), "{current}");
    }
    for text in ["Update", "Check", "Download", " → "] {
        assert!(!current.contains(text), "{current}");
    }

    let direct = startup_menu(&home, &server, &launcher, "direct")?;
    for output in [&current, &direct] {
        assert!(
            output.lines().any(|line| {
                let visible = line
                    .rsplit('\r')
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("\x1b[2K");
                visible.trim_start().starts_with("✔ Storm AI ")
                    && visible.ends_with(" · Up to date")
            }),
            "{output}"
        );
        assert_eq!(output.matches("Up to date").count(), 1);
    }

    server.insert("/__latest_tag".into(), b"invalid".to_vec())?;
    let failed = startup_menu(&home, &server, &launcher, "none")?;
    assert!(failed.contains("Update skipped:"), "{failed}");
    assert!(!failed.contains("✔ Storm") && !failed.contains("Up to date"));

    let tools = tool_artifacts_with_omp(&home, &server, "19.4.12")?;
    publish(&server, &home, VERSION_STARTUP_UPDATE, true, &tools)?;
    let declined = startup_menu(&home, &server, &launcher, "")?;
    let screen = format!(
        "STRM {version} → {VERSION_STARTUP_UPDATE}\r\nOMP 19.4.8 → 19.4.12\r\nUpdate now? [y/N] "
    );
    assert!(declined.contains(&screen), "{declined}");
    assert!(!declined.contains("✔ Storm") && !declined.contains("Up to date"));
    assert!(
        declined.contains("New session") && declined.contains("/19.4.8"),
        "{declined}"
    );
    assert_unchanged(&home, &old)?;
    assert!(!home
        .path()
        .join("data/storm-next/tools/omp/19.4.12")
        .exists());

    let headless = fixture_command(&launcher, &home)
        .args(["ai", "--new"])
        .env("STRM_RELEASES_URL", server.root())
        .env_remove("STORM_UPDATE_REEXEC")
        .output()?;
    let headless_output = String::from_utf8_lossy(&headless.stdout);
    assert!(
        headless.status.success(),
        "{}",
        String::from_utf8_lossy(&headless.stderr)
    );
    assert!(
        headless_output.contains("/19.4.8") && !headless_output.contains("Update now?"),
        "{headless_output}"
    );
    assert!(!headless_output.contains('✔'), "{headless_output}");
    assert_unchanged(&home, &old)?;

    let accepted = startup_menu(&home, &server, &launcher, "y")?;
    assert!(accepted.contains(&screen), "{accepted}");
    assert_eq!(accepted.matches("Update now?").count(), 1, "{accepted}");
    assert!(accepted.contains("✔ OMP       19.4.12"), "{accepted}");
    assert!(
        accepted.contains("New session") && accepted.contains("/19.4.12"),
        "{accepted}"
    );
    assert_ne!(current_target(&home)?, old);
    assert_eq!(
        fs::read(home.path().join("config/storm/storm.yml"))?,
        STARTUP_SETTINGS
    );
    Ok(())
}

#[test]
fn dev_startup_menu_does_not_offer_or_install_an_available_update() -> io::Result<()> {
    let home = TempHome::new();
    let server = ReleaseServer::start()?;
    let tools = tool_artifacts(&home, &server)?;
    let old = install_startup_fixture(&home, &server, &tools)?;
    publish(&server, &home, VERSION_STARTUP_UPDATE, true, &tools)?;
    super::fixture_tool(
        &home.path().join("data/storm/tools/omp/19.4.8/omp"),
        fs::read(home.path().join("data/storm-next/tools/omp/19.4.8/omp"))?,
    )?;

    let dev = env!("CARGO_BIN_EXE_strm");
    let expected_version = format!(
        "Storm AI {} · {}",
        env!("CARGO_PKG_VERSION"),
        env!("STRM_BUILD_LABEL")
    );
    let reported_version = fixture_command(dev, &home).arg("--version").output()?;
    assert!(reported_version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&reported_version.stdout).trim_end(),
        expected_version
    );
    let screen = startup_menu(&home, &server, dev, "y")?;
    assert!(screen.contains(&expected_version), "{screen}");
    assert!(screen.contains("1. New session"), "{screen}");
    for text in ["Update now?", "Update available", " → "] {
        assert!(!screen.contains(text), "{screen}");
    }
    if env!("STRM_BUILD_KIND") == "dev" {
        let check = fixture_command(dev, &home)
            .args(["update", "--check"])
            .output()?;
        let status = String::from_utf8_lossy(&check.stdout);
        assert!(check.status.success() && status.contains("local main"));
        assert!(status.contains("./install.sh --dev") && status.contains("strm update"));
        assert!(status.contains("Resume previous sessions"));
        let row = screen
            .lines()
            .find(|line| line.contains(&expected_version))
            .ok_or_else(|| io::Error::other("Missing Storm version row"))?;
        assert!(row.contains("local main"), "{screen}");
        assert_eq!(
            row.contains("✔ Storm"),
            status.starts_with("Storm up to date")
        );
        assert!(status.contains("OMP 19.4.8 · tested "), "{status}");
        assert!(screen.contains("○ OMP       19.4.8 · tested "), "{screen}");
        let update = fixture_command(dev, &home)
            .arg("__update-before-claim")
            .env("STRM_RELEASES_URL", server.root())
            .output()?;
        assert!(update.status.success());
        assert!(String::from_utf8_lossy(&update.stdout).contains("manual rebuild"));
        assert_eq!(
            fs::read_dir(home.path().join("data/storm/tools/omp"))?.count(),
            1
        );
    } else {
        assert!(!screen.contains("✔ Storm") && !screen.contains("Up to date"));
    }
    assert_unchanged(&home, &old)
}
fn flow_tool_artifacts(home: &TempHome, server: &ReleaseServer) -> io::Result<ToolSet> {
    let mut tools = tool_artifacts(home, server)?;
    let script = r#"#!/bin/sh
home="${HOME:?}"
if [ "$1" != --version ] && [ -f "$home/bin/fixture-worker" ]; then
  exec "$home/bin/fixture-worker" "$@"
fi
case "$1" in
 --cwd) echo 'OMP session from fixture';;
 models)
         if [ "$5" = all ] || [ -f "$home/.omp/openai-codex-signed-in" ]; then
           echo '{"models":[{"provider":"openai-codex","selector":"openai-codex/fixture"}]}'
         else
           echo '{"models":[]}'
         fi;;
 --version) echo 'omp 19.4.8';;
 login)
  [ "$2" = openai-codex ] || exit 2
  mkdir -p "$home/.omp"
  : > "$home/.omp/openai-codex-signed-in"
  echo 'Signed in to OpenAI Codex (fixture)'
  ;;
 config) echo '{"value":null}';;
 *) exit 2;;
esac
"#;
    let omp_dir = home.path().join("tool-omp-flow");
    fs::create_dir_all(&omp_dir)?;
    let omp_path = omp_dir.join("omp");
    executable(&omp_path, script.as_bytes())?;
    let bytes = fs::read(omp_path)?;
    let url = format!("{}/tools/omp", server.root());
    server.insert("/tools/omp".into(), bytes.clone())?;
    tools.insert(
        "omp",
        ToolArtifact {
            version: "19.4.8",
            executable: "omp",
            args: "--version",
            url,
            sha256: digest(&bytes),
            size: bytes.len(),
        },
    );
    let bytes = tool_archive(home, "gitleaks", "gitleaks",
        b"#!/bin/sh\ncase \"$1\" in version) echo 'gitleaks 8.30.1';; stdin) cat >/dev/null;; dir) :;; *) exit 2;; esac\n")?;
    let scanner = tools
        .get_mut("gitleaks")
        .ok_or_else(|| io::Error::other("missing fixture Gitleaks pin"))?;
    scanner.sha256 = digest(&bytes);
    scanner.size = bytes.len();
    server.insert("/tools/gitleaks".into(), bytes)?;
    Ok(tools)
}

fn local_source_fixture(home: &TempHome) -> io::Result<(PathBuf, &'static [u8], PathBuf)> {
    let repository = home.path().join("source-repository");
    let product = repository.join("strm-ai");
    let crate_root = product.join("strm");
    let assets = product.join("controller");
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| io::Error::other("missing product root"))?;
    fs::create_dir_all(&product)?;
    let copied = Command::new("cp")
        .arg("-R")
        .args([
            source.join("controller"),
            source.join("packs"),
            source.join("LICENSE"),
            source.join("LICENSE-MIT"),
        ])
        .arg(&product)
        .status()?;
    assert!(copied.success());
    fs::create_dir_all(&crate_root)?;
    let copied = Command::new("cp")
        .arg("-R")
        .args([
            source.join("strm/src"),
            source.join("strm/Cargo.toml"),
            source.join("strm/Cargo.lock"),
            source.join("strm/build.rs"),
        ])
        .arg(&crate_root)
        .status()?;
    assert!(copied.success());

    let release = home.path().join(format!("fixture-{VERSION_1}"));
    let lock: serde_json::Value = serde_json::from_slice(&fs::read(release.join("lock.json"))?)?;
    let source_lock = serde_json::json!({
        "schema": 1, "version": VERSION_1,
        "platforms": {(format!("linux-{}-musl", native_arch()?)): {
            "tools": lock["tools"], "archive_sizes": lock["archive_sizes"]
        }}
    });
    fs::write(assets.join("lock.json"), serde_json::to_vec(&source_lock)?)?;
    for path in ["Cargo.toml", "Cargo.lock"] {
        let file = crate_root.join(path);
        let bytes = fs::read_to_string(&file)?.replacen(
            concat!(
                "name = \"strm\"\nversion = \"",
                env!("CARGO_PKG_VERSION"),
                "\""
            ),
            "name = \"strm\"\nversion = \"1.0.0\"",
            1,
        );
        fs::write(file, bytes)?;
    }

    let git = |cwd: &Path, args: &[&str]| -> io::Result<()> {
        let output = fixture_command("git", home)
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()?;
        assert!(output.status.success(), "{args:?}: {output:?}");
        Ok(())
    };
    git(&repository, &["init", "-q", "-b", "main"])?;
    git(&repository, &["config", "user.name", "Fixture"])?;
    git(
        &repository,
        &["config", "user.email", "fixture@example.invalid"],
    )?;
    git(&repository, &["add", "strm-ai"])?;
    git(&repository, &["commit", "-qm", "Old fixture"])?;
    let checkout = home.path().join("source-checkout");
    git(
        home.path(),
        &[
            "clone",
            "-q",
            repository
                .to_str()
                .ok_or_else(|| io::Error::other("non-UTF-8 origin path"))?,
            checkout
                .to_str()
                .ok_or_else(|| io::Error::other("non-UTF-8 checkout path"))?,
        ],
    )?;
    Ok((
        checkout.join("strm-ai"),
        b"not valid Rust: dirty working tree edit\n",
        repository,
    ))
}
