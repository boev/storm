use crate::core::{
    config, config_format,
    yaml::{self, Mapping, Value},
};
use crate::ports::{Editor, Files};
use std::{
    fmt, io,
    path::{Path, PathBuf},
};

const PROFILE_MODE: u32 = 0o600;

#[derive(Debug)]
pub enum ReadError {
    Read(io::Error),
    Change(io::Error),
    Editor(io::Error),
    Config(config::ConfigError),
    Root(PathBuf),
    Conflict,
}

impl fmt::Display for ReadError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(out, "cannot read storm.yml: {error}"),
            Self::Change(error) => write!(out, "cannot update storm.yml: {error}"),
            Self::Editor(error) => write!(out, "{error}; configuration was not changed"),
            Self::Config(error) => error.fmt(out),
            Self::Root(path) => write!(out, "{}: Storm config must be a mapping", path.display()),
            Self::Conflict => out.write_str(
                "configuration changed while the editor was open; reopen it and try again",
            ),
        }
    }
}

pub struct Location<'a> {
    pub path: &'a Path,
    pub home: &'a Path,
    pub root: &'a Path,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Mutation {
    Set {
        key: String,
        value: String,
        workspace: bool,
    },
    Unset {
        key: String,
        workspace: bool,
    },
    Edit {
        workspace: bool,
    },
}

pub fn read(files: &dyn Files, path: &Path, home: &Path, root: &Path) -> Result<Value, ReadError> {
    let input = match files.read(path) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(ReadError::Read(error)),
    };
    config::effective(&input, home, root).map_err(|error| match error {
        config::ConfigError::Root => ReadError::Root(path.into()),
        other => ReadError::Config(other),
    })
}

pub(crate) fn descriptions(
    files: &dyn Files,
    location: &Location<'_>,
    keys: &[&str],
) -> Result<Vec<Mapping>, ReadError> {
    let (_, profile) = read_profile(files, location.path)?;
    config::describe(&profile, location.path, location.home, location.root, keys)
        .map_err(ReadError::Config)
}

pub fn change(
    files: &dyn Files,
    editor: &dyn Editor,
    location: Location<'_>,
    mutation: Mutation,
) -> Result<Value, ReadError> {
    match mutation {
        Mutation::Set {
            key,
            value,
            workspace,
        } => set(files, location, &key, &value, workspace, None),
        Mutation::Unset { key, workspace } => unset(files, location, &key, workspace),
        Mutation::Edit { workspace } => edit(files, editor, location, workspace),
    }
}

fn set(
    files: &dyn Files,
    location: Location<'_>,
    key: &str,
    raw_value: &str,
    workspace: bool,
    visible: Option<&dyn Fn(&Value) -> bool>,
) -> Result<Value, ReadError> {
    let value = config::parse_config_flow(raw_value).map_err(ReadError::Config)?;
    config::check_set(key, &value, workspace).map_err(ReadError::Config)?;
    let _guard = files
        .settings_lock(location.path)
        .map_err(ReadError::Change)?;
    let (previous, mut profile) = read_raw_profile(files, location.path)?;
    if visible.is_none() {
        config::canonicalize_roles(&mut profile);
    }
    apply_set(&mut profile, location.root, key, value, workspace, visible)?;
    if visible.is_some() {
        // Explain validates the effective result on a copy, without migrating
        // legacy aliases or normalizing unrelated settings in the saved map.
        let result = config::explain(
            &profile,
            key,
            location.path,
            location.home,
            location.root,
            false,
        )
        .map_err(ReadError::Config)?;
        let content = config_format::dump(&profile, &leading_header(previous.as_deref())?);
        if parse_profile(content.as_bytes(), location.path)
            .ok()
            .as_ref()
            != Some(&profile)
        {
            return Err(ReadError::Config(config::ConfigError::Invalid(
                "Save would change the settings format; edit storm.yml locally".into(),
            )));
        }
        files
            .replace(
                location.path,
                previous.as_deref(),
                content.as_bytes(),
                PROFILE_MODE,
            )
            .map_err(ReadError::Change)?;
        return Ok(result);
    }
    let mut profile = config::versioned(&profile);
    config::prepare_write(&mut profile, location.home).map_err(ReadError::Config)?;
    save(files, location.path, previous.as_deref(), &profile)?;
    config::explain(
        &profile,
        key,
        location.path,
        location.home,
        location.root,
        false,
    )
    .map_err(ReadError::Config)
}

