use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::core::yaml::{self, Value};
use rustix::process::getuid;

const SESSION_FORMAT: &str =
    "#{session_name}\t#{@strm_tag}\t#{@strm_kind}\t#{@strm_state}\t#{@strm_card}\t#{@strm_window}\t#{window_name}\t#{pane_dead}";
const PROJECT_QUERY: &str = "query($owner:String!, $name:String!, $cursor:String) { repository(owner:$owner,name:$name) { isPrivate projectsV2(first:100, after:$cursor) { nodes { id title closed public owner { ... on User { login } ... on Organization { login } } } pageInfo { hasNextPage endCursor } } } }";
const ITEMS_QUERY: &str = "query($id:ID!, $cursor:String) { node(id:$id) { ... on ProjectV2 { items(first:100, after:$cursor) { nodes { isArchived repo:fieldValueByName(name:\"Repo\") { ... on ProjectV2ItemFieldTextValue { text } ... on ProjectV2ItemFieldSingleSelectValue { name } } content { ... on Issue { number repository { nameWithOwner } } } } pageInfo { hasNextPage endCursor } } } } }";

pub(crate) struct Room {
    pub tag: String,
    pub label: String,
    target: String,
    window: String,
}

pub(crate) fn lint(home: &Path, settings: &Value, number: u32) -> io::Result<String> {
    let body = card_body(settings, number)?;
    let mut result = super::board_skills::lint(home, settings, &body, number)?;
    if super::board_host::lint_model(&body, settings)? {
        result.push_str("\nNote: legacy ## Complexity is ignored; the orchestrator decides whether to delegate.");
    }
    Ok(result)
}

pub(super) fn card_body(settings: &Value, number: u32) -> io::Result<String> {
    let repo = board_repo(settings)?;
    let response = Command::new("gh")
        .args([
            "api",
            "--hostname",
            "github.com",
            &format!("repos/{repo}/issues/{number}"),
        ])
        .output()?;
    if !response.status.success() {
        return Err(invalid("could not read the configured board issue"));
    }
    let issue = yaml::parse_bytes(&response.stdout)
        .map_err(|_| invalid("GitHub returned an invalid issue"))?;
    if value_at(&issue, &["number"]).and_then(as_u32) != Some(number)
        || value_at(&issue, &["pull_request"]).is_some()
    {
        return Err(invalid("GitHub did not return the requested board issue"));
    }
    let card = crate::core::board::Card::parse(&issue)?;
    if crate::core::board_epic::is_epic(&card) {
        let epic = crate::core::board_epic::Epic::parse(&card.body)?;
        let next = epic
            .next()
            .ok_or_else(|| invalid("Epic has no unchecked milestones"))?;
        Ok(epic.scoped_body(next))
    } else {
        Ok(card.body)
    }
}

fn board_repo(settings: &Value) -> io::Result<&str> {
    setting_string(settings, &["board", "repo"])
        .filter(|value| valid_repo(value))
        .ok_or_else(|| invalid("configured board repository is invalid"))
}

pub(crate) fn card_root(home: &Path, settings: &Value, number: u32) -> io::Result<PathBuf> {
    if number == 0 {
        return Err(invalid("issue number must be positive"));
    }
    let board_repo = board_repo(settings)?;
    let project = setting_string(settings, &["board", "project"])
        .ok_or_else(|| invalid("configured board project is missing"))?;
    let (owner, name) = split_repo(board_repo)?;
    let project_id = configured_project_id(owner, name, project)?;
    let repo = issue_repository(&project_id, number)?;
    let response = Command::new("gh")
        .args(["api", "--hostname", "github.com", &format!("repos/{repo}")])
        .output()?;
    let private = yaml::parse_bytes(&response.stdout)
        .ok()
        .is_some_and(|value| {
            value_at(&value, &["private"]).and_then(as_bool) == Some(true)
                && value_at(&value, &["full_name"])
                    .and_then(as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case(&repo))
        });
    if !response.status.success() || !private {
        return Err(invalid("board issue repository must be private"));
    }
    matching_workspace(home, settings, &repo)
}

