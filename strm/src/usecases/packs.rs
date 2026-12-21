use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

use crate::core::{
    pack, skill,
    yaml::{self, Mapping, Value},
};

pub(crate) const MAX_BYTES: usize = 5 * 1024 * 1024;
pub(crate) const MAX_ENTRIES: usize = 400;

#[derive(PartialEq, Eq)]
pub(crate) struct File {
    pub path: PathBuf,
    pub contents: Vec<u8>,
    pub executable: bool,
}

pub(crate) struct Intake {
    pub files: Vec<File>,
    pub directories: Vec<PathBuf>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Skill {
    pub name: String,
    pub path: PathBuf,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Checked {
    pub name: String,
    pub version: String,
    pub files: Vec<File>,
    pub skills: Vec<Skill>,
    pub rules: Vec<PathBuf>,
    pub guardrails: Vec<PathBuf>,
    pub built_in: bool,
}

struct Manifest {
    name: String,
    version: String,
    skills: Vec<PathBuf>,
    rules: Vec<PathBuf>,
    guardrails: Vec<PathBuf>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::other(message)
}

pub(crate) fn builtin_board() -> io::Result<Checked> {
    let manifest = parse_manifest(include_bytes!("../../../packs/board/pack.yml"))?;
    if manifest.name != "board" {
        return Err(invalid("built-in board pack name is invalid"));
    }
    Ok(Checked {
        name: manifest.name,
        version: manifest.version,
        files: Vec::new(),
        skills: manifest
            .skills
            .into_iter()
            .map(|path| Skill {
                name: "board".into(),
                path,
            })
            .collect(),
        rules: manifest.rules,
        guardrails: manifest.guardrails,
        built_in: true,
    })
}

pub(crate) fn validate(intake: Intake) -> io::Result<Checked> {
    if intake.files.is_empty() || intake.files.len() > MAX_ENTRIES {
        return Err(invalid("pack exceeds its file limit"));
    }
    let mut total = 0usize;
    let mut file_paths = BTreeSet::new();
    let mut folded_paths = BTreeSet::new();
    for file in &intake.files {
        if !skill::safe_path(&file.path) || file.executable {
            return Err(invalid("pack contains an unsafe or executable file"));
        }
        let path = file
            .path
            .to_str()
            .ok_or_else(|| invalid("pack contains a non-portable path"))?;
        if !file_paths.insert(path.to_owned()) || !folded_paths.insert(path.to_lowercase()) {
            return Err(invalid("pack contains a duplicate path"));
        }
        if skill::contains_secret(&String::from_utf8_lossy(&file.contents)) {
            return Err(invalid("potential secret detected in pack"));
        }
        total = total
            .checked_add(file.contents.len())
            .filter(|size| *size <= MAX_BYTES)
            .ok_or_else(|| invalid("pack exceeds 5 MiB"))?;
    }
    if intake.directories.len() + intake.files.len() > MAX_ENTRIES {
        return Err(invalid("pack exceeds its entry limit"));
    }
    let manifest_file = intake
        .files
        .iter()
        .find(|file| file.path == Path::new("pack.yml"))
        .ok_or_else(|| invalid("pack manifest is missing"))?;
    if manifest_file.contents.len() > 128 * 1024 {
        return Err(invalid("pack manifest exceeds 128 KiB"));
    }
    let manifest = parse_manifest(&manifest_file.contents)?;
    let mut declared_files = BTreeSet::from(["pack.yml".to_owned()]);
    let mut skills = Vec::new();
    let mut skill_names = BTreeSet::new();
    let mut declared_skill_files = BTreeSet::new();
    for directory in &manifest.skills {
        if manifest.skills.iter().any(|other| {
            other != directory
                && !other.as_os_str().is_empty()
                && !directory.as_os_str().is_empty()
                && (other.starts_with(directory) || directory.starts_with(other))
        }) {
            return Err(invalid("pack skill paths overlap"));
        }
        let skill_file = directory.join("SKILL.md");
        let skill_contents = intake
            .files
            .iter()
            .find(|file| file.path == skill_file)
            .map(|file| file.contents.as_slice())
            .ok_or_else(|| invalid("declared pack skill has no SKILL.md"))?;
        let license_file = intake.files.iter().any(|file| {
            file.path.strip_prefix(directory).is_ok_and(|relative| {
                relative.components().count() == 1
                    && relative
                        .to_str()
                        .is_some_and(|name| name.to_ascii_uppercase().starts_with("LICENSE"))
            })
        });
        let name = skill::inspect_frontmatter(skill_contents, license_file)?.name;
        if !skill_names.insert(name.clone()) {
            return Err(invalid("pack contains duplicate skill names"));
        }
        declared_skill_files.insert(skill_file);
        skills.push(Skill {
            name,
            path: directory.clone(),
        });
        for file in &intake.files {
            if file.path == Path::new("pack.yml") {
                continue;
            }
            let is_within = directory.as_os_str().is_empty() || file.path.starts_with(directory);
            if is_within {
                let path = file
                    .path
                    .to_str()
                    .ok_or_else(|| invalid("pack contains a non-portable path"))?;
                if !declared_files.insert(path.to_owned()) {
                    return Err(invalid("pack file is declared more than once"));
                }
            }
        }
    }
    if intake.files.iter().any(|file| {
        file.path.file_name().and_then(|name| name.to_str()) == Some("SKILL.md")
            && !declared_skill_files.contains(&file.path)
    }) {
        return Err(invalid("pack contains an undeclared nested SKILL.md"));
    }
    for path in manifest.rules.iter().chain(&manifest.guardrails) {
        let file = intake
            .files
            .iter()
            .find(|file| file.path == *path)
            .ok_or_else(|| invalid("declared pack instruction is missing"))?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            || file.contents.len() > 128 * 1024
            || !std::str::from_utf8(&file.contents).is_ok_and(|text| {
                !text.trim().is_empty()
                    && text
                        .chars()
                        .all(|ch| !ch.is_control() || matches!(ch, '\r' | '\n' | '\t'))
            })
        {
            return Err(invalid(
                "pack instructions must be nonempty UTF-8 Markdown under 128 KiB",
            ));
        }
        let path = path
            .to_str()
            .ok_or_else(|| invalid("pack contains a non-portable path"))?;
        if !declared_files.insert(path.to_owned()) {
            return Err(invalid("pack file is declared more than once"));
        }
    }
    if declared_files.len() == 1 {
        return Err(invalid("pack must add at least one skill or instruction"));
    }
    if file_paths != declared_files {
        return Err(invalid("pack contains undeclared or missing files"));
    }
    let mut expected_directories = BTreeSet::new();
    for file in &intake.files {
        let mut parent = file.path.parent();
        while let Some(path) = parent {
            if path.as_os_str().is_empty() {
                break;
            }
            let text = path
                .to_str()
                .ok_or_else(|| invalid("pack contains a non-portable directory"))?;
            expected_directories.insert(text.to_owned());
            parent = path.parent();
        }
    }
    let actual_directories = intake
        .directories
        .iter()
        .map(|path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid("pack contains a non-portable directory"))
        })
        .collect::<io::Result<BTreeSet<_>>>()?;
    if expected_directories != actual_directories {
        return Err(invalid("pack contains undeclared or empty directories"));
    }
    Ok(Checked {
        name: manifest.name,
        version: manifest.version,
        files: intake.files,
        skills,
        rules: manifest.rules,
        guardrails: manifest.guardrails,
        built_in: false,
    })
}

