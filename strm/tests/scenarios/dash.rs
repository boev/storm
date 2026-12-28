use super::{fixture_command, run_cli, TempHome};
use std::{
    ffi::OsString,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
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
    start_dashboard_with(binary, home, &["--port", "0"])
}

fn start_dashboard_with(
    binary: &OsString,
    home: &TempHome,
    args: &[&str],
) -> io::Result<(Dashboard, u16, String, String)> {
    let mut child = Dashboard(
        fixture_command(binary, home)
            .env(
                "PATH",
                format!("{}/bin:/usr/bin:/bin", home.path().display()),
            )
            .arg("dash")
            .args(args)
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
    let (origin, token) = link
        .trim_end()
        .split_once("/#code=")
        .ok_or_else(|| io::Error::other("missing dashboard link"))?;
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
fn a_taken_default_port_moves_the_dashboard_to_a_free_one() -> io::Result<()> {
    let home = TempHome::new();
    let binary = OsString::from(env!("CARGO_BIN_EXE_strm"));
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 7876));
    let (_dashboard, port, origin, code) = start_dashboard_with(&binary, &home, &[])?;
    // Another test may hold the port instead and release it at any time.
    assert!((7876 + u16::from(other.is_ok())..=7895).contains(&port));
    drop(other);
    let again = fixture_command(&binary, &home).arg("dash").output()?;
    assert!(again.status.success());
    assert_eq!(
        String::from_utf8_lossy(&again.stdout).trim_end(),
        format!("{origin}/#code={code}")
    );
    Ok(())
}

#[test]
fn a_second_start_links_to_the_running_dashboard() -> io::Result<()> {
    let home = TempHome::new();
    let binary = OsString::from(env!("CARGO_BIN_EXE_strm"));
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = free.local_addr()?.port();
    drop(free);
    let (dashboard, _, origin, first) =
        start_dashboard_with(&binary, &home, &["--port", &port.to_string()])?;
    let host = format!("Host: localhost:{port}\r\n");
    let sign_in = |code: &str| {
        post(port, "/auth", &host, &origin, &format!("token={code}")).map(|r| status(&r))
    };
    let again = || {
        fixture_command(&binary, &home)
            .args(["dash", "--port", &port.to_string()])
            .output()
    };
    let code = || -> io::Result<String> {
        let output = again()?;
        assert!(output.status.success());
        let link = String::from_utf8_lossy(&output.stdout).into_owned();
        link.trim_end()
            .strip_prefix(&format!("{origin}/#code="))
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("missing link to the running dashboard"))
    };

    assert_eq!(code()?, first);
    assert_eq!(sign_in(&first)?, 204);
    let second = code()?;
    assert_ne!(second, first);
    assert_eq!(sign_in(&first)?, 401);
    assert_eq!(sign_in(&second)?, 204);

    // Another program on the port must not receive the code left behind.
    drop(dashboard);
    let _other = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let output = again()?;
    assert_eq!(output.status.code(), Some(1));
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    assert!(text.contains("is in use") && !text.contains("#code="));
    Ok(())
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
    assert_eq!(status(&change("web.sites", "any", "workspace", csrf)?), 400);
    assert_eq!(
        status(&change("web.search", "google.com", "user", csrf)?),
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
    let search = row("web.search").ok_or_else(|| io::Error::other("missing web search"))?;
    assert_eq!(search.get("value"), Some(&Value::String("provider".into())));
    assert_eq!(search.get("workspace"), Some(&Value::Bool(false)));
    assert_eq!(
        status(&change("web.sites", "%5Bdocs.rs%5D", "user", csrf)?),
        200
    );
    let web = run_cli(&binary, &home, &["config", "--json"]);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&web.stdout)?["effective"]["web"],
        serde_json::json!({"search": "provider", "sites": ["docs.rs"]})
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

