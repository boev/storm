use super::{fixture_command, fixture_tool, TempHome};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

fn run(binary: &std::ffi::OsStr, home: &TempHome, args: &[&str]) -> io::Result<Output> {
    fixture_command(binary, home).args(args).output()
}
fn run_with_input(
    binary: &std::ffi::OsStr,
    home: &TempHome,
    args: &[&str],
    input: &str,
) -> io::Result<Output> {
    let mut child = fixture_command(binary, home)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("setup stdin is unavailable"))?
        .write_all(input.as_bytes())?;
    child.wait_with_output()
}

fn assert_success(output: &Output, args: &[&str]) {
    assert!(
        output.status.success(),
        "{args:?} failed with status {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn install_live_omp(home: &TempHome) -> io::Result<PathBuf> {
    install_mock_omp(home, true)
}

fn install_mock_omp(home: &TempHome, authenticated: bool) -> io::Result<PathBuf> {
    install_mock_omp_catalog(home, authenticated, false, true)
}

fn install_mock_omp_with_anthropic(home: &TempHome, authenticated: bool) -> io::Result<PathBuf> {
    install_mock_omp_catalog(home, authenticated, true, true)
}

fn install_empty_catalog_omp(home: &TempHome) -> io::Result<PathBuf> {
    install_mock_omp_catalog(home, false, false, false)
}

fn install_mock_omp_catalog(
    home: &TempHome,
    authenticated: bool,
    include_anthropic: bool,
    include_catalog_models: bool,
) -> io::Result<PathBuf> {
    let folder = home.path().join("data/storm/tools/omp/19.4.8");
    let log = home.path().join("omp-calls.log");
    let binary = folder.join("omp");
    if authenticated {
        fs::write(
            home.path().join("omp-auth-state"),
            b"synthetic authenticated model",
        )?;
    }
    let openai_model = r#"{"provider":"openai-codex","selector":"openai-codex/test","name":"Fixture Model","deprecated":false,"capabilities":{"reasoning":"strong"},"role_fit":{"default":"strong","coder":"strong","reviewer":"good","researcher":"good","advisor":"good"}}"#;
    let local_model = r#"{"provider":"local","selector":"local/model:8b","name":"Local Fixture","costClass":"free","deprecated":false,"role_fit":{"default":"good"}}"#;
    let openai_catalog = format!(r#"{{"models":[{openai_model}]}}"#);
    let all_catalog = if !include_catalog_models {
        r#"{"models":[]}"#.to_owned()
    } else {
        let mut models = vec![openai_model];
        if include_anthropic {
            models.extend([
                r#"{"provider":"anthropic","selector":"anthropic/test","name":"Claude Fixture","deprecated":false,"role_fit":{"default":"good"}}"#,
                r#"{"provider":"anthropic","selector":"anthropic/claude-opus-5-6"}"#,
                r#"{"provider":"anthropic","selector":"anthropic/claude-sonnet-5-6"}"#,
            ]);
        }
        models.push(local_model);
        format!(r#"{{"models":[{}]}}"#, models.join(","))
    };
    fixture_tool(
        &binary,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{}'
case "$*" in
  'models --json --no-extensions')
    if [ -f "$HOME/omp-auth-state" ]; then printf '%s\n' '{openai_catalog}'; else echo '{{"models":[]}}'; fi ;;
  'models --json --no-extensions --kind all')
    if [ -f "$HOME/native-login" ]; then printf '%s\n' '{openai_catalog}'; else printf '%s\n' '{all_catalog}'; fi ;;
  'login') touch "$HOME/native-login" "$HOME/omp-auth-state" ;;
  'login openai-codex') touch "$HOME/omp-auth-state" ;;
  'config get '*' --json') echo '{{"value":null}}' ;;
  *) exit 1 ;;
esac
"#,
            log.display(),
        ),
    )?;
    Ok(log)
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
}

