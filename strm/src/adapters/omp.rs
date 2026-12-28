use crate::core::{
    launch_config::{self, Inputs},
    yaml::{self, Mapping, Value},
};
use crate::ports::Files;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

pub(crate) fn inputs(profile: &Value, home: &Path, root: &Path) -> io::Result<Inputs> {
    let data_home = data_home(home);
    let (package, tools) = locations(&data_home)?;
    let omp = omp_binary(&package, &tools)?;
    inputs_for_pin(profile, home, root, &data_home, &package, &omp)
}

pub(super) fn locations(local_tools: &Path) -> io::Result<(PathBuf, PathBuf)> {
    Ok(super::release_store::native_package()?
        .unwrap_or_else(|| (source_package(), local_tools.to_path_buf())))
}

pub(crate) fn inputs_for_pin(
    profile: &Value,
    home: &Path,
    root: &Path,
    data_home: &Path,
    package: &Path,
    omp: &Path,
) -> io::Result<Inputs> {
    let profile_mapping =
        as_mapping(profile).ok_or_else(|| invalid("Storm profile must be a mapping"))?;
    let omp_settings =
        mapping(profile_mapping, "omp").ok_or_else(|| invalid("OMP settings must be a mapping"))?;
    let models =
        mapping(profile_mapping, "models").ok_or_else(|| invalid("models must be a mapping"))?;
    let mut result = Inputs::default();

    if mapping(omp_settings, "task").is_some_and(|task| task.contains_key("disabledAgents")) {
        result.native_disabled_agents = Some(config_get(omp, root, "task.disabledAgents")?);
    }
    if models.keys().next().is_some() {
        result.native_model_roles = Some(config_get(omp, root, "modelRoles")?);
    }
    let providers =
        text(profile_mapping.get("providers")).ok_or_else(|| invalid("providers must be text"))?;
    if !matches!(providers, "all" | "custom") {
        read_catalog(omp, root, profile, &mut result)?;
    }
    result.native_disabled_providers = Some(config_get(omp, root, "disabledProviders")?);
    result.skill_directories = skill_directories(profile_mapping, home, data_home, package)?;
    Ok(result)
}

pub(super) fn source_package() -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../controller");
    source.canonicalize().unwrap_or(source)
}

pub(crate) fn data_home(home: &Path) -> PathBuf {
    super::profile::data(home).join("storm")
}

pub(super) fn tool_lock(package: &Path) -> io::Result<Value> {
    if crate::core::version::is_dev_build() {
        return parse_value(
            &super::release_tools::dev_lock(package)?,
            "Invalid dev lock",
        );
    }
    read_value(&package.join("lock.json"), "release lock is unavailable")
}

pub(crate) fn dev_omp(home: &Path, install: bool) -> io::Result<(Option<String>, String)> {
    let data = data_home(home);
    let bytes = super::release_tools::dev_lock(&source_package())?;
    if install {
        super::release_tools::sync_dev_tools(&bytes, &data)?;
    }
    let lock = parse_value(&bytes, "Invalid dev lock")?;
    let lock = as_mapping(&lock).ok_or_else(|| invalid("Invalid dev lock"))?;
    let channel = mapping(lock, "tools")
        .and_then(|tools| mapping(tools, "omp"))
        .ok_or_else(|| invalid("Missing OMP channel"))?;
    let pin = super::release_tools::tested_omp(lock);
    let tested = pin
        .and_then(|pin| text(pin.get("version")))
        .ok_or_else(|| invalid("No OMP pin for this platform"))?;
    let selected = super::release_tools::cached_pin("omp", channel, &data, pin)?;
    let version = selected.as_ref().and_then(|pin| text(pin.get("version")));
    Ok((version.map(str::to_owned), tested.to_owned()))
}

pub(crate) fn omp_binary(package: &Path, data_home: &Path) -> io::Result<PathBuf> {
    let lock = tool_lock(package)?;
    tool_path(&lock, data_home, "omp")
}

pub(super) fn tool_path(lock: &Value, data: &Path, name: &str) -> io::Result<PathBuf> {
    let lock = as_mapping(lock).ok_or_else(|| invalid("Invalid release lock"))?;
    let tool = mapping(lock, "tools")
        .and_then(|tools| mapping(tools, name))
        .ok_or_else(|| invalid("Release lock has no tool pin"))?;
    let requested = text(tool.get("version")).ok_or_else(|| invalid("Tool lock has no version"))?;
    let executable =
        text(tool.get("executable")).ok_or_else(|| invalid("Tool lock has no executable"))?;
    if !safe_version(requested) || !safe_relative_path(executable) {
        return Err(invalid("Tool lock has an unsafe path"));
    }
    let root = data.join("tools").join(name);
    if requested == "latest" {
        if !lock.contains_key("platforms") || lock.contains_key("platform") {
            return Err(invalid("Managed tools require a fixed version"));
        }
        let tested = if name == "omp" && crate::core::version::is_dev_build() {
            super::release_tools::tested_omp(lock)
        } else {
            None
        };
        let pin = super::release_tools::cached_pin(name, tool, data, tested)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("No verified {name} is installed"),
            )
        })?;
        let version = text(pin.get("version")).ok_or_else(|| invalid("Tool pin has no version"))?;
        return Ok(root.join(version).join(executable));
    }
    let path = root.join(requested).join(executable);
    super::files::SystemFiles::owned_executable(&path)?;
    Ok(path)
}