pub(super) fn install_model_catalog(home: &TempHome) -> io::Result<()> {
    super::fixture_tool(
        &home.path().join("data/storm/tools/omp/19.8.14/omp"),
        r#"#!/bin/sh
case "$*" in
  'models --json --no-extensions')
    echo '{"models":[{"provider":"openai-codex","selector":"openai-codex/coder","name":"Synthetic coder","kind":"chat","accountId":"private-fixture"},{"provider":"openai","selector":"openai/direct","name":"Synthetic direct","kind":"chat","accountId":"private-fixture"},{"provider":"anthropic","selector":"anthropic/reviewer","name":"Synthetic reviewer","kind":"chat","accountId":"private-fixture"}]}' ;;
  'models --json --no-extensions --kind all')
    echo '{"models":[{"provider":"openai-codex","selector":"openai-codex/coder","name":"Synthetic coder","kind":"chat","thinking":["low","high"],"accountId":"private-fixture"},{"provider":"openai","selector":"openai/direct","name":"Synthetic direct","kind":"chat","thinking":["low"],"accountId":"private-fixture"},{"provider":"anthropic","selector":"anthropic/reviewer","name":"Synthetic reviewer","kind":"chat","thinking":["medium"],"accountId":"private-fixture"}]}' ;;
  'config list --json --scope=global') echo '{}' ;;
  'config get '*' --json') echo '{"value":null}' ;;
  *) exit 1 ;;
esac
"#,
    )
}