pub(crate) fn rooms() -> Vec<Room> {
    let Ok(socket) = tmux_socket() else {
        return Vec::new();
    };
    let output = match Command::new("tmux")
        .args(["-N", "-S"])
        .arg(socket)
        .args(["list-sessions", "-F", SESSION_FORMAT])
        .output()
    {
        Ok(result) if result.status.success() => result,
        _ => return Vec::new(),
    };
    let mut rooms = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let fields = line.split('\t').collect::<Vec<_>>();
        let [name, tag, kind, "working", card, window, current, "0"] = fields.as_slice() else {
            continue;
        };
        if !valid_tag(tag)
            || *name != session_name(tag)
            || *kind != "YOU"
            || window != current
            || !valid_window(window)
        {
            continue;
        }
        let label = if !card.is_empty() && card.bytes().all(|byte| byte.is_ascii_digit()) {
            format!("{kind} {tag} · #{card}")
        } else {
            format!("{kind} {tag}")
        };
        rooms.push(Room {
            tag: (*tag).into(),
            label,
            target: format!("={name}:"),
            window: (*window).into(),
        });
    }
    rooms
}

pub(crate) fn attach(room: &Room, takeover: bool) -> io::Error {
    if !valid_tag(&room.tag) || room.target != format!("={}:", session_name(&room.tag)) {
        return invalid("unsafe board room target");
    }
    let socket = match tmux_socket() {
        Ok(socket) => socket,
        Err(error) => return error,
    };
    let prefix = Command::new("tmux")
        .args(["-N", "-S"])
        .arg(&socket)
        .args(["show-options", "-v", "-t", &room.target, "prefix"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok());
    if let Some(prefix) = prefix
        .as_deref()
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty() && prefix.bytes().all(|byte| byte.is_ascii_graphic()))
    {
        eprintln!(
            "{} {} · press {prefix} then d to leave",
            if takeover { "Taking over" } else { "Watching" },
            room.label
        );
    }
    let guard = format!(
        "#{{&&:#{{==:#{{@strm_tag}},{tag}}},#{{&&:#{{==:#{{@strm_state}},working}},#{{&&:#{{==:#{{@strm_window}},{window}}},#{{&&:#{{==:#{{window_name}},{window}}},#{{==:#{{pane_dead}},0}}}}}}}}}}",
        tag = room.tag, window = room.window,
    );
    let attach = format!(
        "attach-session -t {}{}",
        room.target,
        if takeover { "" } else { " -r" }
    );
    Command::new("tmux")
        .args(["-N", "-S"])
        .arg(socket)
        .args([
            "if-shell",
            "-F",
            "-t",
            &room.target,
            &guard,
            &attach,
            "display-message -p 'That AI session has changed; choose again.'",
        ])
        .exec()
}

fn setting_string<'a>(settings: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut current = settings;
    for key in path {
        current = match current {
            Value::Mapping(map) => map.get(key)?,
            _ => return None,
        };
    }
    match current {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn matching_workspace(_home: &Path, settings: &Value, expected: &str) -> io::Result<PathBuf> {
    let workspaces = match settings {
        Value::Mapping(map) => map.get("workspaces"),
        _ => None,
    };
    let Some(Value::Mapping(workspaces)) = workspaces else {
        return Err(invalid("no configured workspace matches the repository"));
    };
    let expected = expected.to_ascii_lowercase();
    let mut matches = Vec::new();
    for (path, _) in workspaces.iter() {
        let configured = Path::new(path);
        if !configured.is_absolute() {
            continue;
        }
        let Ok(root) = super::launch::owned_directory(configured) else {
            continue;
        };
        if !root
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|info| info.file_type().is_file() || info.file_type().is_dir())
        {
            continue;
        }
        let mut git = Command::new("git");
        for (key, _) in env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
        {
            git.env_remove(key);
        }
        let Ok(remote) = git
            .args(["-C"])
            .arg(&root)
            .args(["config", "--local", "--get", "remote.origin.url"])
            .output()
        else {
            continue;
        };
        if remote.status.success()
            && github_repo(String::from_utf8_lossy(&remote.stdout).trim())
                .is_some_and(|repo| repo.eq_ignore_ascii_case(&expected))
        {
            matches.push(root);
        }
    }
    matches.sort();
    matches.dedup();
    match matches.len() {
        1 => Ok(matches.remove(0)),
        0 => Err(invalid(
            "no configured checkout matches the repository origin",
        )),
        _ => Err(invalid(
            "multiple configured checkouts match the repository origin",
        )),
    }
}

