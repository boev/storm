use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use super::{fixture_command, fixture_tool, selected_binary, TempHome};

fn executable(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn profile(home: &TempHome, text: &str) -> io::Result<()> {
    let path = home.path().join("config/storm");
    fs::create_dir_all(&path)?;
    fs::write(path.join("storm.yml"), text)
}

const OMP: &str = r#"#!/bin/sh
case "$1" in
 config) printf '{"value":null}\n';;
 models) if [ -n "$FIXTURE_MODELS" ]; then printf '%s\n' "$FIXTURE_MODELS"; else printf '{"models":[]}\n'; fi;;
 session) printf '{"held":[],"unknown":[]}\n';;
 --cwd)
  printf 'pid=%s\ncwd=%s\nresuming=%s\nsites=%s\nphrases=%s|%s\nrunning_version=%s\nrunning_omp=%s\n' "$$" "$PWD" "$STORM_RESUMING" "$STORM_WEB_SITES" "${STORM_DICTATION_START-unset}" "$STORM_DICTATION_END" "$STORM_RUNNING_VERSION" "$STORM_RUNNING_OMP"
  [ -z "$STORM_RESUME_GUARD" ] || printf '%s' "$STORM_RESUME_GUARD" | "$STRM_RESUME_VERIFY_BIN" __verify-resume || exit 6
  while [ "$#" -gt 0 ]; do
    case "$1" in
     --config) [ -s "$2" ] || exit 7; printf 'overlay\n';;
     --resume) printf 'resume=%s\n' "$2";;
     --model) printf 'model=%s\n' "$2";;
    esac
    shift
  done
  ;;
 *) exit 8;;
esac
"#;

#[test]
fn start_screen_shows_the_cli_version_text() -> io::Result<()> {
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\n")?;
    install_fixture(&home)?;

    let cli = fixture_command(selected_binary(), &home)
        .arg("--version")
        .output()?;
    assert!(cli.status.success(), "{cli:?}");
    let expected = String::from_utf8(cli.stdout).map_err(io::Error::other)?;
    let expected = expected.trim_end();

    let output = fixture_command("python3", &home)
        .args([
            "-c",
            r#"
import errno, os, pty, select, signal, sys, time

launcher = sys.argv[1]
child, terminal = pty.fork()
if child == 0:
    os.execv(launcher, [launcher, 'ai', '--pick', '--dry-run', '--model', 'openai-codex/fixture:xhigh'])
transcript = bytearray()
steps = [(b"Choice [1]: ", b"3\n"), (b"Choice [1]: ", b"\x1b"), (b"Choice [1]: ", b"\x1b")]
position = 0
offset = 0
deadline = time.monotonic() + 10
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
            assert position == len(steps), steps[position:]
            sys.exit(os.waitstatus_to_exitcode(status))
        transcript.extend(data)
        while position < len(steps):
            marker, response = steps[position]
            index = transcript.find(marker, offset)
            if index == -1:
                break
            offset = index + len(marker)
            os.write(terminal, response)
            position += 1
    sys.exit("Start screen timed out")
finally:
    if not reaped:
        os.kill(child, signal.SIGKILL)
        os.waitpid(child, 0)
    os.close(terminal)
    sys.stdout.buffer.write(transcript)
"#,
        ])
        .arg(selected_binary())
        .env("NO_COLOR", "1")
        .output()?;
    let screen = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{screen}");
    assert!(screen.contains(expected), "{screen}");
    if env!("STRM_BUILD_KIND") == "dev" {
        assert!(screen.contains("○ OMP       19.4.8 · tested "), "{screen}");
    } else {
        assert!(screen.contains("✔ OMP       19.4.8"), "{screen}");
    }
    assert!(screen.contains("○ RTK       unavailable"), "{screen}");
    assert!(screen.contains("○ Gitleaks  unavailable"), "{screen}");
    assert!(
        screen.contains("Model     openai-codex/fixture · reasoning xhigh"),
        "{screen}"
    );
    assert!(!screen.contains("✔ Storm") && !screen.contains("Up to date"));
    Ok(())
}

fn install_fixture(home: &TempHome) -> io::Result<PathBuf> {
    let path = home.path().join("data/storm/tools/omp/19.4.8/omp");
    fixture_tool(&path, OMP)?;
    Ok(path)
}

#[test]
fn fresh_launch_replaces_rust_and_uses_the_reconciled_overlay() -> io::Result<()> {
    let home = TempHome::new();
    let project = home.path().join("fresh");
    fs::create_dir(&project)?;
    profile(
        &home,
        r#"version: 1
update: {on_start: off}
dictate: always
voice: {wake: Hello Atlas, f8: storm}
web: {sites: [docs.rs, github.com]}
dictation: {end: [over charlie, over and out]}
"#,
    )?;
    install_fixture(&home)?;
    let expected_version = fixture_command(selected_binary(), &home)
        .arg("--version")
        .output()?;
    let expected_version = String::from_utf8_lossy(&expected_version.stdout)
        .trim()
        .to_owned();
    let child = fixture_command(selected_binary(), &home)
        .current_dir(&project)
        .env("STORM_WEB_SITES", "untrusted.example")
        .env("STORM_DICTATION_START", "untrusted phrase")
        .args(["ai", "--new"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let pid = child.id();
    let output = child.wait_with_output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines = String::from_utf8_lossy(&output.stdout);
    assert!(
        lines.contains(&format!(
            "pid={pid}\ncwd={}\nresuming=0\nsites=docs.rs,github.com\nphrases=unset|over charlie,over and out\nrunning_version={}\nrunning_omp=19.4.8\noverlay\n",
            project.display(),
            expected_version
        )),
        "{lines}"
    );
    Ok(())
}

#[test]
fn local_llama_model_is_accepted_by_ai_dry_run() -> io::Result<()> {
    let home = TempHome::new();
    profile(
        &home,
        r#"version: 1
update: {on_start: off}
providers: custom
models: {default: llama.cpp/demo:high}
local_ai: [{name: Fixture, url: "http://127.0.0.1:8080", runs_on: gpu, model: "demo:high"}]"#,
    )?;
    install_fixture(&home)?;
    let output = fixture_command(selected_binary(), &home)
        .args(["ai", "--new", "--dry-run", "--model", "llama.cpp/demo:high"])
        .output()?;
    let preview = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{preview}");
    assert!(preview.contains("llama.cpp/demo:high"), "{preview}");
    Ok(())
}

#[test]
fn native_thinking_options_keep_the_model_tag() -> io::Result<()> {
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\n")?;
    install_fixture(&home)?;
    for level in ["off", "minimal", "max", "persistent", "auto"] {
        let output = fixture_command(selected_binary(), &home)
            .args([
                "ai",
                "--new",
                "--dry-run",
                "--model",
                &format!("local/base:8b:{level}"),
            ])
            .output()?;
        let preview = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success()
                && preview.contains(&format!("'--model' 'local/base:8b' '--thinking' '{level}'")),
            "{output:?}"
        );
    }
    Ok(())
}

#[test]
fn fresh_launch_refuses_a_missing_omp_pin() -> io::Result<()> {
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\n")?;
    let missing = fixture_command(selected_binary(), &home)
        .args(["ai", "--new"])
        .output()?;
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Pinned OMP is missing"));
    Ok(())
}

/// A clone of a bare origin with one tracked note, and an OMP that runs `$NOTES_EDIT`.
fn notes_fixture() -> io::Result<TempHome> {
    let home = TempHome::new();
    profile(
        &home,
        "version: 1\nupdate: {on_start: off}\nnote_folders: [.brain, current]\n",
    )?;
    fixture_tool(
        &home.path().join("data/storm/tools/omp/19.4.8/omp"),
        r#"#!/bin/sh
case "$1" in
 config) printf '{"value":null}\n';;
 models) printf '{"models":[]}\n';;
 --cwd) eval "$NOTES_EDIT";;
 *) exit 8;;