pub(crate) fn set_visible(
    files: &dyn Files,
    location: Location<'_>,
    key: &str,
    value: &str,
    workspace: bool,
    visible: impl Fn(&Value) -> bool,
) -> Result<(), ReadError> {
    set(files, location, key, value, workspace, Some(&visible)).map(drop)
}

pub(crate) fn update_visible(
    files: &dyn Files,
    location: Location<'_>,
    update: impl FnOnce(&mut Mapping, &Value) -> Result<(), config::ConfigError>,
) -> Result<(), ReadError> {
    let _guard = files
        .settings_lock(location.path)
        .map_err(ReadError::Change)?;
    let (previous, mut profile) = read_raw_profile(files, location.path)?;
    let effective = config::effective(
        previous.as_deref().unwrap_or_default(),
        location.home,
        location.root,
    )
    .map_err(ReadError::Config)?;
    update(&mut profile, &effective).map_err(ReadError::Config)?;
    config::explain(
        &profile,
        "models",
        location.path,
        location.home,
        location.root,
        false,
    )
    .map_err(ReadError::Config)?;
    let content = config_format::dump(&profile, &leading_header(previous.as_deref())?);
    if parse_profile(content.as_bytes(), location.path)
        .ok()
        .as_ref()
        != Some(&profile)
    {
        return Err(ReadError::Config(config::ConfigError::Invalid(
            "Save would change the settings format; edit storm.yml locally".into(),
        )));
    }
    files
        .replace(
            location.path,
            previous.as_deref(),
            content.as_bytes(),
            PROFILE_MODE,
        )
        .map_err(ReadError::Change)
}

fn apply_set(
    profile: &mut Mapping,
    root: &Path,
    key: &str,
    value: Value,
    workspace: bool,
    visible: Option<&dyn Fn(&Value) -> bool>,
) -> Result<(), ReadError> {
    let start = match &value {
        Value::String(value) => match value.as_str() {
            "always" => Some("auto"),
            "ask" => Some("ask"),
            "never" => Some("off"),
            _ => None,
        },
        _ => None,
    };
    if workspace {
        let mut settings = if let Some(visible) = visible {
            let settings = config::raw_workspace_settings(profile, root)
                .map_err(ReadError::Config)?
                .cloned()
                .unwrap_or_default();
            config::check_visible_write(&settings, key, &value, visible)
                .map_err(ReadError::Config)?;
            settings
        } else {
            config::workspace_settings(profile, root).map_err(ReadError::Config)?
        };
        config::set_path(&mut settings, key, value);
        if key == "update.auto" {
            if let Some(start) = start {
                config::set_path(
                    &mut settings,
                    "update.on_start",
                    Value::String(start.into()),
                );
            }
        }
        config::store_workspace(profile, root, settings).map_err(ReadError::Config)
    } else {
        if let Some(visible) = visible {
            config::check_visible_write(profile, key, &value, visible)
                .map_err(ReadError::Config)?;
        }
        config::set_path(profile, key, value);
        if key == "update.auto" {
            if let Some(start) = start {
                config::set_path(profile, "update.on_start", Value::String(start.into()));
            }
        }
        Ok(())
    }
}

fn unset(
    files: &dyn Files,
    location: Location<'_>,
    key: &str,
    workspace: bool,
) -> Result<Value, ReadError> {
    if workspace {
        config::check_workspace_unset(key).map_err(ReadError::Config)?;
    } else {
        config::check_unset(key).map_err(ReadError::Config)?;
    }
    let _guard = files
        .settings_lock(location.path)
        .map_err(ReadError::Change)?;
    let (previous, mut profile) = read_profile(files, location.path)?;
    let scope = if workspace { "workspace" } else { "user" };
    let removed = if workspace {
        let mut settings =
            config::workspace_settings(&profile, location.root).map_err(ReadError::Config)?;
        let removed = config::remove_path(&mut settings, key);
        if removed {
            config::store_workspace(&mut profile, location.root, settings)
                .map_err(ReadError::Config)?;
        }
        removed
    } else {
        config::remove_path(&mut profile, key)
    };
    if !removed {
        return Err(ReadError::Config(config::ConfigError::Invalid(format!(
            "config key is not set in {scope} scope: {key}"
        ))));
    }
    let mut profile = config::versioned(&profile);
    config::prepare_write(&mut profile, location.home).map_err(ReadError::Config)?;
    save(files, location.path, previous.as_deref(), &profile)?;
    config::explain(
        &profile,
        key,
        location.path,
        location.home,
        location.root,
        true,
    )
    .map_err(ReadError::Config)
}