#[test]
fn claude_group_requires_both_models_and_preserves_other_roles() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let args = ["setup", "plan", "--json", "--want", "group:claude-5-6"];
    install_live_omp(&home)?;
    let missing = run(&binary, &home, &args)?;
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Missing current model"));

    install_mock_omp_with_anthropic(&home, true)?;
    let profile = home.path().join("config/storm/storm.yml");
    fs::create_dir_all(profile.parent().unwrap())?;
    for reviewer in ["", "reviewer-b: anthropic/test", "reviewer-b: '@reviewer'"] {
        fs::write(&profile, format!("version: 1\nmodels: {{{reviewer}}}\n"))?;
        let unsafe_plan = run(&binary, &home, &args)?;
        assert!(!unsafe_plan.status.success());
        assert!(String::from_utf8_lossy(&unsafe_plan.stderr).contains("reviewer-b"));
    }
    fs::write(&profile, "version: 1\nproviders: both\nmodels: {coder: openai-codex/test, reviewer-b: openai/test}\n")?;
    let disabled = run(&binary, &home, &args)?;
    assert!(!disabled.status.success());
    assert!(String::from_utf8_lossy(&disabled.stderr).contains("reviewer-b"));
    let original = "version: 1\nproviders: both\nmodels: {default: openai-codex/test, coder: openai-codex/test, reviewer-b: openai-codex/test}\n";
    fs::write(&profile, original)?;
    let planned = run(&binary, &home, &args)?;
    assert_success(&planned, &args);
    let plan: serde_json::Value = serde_json::from_slice(&planned.stdout)?;
    assert_eq!(fs::read_to_string(&profile)?, original);
    assert_eq!(plan["steps"], serde_json::json!([]));
    assert_eq!(plan["config"]["omp"]["advisor"]["enabled"], false);
    let roles = &plan["config"]["models"];
    for role in ["reviewer", "advisor"] {
        assert_eq!(roles[role], "anthropic/claude-opus-5-6:high");
    }
    assert_eq!(roles["researcher"], "anthropic/claude-sonnet-5-6:high");
    for role in ["coder", "reviewer-b"] {
        assert_eq!(roles[role], "openai-codex/test");
    }
    Ok(())
}

#[test]
fn setup_yes_uses_safe_defaults_and_rerun_keeps_config_unchanged() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_live_omp(&home)?;

    let first = run(&binary, &home, &["setup", "--yes"])?;
    assert_success(&first, &["setup", "--yes"]);
    let config = home.path().join("config/storm/storm.yml");
    let saved = read(&config)?;
    let second = run(&binary, &home, &["setup", "--yes"])?;
    assert_success(&second, &["setup", "--yes"]);
    assert_eq!(
        read(&config)?,
        saved,
        "a setup rerun must not rewrite config"
    );

    let calls = fs::read_to_string(calls)?;
    assert!(!calls.lines().any(|line| line.starts_with("login ")));
    assert!(!calls.lines().any(|line| line.starts_with("auth ")));
    Ok(())
}

#[test]
fn interactive_setup_reuses_models_and_sets_explicit_reasoning() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_live_omp(&home)?;

    let setup = run_with_input(&binary, &home, &["setup"], "2\n2\n6\n1\n1\ny\n")?;
    assert_success(&setup, &["setup"]);
    let prompts = String::from_utf8_lossy(&setup.stderr);
    assert!(
        prompts.contains("Reuse existing ChatGPT sign-in"),
        "{prompts}"
    );
    assert!(prompts.contains("Reasoning level"), "{prompts}");
    let profile = fs::read_to_string(home.path().join("config/storm/storm.yml"))?;
    assert!(profile.contains("openai-codex/test:high"), "{profile}");

    let calls = fs::read_to_string(calls)?;
    assert!(!calls.lines().any(|line| line.starts_with("login ")));
    assert!(!calls.lines().any(|line| line.starts_with("auth ")));
    Ok(())
}

#[test]
fn interactive_setup_only_offers_catalog_supported_login_and_waits_for_approval() -> io::Result<()>
{
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_mock_omp(&home, false)?;

    let setup = run_with_input(&binary, &home, &["setup"], "2\n1\n1\n1\nn\n")?;
    assert_success(&setup, &["setup"]);
    let prompts = String::from_utf8_lossy(&setup.stderr);
    assert!(
        prompts.contains("Sign in to ChatGPT with OMP browser sign-in"),
        "{prompts}"
    );
    for unsupported in ["Claude", "Google", "OpenRouter"] {
        assert!(!prompts.contains(unsupported), "{prompts}");
    }
    assert!(!fs::read_to_string(calls)?
        .lines()
        .any(|line| line.starts_with("login ")));
    assert!(!home.path().join("config/storm/storm.yml").exists());
    Ok(())
}