fn safe_version(value: &str) -> bool {
    let mut components = Path::new(value).components();
    !value.is_empty()
        && !value.contains('/')
        && !value.contains('\\')
        && matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

pub(super) fn safe_relative_path(value: &str) -> bool {
    !value.is_empty()
        && !value.contains('\\')
        && Path::new(value)
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}

fn config_get(omp: &Path, root: &Path, key: &str) -> io::Result<Value> {
    let mut command = Command::new(omp);
    command.current_dir(root);
    read_config(&mut command, key)
}

pub(super) fn read_config(command: &mut Command, key: &str) -> io::Result<Value> {
    let output = command
        .args(["config", "get", key, "--json"])
        .env("OMP_SKIP_SETUP", "1")
        .env("PI_CONFIG_FILES", "")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(invalid("OMP could not read native launch settings"));
    }
    let value = parse_value(&output.stdout, "OMP returned invalid launch settings")?;
    as_mapping(&value)
        .and_then(|document| document.get("value"))
        .cloned()
        .ok_or_else(|| invalid("OMP returned no native launch setting"))
}

/// Listing models makes OMP contact open catalogs, so the uninvited providers are
/// blocked for this call as well. The arguments stay plain; the block arrives on stdin.
pub(super) fn list_models(
    omp: &Path,
    folder: &Path,
    all: bool,
    settings: Option<&Value>,
) -> io::Result<Output> {
    // A launch passes the workspace it opens; setup falls back to the current one.
    let current = match settings {
        Some(_) => None,
        None => super::profile::locate().ok().and_then(|at| {
            crate::usecases::config::read(
                &super::files::SystemFiles,
                &at.profile,
                &at.home,
                &at.root,
            )
            .ok()
        }),
    };
    let empty = Mapping::default();
    let profile = settings
        .or(current.as_ref())
        .and_then(as_mapping)
        .unwrap_or(&empty);
    let blocked = serde_json::json!({"disabledProviders": launch_config::catalog_block(profile)});
    let address = launch_config::local_base_url_from_mapping(profile)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let mut command = Command::new("/usr/bin/timeout");
    command
        .args(["-k", "1", "60"])
        .arg(omp)
        .args(["models", "--json", "--no-extensions"]);
    if all {
        command.args(["--kind", "all"]);
    }
    if let Some(address) = address {
        command.env("LLAMA_CPP_BASE_URL", address);
    }
    let mut child = command
        .current_dir(folder)
        .env("OMP_SKIP_SETUP", "1")
        .env("PI_CONFIG_FILES", "/dev/stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        // OMP reports an unreadable list itself; a closed pipe here is not the error to show.
        let _ = input.write_all(blocked.to_string().as_bytes());
    }
    child.wait_with_output()
}

fn read_catalog(omp: &Path, root: &Path, profile: &Value, inputs: &mut Inputs) -> io::Result<()> {
    let output = list_models(omp, root, true, Some(profile))?;
    if !output.status.success() {
        return Err(invalid("OMP could not read its native model catalog"));
    }
    let document = parse_value(&output.stdout, "OMP returned an invalid model catalog")?;
    let rows = as_mapping(&document)
        .and_then(|document| document.get("models"))
        .and_then(sequence)
        .ok_or_else(|| invalid("OMP returned an invalid model catalog"))?;
    for row in rows {
        let Some(row) = as_mapping(row) else { continue };
        // Search engines and local speech models are not model providers.
        if text(row.get("kind")).is_some_and(|kind| kind != "chat") {
            continue;
        }
        let (Some(provider), Some(selector)) =
            (text(row.get("provider")), text(row.get("selector")))
        else {
            continue;
        };
        if !valid_provider(provider)
            || selector.chars().count() > 4096
            || selector.bytes().any(|byte| byte < 32 || byte == 127)
            || !selector
                .strip_prefix(provider)
                .is_some_and(|rest| rest.starts_with('/'))
        {
            continue;
        }
        inputs.available_providers.insert(provider.to_owned());
    }
    Ok(())
}

