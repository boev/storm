use super::{fixture_command, selected_binary, TempHome};
use std::{env, fs, io, path::Path};

const SETTINGS: &str = r#"# Keep this note
version: 1
update: {on_start: off}
providers: both
models: {default: openai-codex/coder, orchestrator: openai-codex/coder, reviewer: anthropic/reviewer}
board: {repo: example/repo, project: Example}
local_ai: [{name: Demo, url: "http://127.0.0.1:9", runs_on: gpu, model: demo}]
"#;

fn browser() -> Option<String> {
    env::var("STRM_BROWSER").ok().or_else(|| {
        [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "brave-browser",
        ]
        .map(|name| format!("/usr/bin/{name}"))
        .into_iter()
        .find(|path| Path::new(path).exists())
    })
}

fn run(flow: &str) -> io::Result<()> {
    let Some(browser) = browser() else {
        if env::var("STRM_REQUIRE_BROWSER").as_deref() == Ok("1") {
            return Err(io::Error::other("The dashboard flows require a browser"));
        }
        eprintln!("SKIP: no Chromium browser; set STRM_BROWSER to run the dashboard flows");
        return Ok(());
    };
    let home = TempHome::new();
    super::dash::install_model_catalog(&home)?;
    fs::create_dir_all(home.path().join("config/storm"))?;
    fs::write(home.path().join("config/storm/storm.yml"), SETTINGS)?;
    let output = fixture_command("node", &home)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/browser.mjs"))
        .arg(flow)
        .arg(selected_binary())
        .arg(browser)
        .output()?;
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn settings_changed_in_the_browser_reach_the_file_the_cli_and_the_next_start() -> io::Result<()> {
    run("settings")
}

#[test]
fn models_changed_in_the_browser_are_used_by_the_next_chat() -> io::Result<()> {
    run("models")
}

#[test]
fn the_dashboard_opens_on_a_busy_port_twice_and_after_a_restart() -> io::Result<()> {
    run("starting")
}

#[test]
fn a_local_model_is_followed_live_until_it_stops() -> io::Result<()> {
    run("local-model")
}