#[test]
fn interactive_setup_uses_omp_login_after_approval_and_corrects_choice_numbers() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_mock_omp(&home, false)?;

    let setup = run_with_input(&binary, &home, &["setup"], "5\n2\n2\n6\n1\n1\ny\n")?;
    assert_success(&setup, &["setup"]);
    let prompts = String::from_utf8_lossy(&setup.stderr);
    assert!(prompts.contains("Enter a number from 1 to 2."), "{prompts}");
    assert!(
        prompts.contains("Sign in to ChatGPT with OMP browser sign-in"),
        "{prompts}"
    );

    let calls = fs::read_to_string(calls)?;
    assert!(calls.lines().any(|line| line == "login openai-codex"));
    assert!(!calls.lines().any(|line| line.starts_with("auth import")));
    assert!(home.path().join("config/storm/storm.yml").exists());
    Ok(())
}

#[test]
fn interactive_setup_explains_omp_login_when_the_catalog_is_empty() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_empty_catalog_omp(&home)?;

    let setup = run(&binary, &home, &["setup"])?;
    assert_success(&setup, &["setup"]);
    let prompts = String::from_utf8_lossy(&setup.stderr);
    assert!(
        prompts.contains(
            "OMP has no available models. Start `strm ai`, use OMP's `/login` and `/model` commands, then run `strm setup` again."
        ),
        "{prompts}"
    );
    assert!(!fs::read_to_string(calls)?
        .lines()
        .any(|line| line.starts_with("login ")));
    assert!(home.path().join("config/storm/storm.yml").exists());
    Ok(())
}

#[test]
fn native_login_requires_consent_and_refreshes_the_model_picker() -> io::Result<()> {
    let home = TempHome::new();
    let calls = install_empty_catalog_omp(&home)?;
    let output = fixture_command("python3", &home)
        .args([
            "-c",
            r#"
import os, pty, select, signal, sys, time
pid, terminal = pty.fork()
if pid == 0:
    os.execv(sys.argv[1], [sys.argv[1], 'setup'])
def expect(label):
    deadline = time.monotonic() + 10
    screen = b''
    while select.select([terminal], [], [], max(0, deadline - time.monotonic()))[0]:
        screen += os.read(terminal, 8192)
        if label in screen:
            return screen
    raise AssertionError(label)
try:
    for answer in (b'\n', b'y\n'):
        assert b'Sign in to another provider with OMP' in expect(b'Choice [1]: ')
        assert not os.path.exists(os.path.expanduser('~/native-login'))
        os.write(terminal, b'2\n')
        expect(b'[y/N]: ')
        os.write(terminal, answer)
    assert b'Reuse existing ChatGPT sign-in' in expect(b'Choice [1]: ')
    os.write(terminal, b'2\n')
    assert b'Fixture Model' in expect(b'Choice [1]: ')
finally:
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
    os.close(terminal)
"#,
        ])
        .arg(super::selected_binary())
        .output()?;
    assert_success(&output, &["setup"]);
    assert_eq!(
        fs::read_to_string(calls)?
            .lines()
            .filter(|line| *line == "login")
            .count(),
        1
    );
    assert!(!home.path().join("config/storm/storm.yml").exists());
    Ok(())
}