fn edit(
    files: &dyn Files,
    editor: &dyn Editor,
    location: Location<'_>,
    workspace: bool,
) -> Result<Value, ReadError> {
    let (previous, mut profile) = read_profile(files, location.path)?;
    let workspace_input = if workspace {
        let settings =
            config::workspace_settings(&profile, location.root).map_err(ReadError::Config)?;
        Some(config_format::dump(&settings, ""))
    } else {
        None
    };
    let input = workspace_input
        .as_ref()
        .map(String::as_bytes)
        .or(previous.as_deref())
        .unwrap_or(b"version: 1\n");
    let candidate = editor.edit(input).map_err(ReadError::Editor)?;
    let edited = parse_profile(&candidate, location.path)?;
    let before = parse_profile(input, location.path)?;
    config::check_policy(&before, &edited).map_err(ReadError::Config)?;
    let content = if workspace {
        config::validate_workspace(&edited, location.home).map_err(ReadError::Config)?;
        config::store_workspace(&mut profile, location.root, edited).map_err(ReadError::Config)?;
        let mut profile = config::versioned(&profile);
        config::prepare_write(&mut profile, location.home).map_err(ReadError::Config)?;
        config_format::dump(&profile, &leading_header(previous.as_deref())?).into_bytes()
    } else {
        config::validate_profile(&edited, location.home).map_err(ReadError::Config)?;
        candidate
    };

    let _guard = files
        .settings_lock(location.path)
        .map_err(ReadError::Change)?;
    let latest = read_original(files, location.path)?;
    if latest.as_deref() != previous.as_deref() {
        return Err(ReadError::Conflict);
    }
    files
        .replace(location.path, previous.as_deref(), &content, PROFILE_MODE)
        .map_err(ReadError::Change)?;
    Ok(edit_result(location.path))
}

fn read_profile(files: &dyn Files, path: &Path) -> Result<(Option<Vec<u8>>, Mapping), ReadError> {
    let (original, mut profile) = read_raw_profile(files, path)?;
    config::canonicalize_roles(&mut profile);
    Ok((original, profile))
}

fn read_raw_profile(
    files: &dyn Files,
    path: &Path,
) -> Result<(Option<Vec<u8>>, Mapping), ReadError> {
    let original = read_original(files, path)?;
    let profile = match original.as_deref() {
        Some(input) => parse_profile(input, path)?,
        None => Mapping::default(),
    };
    Ok((original, profile))
}

fn read_original(files: &dyn Files, path: &Path) -> Result<Option<Vec<u8>>, ReadError> {
    match files.read(path) {
        Ok(input) => Ok(Some(input)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ReadError::Read(error)),
    }
}

fn parse_profile(input: &[u8], path: &Path) -> Result<Mapping, ReadError> {
    config::parse_profile(input).map_err(|error| match error {
        config::ConfigError::Root => ReadError::Root(path.into()),
        other => ReadError::Config(other),
    })
}

fn save(
    files: &dyn Files,
    path: &Path,
    previous: Option<&[u8]>,
    profile: &Mapping,
) -> Result<(), ReadError> {
    let header = leading_header(previous)?;
    let content = config_format::dump(profile, &header);
    files
        .replace(path, previous, content.as_bytes(), PROFILE_MODE)
        .map_err(ReadError::Change)
}

fn leading_header(input: Option<&[u8]>) -> Result<String, ReadError> {
    let Some(input) = input else {
        return Ok(String::new());
    };
    let text = std::str::from_utf8(input)
        .map_err(|_| ReadError::Config(config::ConfigError::Yaml(yaml::YamlError::Encoding)))?;
    let mut rows = Vec::new();
    for row in text.split([
        '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ]) {
        if row.trim_start().starts_with('#') {
            rows.push(row);
        } else if rows.is_empty() || !row.trim().is_empty() {
            break;
        }
    }
    Ok(rows.join("\n"))
}

fn edit_result(path: &Path) -> Value {
    let mut result = Mapping::default();
    result.insert("path".into(), Value::String(path.display().to_string()));
    result.insert("saved".into(), Value::Bool(true));
    Value::Mapping(result)
}
