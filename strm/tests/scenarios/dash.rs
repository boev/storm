use super::{fixture_command, run_cli, TempHome};
use std::{
    ffi::OsString,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    process::{Child, Stdio},
    time::Duration,
};
use strm::core::yaml::{self, Value};

struct Dashboard(Child);

impl Drop for Dashboard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(port: u16, method: &str, path: &str, headers: &str, body: &str) -> io::Result<String> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(socket, "{method} {path} HTTP/1.1\r\n{headers}\r\n{body}")?;
    let mut response = String::new();
    socket.read_to_string(&mut response)?;
    Ok(response)
}

fn header<'a>(response: &'a str, name: &str) -> &'a str {
    response
        .split("\r\n")
        .filter_map(|line| line.split_once(": "))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map_or("", |(_, value)| value)
}

fn status(response: &str) -> u16 {
    response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_default()
}

fn start_dashboard(
    binary: &OsString,
    home: &TempHome,
) -> io::Result<(Dashboard, u16, String, String)> {
    let mut child = Dashboard(
        fixture_command(binary, home)
            .env(
                "PATH",
                format!("{}/bin:/usr/bin:/bin", home.path().display()),
            )
            .args(["dash", "--port", "0"])
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut link = String::new();
    let mut output = BufReader::new(
        child
            .0
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing dashboard output"))?,
    );
    output.read_line(&mut link)?;
    let origin = link
        .trim_end()
        .strip_suffix('/')
        .ok_or_else(|| io::Error::other("missing dashboard root"))?;
    let mut code = String::new();
    output.read_line(&mut code)?;
    let token = code
        .trim_end()
        .strip_prefix("One-time code: ")
        .ok_or_else(|| io::Error::other("missing one-time code"))?;
    let port = origin
        .strip_prefix("http://localhost:")
        .ok_or_else(|| io::Error::other("not localhost"))?
        .parse()
        .map_err(io::Error::other)?;
    Ok((child, port, origin.into(), token.into()))
}

fn post(port: u16, path: &str, headers: &str, origin: &str, body: &str) -> io::Result<String> {
    request(
        port, "POST", path,
        &format!("{headers}Origin: {origin}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", body.len()),
        body,
    )
}

#[test]
fn dashboard_user_save_preserves_unedited_raw_settings() -> io::Result<()> {
    dashboard_preserves_raw_settings("user")
}

#[test]
fn dashboard_workspace_save_preserves_unedited_raw_settings() -> io::Result<()> {
    dashboard_preserves_raw_settings("workspace")
}

fn dashboard_preserves_raw_settings(scope: &str) -> io::Result<()> {
    let home = TempHome::new();
    let dashboard_path = home.path().join("config/storm/storm.yml");
    let root = home.path().canonicalize()?;
    let root = root.display();
    let prefs = |user, workspace| {
        format!(
        "version: 1\nproviders: {user}\nupdate: {{source: '~/checked-source', on_start: off}}\n\
         omp: {{modelRoles: legacy-user, task: {{fixture: \"a\\u2028b\"}}}}\n\
         workspaces:\n  \"{root}\":\n    providers: {workspace}\n    omp: {{modelRoles: {{coder: openai-codex/example}}}}\n  /another/workspace: {{omp: {{modelRoles: untouched-scalar}}}}\n"
    )
    };
    fs::create_dir_all(home.path().join("config/storm"))?;
    fs::write(&dashboard_path, prefs("all", "both"))?;
    let binary = OsString::from(env!("CARGO_BIN_EXE_strm"));
    let (_dashboard, port, origin, token) = start_dashboard(&binary, &home)?;
    let host = format!("Host: localhost:{port}\r\n");
    let login = post(port, "/auth", &host, &origin, &format!("token={token}"))?;
    assert_eq!(status(&login), 204);
    let page = header(&login, "Location");
    let cookie = header(&login, "Set-Cookie")
        .split(';')
        .next()
        .unwrap_or_default();
    let auth = format!("{host}Cookie: {cookie}\r\n");
    let index = request(port, "GET", page, &auth, "")?;
    assert_eq!(status(&index), 200);
    let csrf = index
        .split("name=\"csrf-token\" content=\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .ok_or_else(|| io::Error::other("missing CSRF meta"))?;
    let response = post(
        port,
        &format!("{page}api/config"),
        &auth,
        &origin,
        &format!("key=providers&value=openai&scope={scope}&csrf={csrf}"),
    )?;
    assert_eq!(status(&response), 200);
    let expected = if scope == "user" {
        prefs("openai", "both")
    } else {
        prefs("all", "openai")
    };
    let parse = |text: &str| yaml::parse(text).map_err(|error| io::Error::other(error.to_string()));
    assert_eq!(
        parse(&fs::read_to_string(&dashboard_path)?)?,
        parse(&expected)?
    );
    let saved = fs::read(&dashboard_path)?;
    let change = |key, value| {
        post(
            port,
            &format!("{page}api/config"),
            &auth,
            &origin,
            &format!("key={key}&value={value}&scope={scope}&csrf={csrf}"),
        )
    };
    if scope == "workspace" {
        assert_eq!(status(&change("models", "%7B%7D")?), 400);
        assert_eq!(fs::read(&dashboard_path)?, saved);
    }
    let marker = ["github", "pat", "fixture-only"].join("_");
    let hidden = if scope == "user" {
        expected.replace(
            "modelRoles: legacy-user",
            &format!("modelRoles: {{coder: openai-codex/{marker}}}"),
        )
    } else {
        expected.replace(
            "coder: openai-codex/example",
            &format!("coder: openai-codex/{marker}"),
        )
    };
    fs::write(&dashboard_path, &hidden)?;
    let denied = change("models", "%7Bcoder%3A%20openai-codex%2Freplacement%7D")?;
    assert_eq!(status(&denied), 400);
    assert!(denied.contains("Sensitive settings cannot be edited"));
    assert_eq!(fs::read_to_string(&dashboard_path)?, hidden);

    // Flow and block nesting have separate parse budgets. Saving a valid mixed
    // representation must not replace it with an unreadable block document.
    let mut deep = expected.replace("task: {fixture: \"a\\u2028b\"}", "task: {}");
    deep = deep.replace(
        "omp: {modelRoles: legacy-user, task: {}}\n",
        "omp:\n  modelRoles: legacy-user\n  task:\n",
    );
    let tail = deep.split_off(
        deep.find("workspaces:")
            .ok_or_else(|| io::Error::other("missing workspace fixture"))?,
    );
    for level in 2..256 {
        deep.push_str(&format!("{:width$}layer:\n", "", width = level * 2));
    }
    deep.push_str(&format!("{:width$}end: {{x: {{y: 1}}}}\n", "", width = 512));
    deep.push_str(&tail);
    parse(&deep)?;
    fs::write(&dashboard_path, &deep)?;
    assert_eq!(status(&change("providers", "all")?), 400);
    assert_eq!(fs::read_to_string(&dashboard_path)?, deep);
    Ok(())
}

#[test]
fn loopback_config_matches_cli_and_keeps_wiki_private() -> Result<(), Box<dyn std::error::Error>> {
    let home = TempHome::new();
    let oracle = TempHome::new();
    let binary = OsString::from(env!("CARGO_BIN_EXE_strm"));
    let dashboard_path = home.path().join("config/storm/storm.yml");
    let oracle_path = oracle.path().join("config/storm/storm.yml");
    let before = "version: 1\nmodels: {default: openai-codex/example}\nboard: {paused: true, required_checks: [{repo: example/repo, cwd: '', argv: [check, fixture-private-argument]}]}\nupdate: {on_start: off}\n";
    for path in [&dashboard_path, &oracle_path] {
        fs::create_dir_all(
            path.parent()
                .ok_or_else(|| io::Error::other("profile needs parent"))?,
        )?;
        fs::write(path, before)?;
    }
    let (_dashboard, port, origin, token) = start_dashboard(&binary, &home)?;
    let origin = origin.as_str();
    let local = format!("Host: localhost:{port}\r\n");
    let landing = request(port, "GET", "/", &local, "")?;
    assert_eq!(status(&landing), 200);
    assert!(!landing.contains(&token) && !landing.contains("/private/"));
    assert_eq!(
        status(&request(port, "GET", "/api/state", &local, "")?),
        401
    );
    let foreign_host = request(port, "GET", "/", "Host: example.invalid\r\n", "")?;
    assert_eq!(status(&foreign_host), 403);
    let form = |path: &str, headers: &str, origin: &str, body: &str| {
        post(port, path, headers, origin, body)
    };
    let login = format!("token={token}");
    for framing in [
        format!("Content-Length: +{}\r\n", login.len()),
        format!(
            "Content-Length: {}\r\nContent-Length: {}\r\n",
            login.len(),
            login.len()
        ),
        format!(
            "Content-Length: {}\r\nTransfer-Encoding: chunked\r\n",
            login.len()
        ),
    ] {
        let headers = format!("{local}Origin: {origin}\r\nContent-Type: application/x-www-form-urlencoded\r\n{framing}");
        assert_eq!(
            status(&request(port, "POST", "/auth", &headers, &login)?),
            400
        );
    }
    assert_eq!(
        status(&form("/auth", &local, "https://example.invalid", &login)?),
        403
    );
    assert_eq!(status(&form("/auth", &local, origin, "token=wrong")?), 401);
    let session = form("/auth", &local, origin, &login)?;
    assert_eq!(status(&session), 204);
    assert_eq!(status(&form("/auth", &local, origin, &login)?), 401);
    let page = header(&session, "Location");
    let cookie = header(&session, "Set-Cookie");
    assert!(page.starts_with("/private/") && page.ends_with('/'));
    assert!(cookie.contains("; HttpOnly") && cookie.contains("; SameSite=Strict"));
    assert!(cookie.contains(&format!("; Path={page}")));
    let cookie = cookie
        .split(';')
        .next()
        .ok_or_else(|| io::Error::other("missing session cookie"))?;
    let auth = format!("{local}Cookie: {cookie}\r\n");
    let state_path = format!("{page}api/state");
    let resume = format!("{page}session");
    assert_eq!(status(&request(port, "GET", &resume, &local, "")?), 401);
    assert_eq!(status(&request(port, "GET", &resume, &auth, "")?), 204);
    assert_eq!(status(&request(port, "GET", "/session", &auth, "")?), 401);
    assert_eq!(status(&request(port, "GET", &state_path, &local, "")?), 401);
    let index = request(port, "GET", page, &auth, "")?;
    assert_eq!(status(&index), 200);
    assert!(header(&index, "Content-Security-Policy").contains("frame-ancestors 'none'"));
    let csrf = index
        .split("name=\"csrf-token\" content=\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .ok_or_else(|| io::Error::other("missing CSRF meta"))?;
    let settings_path = format!("{page}api/config");
    let change = |key: &str, value: &str, scope: &str, csrf: &str| {
        form(
            &settings_path,
            &auth,
            origin,
            &format!("key={key}&value={value}&scope={scope}&csrf={csrf}"),
        )
    };
    assert_eq!(status(&change("view", "detailed", "user", "wrong")?), 403);
    assert_eq!(
        status(&change("voice.wake", "Hello", "workspace", csrf)?),
        400
    );
    assert_eq!(
        status(&change("voice.close", "Hey%20Storm", "user", csrf)?),
        400
    );
    assert_eq!(
        status(&change("update.on_start", "sometimes", "user", csrf)?),
        400
    );
    assert_eq!(
        status(&change("omp.startup.checkUpdate", "true", "user", csrf)?),
        400
    );
    assert_eq!(
        status(&change("board.paused", "false", "workspace", csrf)?),
        400
    );
    assert_eq!(
        status(&change("omp.apiKey", "fixture-only", "user", csrf)?),
        400
    );
    assert_eq!(
        status(&change("board.required_checks", "%5B%5D", "user", csrf)?),
        400
    );
    assert_eq!(fs::read_to_string(&dashboard_path)?, before);
    let script_path = format!("{page}app.js");
    assert_eq!(
        status(&request(port, "GET", &script_path, &local, "")?),
        401
    );
    assert_eq!(status(&request(port, "GET", &script_path, &auth, "")?), 200);
    assert_eq!(status(&change("view", "detailed", "user", csrf)?), 200);
    let cli = run_cli(&binary, &oracle, &["config", "set", "view", "detailed"]);
    assert!(cli.status.success());
    assert_eq!(fs::read(&dashboard_path)?, fs::read(&oracle_path)?);
    assert_eq!(
        status(&change("providers", "both", "workspace", csrf)?),
        200
    );
    let state = request(port, "GET", &state_path, &auth, "")?;
    assert_eq!(status(&state), 200);
    assert!(!state.contains("fixture-private-argument"));
    let payload = state
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::other("missing response body"))?
        .1;
    let Value::Mapping(state) =
        yaml::parse(payload).map_err(|error| io::Error::other(error.to_string()))?
    else {
        return Err(io::Error::other("invalid state response").into());
    };
    let Some(Value::Mapping(config)) = state.get("configuration") else {
        return Err(io::Error::other("missing configuration").into());
    };
    let Some(Value::Sequence(settings)) = config.get("settings") else {
        return Err(io::Error::other("missing settings").into());
    };
    let row = |name: &str| {
        settings
            .iter()
            .filter_map(|entry| match entry {
                Value::Mapping(row) => Some(row),
                _ => None,
            })
            .find(|row| matches!(row.get("key"), Some(Value::String(key)) if key == name))
    };
    assert_eq!(
        row("update.on_start").and_then(|item| item.get("value")),
        Some(&Value::String("off".into()))
    );
    let wake = row("voice.wake").ok_or_else(|| io::Error::other("missing wake phrase"))?;
    assert_eq!(wake.get("value"), Some(&Value::String("Hey Storm".into())));
    assert_eq!(wake.get("workspace"), Some(&Value::Bool(false)));
    assert_eq!(
        status(&change("voice.close", "End%20message", "user", csrf)?),
        200
    );
    let install = format!("{page}api/voice-install");
    let body = format!("model=base&bytes=147951465&csrf={csrf}");
    assert_eq!(status(&form(&install, &local, origin, &body)?), 401);
    assert_eq!(
        status(&form(
            &install,
            &auth,
            origin,
            "model=base&bytes=1&csrf=wrong"
        )?),
        403
    );
    assert!(form(&install, &auth, origin, &body)?.contains("Check the selected voice model"));
    for (key, value) in [
        ("voice.f8", "storm"),
        ("voice.model", "base"),
        ("voice.language", "auto"),
        ("voice.microphone", "alsa_input.usb-1"),
    ] {
        assert_eq!(status(&change(key, value, "workspace", csrf)?), 400);
        assert_eq!(status(&change(key, value, "user", csrf)?), 200);
    }
    assert!(form(&install, &auth, origin, &body)?.contains("Check the selected voice model"));
    let voice = run_cli(&binary, &home, &["config", "--json"]);
    assert!(voice.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&voice.stdout)?["effective"]["voice"],
        serde_json::json!({"wake": "Hey Storm", "close": "End message", "f8":"storm",
            "model":"base", "language":"auto", "microphone":"alsa_input.usb-1"})
    );
    let providers = row("providers").ok_or_else(|| io::Error::other("missing provider setting"))?;
    assert_eq!(providers.get("value"), Some(&Value::String("both".into())));
    assert_eq!(
        providers.get("source"),
        Some(&Value::String("workspace".into()))
    );
    assert_eq!(providers.get("editor"), Some(&Value::String("all".into())));
    assert_eq!(
        row("models").and_then(|item| item.get("workspace_editor")),
        Some(&Value::String("{}".into()))
    );
    assert_eq!(
        row("board.required_checks").and_then(|item| item.get("value")),
        Some(&Value::Integer("1".into()))
    );
    assert_eq!(
        row("omp.startup.checkUpdate").and_then(|item| item.get("locked")),
        Some(&Value::Bool(true))
    );
    let marker = ["github", "pat", "fixture-only"].join("_");
    let blocked = format!("%7B{marker}%3A%20off%7D");
    let saved = fs::read(&dashboard_path)?;
    assert_eq!(
        status(&change("omp.task.agentAdvisor", &blocked, "user", csrf)?),
        400
    );
    assert_eq!(fs::read(&dashboard_path)?, saved);
    let hidden = format!("{before}omp: {{task: {{agentAdvisor: {{{marker}: off}}}}}}\n");
    fs::write(&dashboard_path, &hidden)?;
    let response = request(port, "GET", &state_path, &auth, "")?;
    assert_eq!(status(&response), 200);
    assert!(response.contains("[REDACTED]"));
    assert!(!response.contains(&marker));
    let scalar = format!("{before}omp: {{task: hidden-parent-fixture}}\n");
    fs::write(&dashboard_path, &scalar)?;
    assert_eq!(
        status(&change("omp.task.maxConcurrency", "2", "user", csrf)?),
        400
    );
    assert_eq!(fs::read_to_string(&dashboard_path)?, scalar);
    Ok(())
}

struct Session {
    _server: Dashboard,
    port: u16,
    origin: String,
    page: String,
    auth: String,
    csrf: String,
}

impl Session {
    fn open(home: &TempHome) -> io::Result<Self> {
        let binary = OsString::from(env!("CARGO_BIN_EXE_strm"));
        let (server, port, origin, token) = start_dashboard(&binary, home)?;
        let host = format!("Host: localhost:{port}\r\n");
        let login = post(port, "/auth", &host, &origin, &format!("token={token}"))?;
        assert_eq!(status(&login), 204);
        let page = header(&login, "Location").to_owned();
        let cookie = header(&login, "Set-Cookie")
            .split(';')
            .next()
            .unwrap_or_default();
        let auth = format!("{host}Cookie: {cookie}\r\n");
        let index = request(port, "GET", &page, &auth, "")?;
        let csrf = index
            .split("name=\"csrf-token\" content=\"")
            .nth(1)
            .and_then(|tail| tail.split('"').next())
            .ok_or_else(|| io::Error::other("missing CSRF"))?
            .to_owned();
        Ok(Self {
            _server: server,
            port,
            origin,
            page,
            auth,
            csrf,
        })
    }

    fn query(&self, name: &str) -> io::Result<serde_json::Value> {
        self.form(name, "")
    }

    fn form(&self, name: &str, fields: &str) -> io::Result<serde_json::Value> {
        let path = format!("{}api/{name}", self.page);
        let send = |body: &str| post(self.port, &path, &self.auth, &self.origin, body);
        assert_eq!(status(&send("csrf=wrong")?), 403);
        let response = send(&format!("csrf={}{fields}", self.csrf))?;
        assert_eq!(status(&response), 200);
        let (_, body) = response
            .split_once("\r\n\r\n")
            .ok_or_else(|| io::Error::other("missing body"))?;
        Ok(serde_json::from_str(body)?)
    }
}

#[test]
fn usage_reports_windows_without_account_identity() -> io::Result<()> {
    let home = TempHome::new();
    super::fixture_tool(
        &home.path().join("data/storm/tools/omp/19.4.8/omp"),
        r#"#!/bin/sh
[ "$*" = "usage --json --redact --no-extensions" ] || exit 1
echo '{"reports":[{"provider":"anthropic","accountId":"private-fixture","limits":[
  {"label":"5h","window":{"resetsAt":1900000000000},"amount":{"usedFraction":0.426}},
  {"label":"Weekly","amount":{"used":2,"limit":8}},
  {"label":"Daily","amount":{"usedFraction":0.02}},
  {"label":"Monthly","amount":{"remainingFraction":0.02}},
  {"label":"Unreported","amount":{}}
]}],"accountsWithoutUsage":[{"provider":"openai","email":"private-fixture"}]}'
"#,
    )?;
    let usage = Session::open(&home)?.query("usage")?;
    assert_eq!(usage["providers"][0]["windows"][0]["percent"], 43.0);
    assert_eq!(
        usage["providers"][0]["windows"][0]["reset"],
        1900000000000u64
    );
    assert_eq!(usage["providers"][0]["windows"][1]["percent"], 25.0);
    assert_eq!(usage["providers"][0]["windows"][2]["percent"], 2.0);
    assert_eq!(usage["providers"][0]["windows"][3]["percent"], 98.0);
    assert!(usage["providers"][0]["windows"][4]["percent"].is_null());
    assert_eq!(usage["providers"][1]["provider"], "openai");
    assert!(!usage.to_string().contains("private-fixture"));
    Ok(())
}