#[test]
fn setup_plan_rejects_unlisted_providers_and_keeps_colon_model_tags() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    install_live_omp(&home)?;

    for (want, expected) in [
        ("provider:google", "listed by `strm models`"),
        (
            "provider:openai-codex=api_key",
            "supported OMP sign-in method",
        ),
    ] {
        let output = run(&binary, &home, &["setup", "plan", "--want", want])?;
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let list = run(&binary, &home, &["models"])?;
    let list = String::from_utf8_lossy(&list.stdout);
    assert!(list.contains("local/model:8b  [Local candidate · endpoint unverified]"));
    let catalog = run(&binary, &home, &["models", "--json"])?;
    let catalog: serde_json::Value = serde_json::from_slice(&catalog.stdout)?;
    let local = catalog["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["selector"] == "local/model:8b")
        .unwrap();
    assert_eq!(local["family"], "local-candidate");
    assert_eq!(local["cost_class"], "unknown");

    let tagged = run(
        &binary,
        &home,
        &[
            "setup",
            "plan",
            "--json",
            "--want",
            "model:default=local/model:8b:high",
        ],
    )?;
    assert_success(&tagged, &["setup", "plan", "--json"]);
    assert!(String::from_utf8_lossy(&tagged.stdout).contains("local/model:8b:high"));
    Ok(())
}

#[test]
fn setup_plan_rejects_saved_voice_defaults_without_changing_preferences() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    install_live_omp(&home)?;
    let profile = home.path().join("config/storm/storm.yml");
    fs::create_dir_all(profile.parent().expect("profile parent"))?;
    let original = "version: 1\nrtk: true\n";
    fs::write(&profile, original)?;

    let planned = run(
        &binary,
        &home,
        &["setup", "plan", "--json", "--want", "set:dictate=always"],
    )?;
    assert!(!planned.status.success());
    assert!(String::from_utf8_lossy(&planned.stderr).contains("/heystorm"));
    assert_eq!(fs::read_to_string(&profile)?, original);
    Ok(())
}

#[test]
fn setup_plan_applies_live_model_choice_and_undo_restores_config() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_live_omp(&home)?;

    let planned = run(
        &binary,
        &home,
        &[
            "setup",
            "plan",
            "--json",
            "--want",
            "model:default=openai-codex/test",
        ],
    )?;
    assert_success(&planned, &["setup", "plan", "--json"]);
    let plan = home.path().join("approved-plan.json");
    fs::write(&plan, planned.stdout)?;
    let plan = plan.to_str().expect("temporary path is UTF-8");
    let applied = run(&binary, &home, &["setup", "apply", plan, "--yes"])?;
    assert_success(&applied, &["setup", "apply", "--yes"]);
    let config = fs::read_to_string(home.path().join("config/storm/storm.yml"))?;
    assert!(config.contains("openai-codex/test"));

    let undone = run(&binary, &home, &["setup", "undo"])?;
    assert_success(&undone, &["setup", "undo"]);
    assert!(!home.path().join("config/storm/storm.yml").exists());

    let calls = fs::read_to_string(calls)?;
    assert!(calls
        .lines()
        .any(|line| line == "models --json --no-extensions --kind all"));
    assert!(!calls.lines().any(|line| line.starts_with("login ")));
    Ok(())
}

#[test]
fn stale_setup_apply_and_undo_preserve_later_profile_bytes() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_live_omp(&home)?;
    let profile = home.path().join("config/storm/storm.yml");
    fs::create_dir_all(profile.parent().expect("profile parent"))?;
    let initial = b"version: 1\nupdate: {on_start: off}\n";
    let later = b"version: 1\n# owner edit\nupdate: {on_start: off}\n";
    fs::write(&profile, initial)?;
    let plan = || {
        run(
            &binary,
            &home,
            &["setup", "plan", "--want", "model:default=openai-codex/test"],
        )
    };
    assert_success(&plan()?, &["setup", "plan"]);
    fs::write(&profile, later)?;
    let stale = run(&binary, &home, &["setup", "apply", "--yes"])?;
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("changed since planning"));
    assert_eq!(fs::read(&profile)?, later);
    assert_success(&plan()?, &["setup", "plan"]);
    assert_success(
        &run(&binary, &home, &["setup", "apply", "--yes"])?,
        &["setup", "apply"],
    );
    fs::write(&profile, initial)?;
    let undo = run(&binary, &home, &["setup", "undo"])?;
    assert!(!undo.status.success());
    assert!(String::from_utf8_lossy(&undo.stderr).contains("undo did not overwrite them"));
    assert_eq!(fs::read(&profile)?, initial);
    assert_success(&plan()?, &["setup", "plan"]);
    assert_success(
        &run(&binary, &home, &["setup", "apply", "--yes"])?,
        &["setup", "apply"],
    );
    assert!(fs::read_to_string(&profile)?.contains("openai-codex/test"));
    assert_success(
        &run(&binary, &home, &["setup", "undo"])?,
        &["setup", "undo"],
    );
    assert_eq!(fs::read(&profile)?, initial);
    assert!(!fs::read_to_string(calls)?.contains("login "));
    Ok(())
}