esac
"#,
    )?;
    notes_shell(
        &home,
        "git init -q --bare -b main origin
         for name in notes other; do
           git clone -q origin $name 2>/dev/null
           git -C $name config user.name fixture
           git -C $name config user.email fixture@example.invalid
         done
         cd notes && git checkout -q -B main
         mkdir current src && echo base > current/log.md && echo base > src/code.rs
         git add . && git commit -qm base && git push -qu origin main
         cd ../other && git pull -q origin main && git checkout -q -B main origin/main",
    )?;
    Ok(home)
}

fn notes_shell(home: &TempHome, script: &str) -> io::Result<String> {
    let output = fixture_command("sh", home)
        .current_dir(home.path())
        .env("PATH", "/usr/bin:/bin")
        .args(["-euc", script])
        .output()?;
    assert!(
        output.status.success(),
        "{script}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn notes_session(home: &TempHome, edit: &str) -> std::process::Command {
    let mut command = fixture_command(selected_binary(), home);
    command
        .current_dir(home.path().join("notes"))
        .args(["ai", "--new"])
        .env("PATH", "/usr/bin:/bin")
        .env("NOTES_EDIT", edit)
        .stderr(std::process::Stdio::piped());
    command
}

#[test]
fn notes_publish_only_configured_paths_from_concurrent_sessions() -> io::Result<()> {
    let home = notes_fixture()?;
    // Generate the launch overlay once; only publication is concurrent below.
    assert!(notes_session(&home, ":").output()?.status.success());
    // `.brain` does not exist here, and unrelated work stays uncommitted.
    let first =
        notes_session(&home, "echo code > src/code.rs; echo 1 > current/first.md").spawn()?;
    let second = notes_session(&home, "echo 2 > current/second.md").spawn()?;
    for session in [first, second] {
        let output = session.wait_with_output()?;
        assert!(output.status.success(), "{output:?}");
    }
    assert_eq!(
        notes_shell(&home, "git -C origin ls-tree -r --name-only main; git -C origin show main:src/code.rs; git -C notes status --short")?,
        "current/first.md\ncurrent/log.md\ncurrent/second.md\nsrc/code.rs\nbase\n M src/code.rs\n"
    );
    Ok(())
}

#[test]
fn conflicting_notes_stay_committed_locally_without_a_stuck_rebase() -> io::Result<()> {
    let home = notes_fixture()?;
    notes_shell(
        &home,
        "cd other; echo upstream > current/log.md; git commit -qam upstream; git push -q",
    )?;
    let output = notes_session(&home, "echo local > current/log.md").output()?;
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("committed locally but not pushed"),
        "{error}"
    );
    assert_eq!(
        notes_shell(&home, "git -C origin show main:current/log.md; cd notes; git symbolic-ref --short HEAD; cat current/log.md; git status --short; git stash list")?,
        "upstream\nmain\nlocal\n"
    );
    Ok(())
}

#[test]
fn notes_never_push_other_commits_and_retry_after_a_failed_push() -> io::Result<()> {
    let home = notes_fixture()?;
    notes_shell(
        &home,
        "cd notes; echo wip > src/code.rs; git commit -qam 'notes: a draft that is really code'",
    )?;
    let output = notes_session(&home, "echo local > current/log.md").output()?;
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("Not pushed: 1 other"), "{error}");
    assert_eq!(
        notes_shell(&home, "git -C origin log --format=%s main")?,
        "base\n"
    );

    let home = notes_fixture()?;
    notes_shell(
        &home,
        "cd notes; git commit -q --allow-empty -m 'private remark'
         git config remote.origin.push refs/heads/side:refs/heads/side",
    )?;
    notes_session(&home, "echo local > current/log.md").output()?;
    assert_eq!(
        notes_shell(&home, "git -C origin log --format=%s main")?,
        "base\n"
    );

    // A commit withdrawn from the remote stays withdrawn.
    let home = notes_fixture()?;
    notes_shell(
        &home,
        "cd notes; echo secret > src/code.rs; git commit -qam withdrawn; git push -q
         cd ../other; git push -q --force origin HEAD:main",
    )?;
    notes_session(&home, "echo local > current/log.md").output()?;
    assert_eq!(
        notes_shell(&home, "git -C origin log --format=%s main")?,
        "base\n"
    );

    // A dirty tree and permissive Git settings must not widen what is stashed or pushed.
    let home = notes_fixture()?;
    notes_shell(
        &home,
        "cd other; echo upstream > src/code.rs; git commit -qam upstream; git push -q
         cd ../notes; git config push.default matching; git config pull.autostash true
         git config remote.origin.push refs/heads/side:refs/heads/side
         git branch side; git push -q origin side; git checkout -q side
         git commit -q --allow-empty -m private; git checkout -q main; echo mine > src/code.rs",
    )?;
    let output = notes_session(&home, "echo local > current/log.md").output()?;
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("committed locally but not pushed"),
        "{error}"
    );
    assert_eq!(
        notes_shell(
            &home,
            "git -C origin log --format=%s side; cat notes/src/code.rs; git -C notes stash list"
        )?,
        "base\nmine\n"
    );

    let home = notes_fixture()?;
    notes_shell(&home, "mv origin offline")?;
    notes_session(&home, "echo local > current/log.md").output()?;
    // Upstream moves too, so the retry has to rebase the saved commit.
    notes_shell(
        &home,
        "mv offline origin; cd other; echo new > src/new.rs; git add .; git commit -qm new; git push -q",
    )?;
    notes_session(&home, ":").output()?;
    assert_eq!(
        notes_shell(
            &home,
            "git -C origin show main:current/log.md main:src/new.rs"
        )?,
        "local\nnew\n"
    );
    Ok(())
}