#[test]
fn overview_check_never_installs_into_empty_home() -> io::Result<()> {
    let home = TempHome::new();
    let response = Session::open(&home)?.query("update-check")?;
    assert!(
        response["error"] == "Update check unavailable"
            || response["status"]
                .as_str()
                .is_some_and(|status| status.contains("local main"))
    );
    assert!(!home.path().join(".local/bin/strm").exists());
    Ok(())
}

#[test]
fn agents_show_workspace_and_owner_card_choices_without_private_fields() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let home = TempHome::new();
    let root = home.path().canonicalize()?;
    fs::create_dir_all(root.join("config/storm"))?;
    fs::write(root.join("config/storm/storm.yml"),format!("version: 1\nboard: {{repo: example/demo, paused: true}}\nmodels: {{orchestrator: openai-codex/lead:high, coder: anthropic/example, reviewer: '@coder:high'}}\nworkspaces:\n  \"{}\":\n    models: {{coder: openai-codex/other:medium}}\n",root.display()))?;
    super::fixture_tool(
        &root.join("data/storm/tools/omp/19.4.8/omp"),
        r#"#!/bin/sh
case "$*" in
 *"kind all") echo '{"models":[{"provider":"openai-codex","selector":"openai-codex/lead"},{"provider":"anthropic","selector":"anthropic/example"}]}' ;;
 *) echo '{"models":[{"provider":"openai-codex","selector":"openai-codex/lead","accountId":"private-fixture"}]}' ;;
