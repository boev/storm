use super::{
    fixture, fixture_command, fixture_tool, native_binary, run_cli, TempHome, WP1A_FIXTURES,
};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::Output,
};

const NATIVE: &str = "native OMP settings are not a Storm output\n";
fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture_write(folder: &Path, relative: &str, data: impl AsRef<[u8]>) -> PathBuf {
    let path = folder.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    path
}

fn fixture_script(folder: &Path, relative: &str, text: &str) -> PathBuf {
    let path = fixture_write(folder, relative, text);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

fn installed_fixture(contents: Option<&str>) -> (TempHome, PathBuf) {
    let (home, profile) = fixture(contents).unwrap();
    let folder = home.path();
    fixture_write(folder, ".omp/agent/config.yml", NATIVE);
    fixture_tool(
        &folder.join("data/storm/tools/omp/19.4.8/omp"),
        r#"#!/bin/sh
case "$*" in
'config get modelRoles --json') printf '%s\n' '{"value":{"coder":"anthropic/old","native":"anthropic/native"}}' ;;
'config get task.disabledAgents --json') printf '%s\n' '{"value":["user-agent"]}' ;;
'config get disabledProviders --json') printf '%s\n' '{"value":["user-disabled"]}' ;;
'models --json --no-extensions --kind all') printf '%s\n' '{"models":[{"provider":"openai-codex","selector":"openai-codex/main"},{"provider":"anthropic","selector":"anthropic/coder"},{"provider":"ollama","selector":"ollama/local"},{"provider":"google","selector":"google/other","pricingStatus":"fixed","cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}' ;;
*) exit 12 ;;
esac
"#,
    ).unwrap();
    // Both launchers look eight parents up for Fish before they consult SHELL.
    // Isolate those parents so fixtures also work when check.sh starts from Fish.
    fixture_write(
        folder,
        "shell-fixture.sh",
        r#"depth=$1
shift
if [ "$depth" -gt 0 ]; then
    sh "$0" "$((depth - 1))" "$@"
    exit "$?"
fi
exec "$@"
"#,
    );
    (home, profile)
}

fn shell_fixture_command(
    binary: impl AsRef<std::ffi::OsStr>,
    home: &TempHome,
    shell: &str,
) -> std::process::Command {
    let mut command = fixture_command("sh", home);
    command
        .arg(home.path().join("shell-fixture.sh"))
        .arg("9")
        .arg(binary)
        .env("SHELL", shell)
        .env("PI_CODING_AGENT_DIR", home.path().join(".omp/agent"));
    command
}

fn rust_sync(home: &TempHome, shell: &str, installed: bool) -> Output {
    let rust = native_binary();
    let mut command = shell_fixture_command(rust, home, shell);
    command.arg("__reconcile");
    if installed {
        command.arg("--installed");
    }
    let output = command.output().unwrap();
    assert_success(&output);
    output
}

fn generated(home: &TempHome) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(home.path().join("state/storm/omp-overlay"))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn reconcile_applies_profiles_without_rewriting_inputs() {
    let scoped = "version: 1\nproviders: both\nfree_models: true\nclaude_code_skills: true\nmodels: {coder: anthropic/coder, default: openai-codex/main}\nomp: {task: {disabledAgents: [profile-agent]}}\npacks: [fixture]\n";
    for (name, contents) in WP1A_FIXTURES.into_iter().chain([("scoped", Some(scoped))]) {
        let (home, profile) = installed_fixture(contents);
        fs::create_dir_all(home.path().join("data/storm/skills")).unwrap();
        if name == "scoped" {
            fixture_write(
                home.path(),
                "data/storm/packs/fixture/pack.yml",
                "name: fixture\nversion: '1.0.0'\nrequires: {}\nadds: {skills: [a-skill]}\n",
            );
            fixture_write(
                home.path(),
                "data/storm/packs/fixture/a-skill/SKILL.md",
                "---\nname: a-skill\ndescription: Read the synthetic fixture.\nlicense: MIT\n---\n\n# Synthetic fixture\n",
            );
        }
        let output = rust_sync(&home, "/bin/bash", false);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Storm theme, dashboard CSS, overlay")
        );
        let expected = generated(&home);
        assert_eq!(expected.len(), 3, "{name}");
        if name == "scoped" {
            let overlay = expected
                .values()
                .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                .find(|row| row.get("enabledModels").is_some())
                .unwrap();
            assert_eq!(overlay["modelRoles"]["coder"], "anthropic/coder");
            assert_eq!(
                overlay["enabledModels"],
                serde_json::json!(["anthropic/*", "openai-codex/*"])
            );
            for excluded in ["google", "ollama"] {
                assert!(overlay["disabledProviders"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|provider| provider == excluded));
            }
        }
        if let Some(contents) = contents {
            assert_eq!(fs::read_to_string(&profile).unwrap(), contents);
        }
        assert_eq!(
            fs::read_to_string(home.path().join(".omp/agent/config.yml")).unwrap(),
            NATIVE
        );
        if name == "scoped" {
            symlink(
                &profile,
                home.path()
                    .join("data/storm/packs/fixture/a-skill/unsafe-link"),
            )
            .unwrap();
            let rust = native_binary();
            let rejected = run_cli(&rust, &home, &["__reconcile"]);
            assert_eq!(rejected.status.code(), Some(1));
            assert!(String::from_utf8_lossy(&rejected.stderr)
                .contains("pack contains a symbolic link or special file"));
            assert_eq!(generated(&home), expected);
        }
    }
}