fn parse_manifest(contents: &[u8]) -> io::Result<Manifest> {
    let value = yaml::parse_bytes(contents).map_err(|error| io::Error::other(error.to_string()))?;
    let fields = mapping(Some(&value)).ok_or_else(|| invalid("pack manifest must be a mapping"))?;
    if !only(
        fields,
        &["name", "version", "description", "requires", "adds"],
    ) {
        return Err(invalid("pack manifest contains unsupported fields"));
    }
    let name = text(fields.get("name")).ok_or_else(|| invalid("pack manifest name is invalid"))?;
    if !pack::name(name) {
        return Err(invalid("pack manifest name is invalid"));
    }
    let version = text(fields.get("version"))
        .filter(|value| {
            (1..=80).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".+_-".contains(&byte))
        })
        .ok_or_else(|| invalid("pack manifest version is invalid"))?;
    if let Some(description) = fields.get("description") {
        if !matches!(description, Value::String(value) if value.chars().count() <= 300 && !value.chars().any(char::is_control))
        {
            return Err(invalid("pack manifest description is invalid"));
        }
    }
    if let Some(requires) = fields.get("requires") {
        let requires = mapping(Some(requires))
            .ok_or_else(|| invalid("pack requirements must be a mapping"))?;
        if !only(requires, &["tools"]) {
            return Err(invalid("pack declares unsupported requirements"));
        }
        if let Some(tools) = requires.get("tools") {
            if !matches!(tools, Value::Sequence(items) if items.is_empty()) {
                return Err(invalid("pack cannot install or require tools"));
            }
        }
    }
    let adds = mapping(fields.get("adds")).ok_or_else(|| invalid("pack adds must be a mapping"))?;
    if !only(adds, &["skills", "rules", "guardrails"]) {
        return Err(invalid("pack declares unsupported additions"));
    }
    let skills = paths(adds.get("skills"), true)?;
    let rules = paths(adds.get("rules"), false)?;
    let guardrails = paths(adds.get("guardrails"), false)?;
    let mut unique = BTreeSet::new();
    for path in skills.iter().chain(&rules).chain(&guardrails) {
        if !unique.insert(path.clone()) {
            return Err(invalid("pack addition is declared more than once"));
        }
    }
    Ok(Manifest {
        name: name.to_owned(),
        version: version.to_owned(),
        skills,
        rules,
        guardrails,
    })
}