pub(super) fn skill_directories(
    profile: &Mapping,
    home: &Path,
    data_home: &Path,
    package: &Path,
) -> io::Result<Vec<String>> {
    let mut folders = vec![package
        .join("catalog/skills")
        .to_string_lossy()
        .into_owned()];
    if profile
        .get("packs")
        .and_then(sequence)
        .is_some_and(|packs| packs.iter().any(|pack| text(Some(pack)) == Some("board")))
    {
        let folder = if package
            == Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../controller")
                .canonicalize()
                .unwrap_or_default()
        {
            package.join("../packs/board").canonicalize()?
        } else {
            package.join("packs/board")
        };
        super::files::SystemFiles::owned_regular(&folder.join("SKILL.md"))?;
        folders.push(folder.to_string_lossy().into_owned());
    }
    let user_skills = data_home.join("skills");
    if user_skills.is_dir() {
        folders.push(user_skills.to_string_lossy().into_owned());
    }
    for (_, path) in super::skills::Store::new(home)?.list()? {
        if let Some(folder) = path.parent().and_then(Path::parent) {
            if folder != user_skills {
                let folder = folder.to_string_lossy();
                if !folders.iter().any(|entry| entry == folder.as_ref()) {
                    folders.push(folder.into_owned());
                }
            }
        }
    }
    folders.extend(
        active_pack_skill_directories(profile, data_home)?
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned()),
    );
    if matches!(profile.get("claude_code_skills"), Some(Value::Bool(true))) {
        folders.push(home.join(".claude/skills").to_string_lossy().into_owned());
    }
    Ok(folders)
}

pub(super) fn active_pack_skill_directories(
    profile: &Mapping,
    data_home: &Path,
) -> io::Result<Vec<PathBuf>> {
    Ok(active_pack_skills(profile, data_home)?
        .into_iter()
        .map(|(_, path)| path)
        .collect())
}

pub(super) fn active_pack_skills(
    profile: &Mapping,
    data_home: &Path,
) -> io::Result<Vec<(String, PathBuf)>> {
    let mut skills = Vec::new();
    if let Some(packs) = profile.get("packs").and_then(sequence) {
        let packs_root = data_home.join("packs");
        for pack in packs {
            let name = text(Some(pack)).ok_or_else(|| invalid("profile pack name is invalid"))?;
            if !crate::core::pack::name(name) {
                return Err(invalid("profile pack name is invalid"));
            }
            let folder = packs_root.join(name);
            let checked = crate::adapters::packs::Store::load_active(&folder, name)?;
            if checked.built_in {
                continue;
            }
            skills.extend(checked.skills.into_iter().map(|skill| {
                let folder = if skill.path.as_os_str().is_empty() {
                    folder.clone()
                } else {
                    folder.join(skill.path)
                };
                (skill.name, folder)
            }));
        }
    }
    Ok(skills)
}

fn valid_provider(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn read_value(path: &Path, message: &'static str) -> io::Result<Value> {
    let bytes = super::files::SystemFiles
        .read(path)
        .map_err(|_| invalid(message))?;
    parse_value(&bytes, message)
}

fn parse_value(bytes: &[u8], message: &'static str) -> io::Result<Value> {
    yaml::parse_bytes(bytes).map_err(|_| invalid(message))
}

fn as_mapping(value: &Value) -> Option<&Mapping> {
    if let Value::Mapping(map) = value {
        Some(map)
    } else {
        None
    }
}

fn mapping<'a>(parent: &'a Mapping, key: &str) -> Option<&'a Mapping> {
    parent.get(key).and_then(as_mapping)
}

fn sequence(value: &Value) -> Option<&[Value]> {
    if let Value::Sequence(items) = value {
        Some(items)
    } else {
        None
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    if let Some(Value::String(text)) = value {
        Some(text)
    } else {
        None
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::other(message)
}

#[cfg(all(test, unix))]
mod tests {
    use super::list_models;
    use crate::core::yaml;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn model_catalog_uses_the_matching_launch_address() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("strm-omp-catalog-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let omp = root.join("omp");
        fs::write(
            &omp,
            r#"#!/bin/sh
printf '{"address":"%s"}' "$LLAMA_CPP_BASE_URL"
"#,
        )
        .unwrap();
        fs::set_permissions(&omp, fs::Permissions::from_mode(0o700)).unwrap();
        let profile = yaml::parse(
            r#"models: {default: llama.cpp/demo}
local_ai: [{name: Fixture, url: "http://localhost:9123/", runs_on: gpu, model: demo}]"#,
        )
        .unwrap();
        let output = list_models(&omp, &root, true, Some(&profile)).unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("http://127.0.0.1:9123"));
        fs::remove_dir_all(root).unwrap();
    }
}