#[test]
fn main_model_api_saves_atomically_and_preserves_provider_roles() -> io::Result<()> {
    let home = TempHome::new();
    install_model_catalog(&home)?;
    let config_dir = home.path().join("config/storm");
    fs::create_dir_all(&config_dir)?;
    let profile = config_dir.join("storm.yml");
    let original = "version: 1\nproviders: both\nmodels: {default: openai-codex/coder, coder: openai-codex/coder, reviewer: anthropic/reviewer}\nlocal_ai:\n  - {name: Fixture, url: \"http://127.0.0.1:8080\", runs_on: gpu, model: demo}\n";
    fs::write(&profile, original)?;
    let session = Session::open(&home)?;
    let api = format!("{}api/main-model", session.page);
    let response = request(session.port, "GET", &api, &session.auth, "")?;
    assert_eq!(status(&response), 200);
    assert!(!response.contains("private-fixture"));
    let body = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::other("missing catalog body"))?
        .1;
    let catalog: serde_json::Value = serde_json::from_str(body)?;
    assert_eq!(catalog["board_connected"], serde_json::Value::Bool(false));
    assert!(catalog.get("board_models").is_none());
    assert!(response.contains("Fixture"));
    assert!(response.contains(r#""id":"demo""#));
    assert_eq!(
        status(&request(
            session.port,
            "GET",
            &api,
            &format!("Host: localhost:{}\r\n", session.port),
            ""
        )?),
        401
    );

    let invalid = post(
        session.port,
        &api,
        &session.auth,
        &session.origin,
        &format!(
            "csrf={}&role=default&selector=llama.cpp/not-configured",
            session.csrf
        ),
    )?;
    assert_eq!(status(&invalid), 400);
    assert_eq!(fs::read_to_string(&profile)?, original);

    let rejected_csrf = post(
        session.port,
        &api,
        &session.auth,
        &session.origin,
        "csrf=wrong&role=default&selector=llama.cpp/demo",
    )?;
    assert_eq!(status(&rejected_csrf), 403);
    assert_eq!(fs::read_to_string(&profile)?, original);

    let saved_response = post(
        session.port,
        &api,
        &session.auth,
        &session.origin,
        &format!("csrf={}&role=default&selector=llama.cpp/demo", session.csrf),
    )?;
    assert_eq!(status(&saved_response), 200, "{saved_response}");
    let (_, saved_body) = saved_response
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::other("missing save body"))?;
    let saved: serde_json::Value = serde_json::from_str(saved_body)?;
    assert_eq!(saved["ok"], true);
    let parsed = yaml::parse(&fs::read_to_string(&profile)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(parsed) = parsed else {
        return Err(io::Error::other("expected profile mapping"));
    };
    let Some(Value::Mapping(models)) = parsed.get("models") else {
        return Err(io::Error::other("expected model mapping"));
    };
    assert_eq!(
        parsed.get("providers"),
        Some(&Value::String("custom".into()))
    );
    assert_eq!(
        models.get("default"),
        Some(&Value::String("llama.cpp/demo".into()))
    );
    assert!(!models.contains_key("orchestrator"));
    assert_eq!(
        models.get("coder"),
        Some(&Value::String("openai-codex/coder".into()))
    );
    assert_eq!(
        models.get("reviewer"),
        Some(&Value::String("anthropic/reviewer".into()))
    );
    let before_subscription = fs::read_to_string(&profile)?;
    let subscription = post(
        session.port,
        &api,
        &session.auth,
        &session.origin,
        &format!(
            "csrf={}&role=default&selector=anthropic/reviewer",
            session.csrf
        ),
    )?;
    assert_eq!(status(&subscription), 200, "{subscription}");
    let subscribed = yaml::parse(&fs::read_to_string(&profile)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(subscribed) = subscribed else {
        return Err(io::Error::other("expected profile mapping"));
    };
    let Some(Value::Mapping(models)) = subscribed.get("models") else {
        return Err(io::Error::other("expected model mapping"));
    };
    assert_eq!(
        models.get("default"),
        Some(&Value::String("anthropic/reviewer".into()))
    );
    assert!(!models.contains_key("orchestrator"));
    assert_ne!(fs::read_to_string(&profile)?, before_subscription);
    let blocked = TempHome::new();
    install_model_catalog(&blocked)?;
    let blocked_dir = blocked.path().join("config/storm");
    fs::create_dir_all(&blocked_dir)?;
    let blocked_profile = blocked_dir.join("storm.yml");
    let blocked_before = r#"version: 1
providers: custom
models: {default: openai-codex/coder, orchestrator: openai-codex/coder, coder: openai-codex/coder}
local_ai:
  - {name: Fixture, url: "http://127.0.0.1:8080", runs_on: gpu, model: demo}
"#;
    fs::write(&blocked_profile, blocked_before)?;
    let blocked_session = Session::open(&blocked)?;
    let blocked_api = format!("{}api/main-model", blocked_session.page);
    let refused = post(
        blocked_session.port,
        &blocked_api,
        &blocked_session.auth,
        &blocked_session.origin,
        &format!(
            "csrf={}&role=default&selector=llama.cpp/demo",
            blocked_session.csrf
        ),
    )?;
    assert_eq!(status(&refused), 200, "{refused}");
    let kept = yaml::parse(&fs::read_to_string(&blocked_profile)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(kept) = kept else {
        return Err(io::Error::other("expected profile mapping"));
    };
    let Some(Value::Mapping(models)) = kept.get("models") else {
        return Err(io::Error::other("expected model mapping"));
    };
    assert_eq!(
        models.get("orchestrator"),
        Some(&Value::String("openai-codex/coder".into()))
    );

    let scoped_before = r#"version: 1
providers: claude
models: {default: anthropic/reviewer}
"#;
    fs::write(&blocked_profile, scoped_before)?;
    let scoped_refused = post(
        blocked_session.port,
        &blocked_api,
        &blocked_session.auth,
        &blocked_session.origin,
        &format!(
            "csrf={}&role=default&selector=openai-codex/coder",
            blocked_session.csrf
        ),
    )?;
    assert_eq!(status(&scoped_refused), 400);
    assert!(scoped_refused.contains("not admitted"));
    assert_eq!(fs::read_to_string(&blocked_profile)?, scoped_before);

    let openai_before = r#"version: 1
providers: both
models: {default: openai-codex/coder, coder: openai-codex/coder}
"#;
    fs::write(&blocked_profile, openai_before)?;
    let openai_refused = post(
        blocked_session.port,
        &blocked_api,
        &blocked_session.auth,
        &blocked_session.origin,
        &format!(
            "csrf={}&role=default&selector=openai/direct",
            blocked_session.csrf
        ),
    )?;
    assert_eq!(status(&openai_refused), 400);
    assert!(openai_refused.contains("not admitted"));
    assert_eq!(fs::read_to_string(&blocked_profile)?, openai_before);

    let custom_before = r#"version: 1
providers: custom
models: {default: openai-codex/coder}
"#;
    fs::write(&blocked_profile, custom_before)?;
    let custom_accepted = post(
        blocked_session.port,
        &blocked_api,
        &blocked_session.auth,
        &blocked_session.origin,
        &format!(
            "csrf={}&role=default&selector=anthropic/reviewer",
            blocked_session.csrf
        ),
    )?;
    assert_eq!(status(&custom_accepted), 200, "{custom_accepted}");
    let saved = yaml::parse(&fs::read_to_string(&blocked_profile)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(saved) = saved else {
        return Err(io::Error::other("expected profile mapping"));
    };
    let Some(Value::Mapping(models)) = saved.get("models") else {
        return Err(io::Error::other("expected model mapping"));
    };
    assert_eq!(
        models.get("default"),
        Some(&Value::String("anthropic/reviewer".into()))
    );
    Ok(())
}

#[test]
fn subscription_model_keeps_board_orchestrator_without_cost_cap() -> io::Result<()> {
    let home = TempHome::new();
    install_model_catalog(&home)?;
    let config_dir = home.path().join("config/storm");
    fs::create_dir_all(&config_dir)?;
    let profile = config_dir.join("storm.yml");
    fs::write(
        &profile,
        r#"version: 1
providers: both
models: {default: openai-codex/coder, orchestrator: openai-codex/coder}
"#,
    )?;
    let session = Session::open(&home)?;
    let api = format!("{}api/main-model", session.page);
    let response = post(
        session.port,
        &api,
        &session.auth,
        &session.origin,
        &format!(
            "csrf={}&role=default&selector=anthropic/reviewer",
            session.csrf
        ),
    )?;
    assert_eq!(status(&response), 200, "{response}");
    let saved = yaml::parse(&fs::read_to_string(&profile)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(saved) = saved else {
        return Err(io::Error::other("expected profile mapping"));
    };
    let Some(Value::Mapping(models)) = saved.get("models") else {
        return Err(io::Error::other("expected model mapping"));
    };
    assert_eq!(
        models.get("default"),
        Some(&Value::String("anthropic/reviewer".into()))
    );
    assert_eq!(
        models.get("orchestrator"),
        Some(&Value::String("openai-codex/coder".into()))
    );
    Ok(())
}

#[test]
fn board_model_permission_controls_orchestrator_updates() -> io::Result<()> {
    let home = TempHome::new();
    install_model_catalog(&home)?;
    let config_dir = home.path().join("config/storm");
    fs::create_dir_all(&config_dir)?;
    let profile = config_dir.join("storm.yml");
    let original = r#"version: 1
providers: custom
models: {default: openai-codex/coder, orchestrator: openai-codex/older, coder: openai-codex/coder}
board: {repo: fixture/repo}
"#;
    fs::write(&profile, original)?;
    let session = Session::open(&home)?;
    let api = format!("{}api/main-model", session.page);
    let catalog = request(session.port, "GET", &api, &session.auth, "")?;
    assert_eq!(status(&catalog), 200);
    let catalog = catalog
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::other("missing catalog body"))?
        .1;
    let catalog: serde_json::Value = serde_json::from_str(catalog)?;
    assert_eq!(catalog["board_connected"], serde_json::Value::Bool(true));
    assert_eq!(
        catalog["board_models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model["selector"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["openai-codex/coder"]
    );
    let save = |role: &str, selector: &str| {
        post(
            session.port,
            &api,
            &session.auth,
            &session.origin,
            &format!("csrf={}&role={role}&selector={selector}", session.csrf),
        )
    };
    let chat = save("default", "anthropic/reviewer")?;
    assert_eq!(status(&chat), 200, "{chat}");
    let after_chat = yaml::parse(&fs::read_to_string(&profile)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(after_chat) = after_chat else {
        return Err(io::Error::other("expected profile mapping"));
    };
    let Some(Value::Mapping(models)) = after_chat.get("models") else {
        return Err(io::Error::other("expected model mapping"));
    };
    assert_eq!(
        models.get("default"),
        Some(&Value::String("anthropic/reviewer".into()))
    );
    assert_eq!(
        models.get("orchestrator"),
        Some(&Value::String("openai-codex/older".into()))
    );
    let after_chat_text = fs::read_to_string(&profile)?;

    let refused = save("orchestrator", "anthropic/reviewer")?;
    assert_eq!(status(&refused), 400, "{refused}");
    assert!(refused.contains("accepted by the board"));
    assert_eq!(fs::read_to_string(&profile)?, after_chat_text);

    let board = save("orchestrator", "openai-codex/coder")?;
    assert_eq!(status(&board), 200, "{board}");
    let after_board = yaml::parse(&fs::read_to_string(&profile)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(after_board) = after_board else {
        return Err(io::Error::other("expected profile mapping"));
    };
    let Some(Value::Mapping(models)) = after_board.get("models") else {
        return Err(io::Error::other("expected model mapping"));
    };
    assert_eq!(
        models.get("default"),
        Some(&Value::String("anthropic/reviewer".into()))
    );
    assert_eq!(
        models.get("orchestrator"),
        Some(&Value::String("openai-codex/coder".into()))
    );
    Ok(())
}

#[test]
fn role_saves_preserve_previously_admitted_other_role() -> io::Result<()> {
    let both = TempHome::new();
    install_model_catalog(&both)?;
    let both_config = both.path().join("config/storm");
    fs::create_dir_all(&both_config)?;
    let both_profile = both_config.join("storm.yml");
    let both_original = r#"version: 1
providers: both
models: {default: openai/direct}
board: {repo: fixture/repo}
"#;
    fs::write(&both_profile, both_original)?;
    let both_session = Session::open(&both)?;
    let both_api = format!("{}api/main-model", both_session.page);
    let chatgpt_board = post(
        both_session.port,
        &both_api,
        &both_session.auth,
        &both_session.origin,
        &format!(
            "csrf={}&role=orchestrator&selector=openai-codex/coder",
            both_session.csrf
        ),
    )?;
    assert_eq!(status(&chatgpt_board), 400, "{chatgpt_board}");
    assert!(chatgpt_board.contains("Chats model provider"));
    assert_eq!(fs::read_to_string(&both_profile)?, both_original);

    let openai = TempHome::new();
    install_model_catalog(&openai)?;
    let openai_config = openai.path().join("config/storm");
    fs::create_dir_all(&openai_config)?;
    let openai_profile = openai_config.join("storm.yml");
    let openai_original = r#"version: 1
providers: openai
models: {default: openai-codex/coder, orchestrator: openai-codex/coder}
board: {repo: fixture/repo}
"#;
    fs::write(&openai_profile, openai_original)?;
    let openai_session = Session::open(&openai)?;
    let openai_api = format!("{}api/main-model", openai_session.page);
    let chat = post(
        openai_session.port,
        &openai_api,
        &openai_session.auth,
        &openai_session.origin,
        &format!(
            "csrf={}&role=default&selector=openai/direct",
            openai_session.csrf
        ),
    )?;
    assert_eq!(status(&chat), 400, "{chat}");
    assert!(chat.contains("Board model provider"));
    assert_eq!(fs::read_to_string(&openai_profile)?, openai_original);
    Ok(())
}

#[test]
fn local_model_choices_survive_a_catalog_failure() -> io::Result<()> {
    let home = TempHome::new();
    let config_dir = home.path().join("config/storm");
    fs::create_dir_all(&config_dir)?;
    fs::write(
        config_dir.join("storm.yml"),
        r#"version: 1
providers: custom
models: {default: llama.cpp/main}
local_ai: [{name: Synthetic Qwen, url: "http://127.0.0.1:8080", runs_on: gpu, model: main}]
"#,
    )?;
    super::fixture_tool(
        &home.path().join("data/storm/tools/omp/19.8.14/omp"),
        r#"#!/bin/sh
exit 1
"#,
    )?;
    let session = Session::open(&home)?;
    let path = format!("{}api/main-model", session.page);
    let response = request(session.port, "GET", &path, &session.auth, "")?;
    assert_eq!(status(&response), 200);
    assert!(response.contains("Model catalog unavailable"));
    assert!(response.contains("Synthetic Qwen"));
    assert!(response.contains("llama.cpp/main"));
    Ok(())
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
fn local_ai_api_reads_loopback_servers_with_a_bounded_parallel_budget() -> io::Result<()> {
    let home = TempHome::new();
    let config_dir = home.path().join("config/storm");
    fs::create_dir_all(&config_dir)?;
    let server = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server_port = server.local_addr()?.port();
    server.set_nonblocking(true)?;
    let server_thread = std::thread::spawn(move || {
        for _ in 0..4 {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            let (mut stream, _) = loop {
                match server.accept() {
                    Ok(pair) => break pair,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("timed out accepting Local AI request: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0; 1];
            while stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
                if request.ends_with(&[13, 10, 13, 10]) {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&request);
            let body = if request.starts_with("GET /health ") {
                "{}".to_owned()
            } else if request.starts_with("GET /props ") {
                r#"{"model_path":"/synthetic/models/demo.gguf","default_generation_settings":{"n_ctx":8192},"build_info":"synthetic"}"#.to_owned()
            } else if request.starts_with("GET /slots ") {
                r#"[{"is_processing":true,"id_task":91,"next_token":[{"n_decoded":12,"content":"private fixture"}]}]"#.to_owned()
            } else {
                "llamacpp:tokens_predicted_total 1234
llamacpp:tokens_predicted_seconds_total 40
llamacpp:prompt_tokens_total 567
llamacpp:prompt_seconds_total 39.10344827586207
llamacpp:requests_processing 1
"
                .to_owned()
            };
            let crlf = format!("{}{}", char::from(13), char::from(10));
            let response = format!(
                "HTTP/1.1 200 OK{crlf}Content-Length: {}{crlf}Connection: close{crlf}{crlf}{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let dead_listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let dead_port = dead_listener.local_addr()?.port();
    drop(dead_listener);
    let silent_listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let silent_port = silent_listener.local_addr()?.port();
    silent_listener.set_nonblocking(true)?;
    let silent_thread = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            match silent_listener.accept() {
                Ok((_stream, _)) => {
                    std::thread::sleep(Duration::from_millis(450));
                    break;
                }
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("timed out accepting silent Local AI request: {error}"),
            }
        }
    });
    fs::write(
        config_dir.join("storm.yml"),
        format!(
            "version: 1
local_ai:
  - {{name: Synthetic, url: 'http://127.0.0.1:{server_port}', runs_on: gpu}}
  - {{name: Dead, url: 'http://127.0.0.1:{dead_port}', runs_on: cpu}}
  - {{name: Silent, url: 'http://127.0.0.1:{silent_port}', runs_on: both}}
"
        ),
    )?;
    let session = Session::open(&home)?;
    let started = std::time::Instant::now();
    let data = session.query("local-ai")?;
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(1), "query took {elapsed:?}");
    let rows = data["servers"].as_array().unwrap();
    assert!(data["computer"]["cpu"]["busy"].is_number());
    assert!(data["computer"]["cpu"]["total"].is_number());
    let synthetic = rows.iter().find(|row| row["name"] == "Synthetic").unwrap();
    assert_eq!(synthetic["state"], "running");
    assert_eq!(synthetic["model"], "demo.gguf");
    assert_eq!(synthetic["context"], 8192);
    assert_eq!(synthetic["writing_average"], 30.85);
    assert_eq!(synthetic["reading_speed"], 14.5);
    assert_eq!(synthetic["tokens_written"], 1234);
    assert!(!data.to_string().contains("prompt_tokens"));
    assert_eq!(
        synthetic["writing"],
        serde_json::json!([{"task":91,"tokens":12}])
    );
    assert!(!data.to_string().contains("private fixture"));
    let dead = rows.iter().find(|row| row["name"] == "Dead").unwrap();
    assert_eq!(dead["state"], "not running");
    assert!(dead["writing"].is_null());
    let silent = rows.iter().find(|row| row["name"] == "Silent").unwrap();
    assert_eq!(silent["state"], "not running");
    assert!(silent["writing"].is_null());
    fs::write(
        config_dir.join("storm.yml"),
        "version: 1
local_ai: [{name: Invalid, url: 'http://192.168.1.5:8080', runs_on: cpu}]
",
    )?;
    let broken = session.query("local-ai")?;
    assert_eq!(broken["servers"], serde_json::json!([]));
    assert_eq!(broken["error"], "Local AI settings unavailable");
    server_thread.join().unwrap();
    silent_thread.join().unwrap();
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
    fs::write(
        root.join("config/storm/storm.yml"),
        format!(
            r#"version: 1
board: {{repo: example/demo, paused: true}}
models: {{default: anthropic/example, orchestrator: openai-codex/lead:high, coder: anthropic/example, reviewer: '@coder:high'}}
workspaces:
  "{}":
    models: {{default: openai-codex/other:medium, coder: openai-codex/other:medium}}
"#,
            root.display()
        ),
    )?;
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
    let state_path = format!("{}api/state", session.page);
    let response = request(session.port, "GET", &state_path, &session.auth, "")?;
    assert_eq!(status(&response), 200);
    let separator = String::from_utf8_lossy(&[13, 10, 13, 10]);
    let state_body = response
        .split_once(separator.as_ref())
        .ok_or_else(|| io::Error::other("missing state body"))?
        .1;
    let state: serde_json::Value = serde_json::from_str(state_body)?;
    let model_setting = state["configuration"]["settings"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["key"] == "models"))
        .unwrap();
    assert_eq!(model_setting["user_models"]["default"], "anthropic/example");
    assert_eq!(
        model_setting["workspace_models"]["default"],
        "openai-codex/other:medium"
    );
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