#[test]
fn reconcile_creates_integrations_and_second_run_does_not_write() {
    let (home, profile) = installed_fixture(Some("version: 1\nsetup: {desktop_icon: true}\n"));
    let files = [".bashrc", ".profile", "Desktop/STRM AI.desktop"];
    let first = rust_sync(&home, "/bin/bash", true);
    assert!(
        String::from_utf8_lossy(&first.stderr).contains("desktop launcher, overlay, shell PATH")
    );
    assert!(fs::read_to_string(home.path().join(files[0]))
        .unwrap()
        .contains(".local/bin"));
    assert!(fs::read_to_string(home.path().join(files[1]))
        .unwrap()
        .contains(".bashrc"));
    let desktop = home.path().join(files[2]);
    assert_eq!(
        fs::metadata(&desktop).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let paths = files
        .map(|path| home.path().join(path))
        .into_iter()
        .chain(
            generated(&home)
                .into_keys()
                .map(|path| home.path().join("state/storm/omp-overlay").join(path)),
        )
        .collect::<Vec<_>>();
    let identity = |path: &PathBuf| {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(path).unwrap();
        (m.ino(), m.mtime(), m.mtime_nsec())
    };
    let before = paths.iter().map(identity).collect::<Vec<_>>();
    assert!(rust_sync(&home, "/bin/bash", true).stderr.is_empty());
    assert_eq!(paths.iter().map(identity).collect::<Vec<_>>(), before);
    fs::write(profile, "version: 1\nsetup: {desktop_icon: false}\n").unwrap();
    let removed = rust_sync(&home, "/bin/bash", true);
    assert_eq!(
        String::from_utf8_lossy(&removed.stderr),
        "INFO Synced: desktop launcher\n"
    );
    assert!(!desktop.exists());
}

#[test]
fn reconcile_fish_keeps_user_lines_and_existing_startup_file_mode() {
    let (home, _) = installed_fixture(None);
    let relative = "config/fish/conf.d/strm.fish";
    let custom = "# personal initialization\nset -gx EDITOR vi\n";
    let file = fixture_write(home.path(), relative, custom);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    rust_sync(&home, "/usr/bin/fish", true);
    let updated = fs::read_to_string(&file).unwrap();
    assert!(updated.ends_with(custom));
    assert!(updated.contains(".local/bin"));
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert!(rust_sync(&home, "/usr/bin/fish", true).stderr.is_empty());
}

#[test]
fn reconcile_never_overwrites_edited_shell_blocks() {
    let (home, _) = installed_fixture(None);
    let text = "# >>> Storm AI managed PATH >>>\n# My own PATH\n# <<< Storm AI managed PATH <<<\n";
    let rc = fixture_write(home.path(), ".bashrc", text);
    let result = rust_sync(&home, "/bin/bash", true);
    assert!(String::from_utf8_lossy(&result.stderr).contains("managed PATH block was edited"));
    assert_eq!(fs::read_to_string(rc).unwrap(), text);
    assert!(!home.path().join(".profile").exists());
}

#[test]
fn reconcile_leaves_foreign_launcher_alone_on_enable_disable_and_opt_out() {
    let (home, profile) = installed_fixture(Some("version: 1\n"));
    let foreign = "[Desktop Entry]\nExec=another-product\n";
    let file = fixture_write(home.path(), "Desktop/STRM AI.desktop", foreign);
    for (config, warned) in [
        ("version: 1\n", false),
        ("version: 1\nsetup: {desktop_icon: true}\n", true),
        ("version: 1\nsetup: {desktop_icon: false}\n", true),
    ] {
        fs::write(&profile, config).unwrap();
        let result = rust_sync(&home, "/bin/sh", true);
        assert_eq!(
            String::from_utf8_lossy(&result.stderr).contains("changed outside Storm"),
            warned
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), foreign);
    }
}