#[test]
fn malformed_plan_cannot_start_a_provider_action() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_mock_omp_with_anthropic(&home, true)?;
    let planned = run(
        &binary,
        &home,
        &["setup", "plan", "--json", "--want", "provider:anthropic"],
    )?;
    assert_success(&planned, &["setup", "plan"]);
    let original = String::from_utf8_lossy(&planned.stdout);
    let path = home.path().join("unreviewable-plan.json");
    let path_arg = path
        .to_str()
        .ok_or_else(|| io::Error::other("non-UTF-8 test path"))?;
    for (modified, diagnostic) in [
        (
            original.replacen('{', "{\"status\":\"No changes\",", 1),
            "unexpected or missing fields",
        ),
        (
            original.replacen("\"steps\": [", "\"steps\": [{\"action\":\"unknown\"}, ", 1),
            "configuration or actions changed",
        ),
    ] {
        assert_ne!(modified, original);
        fs::write(&path, modified)?;
        let refused = run(&binary, &home, &["setup", "apply", path_arg, "--yes"])?;
        assert!(!refused.status.success());
        assert!(String::from_utf8_lossy(&refused.stderr).contains(diagnostic));
    }
    assert!(!home.path().join("config/storm/storm.yml").exists());
    assert!(!fs::read_to_string(calls)?
        .lines()
        .any(|line| line.starts_with("login ")));
    Ok(())
}

#[test]
fn doctor_reports_broken_config_and_generated_overlay() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let setup = run(&binary, &home, &["setup", "--yes"])?;
    assert_success(&setup, &["setup", "--yes"]);

    let config = home.path().join("config/storm/storm.yml");
    fs::write(&config, "models: [\n")?;
    let overlay_dir = home.path().join("state/storm/omp-overlay");
    let overlay = fs::read_dir(overlay_dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .expect("setup should create its generated OMP overlay");
    fs::write(overlay, "{ broken overlay\n")?;

    let doctor = run(&binary, &home, &["doctor"])?;
    assert!(
        !doctor.status.success(),
        "doctor should fail on broken configuration"
    );
    let report = String::from_utf8_lossy(&doctor.stdout);
    assert!(report.to_ascii_lowercase().contains("config"), "{report}");
    assert!(report.to_ascii_lowercase().contains("overlay"), "{report}");
    assert!(report.contains("OMP overlay (damaged)"), "{report}");
    Ok(())
}

#[test]
fn setup_help_and_first_run_wizard_explain_safe_defaults_without_theme_prompt() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let help = run(&binary, &home, &["setup", "--help"])?;
    assert_success(&help, &["setup", "--help"]);
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("safe first-run defaults"));
    assert!(help.contains("reviewed plan"));
    assert!(help.contains("Provider sign-ins"));

    install_live_omp(&home)?;
    let wizard = run(&binary, &home, &["setup"])?;
    assert_success(&wizard, &["setup"]);
    assert!(
        !String::from_utf8_lossy(&wizard.stderr).contains("Theme"),
        "the wizard should not ask a one-option theme question"
    );
    Ok(())
}