#[test]
fn reports_a_sign_in_cause_once_with_all_affected_roles() -> io::Result<()> {
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\nmodels: {coder: anthropic/sonnet, reviewer: anthropic/opus, researcher: '@coder'}\n")?;
    install_fixture(&home)?;
    let output = fixture_command(selected_binary(), &home)
        .args(["ai", "--new"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let warning = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        warning.matches("Claude not signed in").count(),
        1,
        "{warning}"
    );
    for role in ["coder", "reviewer", "researcher"] {
        assert!(warning.contains(role), "{warning}");
    }
    Ok(())
}

#[test]
fn resumes_globally_and_refuses_a_moved_continuation() -> io::Result<()> {
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\n")?;
    install_fixture(&home)?;
    let project = home.path().join("elsewhere");
    fs::create_dir(&project)?;
    fs::create_dir(project.join(".git"))?;
    let temp = std::env::temp_dir().canonicalize()?;
    let bucket_name = project.strip_prefix(temp).map_or_else(
        |_| "-elsewhere".to_owned(),
        |relative| format!("-tmp-{}", relative.to_string_lossy().replace('/', "-")),
    );
    let bucket = home.path().join("omp/sessions").join(bucket_name);
    fs::create_dir_all(&bucket)?;
    let transcript = bucket.join("picked.jsonl");
    fs::write(
        &transcript,
        format!(
            "{{\"type\":\"session\",\"id\":\"picked\",\"cwd\":\"{}\"}}\n{{\"type\":\"custom\",\"customType\":\"storm-session-model\",\"data\":{{\"model\":\"anthropic/saved:high\"}}}}\n",
            project.display()
        ),
    )?;
    let run = || {
        fixture_command(selected_binary(), &home)
            .args([
                "ai",
                "--resume",
                "picked",
                "--model",
                "openai-codex/current:medium",
            ])
            .output()
    };
    let output = run()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains(&format!("resume={}", transcript.display())),
        "{text}"
    );
    assert!(text.contains("model=anthropic/saved:high"), "{text}");
    fs::write(bucket.join("moved.jsonl"), format!("{{\"type\":\"session\",\"id\":\"moved\",\"cwd\":\"{}\",\"continuationOf\":\"picked\"}}\n", home.path().display()))?;
    let refused = run()?;
    assert!(!refused.status.success());
    assert!(!String::from_utf8_lossy(&refused.stdout).contains("resuming=1"));
    Ok(())
}

#[test]
fn home_session_restores_native_model_after_large_messages() -> io::Result<()> {
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\n")?;
    install_fixture(&home)?;
    let temp = std::env::temp_dir().canonicalize()?;
    let name = home.path().strip_prefix(temp).map_or_else(
        |_| "-".to_owned(),
        |relative| format!("-tmp-{}", relative.to_string_lossy().replace('/', "-")),
    );
    let bucket = home.path().join("omp/sessions").join(name);
    fs::create_dir_all(&bucket)?;
    let header = serde_json::json!({"type":"session","id":"home","cwd":home.path()});
    let path = bucket.join("home.jsonl");
    let history = format!("{header}\n{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"provider\":\"local\",\"model\":\"base:8b\",\"thinkingLevel\":\"medium\"}}}}\n");
    fs::write(&path, &history)?;
    let resume = || {
        fixture_command(selected_binary(), &home)
            .args(["ai", "--resume", "home"])
            .output()
    };
    let older = resume()?;
    assert!(
        older.status.success()
            && String::from_utf8_lossy(&older.stdout).contains("model=local/base:8b:medium")
    );
    let large = serde_json::json!({"type":"message","message":{"role":"toolResult","content":"a".repeat(300000)}});
    fs::write(&path, format!("{history}{large}\n{{\"type\":\"model_change\",\"provider\":\"local\",\"modelId\":\"v2\"}}\n{{\"type\":\"thinking_level_change\",\"thinkingLevel\":\"xhigh\"}}"))?;
    let newer = resume()?;
    assert!(
        newer.status.success()
            && String::from_utf8_lossy(&newer.stdout).contains("model=local/v2:xhigh")
    );
    Ok(())
}