fn github_repo(remote: &str) -> Option<String> {
    let value = remote
        .strip_prefix("https://github.com/")
        .or_else(|| remote.strip_prefix("git@github.com:"))
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))?;
    let value = value.strip_suffix('/').unwrap_or(value);
    let value = value.strip_suffix(".git").unwrap_or(value);
    valid_repo(value).then(|| value.to_ascii_lowercase())
}

fn configured_project_id(owner: &str, name: &str, title: &str) -> io::Result<String> {
    let mut cursor = None;
    let mut selected = None;
    loop {
        let mut variables = vec![("owner", owner), ("name", name)];
        if let Some(cursor) = cursor.as_deref() {
            variables.push(("cursor", cursor));
        }
        let response = graphql(PROJECT_QUERY, &variables)?;
        if value_at(&response, &["data", "repository", "isPrivate"]).and_then(as_bool) != Some(true)
        {
            return Err(invalid("configured board repository must be private"));
        }
        let projects = value_at(&response, &["data", "repository", "projectsV2", "nodes"])
            .and_then(as_sequence)
            .ok_or_else(|| invalid("configured board project was not found"))?;
        for candidate in projects {
            if value_at(candidate, &["title"]).and_then(as_str) != Some(title)
                || value_at(candidate, &["closed"]).and_then(as_bool) != Some(false)
                || value_at(candidate, &["owner", "login"])
                    .and_then(as_str)
                    .is_none_or(|login| !login.eq_ignore_ascii_case(owner))
            {
                continue;
            }
            if selected.is_some() {
                return Err(invalid("more than one configured board project matches"));
            }
            if value_at(candidate, &["public"]).and_then(as_bool) != Some(false) {
                return Err(invalid("board project must be private"));
            }
            selected = value_at(candidate, &["id"])
                .and_then(as_str)
                .map(str::to_owned);
        }
        let (has_next, next_cursor) = page_info(&response, &["data", "repository", "projectsV2"])?;
        if !has_next {
            break;
        }
        cursor = Some(next_cursor.ok_or_else(|| invalid("GitHub omitted the board cursor"))?);
    }
    selected.ok_or_else(|| invalid("configured board project was not found"))
}