fn paths(value: Option<&Value>, allow_root: bool) -> io::Result<Vec<PathBuf>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Value::Sequence(values) = value else {
        return Err(invalid("pack additions must be lists"));
    };
    values
        .iter()
        .map(|value| {
            let text = text(Some(value)).ok_or_else(|| invalid("pack addition path is invalid"))?;
            if allow_root && text == "." {
                return Ok(PathBuf::new());
            }
            let path = PathBuf::from(text);
            if !skill::safe_path(&path) {
                return Err(invalid("pack addition path is unsafe"));
            }
            Ok(path)
        })
        .collect()
}

fn only(mapping: &Mapping, expected: &[&str]) -> bool {
    mapping.keys().all(|key| expected.contains(&key))
}

fn mapping(value: Option<&Value>) -> Option<&Mapping> {
    match value? {
        Value::Mapping(mapping) => Some(mapping),
        _ => None,
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    match value? {
        Value::String(text) => Some(text),
        _ => None,
    }
}
pub(crate) fn update_activation(
    files: &dyn crate::ports::Files,
    location: crate::usecases::config::Location<'_>,
    expected: &[String],
    next: &[String],
) -> io::Result<()> {
    let _lock = files
        .settings_lock(location.path)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let previous = match files.read(location.path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let current = crate::core::config::effective(
        previous.as_deref().unwrap_or_default(),
        location.home,
        location.root,
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    if active_names(&current)?.as_slice() != expected {
        return Err(io::Error::other(
            "Active packs changed; retry the pack operation",
        ));
    }
    let mut profile = match previous.as_deref() {
        Some(contents) => match yaml::parse_bytes(contents)
            .map_err(|error| io::Error::other(error.to_string()))?
        {
            Value::Mapping(profile) => profile,
            _ => return Err(invalid("Storm profile must be a mapping")),
        },
        None => Mapping::default(),
    };
    let value = Value::Sequence(next.iter().cloned().map(Value::String).collect());
    crate::core::config::check_set("packs", &value, false)
        .map_err(|error| io::Error::other(error.to_string()))?;
    crate::core::config::set_path(&mut profile, "packs", value);
    let content = crate::core::config_format::dump(&profile, &profile_header(previous.as_deref())?);
    if yaml::parse_bytes(content.as_bytes()).map_err(|error| io::Error::other(error.to_string()))?
        != Value::Mapping(profile.clone())
    {
        return Err(invalid("Pack activation would change the settings format"));
    }
    let updated = crate::core::config::effective(content.as_bytes(), location.home, location.root)
        .map_err(|error| io::Error::other(error.to_string()))?;
    if active_names(&updated)?.as_slice() != next {
        return Err(io::Error::other(
            "Pack activation is overridden by workspace settings",
        ));
    }
    files
        .replace(
            location.path,
            previous.as_deref(),
            content.as_bytes(),
            0o600,
        )
        .map_err(|error| io::Error::other(error.to_string()))
}

fn active_names(settings: &Value) -> io::Result<Vec<String>> {
    let Value::Mapping(settings) = settings else {
        return Err(invalid("Storm profile must be a mapping"));
    };
    match settings.get("packs") {
        None => Ok(Vec::new()),
        Some(Value::Sequence(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(name) => Ok(name.clone()),
                _ => Err(invalid("Storm profile contains an invalid pack name")),
            })
            .collect(),
        Some(_) => Err(invalid("Storm profile packs must be a list")),
    }
}

fn profile_header(previous: Option<&[u8]>) -> io::Result<String> {
    let Some(previous) = previous else {
        return Ok(String::new());
    };
    let contents =
        std::str::from_utf8(previous).map_err(|error| io::Error::other(error.to_string()))?;
    let mut header = String::new();
    for line in contents.lines() {
        if line.trim_start().starts_with('#') {
            header.push_str(line);
            header.push('\n');
        } else {
            break;
        }
    }
    Ok(header)
}