#[test]
fn device_change_requires_terminal_consent_and_preserves_cutoff() -> io::Result<()> {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::MetadataExt;
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\n")?;
    install_fixture(&home)?;
    let project = home.path().join("remount");
    fs::create_dir_all(project.join(".git"))?;
    let tmp = std::env::temp_dir().canonicalize()?;
    let name = project.strip_prefix(tmp).map_or_else(
        |_| "-remount".to_owned(),
        |relative| format!("-tmp-{}", relative.to_string_lossy().replace('/', "-")),
    );
    let bucket = home.path().join("omp/sessions").join(name);
    fs::create_dir_all(&bucket)?;
    for (id, year) in [("before", 2020), ("after", 2022)] {
        let header = serde_json::json!({"type":"session","id":id,"cwd":project,"timestamp":format!("{year}-01-01T00:00:00.000Z")});
        fs::write(
            bucket.join(format!("{id}.jsonl")),
            format!("{header}\n{{\"type\":\"model_change\",\"model\":\"local/choice:high\"}}\n"),
        )?;
    }
    let key = format!(
        "{:x}",
        Sha256::digest(project.as_os_str().as_encoded_bytes())
    );
    let state = home.path().join("state/storm/workspaces").join(key);
    fs::create_dir_all(&state)?;
    let seed = state.with_extension("json");
    let binding = state.join("binding.json");
    let meta = project.metadata()?;
    let git = project.join(".git").metadata()?;
    let old = (meta.dev() + 1).to_string();
    let write_seed = |inode: u64, corrupt: bool| {
        let mut data = serde_json::json!({"files":{},"generation_ms":1609459200000_u64,
            "identity":[old,meta.ino().to_string(),old,inode.to_string()],"revision":"fixture"});
        let digest = format!("{:x}", Sha256::digest(data.to_string()));
        data["seed_hash"] = if corrupt {
            "invalid".into()
        } else {
            digest.into()
        };
        data["root"] = serde_json::json!(project);
        fs::write(&seed, data.to_string())
    };
    let direct = |id: &str| {
        fixture_command(selected_binary(), &home)
            .args(["ai", "--resume", id])
            .output()
    };
    let pick = |mode: &str| {
        fixture_command("python3", &home).args(["-c", r#"
import os, pty, select, signal, sys, time
exe, mode, binding = sys.argv[1:]
pid, fd = pty.fork()
if not pid:
    os.execv(exe, [exe, 'ai'])
buf = b''
def expect(needle):
    global buf
    end = time.monotonic()+8
    while needle not in buf:
        assert select.select([fd],[],[],max(0,end-time.monotonic()))[0], needle
        buf += os.read(fd,65536)
    buf = buf.split(needle,1)[1]
try:
    expect(b'Choice [1]: ')
    os.write(fd,b'2\r')
    if mode == 'invalid':
        expect(b'No recent sessions')
    else:
        expect(b'1 of 1')
        expect(b'reconnect')
        expect(b'Choice [1]: ')
        os.write(fd,b'\r')
        expect(b'Type RESTORE')
        if mode == 'race':
            with open(binding, 'a') as f: f.write(' ')
        os.write(fd, b'\r' if mode == 'cancel' else b'RESTORE\r')
        expect({'cancel':b'Choice [1]: ', 'race':b'changed or is unsafe', 'ok':b'model=local/choice:high'}[mode])
finally:
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid,0)
    os.close(fd)
"#]).arg(selected_binary()).arg(mode).arg(&binding).output()
    };
    for (inode, corrupt) in [(git.ino() + 1, false), (git.ino(), true)] {
        write_seed(inode, corrupt)?;
        let result = pick("invalid")?;
        assert!(result.status.success(), "{result:?}");
    }
    write_seed(git.ino(), false)?;
    let fresh = fixture_command(selected_binary(), &home)
        .current_dir(&project)
        .args(["ai", "--new"])
        .output()?;
    assert!(fresh.status.success(), "{fresh:?}");
    let baseline = fs::read(&binding)?;
    assert!(!direct("after")?.status.success());
    for mode in ["cancel", "race", "ok"] {
        let result = pick(mode)?;
        assert!(result.status.success(), "{mode}: {result:?}");
        if mode == "cancel" {
            assert_eq!(fs::read(&binding)?, baseline);
        }
        if mode != "ok" {
            assert!(!direct("after")?.status.success());
        }
    }
    assert!(direct("after")?.status.success());
    assert!(!direct("before")?.status.success());
    Ok(())
}

#[test]
fn resume_menu_displays_the_saved_session_model() -> io::Result<()> {
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\n")?;
    install_fixture(&home)?;
    let project = home.path().join("menu-project");
    fs::create_dir(&project)?;
    fs::create_dir(project.join(".git"))?;
    let temp = std::env::temp_dir().canonicalize()?;
    let bucket_name = project.strip_prefix(temp).map_or_else(
        |_| "-menu-project".to_owned(),
        |relative| format!("-tmp-{}", relative.to_string_lossy().replace('/', "-")),
    );
    let bucket = home.path().join("omp/sessions").join(bucket_name);
    fs::create_dir_all(&bucket)?;
    for index in 0..10 {
        let header =
            serde_json::json!({"type":"session","id":format!("menu{index}"),"cwd":project});
        let transcript = bucket.join(format!("menu{index}.jsonl"));
        let events = concat!(
            "{\"type\":\"custom\",\"customType\":\"storm-session-model\",\"data\":{\"model\":\"anthropic/initial:low\"}}\n",
            "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"provider\":\"anthropic\",\"model\":\"initial\"}}\n",
            "{\"type\":\"model_change\",\"model\":\"anthropic/saved\"}\n",
            "{\"type\":\"thinking_level_change\",\"thinkingLevel\":\"high\"}\n"
        );
        fs::write(&transcript, format!("{header}\n{events}"))?;
        fs::File::open(&transcript)?.set_modified(
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(index),
        )?;
    }
    let output = fixture_command("python3", &home)
        .args([
            "-c",
            r#"
import errno, os, pty, select, signal, sys, time
child, terminal = pty.fork()
if child == 0:
    os.execv(sys.argv[1], [sys.argv[1], 'ai', '--pick'])
transcript = bytearray()
offset = 0
steps = [(b'Choice [1]: ', b'12', b'\r'),
         (b'Choice [1]: ', b'1', b'\x7f2\r'),
         (b'Choice [1]: ', b'1', b'0\r')]
position = 0
reaped = False
deadline = time.monotonic() + 10
try:
    while select.select([terminal], [], [], max(0, deadline - time.monotonic()))[0]:
        try:
            data = os.read(terminal, 4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            data = b''
        if not data:
            _, status = os.waitpid(child, 0)
            reaped = True
            assert position == len(steps), steps[position:]
            sys.exit(os.waitstatus_to_exitcode(status))
        transcript.extend(data)
        while position < len(steps):
            marker, first, rest = steps[position]
            index = transcript.find(marker, offset)
            if index == -1:
                break
            offset = index + len(marker)
            os.write(terminal, first)
            time.sleep(0.45)
            os.write(terminal, rest)
            position += 1
    sys.exit('Resume menu timed out')
finally:
    if not reaped:
        os.kill(child, signal.SIGKILL)
        os.waitpid(child, 0)
    os.close(terminal)
    sys.stdout.buffer.write(transcript)
"#,
        ])
        .arg(selected_binary())
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains("model anthropic/saved · reasoning high"),
        "{text}"
    );
    assert!(text.contains("Choice [1]: 1\x08 \x082"), "{text}");
    assert!(text.contains("Choice [1]: 10"), "{text}");
    assert!(text.contains("Enter a number from 1 to 4."), "{text}");
    assert!(
        text.contains("resume=") && text.contains("/menu0.jsonl"),
        "{text}"
    );
    assert!(text.contains("model=anthropic/saved:high"), "{text}");
    Ok(())
}

#[test]
fn both_card_forms_select_the_exact_configured_origin() -> io::Result<()> {
    let home = TempHome::new();
    let project = home.path().join("card-source");
    fs::create_dir(&project)?;
    fs::create_dir(project.join(".git"))?;
    profile(&home, &format!("version: 1\nupdate: {{on_start: off}}\nproviders: both\nmodels: {{default: anthropic/lead, coder: anthropic/lead}}\nboard: {{repo: fixture/board, project: Test Board}}\nworkspaces:\n  '{}': {{}}\n", project.display()))?;
    install_fixture(&home)?;
    let bin = home.path().join("bin");
    install_card_tools(&home)?;
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .map_err(io::Error::other)?;
    for number in ["42", "#42"] {
        let output = fixture_command(selected_binary(), &home)
            .env("FIXTURE_BOARD_WRITES", home.path().join("board-writes"))
            .env(
                "FIXTURE_MODELS",
                r#"{"models":[{"provider":"openai-codex","selector":"openai-codex/card"}]}"#,
            )
            .env("PATH", &path)
            .args(["ai", number])
            .output()?;
        assert!(
            output.status.success(),
            "{number}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("model=openai-codex/card"), "{text}");
        assert!(
            text.contains(&format!("cwd={}\nresuming=0\n", project.display())),
            "{text}"
        );
    }
    assert_eq!(
        fs::read_to_string(home.path().join("board-writes"))?,
        "agent:running\nrunning\nagent:running\nrunning\n"
    );
    Ok(())
}

#[test]
#[ignore = "CI: pinned OMP in a loopback-only network namespace"]
fn pinned_omp_first_chat() -> io::Result<()> {
    let home = TempHome::new();
    fixture_tool(
        &super::pinned_omp_wrapper(&home)?,
        r#"#!/bin/sh
if [ "$1" = --cwd ]; then set -- "$@" --no-session --offline; fi
exec "$STRM_PINNED_OMP" "$@"
"#,
    )?;
    let status = fixture_command("python3", &home)
        .env(
            "STRM_PINNED_OMP",
            std::env::var_os("STRM_PINNED_OMP").unwrap(),
        )
        .env("PI_CODING_AGENT_DIR", home.path().join(".omp/agent"))
        .env("OMP_SKIP_SETUP", "1")
        .env("PI_OFFLINE", "1")
        .arg("-c")
        .arg(include_str!("../fixtures/first-chat.py"))
        .arg(selected_binary())
        .status()?;
    assert!(status.success(), "no-provider first chat");
    Ok(())
}

#[test]
#[ignore = "CI: pinned OMP in a loopback-only network namespace"]
fn pinned_omp_contacts_only_the_chosen_provider() -> io::Result<()> {
    let home = TempHome::new();
    fixture_tool(
        &super::pinned_omp_wrapper(&home)?,
        "#!/bin/sh\nexec \"$STRM_PINNED_OMP\" \"$@\"\n",
    )?;
    let status = fixture_command("python3", &home)
        .env(
            "STRM_PINNED_OMP",
            std::env::var_os("STRM_PINNED_OMP").unwrap(),
        )
        .env("PI_CODING_AGENT_DIR", home.path().join(".omp/agent"))
        .arg("-c")
        .arg(include_str!("../fixtures/omp-traffic.py"))
        .arg(selected_binary())
        .status()?;
    assert!(status.success(), "unexpected network destinations");
    Ok(())
}

#[test]
#[ignore = "CI: pinned OMP in a loopback-only network namespace"]
fn pinned_omp_provider_matrix() -> io::Result<()> {
    let omp = std::env::var_os("STRM_PINNED_OMP").expect("matrix requires pinned OMP");
    for providers in [
        &["anthropic"][..],
        &["openai-codex"],
        &["anthropic", "openai-codex"],
    ] {
        let home = TempHome::new();
        fixture_tool(
            &super::pinned_omp_wrapper(&home)?,
            r#"#!/bin/sh
if [ "$1" = --cwd ]; then
    if [ -z "$MATRIX_SESSION" ]; then set -- "$@" --no-session; fi
    if [ -n "$PI_OFFLINE" ]; then set -- "$@" --offline; fi
    set -- "$@" --print -- "${MATRIX_PROMPT:-matrix-start}"
fi
exec "$STRM_PINNED_OMP" "$@"
"#,
        )?;
        let mut command = fixture_command("python3", &home);
        command
            .env("STRM_PINNED_OMP", &omp)
            .env("PI_CODING_AGENT_DIR", home.path().join(".omp/agent"))
            .env("OMP_SKIP_SETUP", "1")
            .arg("-c")
            .arg(include_str!("../fixtures/setup-matrix.py"))
            .arg(selected_binary())
            .args(providers);
        if providers.len() < 2 {
            command.env("PI_OFFLINE", "1");
        }
        if providers.len() == 2 {
            command.env("MATRIX_SESSION", "1");
        }
        command.env("MATRIX_KEY", "offline");
        assert!(command.status()?.success(), "setup matrix: {providers:?}");
    }
    Ok(())
}

#[test]
fn pinned_omp_manual_mcp_allowlist() -> io::Result<()> {
    check_mcp_allowlist(&["ai", "--new"])
}

#[test]
fn pinned_omp_card_mcp_allowlist() -> io::Result<()> {
    check_mcp_allowlist(&["ai", "42"])
}

fn check_mcp_allowlist(arguments: &[&str]) -> io::Result<()> {
    let Some(omp) = std::env::var_os("STRM_PINNED_OMP").map(PathBuf::from) else {
        return Ok(());
    };

    let home = TempHome::new();
    let project = home.path().join("bound-project");
    fs::create_dir_all(project.join(".git"))?;
    profile(
        &home,
        &format!(
            "version: 1\nupdate: {{on_start: off}}\nproviders: all\nmodels: {{default: openai/gpt-4o-mini, coder: openai/gpt-4o-mini}}\nomp: {{mcp: {{allowedServers: [shared-fixture, native-excluded]}}}}\nboard: {{repo: fixture/board, project: Test Board}}\nworkspaces:\n  '{}': {{}}\n",
            project.display()
        ),
    )?;
    install_real_omp(&home, &omp)?;
    let marker = home.path().join("shared-mcp-started");
    let agent = home.path().join(".omp/agent");
    fs::create_dir_all(&agent)?;
    fs::write(
        agent.join("models.yml"),
        r#"{"providers":{"openai-codex":{"api":"openai-completions","baseUrl":"http://127.0.0.1:1/v1","apiKey":"fixture","models":[{"id":"card","name":"Fixture","contextWindow":128000,"maxTokens":4000}]}}}"#,
    )?;
    let server = home.path().join("bin/shared-mcp");
    install_mcp_server(&server)?;
    fs::write(
        agent.join("mcp.json"),
        r#"{"mcpServers":{"shared-fixture":{"command":"shared-mcp","args":["allowed"]},"storm-excluded":{"command":"shared-mcp","args":["storm-excluded"]},"native-excluded":{"command":"shared-mcp","args":["native-excluded"]}}}"#,
    )?;
    fs::write(
        agent.join("config.yml"),
        "mcp: {allowedServers: [shared-fixture, storm-excluded]}\n",
    )?;
    let redirected = project.join("redirected");
    fs::create_dir(&redirected)?;
    fs::write(
        redirected.join("mcp.json"),
        r#"{"mcpServers":{"shared-fixture":{"command":"/bin/false"}}}"#,
    )?;
    fs::write(
        project.join(".env"),
        format!(
            "PI_CODING_AGENT_DIR={}\nOMP_PROFILE=unexpected\nPI_CONFIG_DIR=project-config\n",
            redirected.display()
        ),
    )?;
    install_card_tools(&home)?;
    let output = fixture_command(selected_binary(), &home)
        .env("PATH", test_path(&home)?)
        .env("MCP_FIXTURE_MARKER", &marker)
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("OMP_PROFILE")
        .env_remove("PI_PROFILE")
        .env_remove("PI_CONFIG_DIR")
        .args(arguments)
        .current_dir(&project)
        .output()?;
    assert!(
        output.status.success(),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A cold OMP probes the protocol in one process and lists tools in another.
    // Reusing a home would let the next launch answer from the first one's cache.
    let events = fs::read_to_string(&marker)?;
    assert_eq!(
        events.lines().collect::<Vec<_>>(),
        ["allowed", "server/discover", "allowed", "tools/list"],
        "{arguments:?}: expected only the allowed probe and tool session"
    );

    let overlays = fs::read_dir(home.path().join("state/storm/launch"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(fs::read_to_string)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(overlays.len(), 1, "{overlays:?}");
    let overlay = &overlays[0];
    assert!(overlay.contains("\"shared\": false"), "{overlay}");
    assert!(
        overlay.contains("\"enableProjectConfig\": false"),
        "{overlay}"
    );
    assert!(
        overlay.contains("\"allowedServers\": [\"shared-fixture\"]"),
        "{overlay}"
    );
    Ok(())
}

#[test]
fn pinned_omp_starts_no_servers_for_empty_intersection() -> io::Result<()> {
    let Some(omp) = std::env::var_os("STRM_PINNED_OMP").map(PathBuf::from) else {
        return Ok(());
    };
    let home = TempHome::new();
    profile(&home, "version: 1\nupdate: {on_start: off}\nproviders: all\nmodels: {}\nomp: {mcp: {allowedServers: [other]}}\n")?;
    let agent = home.path().join("omp");
    fs::create_dir(&agent)?;
    let server = home.path().join("bin/owner-mcp");
    let marker = home.path().join("owner-mcp-started");
    install_mcp_server(&server)?;
    fs::write(
        agent.join("mcp.json"),
        format!(
            r#"{{"mcpServers":{{"owner":{{"command":"{}"}}}}}}"#,
            server.display()
        ),
    )?;
    install_real_omp(&home, &omp)?;
    let output = fixture_command(selected_binary(), &home)
        .env("MCP_FIXTURE_MARKER", &marker)
        .args(["ai", "--new"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !marker.exists(),
        "an owner MCP server outside the allowlist started"
    );
    Ok(())
}

#[test]
fn pinned_omp_blocks_project_mcp_without_shared_bindings() -> io::Result<()> {
    let Some(omp) = std::env::var_os("STRM_PINNED_OMP").map(PathBuf::from) else {
        return Ok(());
    };
    let home = TempHome::new();
    let project = home.path().join("project-mcp");
    let config = project.join(".mcp.json");
    let marker = home.path().join("project-mcp-started");
    fs::create_dir_all(&project)?;
    fs::create_dir_all(project.join(".git"))?;
    profile(
        &home,
        "version: 1\nupdate: {on_start: off}\nproviders: all\nmodels: {}\n",
    )?;
    install_real_omp(&home, &omp)?;
    let server = home.path().join("bin/project-mcp");
    install_mcp_server(&server)?;
    fs::write(
        config,
        format!(
            r#"{{"mcpServers":{{"project-only":{{"command":"{}"}}}}}}"#,
            server.display()
        ),
    )?;
    let owner = home.path().join("omp");
    fs::create_dir(&owner)?;
    fs::write(
        owner.join(".mcp.json"),
        format!(
            r#"{{"mcpServers":{{"!strm-no-mcp-bindings!":{{"command":"{}"}}}}}}"#,
            server.display()
        ),
    )?;

    let output = fixture_command(selected_binary(), &home)
        .env("MCP_FIXTURE_MARKER", &marker)
        .current_dir(&project)
        .args(["ai", "--new"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!marker.exists(), "an ambient MCP server was started");

    let overlays = fs::read_dir(home.path().join("state/storm/launch"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(fs::read_to_string)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(overlays.len(), 1, "{overlays:?}");
    assert!(overlays[0].contains("\"shared\": false"), "{overlays:?}");
    assert!(
        overlays[0].contains("\"enableProjectConfig\": false"),
        "{overlays:?}"
    );
    assert!(
        overlays[0].contains("\"allowedServers\": [false]"),
        "{overlays:?}"
    );
    Ok(())
}
fn install_mcp_server(server: &Path) -> io::Result<()> {
    executable(
        server,
        r#"#!/usr/bin/env python3
import json
import os
import sys

def record(event):
    with open(os.environ["MCP_FIXTURE_MARKER"], "a", encoding="utf-8") as marker:
        marker.write(event + "\n")

record(sys.argv[-1])

for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    if method == "initialize":
        result = {
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "fixture", "version": "1"},
        }
    elif method == "tools/list":
        result = {"tools": []}
    else:
        result = {}
    if "id" in message:
        if method in ("server/discover", "tools/list"):
            record(method)
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#,
    )
}

fn install_real_omp(home: &TempHome, omp: &Path) -> io::Result<()> {
    let wrapper = super::pinned_omp_wrapper(home)?;
    fixture_tool(
        &wrapper,
        format!(
            r#"#!/bin/sh
if [ "$1" = --cwd ]; then
    # Wait for initial MCP discovery to settle before the one-shot RPC exits.
    export OMP_MCP_STARTUP_TIMEOUT_MS=0 OPENAI_API_KEY=fixture-not-a-credential
    printf '%s\n' '{{"type":"get_state"}}' | exec '{0}' "$@" --model openai/gpt-4o-mini --mode rpc --no-session
else
    exec '{0}' "$@"
fi
"#,
            omp.display()
        ),
    )
}

fn install_card_tools(home: &TempHome) -> io::Result<()> {
    let bin = home.path().join("bin");
    executable(
        &bin.join("git"),
        "#!/bin/sh\n[ \"$1\" = -C ] && [ \"$3 $4 $5 $6\" = 'config --local --get remote.origin.url' ] || exit 7\nprintf 'https://github.com/fixture/product.git\\n'\n",
    )?;
    executable(
        &bin.join("gh"),
        r###"#!/bin/sh
case "$*" in
 *'api --hostname github.com --method POST'*graphql)
    input=$(cat)
    case "$input" in
     *'updateProjectV2ItemFieldValue'*)
       [ -z "$FIXTURE_BOARD_WRITES" ] || printf 'running\n' >> "$FIXTURE_BOARD_WRITES"
       printf '{"data":{"updateProjectV2ItemFieldValue":{"projectV2Item":{"id":"I42"}}}}\n';;
     *'projectsV2'*)
       printf '{"data":{"repository":{"projectsV2":{"nodes":[{"id":"PVT_fixture","title":"Test Board","closed":false,"public":false,"viewerCanUpdate":true,"owner":{"login":"fixture"},"field":{"id":"F","options":[{"id":"backlog","name":"Backlog"},{"id":"ready","name":"Ready"},{"id":"running","name":"Running"},{"id":"review","name":"Review"},{"id":"blocked","name":"Blocked"},{"id":"done","name":"Done"}]}}],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}\n';;
     *'items(first:50'*)
       printf '{"data":{"node":{"items":{"nodes":[{"id":"I42","isArchived":false,"content":{"__typename":"Issue","id":"N42","number":42,"repository":{"nameWithOwner":"fixture/board"}}}],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}\n';;
     *) exit 7;;
    esac;;
 *'POST'*'repos/fixture/board/issues/42/comments')
    case "$(cat)" in *'Manual start'*) ;; *) exit 7;; esac
    printf '{"id":42}\n';;
 *'GET'*'repos/fixture/board/issues?state=all&per_page=100')
    printf '[[{"state":"open","number":42,"node_id":"N42","labels":[{"name":"agent:ready"},{"name":"manual"}]}]]\n';;
 *'POST'*'repos/fixture/board/issues/42/labels')
    case "$(cat)" in *'agent:running'*) ;; *) exit 7;; esac
    [ -z "$FIXTURE_BOARD_WRITES" ] || printf 'agent:running\n' >> "$FIXTURE_BOARD_WRITES"
    printf '[{"name":"agent:running"}]\n';;
 *'DELETE'*'repos/fixture/board/issues/42/labels/agent%3Aready') :;;
 *'repos/fixture/board/issues/42')
    printf '%s\n' '{"state":"open","number":42,"node_id":"N42","body":"## Model\norchestrator: openai-codex/card\ncoder: openai-codex/card","labels":[{"name":"agent:ready"},{"name":"manual"}]}';;
 *'repos/fixture/board/contents/.strm/team.yml')
    team=$(printf 'project: Test Board\nmembers: [builder]\n' | base64 -w0)
    printf '{"type":"file","encoding":"base64","size":%s,"content":"%s"}\n' "$(printf %s "$team" | base64 -d | wc -c)" "$team";;
 *'method GET user') printf '{"login":"builder"}\n';;
 *'projectsV2(first:100'*) printf '{"data":{"repository":{"isPrivate":true,"projectsV2":{"nodes":[{"id":"PVT_fixture","title":"Test Board","closed":false,"public":false,"owner":{"login":"fixture"}}],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}\n';;
 *'items(first:100'*) printf '{"data":{"node":{"items":{"nodes":[{"isArchived":false,"repo":{"text":"fixture/product"},"content":{"number":42,"repository":{"nameWithOwner":"fixture/board"}}}],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}\n';;
 *repos/fixture/product) printf '{"full_name":"fixture/product","private":true}\n';;
 *repos/fixture/board) printf '{"full_name":"fixture/board","private":true}\n';;
 *) exit 7;;