esac
"#,
    )?;
    fs::create_dir(root.join("bin"))?;
    let gh = root.join("bin/gh");
    fs::write(
        &gh,
        r#"#!/bin/sh
[ "$*" = "api --hostname github.com repos/example/demo/issues/42" ] || exit 1
printf '%s\n' '{"number":42,"node_id":"fixture","state":"open","body":"private-fixture\n## Model\nreviewer: anthropic/card:low\n"}'
"#,
    )?;
    fs::set_permissions(gh, fs::Permissions::from_mode(0o700))?;
    let session = Session::open(&home)?;
    let workspace = session.query("agents")?;
    let card = session.form("agents", "&card=42")?;
    for view in [&workspace, &card] {
        assert_eq!(view["roles"][0]["role"], "orchestrator");
        assert_eq!(view["roles"][0]["choices"][0]["status"], "signed in");
        assert!(!view.to_string().contains("private-fixture"));
    }
    let role = |data: &serde_json::Value, name: &str| {
        data["roles"]
            .as_array()
            .and_then(|roles| roles.iter().find(|r| r["role"] == name))
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(
        role(&workspace, "reviewer")["choices"][0]["model"],
        "openai-codex/other"
    );
    assert_eq!(role(&workspace, "reviewer")["choices"][0]["effort"], "high");
    assert_eq!(
        role(&card, "coder")["choices"][0]["model"],
        "anthropic/example"
    );
    let pinned = role(&card, "reviewer");
    assert_eq!(pinned["source"], "card");
    assert_eq!(pinned["choices"][0]["effort"], "low");
    assert_eq!(pinned["choices"][0]["status"], "not signed in");
    Ok(())
}