fn issue_repository(project_id: &str, number: u32) -> io::Result<String> {
    let mut cursor = None;
    let mut found = None;
    loop {
        let mut variables = vec![("id", project_id)];
        if let Some(cursor) = cursor.as_deref() {
            variables.push(("cursor", cursor));
        }
        let response = graphql(ITEMS_QUERY, &variables)?;
        let items = value_at(&response, &["data", "node", "items", "nodes"])
            .and_then(as_sequence)
            .ok_or_else(|| invalid("configured board issue was not found"))?;
        for item in items {
            if value_at(item, &["isArchived"]).and_then(as_bool) == Some(true)
                || value_at(item, &["content", "number"]).and_then(as_u32) != Some(number)
            {
                continue;
            }
            if found.is_some() {
                return Err(invalid("issue number matches more than one board item"));
            }
            let override_repo = value_at(item, &["repo", "text"])
                .and_then(as_str)
                .or_else(|| value_at(item, &["repo", "name"]).and_then(as_str))
                .unwrap_or("")
                .trim();
            let content_repo = value_at(item, &["content", "repository", "nameWithOwner"])
                .and_then(as_str)
                .unwrap_or("");
            let repo = if override_repo.is_empty() {
                content_repo
            } else {
                override_repo
            };
            if !valid_repo(repo) {
                return Err(invalid("board issue Repo value is invalid"));
            }
            found = Some(repo.to_ascii_lowercase());
        }
        let (has_next, next_cursor) = page_info(&response, &["data", "node", "items"])?;
        if !has_next {
            break;
        }
        cursor = Some(next_cursor.ok_or_else(|| invalid("GitHub omitted the issue cursor"))?);
    }
    found.ok_or_else(|| invalid("issue was not found on the configured board"))
}

fn graphql(query: &str, variables: &[(&str, &str)]) -> io::Result<Value> {
    let mut command = Command::new("gh");
    command
        .args(["api", "--hostname", "github.com", "graphql", "-f"])
        .arg(format!("query={query}"));
    for (name, value) in variables {
        command.arg("-f").arg(format!("{name}={value}"));
    }
    let result = command.output()?;
    if !result.status.success() {
        return Err(invalid("could not read the configured board issue"));
    }
    yaml::parse_bytes(&result.stdout)
        .map_err(|_| invalid("GitHub returned an invalid board response"))
}

fn page_info(value: &Value, path: &[&str]) -> io::Result<(bool, Option<String>)> {
    let mut page_path = path.to_vec();
    page_path.push("pageInfo");
    let page =
        value_at(value, &page_path).ok_or_else(|| invalid("GitHub omitted pagination data"))?;
    let has_next = value_at(page, &["hasNextPage"])
        .and_then(as_bool)
        .ok_or_else(|| invalid("GitHub returned invalid pagination data"))?;
    let cursor = value_at(page, &["endCursor"])
        .and_then(as_str)
        .map(str::to_owned);
    Ok((has_next, cursor))
}

fn value_at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for key in path {
        current = match current {
            Value::Mapping(map) => map.get(key)?,
            _ => return None,
        };
    }
    Some(current)
}

fn as_sequence(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Sequence(items) => Some(items),
        _ => None,
    }
}

fn as_str(value: &Value) -> Option<&str> {
    match value {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        _ => None,
    }
}

fn as_u32(value: &Value) -> Option<u32> {
    match value {
        Value::Integer(value) => value.parse().ok(),
        _ => None,
    }
}

pub(super) fn valid_repo(value: &str) -> bool {
    let mut parts = value.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    valid_segment(owner, true) && valid_segment(name, false)
}

fn split_repo(value: &str) -> io::Result<(&str, &str)> {
    let (owner, name) = value
        .split_once('/')
        .ok_or_else(|| invalid("invalid repository"))?;
    Ok((owner, name))
}

fn valid_segment(value: &str, owner: bool) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.is_ascii()
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || byte == b'-'
                || (!owner && (byte == b'_' || byte == b'.'))
        })
        && value != "."
        && value != ".."
}

fn valid_tag(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 48
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn session_name(tag: &str) -> String {
    format!("strm-{}", tag.replace('.', "~"))
}

fn valid_window(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn tmux_socket() -> io::Result<PathBuf> {
    let runtime = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", getuid().as_raw())));
    let parent = runtime.join("strm-tmux");
    super::sessions::directory(&parent)?;
    let socket = parent.join("tmux.sock");
    let metadata = fs::symlink_metadata(&socket)?;
    if !metadata.file_type().is_socket()
        || metadata.uid() != getuid().as_raw()
        || metadata.mode() & 0o022 != 0
    {
        return Err(invalid("Unsafe Storm tmux socket"));
    }
    Ok(socket)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
