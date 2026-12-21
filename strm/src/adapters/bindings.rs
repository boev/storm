use std::{
    env,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
};

use super::{files::SystemFiles, launch, omp, sessions};
use crate::core::{
    config_format::flow,
    setup::{mapping, object, string},
    yaml::{self, Value},
};

// Use the pinned OMP's native owner-level MCP file as the sole bindings source.
// Only parse names for the discovery fence; OMP reads the definitions unchanged.
pub(crate) fn apply(
    command: &mut Command,
    home: &Path,
    state: &Path,
    profile_settings: &Value,
) -> io::Result<()> {
    let (directory, root, profile) = scope(home)?;
    let source = directory.join("mcp.json");
    // OMP loads workspace dotenv before discovery. Keep its file lookup aligned
    // with the owner directory checked here, without editing OMP's settings.
    let scope_env = [
        ("PI_CODING_AGENT_DIR", directory.into_os_string()),
        ("PI_CONFIG_DIR", root.into()),
        ("OMP_PROFILE", profile.clone().into()),
        ("PI_PROFILE", profile.into()),
    ];
    command.envs(scope_env.iter().map(|(key, value)| (*key, value)));
    let bytes = match SystemFiles::open_regular(&source) {
        Ok(input) => {
            let mut bytes = Vec::new();
            input.take(128 * 1024 + 1).read_to_end(&mut bytes)?;
            if bytes.len() > 128 * 1024 {
                return Err(invalid("MCP bindings exceed 128 KiB"));
            }
            Some(bytes)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut names = Vec::new();
    if let Some(bytes) = bytes {
        let parsed =
            yaml::parse_bytes(&bytes).map_err(|_| invalid("MCP bindings are not valid JSON"))?;
        let config = mapping(&parsed)
            .and_then(|root| root.get("mcpServers"))
            .and_then(mapping)
            .ok_or_else(|| invalid("MCP bindings need an mcpServers object"))?;
        for (name, server) in config.iter() {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
                || mapping(server).is_none()
            {
                return Err(invalid("Invalid MCP binding name or definition"));
            }
            names.push(string(name));
        }
    }
    let configured = launch::field(profile_settings, "omp")
        .and_then(|omp| launch::field(omp, "mcp"))
        .and_then(|mcp| launch::field(mcp, "allowedServers"));
    if let Some(configured) = configured {
        narrow(&mut names, configured)?;
    }
    if !names.is_empty() {
        let mut probe = Command::new(command.get_program());
        if let Some(cwd) = command.get_current_dir() {
            probe.current_dir(cwd);
        }
        probe.envs(scope_env);
        let native = omp::read_config(&mut probe, "mcp.allowedServers")?;
        narrow(&mut names, &native)?;
    }
    // The pinned OMP treats an empty list as unrestricted and compares entries
    // against string server names without coercion.
    if names.is_empty() {
        names.push(Value::Bool(false));
    }
    let settings = object([(
        "mcp",
        object([
            ("enableProjectConfig", Value::Bool(false)),
            ("shared", Value::Bool(false)),
            ("allowedServers", Value::Sequence(names)),
        ]),
    )]);
    let bytes = flow(&settings, true);
    let file = launch::addressed(state, bytes.as_bytes(), ".mcp-overlay.json")?;
    command.arg("--config").arg(file);
    Ok(())
}

fn narrow(names: &mut Vec<Value>, allowed: &Value) -> io::Result<()> {
    let Value::Sequence(allowed) = allowed else {
        return Err(invalid("OMP MCP allowedServers must be a list"));
    };
    // OMP treats a configured empty list as unrestricted.
    if !allowed.is_empty() {
        names.retain(|name| allowed.contains(name));
    }
    Ok(())
}

fn scope(home: &Path) -> io::Result<(PathBuf, String, String)> {
    let profile = env::var("OMP_PROFILE")
        .or_else(|_| env::var("PI_PROFILE"))
        .unwrap_or_default();
    let profile = match profile.trim() {
        "" => "default",
        profile => profile,
    };
    let root = env::var("PI_CONFIG_DIR")
        .ok()
        .filter(|value| !value.is_empty());
    let root = root.as_deref().unwrap_or(".omp");
    let directory = if profile != "default" {
        if !profile.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            || profile.ends_with('.')
            || profile.len() > 64
            || !profile
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
        {
            return Err(invalid("Invalid OMP profile name"));
        }
        home.join(root).join("profiles").join(profile).join("agent")
    } else if env::var_os("PI_CODING_AGENT_DIR").is_some_and(|path| !path.is_empty()) {
        sessions::agent_directory(home)
    } else {
        home.join(root).join("agent")
    };
    Ok((directory, root.to_owned(), profile.to_owned()))
}

fn invalid(message: &str) -> io::Error {
    io::Error::other(message)
}