#[test]
fn skills_show_load_roots_and_versions_without_instructions() -> io::Result<()> {
    let home = TempHome::new();
    let data = home.path().join("data/storm");
    for (folder, name, metadata) in [
        ("skills", "fixture", "metadata:\n  version: 2.3.4\n"),
        ("skill-collections/example", "other", ""),
    ] {
        let path = data.join(folder).join(name);
        fs::create_dir_all(&path)?;
        fs::write(
            path.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: private-fixture\n{metadata}---\nprivate-fixture"
            ),
        )?;
    }
    std::os::unix::fs::symlink(data.join("skills/fixture"), data.join("skills/link"))?;
    use std::os::unix::fs::PermissionsExt;
    let external = home.path().join(".claude/skills");
    fs::create_dir_all(&external)?;
    fs::set_permissions(&external, fs::Permissions::from_mode(0o775))?;
    fs::create_dir_all(home.path().join("config/storm"))?;
    fs::write(
        home.path().join("config/storm/storm.yml"),
        "version: 1\nclaude_code_skills: true\n",
    )?;
    let result = Session::open(&home)?.query("skills")?;
    assert_eq!(result["incomplete"], true);
    let rows = result["skills"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing skills"))?;
    assert!(rows
        .iter()
        .any(|r| r["name"] == "fixture" && r["version"] == "2.3.4" && r["loaded"] == "skills"));
    assert!(rows.iter().any(|r| r["name"] == "other"
        && r["version"].is_null()
        && r["loaded"] == "skill-collections/example"));
    assert!(rows.iter().any(|r| r["name"] == "trunk-based-dev"
        && r["version"].is_string()
        && r["source"] == "STRM catalog"));
    assert_eq!(rows.iter().filter(|r| r["name"] == "fixture").count(), 1);
    assert!(!result.to_string().contains("private-fixture"));
    Ok(())
}

