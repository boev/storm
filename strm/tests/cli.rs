#[path = "scenarios/board.rs"]
mod board;
#[path = "scenarios/brain.rs"]
mod brain;
#[cfg(test)]
#[path = "scenarios/browser.rs"]
mod browser;
#[cfg(test)]
#[path = "scenarios/config_reconcile.rs"]
mod config_reconcile;
#[path = "scenarios/dash.rs"]
mod dash;
#[path = "scenarios/launch.rs"]
mod launch;
#[path = "scenarios/packs.rs"]
mod packs;
#[path = "scenarios/release.rs"]
mod release;
#[path = "scenarios/setup.rs"]
mod setup;
#[path = "scenarios/skills.rs"]
mod skills;
mod spec;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct TempHome {
    path: PathBuf,
}

impl TempHome {
    fn new() -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        // The Python oracle refuses world-writable ancestors such as Linux /tmp.
        let parent = env::var_os("TMPDIR")
            .or_else(|| env::var_os("XDG_RUNTIME_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(env::temp_dir)
            .canonicalize()
            .unwrap_or_else(|error| panic!("cannot resolve test temp directory: {error}"));
        for suffix in 0..100_u32 {
            let path = parent.join(format!(
                "strm-cli-{}-{timestamp}-{suffix}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test HOME {}: {error}", path.display()),
            }
        }
        panic!("could not create a unique test HOME");
    }
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn selected_binary() -> OsString {
    env::var_os("STRM_BIN").unwrap_or_else(|| OsString::from(env!("CARGO_BIN_EXE_strm")))
}

fn run_cli(binary: &OsString, home: &TempHome, arguments: &[&str]) -> Output {
    let mut command = fixture_command(binary, home);
    command
        .args(arguments)
        .output()
        .unwrap_or_else(|error| panic!("run selected STRM_BIN {:?}: {error}", binary))
}

/// Where coverage.sh collects what a started strm ran; nothing in a normal run.
fn coverage_output() -> Option<(&'static str, OsString)> {
    env::var_os("LLVM_PROFILE_FILE").map(|path| ("LLVM_PROFILE_FILE", path))
}

fn fixture_command(binary: impl AsRef<std::ffi::OsStr>, home: &TempHome) -> Command {
    let mut command = Command::new(binary);
    let cargo = env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| {
        env::var_os("HOME")
            .map(PathBuf::from)
            .map(|path| path.join(".cargo"))
    });
    command.env_clear();
    if let Some(cargo) = cargo {
        command.env("CARGO_HOME", cargo);
    }
    if let Some(temporary) = env::var_os("TMPDIR") {
        command.env("TMPDIR", temporary);
    }
    command
        .envs(coverage_output())
        .current_dir(home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", "/dev/null")
        .env("GIT_CONFIG_KEY_1", "commit.gpgSign")
        .env("GIT_CONFIG_VALUE_1", "false")
        .env("PI_CODING_AGENT_DIR", home.path().join("omp"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env("TERM", "xterm-256color")
        .env("LANG", "C.UTF-8")
        .env("NO_PROXY", "127.0.0.1,localhost,::1");
    command
}

fn fixture_tool(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    use sha2::{Digest, Sha256};
    let root = path
        .parent()
        .ok_or_else(|| io::Error::other("missing tool directory"))?;
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .ok_or_else(|| io::Error::other("missing tool name"))?;
    let version = root
        .file_name()
        .and_then(|part| part.to_str())
        .ok_or_else(|| io::Error::other("missing tool version"))?;
    let contents = contents.as_ref();
    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let hash = digest(contents);
    let source = serde_json::json!({
        "version": version, "executable": name, "sha256": hash,
        "url": "https://example.invalid/fixture", "version_args": ["--version"]
    })
    .to_string();
    fs::create_dir_all(root)?;
    fs::write(path, contents)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    fs::write(root.join(".storm-source.json"), &source)?;
    let manifest = serde_json::json!({".storm-source.json": digest(source.as_bytes()), name: hash});
    fs::write(root.join(".storm-manifest.json"), manifest.to_string())
}

#[test]
fn acceptance_scenarios_run_against_selected_strm_binary() {
    let binary = selected_binary();
    for scenario in spec::scenarios() {
        let home = TempHome::new();
        let output = run_cli(&binary, &home, scenario.arguments);
        assert_eq!(
            output.status.code(),
            Some(scenario.exit_code),
            "{}: status mismatch; stdout={} stderr={}",
            scenario.name,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for expected in scenario.stdout_contains {
            assert!(
                stdout.contains(expected),
                "{}: stdout lacked {expected:?}: {stdout}",
                scenario.name
            );
        }
        for expected in scenario.stderr_contains {
            assert!(
                stderr.contains(expected),
                "{}: stderr lacked {expected:?}: {stderr}",
                scenario.name
            );
        }
    }
}

fn pinned_omp_wrapper(home: &TempHome) -> io::Result<PathBuf> {
    let version = env::var("STRM_PINNED_OMP_VERSION").map_err(io::Error::other)?;
    let wrapper = format!("data/storm/tools/omp/{version}/omp");
    Ok(home.path().join(wrapper))
}

fn fixture(contents: Option<&str>) -> io::Result<(TempHome, PathBuf)> {
    let home = TempHome::new();
    let config_dir = home.path().join("config/storm");
    let profile = config_dir.join("storm.yml");
    if let Some(contents) = contents {
        fs::create_dir_all(config_dir)?;
        fs::write(&profile, contents)?;
    }
    let omp = home.path().join("data/storm/tools/omp/19.4.8/omp");
    fixture_tool(
        &omp,
        "#!/bin/sh\n[ \"$*\" = 'config list --json --scope=global' ] || exit 1\ncat omp-global.json\n",
    )?;
    fs::write(home.path().join("omp-global.json"), "{}\n")?;
    Ok((home, profile))
}

fn stdout(binary: &OsString, home: &TempHome, args: &[&str]) -> String {
    let output = run_cli(binary, home, args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap_or_else(|error| panic!("{args:?}: {error}"))
}

fn native_binary() -> OsString {
    OsString::from(env!("CARGO_BIN_EXE_strm"))
}

fn config_outputs(binary: &OsString, contents: Option<&str>) -> io::Result<[String; 2]> {
    let (home, profile) = fixture(contents)?;
    let shown = [
        stdout(binary, &home, &["config"]),
        stdout(binary, &home, &["config", "--json"]),
    ];
    if let Some(contents) = contents {
        assert_eq!(
            fs::read_to_string(&profile)?,
            contents,
            "{binary:?} rewrote storm.yml"
        );
    } else {
        assert!(!profile.try_exists()?, "{binary:?} created storm.yml");
    }
    Ok(shown)
}

const LEGACY: &str = concat!(
    "version: 1\nmodels: {coder: anthropic/override}\nomp:\n",
    "  modelRoles: {default: openai-codex/main, coder: openai/stale, advisor: '@coder:high'}\n",
    "  startup: {checkUpdate: false}\nupdate: {auto: never}\n",
);
const WP1A_FIXTURES: [(&str, Option<&str>); 4] = [
    ("default", None),
    ("dusk", Some("version: 1\ntheme: dusk\nview: detailed\nomp: {display: {pinnedAgents: compact}}\n")),
    ("board", Some("version: 1\nboard:\n  repo: example/widgets\n  max_cost: '0.50'\n  source_paths: [src, tests]\n  needs_label: needs:person\n  chat_cards: [2, 4]\n  agent_room: {repo: example/widgets, issue: 2, comments: 10}\n")),
    ("legacy", Some(LEGACY)),
];

#[test]
fn legacy_config_keeps_model_roles_and_disables_startup_updates() {
    let [yaml, json] = config_outputs(&native_binary(), Some(LEGACY)).unwrap();
    assert_legacy_model_compatibility(&yaml, &json);
    assert!(json.contains("\"on_start\": \"off\""));
}

fn assert_legacy_model_compatibility(yaml: &str, json: &str) {
    assert!(yaml.contains(
        "  models:\n    default: openai-codex/main\n    coder: anthropic/override\n    advisor: \"@coder:high\"\n"
    ));
    assert!(yaml.contains("    advisor:\n      enabled: true\n"));
    assert!(!yaml.contains("modelRoles"));
    assert!(json.contains(
        "\"models\": {\"advisor\": \"@coder:high\", \"coder\": \"anthropic/override\", \"default\": \"openai-codex/main\"}"
    ));
    assert!(json.contains("\"advisor\": {\"enabled\": true}"));
    assert!(!json.contains("modelRoles"));
}

#[test]
fn config_refuses_symlinked_profiles() {
    let binary = native_binary();
    let (home, profile) = fixture(None).unwrap();
    let target = home.path().join("shared.yml");
    fs::write(&target, "version: 1\n").unwrap();
    fs::create_dir_all(profile.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &profile).unwrap();

    for target_exists in [true, false] {
        if !target_exists {
            fs::remove_file(&target).unwrap();
        }
        let output = run_cli(&binary, &home, &["config"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(output.stdout.is_empty());
        assert!(stderr.contains("symlink"), "{stderr}");
        assert_eq!(fs::read_link(&profile).unwrap(), target);
    }
}