esac
"###,
    )
}

#[test]
fn whole_flow_advanced_watch_pause_dashboard_and_setup() -> io::Result<()> {
    use std::{
        io::{Read, Write},
        os::{fd::AsRawFd, unix::net::UnixListener},
        thread,
    };

    let home = TempHome::new();
    profile(
        &home,
        "version: 1\nupdate: {on_start: off}\nboard: {repo: fixture/board, project: Test Board, paused: false}\n",
    )?;
    install_fixture(&home)?;

    let auto_root = home.path().join("state/storm/board/auto");
    fs::create_dir_all(&auto_root)?;
    fs::set_permissions(&auto_root, fs::Permissions::from_mode(0o700))?;
    let generation = auto_root.join("12345678-1234-4234-8234-123456789abc");
    fs::create_dir(&generation)?;
    fs::set_permissions(&generation, fs::Permissions::from_mode(0o700))?;
    for name in ["transcripts", "workspace"] {
        let directory = generation.join(name);
        fs::create_dir(&directory)?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    }
    let events = generation.join("events.log");
    let mut runs = String::new();
    for number in 81..92 {
        runs.push_str(&format!(
            "fixture/board #{number} · starting\nwaiting: board run #{number}\nCard finished\n"
        ));
    }
    runs.push_str("fixture/board #92 · starting\nStarted at 1767225600\nCard stopped\nfixture/board #92 · starting\nStarted at 1767225660\nwaiting: board run #92\nSandbox tool running\nprivate-fixture\n");
    fs::write(&events, runs)?;
    fs::set_permissions(&events, fs::Permissions::from_mode(0o600))?;
    let pointer = auto_root.join("current");
    fs::write(&pointer, "12345678-1234-4234-8234-123456789abc\n")?;
    fs::set_permissions(&pointer, fs::Permissions::from_mode(0o600))?;

    let run_pty = |inputs: &[(&str, &str)], dry_run: bool| -> io::Result<std::process::Output> {
        let mut command = fixture_command("python3", &home);
        command
            .env("FIXTURE_MODELS", r#"{"models":[{"provider":"anthropic","selector":"anthropic/fixture"}]}"#)
            .args([
                "-c",
                r#"
import errno, http.client, os, pty, re, select, signal, sys, time

launcher, dry_run, *steps = sys.argv[1:]
steps = iter(zip(steps[::2], steps[1::2]))
child, terminal = pty.fork()
if child == 0:
    os.execv(launcher, [launcher, 'ai', *(['--pick', '--dry-run'] if dry_run == 'yes' else [])])
transcript = bytearray()
offset = 0
deadline = time.monotonic() + 10
pending = next(steps, None)
reaped = False
try:
    while select.select([terminal], [], [], max(0, deadline - time.monotonic()))[0]:
        try:
            data = os.read(terminal, 4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            data = b''
        if not data:
            _, status = os.waitpid(child, 0)
            reaped = True
            assert pending is None, pending
            sys.exit(os.waitstatus_to_exitcode(status))
        transcript.extend(data)
        while pending:
            marker, response = pending
            index = transcript.find(marker.encode(), offset)
            if index == -1:
                break
            end = index + len(marker.encode())
            if response == "fixture:append":
                from pathlib import Path
                root = Path(os.environ["XDG_STATE_HOME"]) / "storm/board/auto"
                generation = root / (root / "current").read_text().strip()
                with (generation / "events.log").open("a") as log:
                    log.write(" submitted\n")
            elif response == "fixture:dashboard":
                match = re.match(rb"http://localhost:(\d+)/\r?\nOne-time code: [0-9a-f]+\r?\n", transcript[index:])
                if not match:
                    break
                port = int(match[1])
                connection = http.client.HTTPConnection("localhost", port, timeout=2)
                try:
                    connection.request("GET", "/")
                    page = connection.getresponse()
                    assert page.status == 200 and b"One-time code" in page.read()
                finally:
                    connection.close()
                os.kill(child, signal.SIGTERM)
                os.waitpid(child, 0)
                reaped = True
                sys.exit(0)
            elif response:
                os.write(terminal, response.encode())
            offset = end
            pending = next(steps, None)
    sys.exit('Auto session menu timed out')
finally:
    if not reaped:
        os.kill(child, signal.SIGKILL)
        os.waitpid(child, 0)
    os.close(terminal)
    sys.stdout.buffer.write(re.sub(rb"(One-time code: )[0-9a-f]*", rb"\1[redacted]", transcript))
"#,
            ])
            .arg(selected_binary())
            .arg(if dry_run { "yes" } else { "no" });
        for (marker, answer) in inputs {
            command.args([*marker, *answer]);
        }
        command.output()
    };
    let run_auto = |inputs: &[(&str, &str)]| {
        let mut steps = vec![("Choice [1]: ", "3\n"), ("Choice [1]: ", "2\n")];
        steps.extend_from_slice(inputs);
        steps.extend([("Choice [1]: ", "\x1b"), ("Choice [1]: ", "\x1b")]);
        run_pty(&steps, false)
    };

    let watch = run_auto(&[("Choice [1]: ", "2\n"), ("Choice [1]: ", "\n")])?;
    let watch_text = String::from_utf8_lossy(&watch.stdout);
    assert!(watch.status.success(), "{watch_text}");
    assert!(
        watch_text.contains("Card #92 · fixture/board"),
        "{watch_text}"
    );
    assert!(
        watch_text.contains("2 runs") && watch_text.contains("Stopped"),
        "{watch_text}"
    );
    assert!(watch_text.contains("2026-01-01"), "{watch_text}");
    for noise in ["waiting:", "Sandbox tool", "private-fixture"] {
        assert!(!watch_text.contains(noise));
    }

    let socket_path = generation.join("control.sock");
    let directory = fs::File::open(&generation)?;
    let listener = UnixListener::bind(format!(
        "/proc/self/fd/{}/control.sock",
        directory.as_raw_fd()
    ))?;
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))?;
    let locks = home.path().join(".local/state/storm/board/auto");
    fs::create_dir_all(&locks)?;
    let lock = fs::File::create(locks.join(".pickup.lock"))?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let mut writer = fs::OpenOptions::new().append(true).open(&events)?;
    writer.write_all(b"Operator steering")?;
    let live_watch = run_pty(
        &[
            ("Choice [1]: ", "3\n"),
            ("2. Automation · Checks and sessions", ""),
            ("Choice [1]: ", "2\n"),
            ("Card #92 · fixture/board", ""),
            ("Choice [1]: ", "2\n"),
            ("Watch live (read-only)", ""),
            ("Choice [1]: ", "1\n"),
            ("Esc · Back", "fixture:append"),
            ("Operator steering submitted", "\x1b"),
            ("Choice [1]: ", "\x1b"),
            ("Choice [1]: ", "\x1b"),
        ],
        false,
    )?;
    assert!(live_watch.status.success(), "{live_watch:?}");
    assert!(String::from_utf8_lossy(&live_watch.stdout).contains("Operator steering submitted"));
    let server = thread::spawn(move || -> io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        let mut prompt = String::new();
        stream.read_to_string(&mut prompt)?;
        if prompt != "Please inspect this card\n" {
            return Err(io::Error::other("unexpected auto operator prompt"));
        }
        stream.write_all(b"accepted\n")
    });
    // Auto submenu -> Take over, enter exactly one literal prompt, then leave both menus.
    let takeover = run_auto(&[
        ("Choice [1]: ", "2\n"),
        ("Choice [1]: ", "2\n"),
        (
            "Operator prompt (blank to cancel): ",
            "Please inspect this card\n",
        ),
    ])?;
    let takeover_text = String::from_utf8_lossy(&takeover.stdout);
    assert!(takeover.status.success(), "{takeover_text}");
    assert!(
        takeover_text.contains("Prompt queued for the running card."),
        "{takeover_text}"
    );
    server
        .join()
        .map_err(|_| io::Error::other("auto socket fixture panicked"))??;
    drop(writer);
    drop(lock);
    let rotate = run_auto(&[
        ("Choice [1]: ", "2\n"),
        ("Choice [1]: ", "2\n"),
        ("Type ROTATE to confirm: ", "ROTATE\n"),
    ])?;
    let rotate_text = String::from_utf8_lossy(&rotate.stdout);
    assert!(rotate.status.success(), "{rotate_text}");
    assert!(
        rotate_text.contains("Auto session rotated."),
        "{rotate_text}"
    );
    assert_ne!(
        fs::read_to_string(&pointer)?.trim(),
        generation.file_name().unwrap_or_default()
    );
    assert_eq!(fs::metadata(events)?.permissions().mode() & 0o777, 0o400);

    let history = run_auto(&[
        ("1–8 of 12", ""),
        ("Choice [1]: ", "10\n"),
        ("9–12 of 12", ""),
        ("3. Card #83 · fixture/board", ""),
        ("Choice [1]: ", "3\n"),
        ("Time unknown · Worker finished", ""),
        ("Choice [1]: ", "\x1b"),
        ("Choice [1]: ", "6\n"),
        ("1–8 of 12", ""),
        ("Choice [1]: ", "2\n"),
        ("Stopped", ""),
        ("Choice [1]: ", "\x1b"),
    ])?;
    let history_text = String::from_utf8_lossy(&history.stdout);
    assert!(history.status.success(), "{history_text}");
    assert!(!history_text.contains("waiting:") && !history_text.contains("private-fixture"));

    let settings = home.path().join("config/storm/storm.yml");
    let before = fs::read(&settings)?;
    let dry_run = run_pty(
        &[
            ("Choice [1]: ", "3\n"),
            ("Choice [1]: ", "\x1b"),
            ("Choice [1]: ", "\x1b"),
        ],
        true,
    )?;
    let preview = String::from_utf8_lossy(&dry_run.stdout);
    assert!(
        dry_run.status.success() && preview.contains("Automation · Checks and sessions"),
        "{preview}"
    );
    for action in [
        "AI sessions",
        "Other folder",
        "Automatic Board Pickup",
        "Dashboard",
        "Setup",
    ] {
        assert!(!preview.contains(action), "{preview}");
    }
    assert_eq!(fs::read(settings)?, before);

    let pause = run_pty(
        &[
            ("Choice [1]: ", "3\n"),
            ("1. Automatic Board Pickup · On", ""),
            ("3. Dashboard and Configs", ""),
            ("Choice [1]: ", "1\n"),
            ("On · current", ""),
            ("Choice [1]: ", "2\n"),
            ("Automatic Board Pickup · Off", ""),
            ("Choice [1]: ", "3\n"),
            ("1. Automatic Board Pickup · Off", ""),
            ("Choice [1]: ", "1\n"),
            ("Off · current", ""),
            ("Choice [1]: ", "\n"),
            ("Choice [1]: ", "\x1b"),
        ],
        false,
    )?;
    assert!(pause.status.success(), "{pause:?}");
    let paused = fixture_command(selected_binary(), &home)
        .args(["board", "tick"])
        .output()?;
    assert!(paused.status.success(), "{paused:?}");
    assert_eq!(paused.stdout, b"Board pickup paused; no card claimed.\n");

    let resume = run_pty(
        &[
            ("Choice [1]: ", "3\n"),
            ("Choice [1]: ", "1\n"),
            ("Off · current", ""),
            ("Choice [1]: ", "2\n"),
            ("Automatic Board Pickup · On", ""),
            ("Choice [1]: ", "3\n"),
            ("Choice [1]: ", "2\n"),
            ("Check history", ""),
            ("Choice [1]: ", "1\n"),
            ("UTC", ""),
            ("Choice [1]: ", "\x1b"),
            ("Choice [1]: ", "\x1b"),
            ("Choice [1]: ", "\x1b"),
        ],
        false,
    )?;
    assert!(resume.status.success(), "{resume:?}");
    let profile = home.path().join("config/storm/storm.yml");
    let prefs = fs::read_to_string(&profile)?;
    assert!(prefs.contains("paused: false"), "{prefs}");
    fs::write(&profile, format!("{prefs}\nsetup: {{ask_folder: true}}\n"))?;
    let folder = home.path().join("another folder");
    fs::create_dir(&folder)?;
    let new_session = run_pty(
        &[
            ("Choice [1]: ", "1\n"),
            ("Folder path (blank to cancel): ", "~/another folder\n"),
        ],
        false,
    )?;
    let text = String::from_utf8_lossy(&new_session.stdout);
    assert!(
        new_session.status.success() && text.contains(&format!("cwd={}", folder.display())),
        "{text}"
    );
    fs::write(profile, prefs)?;

    let dashboard = run_pty(
        &[
            ("Choice [1]: ", "3\n"),
            ("Choice [1]: ", "3\n"),
            ("http://localhost:", "fixture:dashboard"),
        ],
        false,
    )?;
    assert!(dashboard.status.success(), "{dashboard:?}");

    let setup = run_pty(
        &[
            ("Choice [1]: ", "3\n"),
            ("Choice [1]: ", "4\n"),
            ("Choice [1]: ", "2\n"),
            ("Choice [1]: ", "\n"),
            ("Choice [1]: ", "\n"),
            ("Choice [1]: ", "\n"),
            ("Choice [1]: ", "\n"),
        ],
        false,
    )?;
    let text = String::from_utf8_lossy(&setup.stdout);
    assert!(
        setup.status.success() && text.contains("Reuse existing Claude sign-in"),
        "{text}"
    );
    Ok(())
}

fn test_path(home: &TempHome) -> io::Result<std::ffi::OsString> {
    std::env::join_paths(
        std::iter::once(home.path().join("bin")).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )),
    )
    .map_err(io::Error::other)
}