#[test]
fn doctor_distinguishes_missing_and_stale_overlays_and_preserves_old_artifacts() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    install_live_omp(&home)?;
    let setup = run(&binary, &home, &["setup", "--yes"])?;
    assert_success(&setup, &["setup", "--yes"]);
    let overlay_dir = home.path().join("state/storm/omp-overlay");
    fs::remove_dir_all(&overlay_dir)?;
    let missing = run(&binary, &home, &["doctor", "--json"])?;
    assert!(String::from_utf8_lossy(&missing.stdout).contains("OMP overlay (missing)"));

    let setup = run(&binary, &home, &["setup", "--yes"])?;
    assert_success(&setup, &["setup", "--yes"]);
    let old_contents = b"{\"old\":true}\n";
    let old_path = overlay_dir.join(format!("{:x}.json", Sha256::digest(old_contents)));
    fs::write(&old_path, old_contents)?;
    let prior_theme =
        overlay_dir.join(format!("{:x}.omp-theme.json", Sha256::digest(old_contents)));
    fs::write(prior_theme, old_contents)?;
    let current = run(&binary, &home, &["doctor", "--json"])?;
    assert!(String::from_utf8_lossy(&current.stdout).contains("\"name\": \"OMP overlay\""));

    let profile = home.path().join("config/storm/storm.yml");
    fs::write(&profile, "version: 1\nmodels: {coder: openai-codex/old}\n")?;
    let stale = run(&binary, &home, &["doctor"])?;
    let report = String::from_utf8_lossy(&stale.stdout);
    assert!(
        report.contains("stale (rebuilt at next launch)"),
        "{report}"
    );
    assert!(!report.contains("damaged"), "{report}");

    let css = fs::read_dir(&overlay_dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|extension| extension == "css"))
        .expect("setup should create its generated CSS artifact");
    fs::remove_file(&css)?;
    let partial = run(&binary, &home, &["doctor", "--json"])?;
    assert!(String::from_utf8_lossy(&partial.stdout).contains("stale (rebuilt at next launch)"));
    let set = ["config", "set", "models.coder", "openai-codex/test:high"];
    assert_success(&run(&binary, &home, &set)?, &set);
    let current = run(&binary, &home, &["doctor", "--json"])?;
    let current = String::from_utf8_lossy(&current.stdout);
    assert!(current.contains("\"name\": \"OMP overlay\""), "{current}");
    assert!(!current.contains("stale"), "{current}");
    assert!(css.exists());
    assert!(old_path.exists(), "repair must preserve prior overlays");
    let generated = fs::read_dir(&overlay_dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| fs::read_to_string(path).is_ok_and(|s| s.contains("openai-codex/test:high")))
        .expect("config set should generate the selected model immediately");
    fs::write(&generated, b"{}")?;
    let damaged = run(&binary, &home, &["doctor"])?;
    assert!(String::from_utf8_lossy(&damaged.stdout).contains("OMP overlay (damaged)"));
    let refused = run(&binary, &home, &set)?;
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Settings saved"));
    assert_eq!(fs::read(generated)?, b"{}");
    Ok(())
}

#[test]
fn partial_apply_is_reported_without_overlay_regeneration_and_undo_details() -> io::Result<()> {
    let home = TempHome::new();
    let binary = super::selected_binary();
    let calls = install_mock_omp_with_anthropic(&home, true)?;
    let planned = run(
        &binary,
        &home,
        &[
            "setup",
            "plan",
            "--json",
            "--want",
            "provider:openai-codex",
            "--want",
            "provider:anthropic",
        ],
    )?;
    assert_success(&planned, &["setup", "plan"]);
    let path = home.path().join("partial-plan.json");
    fs::write(&path, planned.stdout)?;
    let path = path
        .to_str()
        .ok_or_else(|| io::Error::other("non-UTF-8 test path"))?;
    let applied = run(&binary, &home, &["setup", "apply", path, "--yes"])?;
    assert!(!applied.status.success());
    let report = String::from_utf8_lossy(&applied.stdout);
    assert!(report.contains("partial apply"), "{report}");
    assert!(report.contains("failure"), "{report}");
    assert!(report.contains("recovery"), "{report}");
    assert!(report.contains("already_signed_in"), "{report}");
    assert!(
        report.contains("Provider sign-in did not finish"),
        "{report}"
    );
    assert!(!home.path().join("config/storm/storm.yml").exists());
    let history = fs::read_to_string(&calls)?;
    assert!(!history.lines().any(|line| line.starts_with("config get ")));
    let retry = run(&binary, &home, &["setup", "apply", path, "--yes"])?;
    assert!(!retry.status.success());
    assert!(String::from_utf8_lossy(&retry.stderr).contains("incomplete setup"));
    assert_eq!(fs::read_to_string(calls)?, history);

    let undone = run(&binary, &home, &["setup", "undo"])?;
    assert_success(&undone, &["setup", "undo"]);
    assert!(String::from_utf8_lossy(&undone.stdout).contains("cannot_reverse"));
    Ok(())
}