#[test]
fn retired_dictation_does_not_change_the_saved_profile() {
    let rust = native_binary();
    let (home, profile) = fixture(Some("version: 1\ndictate: always\n")).unwrap();
    let before = fs::read(&profile).unwrap();
    for value in ["off", "on", "always"] {
        let refused = run_cli(&rust, &home, &["config", "set", "dictate", value, "--json"]);
        assert_eq!(refused.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&refused.stderr).contains("omp.stt.enabled"));
        assert_eq!(fs::read(&profile).unwrap(), before);
    }
}

#[test]
fn config_mutations_keep_the_user_header_and_file_mode() {
    let rust = native_binary();
    let original = "# Owner header\n\nversion: 1\nrtk: false # rewritten on set\n";
    let (home, profile) = fixture(Some(original)).unwrap();
    let cases: &[&[&str]] = &[
        &["config", "set", "update.auto", "never", "--json"],
        &[
            "config",
            "set",
            "update.source",
            "/tmp/first/../second",
            "--json",
        ],
        &["config", "set", "rtk", "true", "--workspace", "--json"],
        &["config", "unset", "rtk", "--workspace", "--json"],
        &["config", "unset", "rtk", "--json"],
    ];
    for arguments in cases {
        let actual = run_cli(&rust, &home, arguments);
        assert_success(&actual);
        assert_eq!(
            fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(fs::read_to_string(&profile)
        .unwrap()
        .starts_with("# Owner header\nversion: 1\n"));
    let before = fs::read(&profile).unwrap();
    for (arguments, message) in [
        (["config", "set", "omp.update.auto", "true"], "is locked"),
        (["config", "set", "view", "other"], "view must be"),
    ] {
        let output = run_cli(&rust, &home, &arguments);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        assert_eq!(fs::read(&profile).unwrap(), before);
    }
}

#[test]
fn config_edit_preserves_comments_and_rejects_invalid_failed_or_concurrent_edits() {
    let rust = native_binary();
    let original = "version: 1\n# Original comment\nrtk: false\n";
    let valid = "version: 1\n# User comment kept\nrtk: true\n";
    let (home, profile) = fixture(Some(original)).unwrap();
    let script = fixture_script(
        home.path(),
        "editor with space",
        "#!/bin/sh\n[ \"$1\" = 'two words' ] || exit 33\ncat \"$HOME/new.yml\" > \"$2\"\n",
    );
    let command = format!("'{}' 'two words'", script.display());
    let replacement = fixture_write(home.path(), "new.yml", valid);
    let edit = |binary: &std::ffi::OsString, editor: &str, workspace: bool| {
        let mut process = fixture_command(binary, &home);
        process
            .env("EDITOR", editor)
            .args(["config", "edit", "--json"]);
        if workspace {
            process.arg("--workspace");
        }
        process.output().unwrap()
    };
    let output = edit(&rust, &command, false);
    assert_success(&output);
    assert_eq!(fs::read_to_string(&profile).unwrap(), valid);
    assert_eq!(
        fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::write(&replacement, "version: 1\nrtk: bogus\n").unwrap();
    assert_eq!(edit(&rust, &command, false).status.code(), Some(1));
    assert_eq!(edit(&rust, "false", false).status.code(), Some(1));
    assert_eq!(fs::read_to_string(&profile).unwrap(), valid);
    let script = fixture_script(
        home.path(),
        "concurrent-editor",
        "#!/bin/sh\nprintf 'version: 1\\nrtk: false\\n' > \"$HOME/config/storm/storm.yml\"\n",
    );
    let raced = edit(&rust, script.to_str().unwrap(), false);
    assert!(String::from_utf8_lossy(&raced.stderr)
        .contains("configuration changed while the editor was open"));
    assert_eq!(
        fs::read_to_string(&profile).unwrap(),
        "version: 1\nrtk: false\n"
    );

    fs::write(&replacement, "rtk: true # workspace only\n").unwrap();
    let output = edit(&rust, &command, true);
    assert_success(&output);
    let after = fs::read_to_string(&profile).unwrap();
    assert!(after.starts_with("version: 1\nrtk: false\n"));
    assert!(after.contains("    rtk: true\n"));
}

#[test]
fn config_does_not_write_through_symlinked_profile_parents() {
    let rust = native_binary();
    let (home, _) = fixture(None).unwrap();
    let original = fixture_write(home.path(), "outside/storm.yml", "version: 1\n");
    fs::create_dir(home.path().join("config")).unwrap();
    symlink(
        home.path().join("outside"),
        home.path().join("config/storm"),
    )
    .unwrap();
    let result = run_cli(&rust, &home, &["config", "set", "rtk", "true"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("symlink"));
    assert_eq!(fs::read_to_string(original).unwrap(), "version: 1\n");
}