#[test]
fn session_activity_excludes_transcript_and_separates_auto_history() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let home = TempHome::new();
    let root = home.path().canonicalize()?;
    let project = root.join("example");
    fs::create_dir_all(project.join(".git"))?;
    let temp = std::env::temp_dir().canonicalize()?;
    let name = project.strip_prefix(temp).map_or_else(
        |_| "-example".to_owned(),
        |p| format!("-tmp-{}", p.to_string_lossy().replace('/', "-")),
    );
    let folder = root.join("omp/sessions").join(name);
    fs::create_dir_all(&folder)?;
    for id in ["held", "finished"] {
        let session = serde_json::json!({"type":"session","id":id,"cwd":project,"timestamp":"2026-01-01T10:00:00.000Z"});
        let event = serde_json::json!({"type":"message","message":{"role":"assistant","provider":"anthropic","model":"example","content":"private-fixture"}});
        fs::write(
            folder.join(format!("{id}.jsonl")),
            format!("{session}\n{event}\n"),
        )?;
    }
    super::fixture_tool(
        &root.join("data/storm/tools/omp/19.4.8/omp"),
        r#"#!/bin/sh
[ "$1 $2 $3 $4" = "session lease --json --" ] || exit 1
echo '{"held":["held"],"unknown":[]}'
"#,
    )?;
    let auto = root.join("state/storm/board/auto");
    let id = "11111111-2222-4333-8444-555555555555";
    let path = auto.join(id);
    fs::create_dir_all(path.join("transcripts"))?;
    for dir in [&auto, &path, &path.join("transcripts")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    for (name, body) in [
        ("model", "openai-codex/example:high"),
        ("events.log", "private-fixture #37 · starting\nCard stopped\nother/board #38 · starting\nCard stopped\nfixture/board #38 · starting\nCard stopped\nfixture/board #38 · starting\nStarted at 1767225600\nSandbox tool running\nprivate-fixture\nCard finished"),
        ("archived", "archived"),
    ] {
        let file = path.join(name);
        fs::write(&file, format!("{body}\n"))?;
        fs::set_permissions(file, fs::Permissions::from_mode(0o400))?;
    }
    let dashboard = Session::open(&home)?;
    let history = dashboard.query("auto-history")?;
    let topics = &history["sessions"];
    assert_eq!(topics[0]["label"], "Card #38 · fixture/board");
    assert_eq!(topics[0]["count"], 2);
    assert_eq!(topics[0]["recent"][1], serde_json::json!([null, "Stopped"]));
    assert_eq!(
        topics[0]["recent"][0],
        serde_json::json!([1767225600, "Worker finished"])
    );
    assert_eq!(topics[0]["end"], 1767225600000u64);
    assert_eq!(topics[1]["label"], "Card #38 · other/board");
    assert_eq!(topics[2]["card"], 37);
    assert!(!history.to_string().contains("Sandbox tool"));
    assert!(!history.to_string().contains("private-fixture"));
    let result = dashboard.query("sessions")?;
    assert!(!result.to_string().contains("private-fixture"));
    assert!(!result.to_string().contains(root.to_string_lossy().as_ref()));
    let rows = result["sessions"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing sessions"))?;
    assert!(rows.iter().any(|r| r["live"] == true
        && r["resume"].is_null()
        && r["steps"][1] == "Assistant response"));
    assert!(rows.iter().any(|r| r["live"] == false
        && r["resume"] == "finished"
        && r["model"] == "anthropic/example"));
    assert!(rows.iter().any(|r| r["kind"] == "Auto"
        && r["live"] == false
        && r["card"] == 38
        && r["result"] == "Worker finished"
        && r["model"] == "openai-codex/example:high"));
    Ok(())
}

pub(super) fn pickup_status(home: &TempHome) -> io::Result<serde_json::Value> {
    Session::open(home)?.query("automation")
}

#[test]
fn pickup_history_distinguishes_skips_and_failed_checks_across_processes() -> io::Result<()> {
    let home = super::board::fixture()?;
    let root = home.path();
    fs::write(root.join("epic-body"), "## Goal\nprivate-fixture\n")?;
    for case in ["manual", "worker-epic", "idle"] {
        fs::write(root.join("card-case"), case)?;
        assert!(super::board::board(&home, "tick")?.status.success());
    }
    fs::write(root.join("outage"), "")?;
    assert!(!super::board::board(&home, "tick")?.status.success());
    let status = pickup_status(&home)?;
    let checks = &status["recent"];
    assert_eq!(status["outcome"], checks[0][1]);
    assert!(status["lastPick"].is_null());
    let reason = |i: usize| {
        checks[i][1]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    assert!(reason(0).contains("fail"), "{checks}");
    assert!(reason(1).contains("no ready"), "{checks}");
    assert!(
        reason(2).contains("#42") && reason(2).contains("journey"),
        "{checks}"
    );
    assert!(
        reason(3).contains("#42") && reason(3).contains("manual"),
        "{checks}"
    );
    assert!(checks[0][0].as_u64().is_some_and(|t| t > 0));
    assert!(!status.to_string().contains("private-fixture"));
    assert!(!root.join("writes").exists());
    let path = root.join("state/storm/board/pickup-checks.json");
    fs::write(&path, "private-fixture: invalid")?;
    let broken = pickup_status(&home)?;
    assert_eq!(broken["problem"], "Pickup history unavailable");
    assert!(!broken.to_string().contains("private-fixture"));
    Ok(())
}

#[test]
fn automation_separates_local_work_from_a_stale_socket_and_saved_preference() -> io::Result<()> {
    use rustix::fs::{flock, FlockOperation};
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    let home = TempHome::new();
    let root = home.path();
    let auto = root.join("state/storm/board/auto");
    let id = "11111111-2222-4333-8444-555555555555";
    let path = auto.join(id);
    fs::create_dir_all(path.join("transcripts"))?;
    for dir in [&auto, &path, &path.join("transcripts")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    let pointer = auto.join("current");
    fs::write(&pointer, format!("{id}\n"))?;
    fs::set_permissions(pointer, fs::Permissions::from_mode(0o600))?;
    let events = path.join("events.log");
    fs::write(
        &events,
        "private-fixture #72 · starting\nwaiting: board run #72\nModel turn started\npartial",
    )?;
    fs::set_permissions(&events, fs::Permissions::from_mode(0o600))?;
    let socket = path.join("control.sock");
    use std::os::fd::AsRawFd;
    let directory = fs::File::open(&path)?;
    drop(UnixListener::bind(format!(
        "/proc/self/fd/{}/control.sock",
        directory.as_raw_fd()
    ))?);
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    let dashboard = Session::open(&home)?;
    let initial = dashboard.query("automation")?;
    assert_eq!(initial["problem"], "No board configured");
    assert_eq!(initial["busy"], false);
    assert_eq!(initial["session"]["live"], false);
    assert!(!initial.to_string().contains("private-fixture"));
    let settings = root.join("config/storm/storm.yml");
    fs::create_dir_all(root.join("config/storm"))?;
    fs::write(
        &settings,
        "version: 1\nboard: {repo: test/project, project: Test, paused: true}\n",
    )?;
    let lock_dir = root.join(".local/state/storm/board/auto");
    fs::create_dir_all(&lock_dir)?;
    let lock = fs::File::create(lock_dir.join(".pickup.lock"))?;
    flock(&lock, FlockOperation::NonBlockingLockExclusive)?;
    let _reader = fs::File::open(&events)?;
    let busy = dashboard.query("automation")?;
    assert_eq!(busy["pickup"], false);
    assert_eq!(busy["busy"], true);
    assert_eq!(busy["session"]["live"], false);
    let writer = fs::OpenOptions::new().append(true).open(&events)?;
    let live = dashboard.query("automation")?;
    assert_eq!(live["session"]["live"], true);
    assert_eq!(live["session"]["card"], 72);
    assert_eq!(live["session"]["result"], "Running");
    assert!(!live.to_string().contains("Model turn") && !live.to_string().contains("partial"));
    drop(writer);
    drop(lock);
    dashboard.form("config", "&key=board.paused&value=false&scope=user")?;
    let enabled = dashboard.query("automation")?;
    assert_eq!(enabled["pickup"], true);
    assert_eq!(enabled["busy"], false);
    assert_eq!(enabled["session"]["live"], false);
    Ok(())
}
