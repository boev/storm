use super::{
    config_sections as checks,
    yaml::{self, Mapping, Value},
};
use std::{collections::BTreeSet, fmt, path::Path};

const DEFAULTS: &str = concat!(
    "version: 1
models: {}
providers: all
claude_code_skills: false
rtk: false
codex_weekly_fallback: null
workspace_commands: {}
omp: {}
board: {}
review: {larger_work: {count: 2, focuses: [correctness, tests]}}
update: {source: ",
    env!("STRM_REPOSITORY"),
    " · releases, on_start: auto, check: every_start}
theme: dusk
view: compact
web: {search: provider, sites: any}
dictation: {start: 'off', end: 'off'}
setup: {}
workspaces: {}
packs: []
note_folders: []
local_ai: []"
);
const OMP_DEFAULTS: &str = include_str!("../../../controller/defaults.yml");
const POLICY: &str = include_str!("../../../controller/policy.json");

#[rustfmt::skip]
pub(crate) const OMP_FEATURES: &[(&str, &str, bool)] = &[
    ("omp.archive.enabled", "Look up previous sessions and prompts.", true),
    ("omp.autolearn.enabled", "Capture lessons and suggest skills after tasks.", true),
    ("omp.browser.enabled", "Control a browser from a session.", true),
    ("omp.magicKeywords.enabled", "Treat special words as extra instructions.", true),
    ("omp.recap.enabled", "Request a model summary after idle time.", true),
    ("omp.speech.enabled", "Read replies aloud.", true),
    ("omp.stt.enabled", "Hold Space to dictate. Runs on this computer; the first use downloads about 800 MB.", true),
    ("omp.providers.cacheWarming", "Refresh cached prompts with extra requests: off, streaming or idle.", true),
    ("omp.retry.modelFallback", "Switch models on errors using omp.retry.fallbackChains.", true),
];

const VOICE_MOVED: &str =
    "Storm voice was removed. Set omp.stt.enabled to true, restart the chat and hold Space to dictate. Spoken phrases are now dictation.start and dictation.end";

#[derive(Debug)]
pub enum ConfigError {
    Yaml(yaml::YamlError),
    Invalid(String),
    Bundled,
    Root,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Yaml(error) => error.fmt(out),
            Self::Invalid(message) => out.write_str(message),
            Self::Root => out.write_str("Storm config must be a mapping"),
            Self::Bundled => {
                out.write_str("cannot read release defaults or locked policy; reinstall Storm")
            }
        }
    }
}

pub(super) fn invalid(message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid(message.into())
}

pub fn effective(input: &[u8], home: &Path, root: &Path) -> Result<Value, ConfigError> {
    let Value::Mapping(raw) = yaml::parse_bytes(input).map_err(ConfigError::Yaml)? else {
        return Err(ConfigError::Root);
    };
    effective_mapping(raw, home, root).map(Value::Mapping)
}

fn effective_mapping(mut raw: Mapping, home: &Path, root: &Path) -> Result<Mapping, ConfigError> {
    raw.set_default("version", Value::Integer("1".into()));
    let defaults = bundled(DEFAULTS)?;
    let locks = bundled(POLICY)?;
    let context = Context {
        defaults: &defaults,
        locks: &locks,
        home,
    };
    let mut profile = validate(raw, &context)?;
    let mut workspace = profile
        .remove("workspaces")
        .as_ref()
        .and_then(map)
        .and_then(|entries| entries.get(root.to_str()?).and_then(map))
        .cloned()
        .unwrap_or_default();
    canonicalize_roles(&mut workspace);
    workspace.remove("free_models");
    let user_omp = managed_omp(&profile);
    let workspace_omp = managed_omp(&workspace);
    profile = merge(profile, workspace);
    let mut omp = bundled(OMP_DEFAULTS)?;
    set_path(
        &mut omp,
        "advisor.enabled",
        Value::Bool(advisor_default(section(&profile, "models")?)),
    );
    omp = merge(merge(omp, user_omp), workspace_omp);
    for (key, value, _) in locks_iter(&locks)? {
        set_path(&mut omp, key, value.clone());
    }
    profile.insert("omp".into(), Value::Mapping(omp));
    Ok(profile)
}

pub(crate) fn parse_profile(input: &[u8]) -> Result<Mapping, ConfigError> {
    match yaml::parse_bytes(input).map_err(ConfigError::Yaml)? {
        Value::Mapping(profile) => Ok(profile),
        _ => Err(ConfigError::Root),
    }
}

pub(crate) fn parse_config_flow(input: &str) -> Result<Value, ConfigError> {
    yaml::parse_flow(input).map_err(ConfigError::Yaml)
}

pub(crate) fn validate_profile(profile: &Mapping, home: &Path) -> Result<(), ConfigError> {
    validate_standalone(profile, home, false).map(|_| ())
}
pub(crate) fn validate_local_ai(profile: &Mapping) -> Result<(), ConfigError> {
    if !profile.contains_key("local_ai") || checks::valid_local_ai(profile) {
        Ok(())
    } else {
        Err(invalid(checks::LOCAL_AI_ERROR))
    }
}

pub(crate) fn prepare_write(profile: &mut Mapping, home: &Path) -> Result<(), ConfigError> {
    let normalized = validate_standalone(profile, home, false)?;
    profile.remove("dictate");
    profile.remove("voice");
    profile.remove("free_models");
    if let Some(source) =
        at(&normalized, "update.source").filter(|_| at(profile, "update.source").is_some())
    {
        set_path(profile, "update.source", source.clone());
    }
    Ok(())
}

pub(crate) fn validate_workspace(profile: &Mapping, home: &Path) -> Result<(), ConfigError> {
    check_workspace(profile)?;
    validate_standalone(profile, home, true).map(|_| ())
}

fn validate_standalone(
    profile: &Mapping,
    home: &Path,
    add_version: bool,
) -> Result<Mapping, ConfigError> {
    let defaults = bundled(DEFAULTS)?;
    let locks = bundled(POLICY)?;
    let context = Context {
        defaults: &defaults,
        locks: &locks,
        home,
    };
    let mut profile = profile.clone();
    if add_version {
        profile.set_default("version", Value::Integer("1".into()));
    }
    validate(profile, &context)
}

pub(crate) fn check_key(key: &str) -> Result<(), ConfigError> {
    if key.is_empty() || key.split('.').any(str::is_empty) {
        return Err(invalid("config key must be a non-empty dotted path"));
    }
    Ok(())
}

pub(crate) fn check_set(key: &str, value: &Value, workspace: bool) -> Result<(), ConfigError> {
    check_key(key)?;
    if key == "free_models" {
        return Err(invalid(
            "Choose providers explicitly; price cannot establish locality",
        ));
    }
    if key == "dictate" || key.split('.').next() == Some("voice") {
        return Err(invalid(VOICE_MOVED));
    }
    if key == "omp.modelRoles"
        || key.starts_with("omp.modelRoles.")
        || (key == "omp" && map(value).is_some_and(|map| map.contains_key("modelRoles")))
    {
        return Err(invalid(
            "Set Storm model roles under models.*, not omp.modelRoles.*",
        ));
    }
    if key == "omp.enabledModels"
        || key.starts_with("omp.enabledModels.")
        || (key == "omp" && map(value).is_some_and(|map| map.contains_key("enabledModels")))
    {
        return Err(invalid(
            "Set Storm's model provider filter in strm setup or dashboard Config",
        ));
    }
    if key == "omp.theme"
        || key.starts_with("omp.theme.")
        || (key == "omp" && map(value).is_some_and(|map| map.contains_key("theme")))
    {
        return Err(invalid(
            "Set the Storm theme under theme; configure native OMP colors in OMP",
        ));
    }
    if workspace {
        check_workspace_key(key)?;
        if key == "omp" && map(value).is_some_and(|map| at(map, "advisor.enabled").is_some()) {
            return Err(invalid(
                "Configure omp.advisor.enabled in the user Storm profile, not --workspace",
            ));
        }
    }
    check_unlocked(key)?;
    let mut change = Mapping::default();
    set_path(&mut change, key, value.clone());
    check_policy(&Mapping::default(), &change)
}

/// Refuse new values that policy would replace. Untouched old ones may stay in the file.
pub(crate) fn check_policy(before: &Mapping, after: &Mapping) -> Result<(), ConfigError> {
    let locks = bundled(POLICY)?;
    let changed = |path: &str| at(after, path).filter(|value| at(before, path) != Some(*value));
    for (locked, expected, reason) in locks_iter(&locks)? {
        if changed(&format!("omp.{locked}")).is_some_and(|value| value != expected) {
            return Err(invalid(format!("omp.{locked} is locked: {reason}")));
        }
    }
    for path in ["models.dictation", "omp.modelRoles.dictation"] {
        if changed(path).is_some_and(|model| !local_speech(model)) {
            return Err(invalid(
                "models.dictation must be one local/ model; speech never leaves this computer",
            ));
        }
    }
    let empty = Mapping::default();
    let spaces = |profile| mapping(profile, "workspaces").unwrap_or(&empty);
    for (root, value) in spaces(after).iter() {
        if let Some(after) = map(value) {
            check_policy(
                spaces(before).get(root).and_then(map).unwrap_or(&empty),
                after,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn check_unset(key: &str) -> Result<(), ConfigError> {
    check_key(key)?;
    check_unlocked(key)
}
pub(crate) fn check_workspace_unset(key: &str) -> Result<(), ConfigError> {
    check_key(key)?;
    check_workspace_key(key)?;
    check_unlocked(key)
}

fn check_unlocked(key: &str) -> Result<(), ConfigError> {
    if key == "update.auto" {
        return Ok(());
    }
    let canonical = key.strip_prefix("omp.").unwrap_or(key);
    let locks = bundled(POLICY)?;
    for (locked_key, _, reason) in locks_iter(&locks)? {
        if locked_key == canonical {
            return Err(invalid(format!("omp.{canonical} is locked: {reason}")));
        }
    }
    Ok(())
}

fn check_workspace_key(key: &str) -> Result<(), ConfigError> {
    const USER_ONLY: &[&str] = &[
        "claude_code_skills",
        "web",
        "dictation",
        "board",
        "update",
        "theme",
        "view",
        "setup",
        "workspaces",
        "packs",
        "note_folders",
        "local_ai",
    ];
    let top = key.split('.').next().unwrap_or_default();
    if USER_ONLY.contains(&top) {
        return Err(invalid(format!(
            "Configure {top} in the user Storm profile, not the workspace"
        )));
    }
    Ok(())
}

pub(crate) fn workspace_settings(profile: &Mapping, root: &Path) -> Result<Mapping, ConfigError> {
    let mut settings = raw_workspace_settings(profile, root)?
        .cloned()
        .unwrap_or_default();
    canonicalize_roles(&mut settings);
    Ok(settings)
}

pub(crate) fn raw_workspace_settings<'a>(
    profile: &'a Mapping,
    root: &Path,
) -> Result<Option<&'a Mapping>, ConfigError> {
    let Some(value) = profile.get("workspaces") else {
        return Ok(None);
    };
    let workspaces = map(value)
        .ok_or_else(|| invalid("workspaces must map absolute paths to workspace settings"))?;
    let root = root
        .to_str()
        .ok_or_else(|| invalid("workspace root path must be valid UTF-8"))?;
    match workspaces.get(root) {
        None => Ok(None),
        Some(Value::Mapping(settings)) => Ok(Some(settings)),
        Some(_) => Err(invalid("workspace settings must be a mapping")),
    }
}

pub(crate) fn store_workspace(
    profile: &mut Mapping,
    root: &Path,
    settings: Mapping,
) -> Result<(), ConfigError> {
    let root = root
        .to_str()
        .ok_or_else(|| invalid("workspace root path must be valid UTF-8"))?;
    let mut workspaces = match profile.get("workspaces") {
        None => Mapping::default(),
        Some(Value::Mapping(workspaces)) => workspaces.clone(),
        Some(_) => {
            return Err(invalid(
                "workspaces must map absolute paths to workspace settings",
            ));
        }
    };
    workspaces.insert(root.into(), Value::Mapping(settings));
    profile.insert("workspaces".into(), Value::Mapping(workspaces));
    Ok(())
}

pub(crate) fn versioned(profile: &Mapping) -> Mapping {
    let mut versioned = Mapping::default();
    versioned.insert(
        "version".into(),
        profile
            .get("version")
            .cloned()
            .unwrap_or_else(|| Value::Integer("1".into())),
    );
    for (key, value) in profile.iter().filter(|(key, _)| *key != "version") {
        versioned.insert(key.into(), value.clone());
    }
    versioned
}

pub(crate) fn remove_path(profile: &mut Mapping, path: &str) -> bool {
    let Some((parent, rest)) = path.split_once('.') else {
        return profile.remove(path).is_some();
    };
    let Some(Value::Mapping(previous)) = profile.get(parent) else {
        return false;
    };
    let mut nested = previous.clone();
    if !remove_path(&mut nested, rest) {
        return false;
    }
    if nested.keys().next().is_some() {
        profile.insert(parent.into(), Value::Mapping(nested));
    } else {
        profile.remove(parent);
    }
    true
}

pub(crate) fn explain(
    profile: &Mapping,
    key: &str,
    profile_path: &Path,
    home: &Path,
    root: &Path,
    missing_ok: bool,
) -> Result<Value, ConfigError> {
    let rows = Explanations::new(profile, profile_path, home, root)?;
    rows.row(key, missing_ok).map(Value::Mapping)
}

pub(crate) fn describe(
    profile: &Mapping,
    profile_path: &Path,
    home: &Path,
    root: &Path,
    keys: &[&str],
) -> Result<Vec<Mapping>, ConfigError> {
    let rows = Explanations::new(profile, profile_path, home, root)?;
    keys.iter()
        .map(|&key| {
            let mut row = rows.row(key, true)?;
            let (path, _, layers) = rows.parts(key)?;
            for (scope, _, layer) in layers {
                if matches!(scope.as_str(), "user" | "workspace") {
                    if let Some(value) = path_value(layer, path) {
                        row.insert(format!("{scope}_value"), value);
                    }
                }
            }
            let workspace = check_workspace_key(key).is_ok() && key != "omp.advisor.enabled";
            row.insert("workspace".into(), Value::Bool(workspace));
            Ok(row)
        })
        .collect()
}

type Layer = (String, Option<String>, Mapping);

struct Explanations {
    effective: Mapping,
    omp: Vec<Layer>,
    storm: Vec<Layer>,
    locks: Mapping,
}

impl Explanations {
    fn new(profile: &Mapping, path: &Path, home: &Path, root: &Path) -> Result<Self, ConfigError> {
        let mut effective = effective_mapping(profile.clone(), home, root)?;
        let locks = bundled(POLICY)?;
        let omp = omp_layers(profile, &effective, path, root, &locks)?;
        let mut user = profile.clone();
        canonicalize_roles(&mut user);
        if let Some(workspaces) = user.get("workspaces") {
            effective.insert("workspaces".into(), workspaces.clone());
        }
        let file = Some(path.display().to_string());
        let storm = vec![
            ("default".into(), None, bundled(DEFAULTS)?),
            ("user".into(), file.clone(), user),
            ("workspace".into(), file, workspace_settings(profile, root)?),
        ];
        Ok(Self {
            effective,
            omp,
            storm,
            locks,
        })
    }

    fn parts<'a, 'k>(
        &'a self,
        key: &'k str,
    ) -> Result<(&'k str, &'a Mapping, &'a [Layer]), ConfigError> {
        if key == "omp" || key.starts_with("omp.") {
            let path = key.strip_prefix("omp.").unwrap_or("");
            Ok((path, section(&self.effective, "omp")?, &self.omp))
        } else {
            Ok((key, &self.effective, &self.storm))
        }
    }

    fn row(&self, key: &str, missing_ok: bool) -> Result<Mapping, ConfigError> {
        check_key(key)?;
        let (path, values, layers) = self.parts(key)?;
        let reason = if key.starts_with("omp.") {
            lock_reason(&self.locks, path)?
        } else {
            None
        };
        let value = path_value(values, path);
        if value.is_none() && !missing_ok {
            return Err(invalid(format!("unknown config key: {key}")));
        }
        let default = layers
            .first()
            .and_then(|(_, _, defaults)| path_value(defaults, path));
        let winning = layers
            .iter()
            .rev()
            .find(|(_, _, layer)| layer_contains(layer, path));
        let source = winning.map(|(source, _, _)| source.clone());
        let file = winning.and_then(|(_, file, _)| file.clone());
        Ok(explanation(key, value, source, file, default, reason))
    }
}

fn omp_layers(
    profile: &Mapping,
    effective: &Mapping,
    profile_path: &Path,
    root: &Path,
    locks: &Mapping,
) -> Result<Vec<Layer>, ConfigError> {
    let mut defaults = bundled(OMP_DEFAULTS)?;
    let models = mapping(effective, "models")
        .ok_or_else(|| invalid("models must be a mapping of role names to model selectors"))?;
    set_path(
        &mut defaults,
        "advisor.enabled",
        Value::Bool(advisor_default(models)),
    );
    let mut user = profile.clone();
    canonicalize_roles(&mut user);
    let user_omp = managed_omp(&user);
    let workspace = workspace_settings(profile, root)?;
    let workspace_omp = managed_omp(&workspace);
    let mut policy = Mapping::default();
    for (key, value, _) in locks_iter(locks)? {
        set_path(&mut policy, key, value.clone());
    }
    let bundled_defaults = controller_file("defaults.yml");
    let bundled_policy = controller_file("policy.json");
    Ok(vec![
        ("default".into(), Some(bundled_defaults), defaults),
        (
            "user".into(),
            Some(profile_path.display().to_string()),
            user_omp,
        ),
        (
            "workspace".into(),
            Some(profile_path.display().to_string()),
            workspace_omp,
        ),
        ("policy".into(), Some(bundled_policy), policy),
    ])
}

fn controller_file(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")))
        .join("controller")
        .join(name)
        .display()
        .to_string()
}

fn path_value(map: &Mapping, path: &str) -> Option<Value> {
    if path.is_empty() {
        Some(Value::Mapping(map.clone()))
    } else {
        at(map, path).cloned()
    }
}

fn layer_contains(map: &Mapping, path: &str) -> bool {
    if path.is_empty() {
        map.keys().next().is_some()
    } else {
        at(map, path).is_some()
    }
}

fn lock_reason(locks: &Mapping, key: &str) -> Result<Option<String>, ConfigError> {
    Ok(locks_iter(locks)?
        .find(|(locked_key, _, _)| *locked_key == key)
        .map(|(_, _, reason)| reason.to_owned()))
}

fn explanation(
    key: &str,
    value: Option<Value>,
    source: Option<String>,
    file: Option<String>,
    default: Option<Value>,
    reason: Option<String>,
) -> Mapping {
    let mut result = Mapping::default();
    result.insert("key".into(), Value::String(key.into()));
    if let Some((_, description, _)) = OMP_FEATURES.iter().find(|row| row.0 == key) {
        result.insert("description".into(), Value::String((*description).into()));
    }
    result.insert("value".into(), value.unwrap_or(Value::Null));
    result.insert("source".into(), source.map_or(Value::Null, Value::String));
    result.insert("file".into(), file.map_or(Value::Null, Value::String));
    result.insert("default".into(), default.unwrap_or(Value::Null));
    result.insert("locked".into(), Value::Bool(reason.is_some()));
    result.insert("reason".into(), reason.map_or(Value::Null, Value::String));
    result
}

fn check_workspace(profile: &Mapping) -> Result<(), ConfigError> {
    for key in [
        "claude_code_skills",
        "web",
        "dictation",
        "board",
        "update",
        "theme",
        "view",
        "setup",
        "workspaces",
        "packs",
        "note_folders",
        "local_ai",
    ] {
        if profile.contains_key(key) {
            return Err(invalid(format!(
                "Configure {key} in the user Storm profile, not the workspace"
            )));
        }
    }
    if mapping(profile, "omp").is_some_and(|omp| at(omp, "advisor.enabled").is_some()) {
        return Err(invalid(
            "Configure omp.advisor.enabled in the user Storm profile, not --workspace",
        ));
    }
    Ok(())
}

fn managed_omp(profile: &Mapping) -> Mapping {
    let mut omp = mapping(profile, "omp").cloned().unwrap_or_default();
    for key in ["modelRoles", "enabledModels", "theme"] {
        omp.remove(key);
    }
    omp
}

struct Context<'a> {
    defaults: &'a Mapping,
    locks: &'a Mapping,
    home: &'a Path,
}

fn validate(mut raw: Mapping, context: &Context<'_>) -> Result<Mapping, ConfigError> {
    match raw.get("version") {
        Some(Value::Bool(true) | Value::Float(1.0)) => (),
        value if integer(value) == Some(1) => (),
        _ => return Err(invalid("storm.yml must be a mapping with version: 1")),
    }
    // Older profiles used price or provider name to widen the provider filter.
    if matches!(raw.get("free_models"), Some(Value::Bool(_))) {
        raw.remove("free_models");
    }
    // Storm's own voice was replaced by OMP dictation. Old settings must not stop a chat.
    raw.remove("dictate");
    raw.remove("voice");
    let extra: BTreeSet<_> = raw
        .keys()
        .filter(|key| {
            !context.defaults.contains_key(key) && !["jobs", "access", "brain"].contains(key)
        })
        .collect();
    if !extra.is_empty() {
        return Err(invalid(format!(
            "storm.yml contains unsupported top-level keys: {}",
            extra.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    canonicalize_roles(&mut raw);
    yield_to_policy(&mut raw, context.locks)?;
    let mut result = merge(context.defaults.clone(), raw.clone());
    normalize_update(&mut result, mapping(&raw, "update"), context.home)?;
    checks::preferences(&result)?;
    validate_workspaces(&result, context)?;
    checks::profile(&result)?;
    checks::board(result.get("board"))?;
    checks::review(result.get("review"))?;
    validate_omp(&result, context.locks)?;
    Ok(result)
}

/// A value saved before a release locked it must not stop a chat, so policy replaces it.
fn yield_to_policy(profile: &mut Mapping, locks: &Mapping) -> Result<(), ConfigError> {
    for (key, locked, _) in locks_iter(locks)? {
        let path = format!("omp.{key}");
        if at(profile, &path).is_some_and(|saved| saved != locked) {
            remove_path(profile, &path);
        }
    }
    if at(profile, "models.dictation").is_some_and(|model| !local_speech(model)) {
        remove_path(profile, "models.dictation");
    }
    if let Some(workspaces) = mapping(profile, "workspaces").cloned() {
        let mut updated = Mapping::default();
        for (root, value) in workspaces.into_entries() {
            let value = match value {
                Value::Mapping(mut workspace) => {
                    yield_to_policy(&mut workspace, locks)?;
                    Value::Mapping(workspace)
                }
                other => other,
            };
            updated.insert(root, value);
        }
        profile.insert("workspaces".into(), Value::Mapping(updated));
    }
    Ok(())
}

fn local_speech(model: &Value) -> bool {
    text(Some(model)).is_some_and(|model| model.starts_with("local/") && !model.contains(','))
}

fn validate_omp(profile: &Mapping, locks: &Mapping) -> Result<(), ConfigError> {
    let omp =
        section(profile, "omp").map_err(|_| invalid("omp must be a mapping of OMP settings"))?;
    if at(omp, "advisor.enabled").is_some_and(|value| !matches!(value, Value::Bool(_))) {
        return Err(invalid("omp.advisor.enabled must be true or false"));
    }
    for &(key, _, _) in OMP_FEATURES {
        let (group, option) = key[4..].split_once('.').ok_or(ConfigError::Bundled)?;
        let Some(settings) = omp.get(group) else {
            continue;
        };
        let settings =
            map(settings).ok_or_else(|| invalid(format!("omp.{group} must be a mapping")))?;
        let Some(value) = settings.get(option) else {
            continue;
        };
        if option == "cacheWarming" {
            if !matches!(text(Some(value)), Some("off" | "idle" | "streaming")) {
                return Err(invalid(format!("{key} must be off, idle or streaming")));
            }
        } else if !matches!(value, Value::Bool(_)) {
            return Err(invalid(format!("{key} must be true or false")));
        }
    }
    for (key, locked, reason) in locks_iter(locks)? {
        if at(omp, key).is_some_and(|configured| configured != locked) {
            return Err(invalid(format!("omp.{key} is locked: {reason}")));
        }
    }
    Ok(())
}

fn normalize_update(
    result: &mut Mapping,
    raw: Option<&Mapping>,
    home: &Path,
) -> Result<(), ConfigError> {
    let message = "update must be a mapping of source, on_start and check";
    let mut update = section(result, "update")
        .map_err(|_| invalid(message))?
        .clone();
    if !only(&update, &["source", "on_start", "check", "auto"]) {
        return Err(invalid(message));
    }
    if let Some(raw) = raw.filter(|raw| !raw.contains_key("on_start")) {
        let start = match text(raw.get("auto")) {
            Some("never") => "off",
            Some("ask") => "ask",
            _ => "auto",
        };
        update.insert("on_start".into(), Value::String(start.into()));
    }
    let source = checks::update_source(text(update.get("source")), home)
        .map_err(|reason| invalid(format!("update.source is invalid: {reason}")))?;
    update.insert("source".into(), Value::String(source));
    #[rustfmt::skip]
    let fields = [
        ("auto", &["ask", "always", "never"][..], "ask, always or never"),
        ("on_start", &["auto", "ask", "off"], "auto, ask or off"),
        ("check", &["every_start", "daily"], "every_start or daily"),
    ];
    for (key, choices, expected) in fields {
        if update.contains_key(key) && !choice(&update, key, choices) {
            return Err(invalid(format!("update.{key} must be {expected}")));
        }
    }
    result.insert("update".into(), Value::Mapping(update));
    Ok(())
}

fn validate_workspaces(result: &Mapping, context: &Context<'_>) -> Result<(), ConfigError> {
    let message = "workspaces must map absolute paths to workspace settings";
    for (path, value) in section(result, "workspaces")
        .map_err(|_| invalid(message))?
        .iter()
    {
        let settings = map(value)
            .filter(|_| path.starts_with('/') && !controls(path))
            .ok_or_else(|| invalid(message))?;
        check_workspace(settings)?;
        let mut profile = settings.clone();
        profile.set_default("version", Value::Integer("1".into()));
        validate(profile, context)?;
    }
    Ok(())
}

pub(crate) fn canonicalize_roles(config: &mut Mapping) {
    let Some(mut omp) = mapping(config, "omp").cloned() else {
        return;
    };
    let Some(legacy) = omp.remove("modelRoles") else {
        return;
    };
    config.insert("omp".into(), Value::Mapping(omp));
    let Some(legacy) = map(&legacy) else {
        return;
    };
    if config
        .get("models")
        .is_some_and(|value| map(value).is_none())
    {
        return;
    }
    let inherited = legacy
        .iter()
        .filter(|(role, value)| role_name(role) && selector(value))
        .map(|(role, value)| (role.to_owned(), value.clone()))
        .collect::<Mapping>();
    if inherited.keys().next().is_some() {
        let models = mapping(config, "models").cloned().unwrap_or_default();
        config.insert("models".into(), Value::Mapping(merge(inherited, models)));
    }
}

pub(super) fn advisor_default(models: &Mapping) -> bool {
    let families = |role| {
        let mut found = BTreeSet::new();
        providers(models, role, &mut Vec::new(), &mut found);
        found
    };
    let (main, advisor) = (families("default"), families("advisor"));
    main.len() == 1 && advisor.len() == 1 && main != advisor
}

fn providers<'a>(
    models: &'a Mapping,
    role: &'a str,
    seen: &mut Vec<&'a str>,
    found: &mut BTreeSet<String>,
) {
    if seen.len() >= 32 || seen.contains(&role) {
        return;
    }
    let Some(value) = text(models.get(role)) else {
        return;
    };
    seen.push(role);
    for selector in value.split(',').map(str::trim) {
        if let Some(alias) = selector.strip_prefix('@') {
            let (name, effort) = alias.split_once(':').unwrap_or((alias, "default"));
            if token(name) && token(effort) {
                providers(models, name, seen, found);
                continue;
            }
        }
        if let Some((provider, _)) = selector.split_once('/').filter(|(name, _)| token(name)) {
            let name = provider.to_ascii_lowercase();
            found.insert(if name == "openai-codex" {
                "openai".into()
            } else {
                name
            });
        }
    }
    seen.pop();
}

fn bundled(input: &str) -> Result<Mapping, ConfigError> {
    match yaml::parse(input) {
        Ok(Value::Mapping(value)) => Ok(value),
        _ => Err(ConfigError::Bundled),
    }
}

fn locks_iter(locks: &Mapping) -> Result<impl Iterator<Item = (&str, &Value, &str)>, ConfigError> {
    let items = sequence(locks.get("locks")).ok_or(ConfigError::Bundled)?;
    let records = items
        .iter()
        .map(lock_record)
        .collect::<Option<Vec<_>>>()
        .ok_or(ConfigError::Bundled)?;
    Ok(records.into_iter())
}

fn lock_record(value: &Value) -> Option<(&str, &Value, &str)> {
    let row = map(value)?;
    let key = text(row.get("key")).filter(|s| !s.is_empty())?;
    let reason = text(row.get("reason")).filter(|s| !s.is_empty())?;
    (row.keys().count() == 3).then_some((key, row.get("value")?, reason))
}

fn merge(mut base: Mapping, overlay: Mapping) -> Mapping {
    for (key, value) in overlay.into_entries() {
        let value = match (base.get(&key), value) {
            (Some(Value::Mapping(previous)), Value::Mapping(next)) => {
                Value::Mapping(merge(previous.clone(), next))
            }
            (_, value) => value,
        };
        base.insert(key, value);
    }
    base
}

/// Locked OMP policy beneath a configuration Storm builds itself.
pub(crate) fn with_policy(config: Mapping) -> Result<Mapping, ConfigError> {
    let locks = bundled(POLICY)?;
    let mut base = Mapping::default();
    for (key, value, _) in locks_iter(&locks)? {
        set_path(&mut base, key, value.clone());
    }
    Ok(merge(base, config))
}

pub(crate) fn omp_features(profile: &Value) -> Mapping {
    OMP_FEATURES
        .iter()
        .filter_map(|&(key, _, _)| Some((key.into(), at(map(profile)?, key)?.clone())))
        .collect()
}

pub(super) fn at<'a>(map: &'a Mapping, path: &str) -> Option<&'a Value> {
    match path.split_once('.') {
        Some((parent, rest)) => at(mapping(map, parent)?, rest),
        None => map.get(path),
    }
}

pub(crate) fn check_visible_write(
    scope: &Mapping,
    path: &str,
    next: &Value,
    visible: &dyn Fn(&Value) -> bool,
) -> Result<(), ConfigError> {
    if path == "models" {
        if let Some(legacy) = at(scope, "omp.modelRoles").filter(|value| map(value).is_some()) {
            if !visible(legacy) {
                return Err(hidden_setting());
            }
            if let (Value::Mapping(legacy), Value::Mapping(models)) = (legacy, next) {
                if legacy.iter().any(|(role, value)| {
                    role_name(role) && selector(value) && !models.contains_key(role)
                }) {
                    return Err(invalid(
                        "Remove legacy model roles from omp.modelRoles in storm.yml",
                    ));
                }
            }
        }
    }
    let mut map = scope;
    let mut path = path;
    while let Some((parent, rest)) = path.split_once('.') {
        match map.get(parent) {
            Some(Value::Mapping(child)) => map = child,
            None => return visible(next).then_some(()).ok_or_else(hidden_setting),
            Some(_) => {
                return Err(invalid(
                    "A parent setting is not a map; edit storm.yml locally",
                ))
            }
        }
        path = rest;
    }
    (map.get(path).is_none_or(visible) && visible(next))
        .then_some(())
        .ok_or_else(hidden_setting)
}

fn hidden_setting() -> ConfigError {
    invalid("Sensitive settings cannot be edited in the dashboard")
}

pub(crate) fn set_path(map: &mut Mapping, path: &str, value: Value) {
    if let Some((parent, rest)) = path.split_once('.') {
        let mut child = mapping(map, parent).cloned().unwrap_or_default();
        set_path(&mut child, rest, value);
        map.insert(parent.into(), Value::Mapping(child));
    } else {
        map.insert(path.into(), value);
    }
}

pub(super) fn map(value: &Value) -> Option<&Mapping> {
    if let Value::Mapping(map) = value {
        Some(map)
    } else {
        None
    }
}
pub(super) fn mapping<'a>(parent: &'a Mapping, key: &str) -> Option<&'a Mapping> {
    parent.get(key).and_then(map)
}
pub(super) fn section<'a>(parent: &'a Mapping, key: &str) -> Result<&'a Mapping, ConfigError> {
    mapping(parent, key).ok_or_else(|| invalid(format!("{key} must be a mapping")))
}
pub(super) fn text(value: Option<&Value>) -> Option<&str> {
    if let Some(Value::String(text)) = value {
        Some(text)
    } else {
        None
    }
}
pub(super) fn sequence(value: Option<&Value>) -> Option<&[Value]> {
    if let Some(Value::Sequence(items)) = value {
        Some(items)
    } else {
        None
    }
}
pub(super) fn integer(value: Option<&Value>) -> Option<i64> {
    if let Some(Value::Integer(number)) = value {
        number.parse().ok()
    } else {
        None
    }
}
pub(super) fn only(map: &Mapping, keys: &[&str]) -> bool {
    map.keys().all(|key| keys.contains(&key))
}
pub(super) fn choice(map: &Mapping, key: &str, choices: &[&str]) -> bool {
    text(map.get(key)).is_some_and(|value| choices.contains(&value))
}
pub(super) fn controls(text: &str) -> bool {
    text.bytes().any(|b| b < 32 || b == 127)
}
pub(super) fn token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
pub(super) fn role_name(name: &str) -> bool {
    name.len() <= 64 && name.starts_with(|c: char| c.is_ascii_alphabetic()) && token(name)
}
pub(super) fn selector(value: &Value) -> bool {
    text(Some(value)).is_some_and(|s| !s.is_empty() && s.chars().count() <= 4096 && !controls(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ai_settings_accept_only_loopback_servers_and_stay_out_of_omp() {
        let home = Path::new("/tmp/storm-home");
        let root = Path::new("/tmp/workspace");
        let row = "{name: Main, url: 'http://127.0.0.1:8080', runs_on: gpu}";
        let valid = format!(
            "local_ai: [{row}, {{name: Routed, url: 'http://127.0.0.1:8080', runs_on: cpu, model: 'main:one'}}]"
        );
        let accepted = effective(valid.as_bytes(), home, root).unwrap();
        let effective_map = map(&accepted).unwrap();
        assert_eq!(sequence(effective_map.get("local_ai")).unwrap().len(), 2);
        assert!(at(effective_map, "omp.local_ai").is_none());
        let workspace = parse_profile(b"local_ai: []").unwrap();
        assert!(validate_workspace(&workspace, home)
            .unwrap_err()
            .to_string()
            .contains("local_ai"));
        let error = effective(
            b"local_ai: [{name: Main, url: 'http://127.0.0.1:8080', runs_on: gpu, model: 'bad model'}]",
            home,
            root,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("explicit ports") && error.contains("ASCII letters"));
        for input in [
            "local_ai: [{name: Main, url: 'http://example.com:8080', runs_on: gpu}]",
            "local_ai: [{name: Main, url: 'https://127.0.0.1:8080', runs_on: gpu}]",
            "local_ai: [{name: Main, url: 'http://user@127.0.0.1:8080', runs_on: gpu}]",
            "local_ai: [{name: Main, url: 'http://127.0.0.1:8080/model', runs_on: gpu}]",
            "local_ai: [{name: Main, url: 'http://127.0.0.1:8080?x=y', runs_on: gpu}]",
            "local_ai: [{name: Same, url: 'http://127.0.0.1:8080', runs_on: gpu}, {name: Same, url: 'http://127.0.0.1:8081', runs_on: cpu}]",
            "local_ai: [{name: Main, url: 'http://127.0.0.1:8080', runs_on: remote}]",
            "local_ai: [{name: Main, url: 'http://127.0.0.1:8080'}]",
            "local_ai: [{name: '', url: 'http://127.0.0.1:8080', runs_on: gpu}]",
            "local_ai: [{name: Main, url: 'http://127.0.0.1:8080', runs_on: gpu, model: ''}]",
            "local_ai: [{name: Main, url: 'http://127.0.0.1:8080', runs_on: gpu, model: 'bad model'}]",
            "local_ai: [{name: Main, url: 'http://127.0.0.1:8080', runs_on: gpu, model: 'a?b'}]",
        ] {
            assert!(effective(input.as_bytes(), home, root).is_err(), "{input}");
        }
        let long_model = "m".repeat(121);
        let invalid = format!(
            "local_ai: [{{name: Main, url: 'http://127.0.0.1:8080', runs_on: gpu, model: '{long_model}'}}]"
        );
        assert!(effective(invalid.as_bytes(), home, root).is_err());
        let nine = (0..9)
            .map(|i| {
                format!(
                    "{{name: S{i}, url: 'http://127.0.0.1:{}', runs_on: cpu}}",
                    8080 + i
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        assert!(effective(format!("local_ai: [{nine}]").as_bytes(), home, root).is_err());
    }

    #[test]
    fn retired_voice_settings_never_stop_a_chat() {
        let home = Path::new("/tmp/storm-home");
        let root = Path::new("/tmp/workspace");
        for input in ["dictate: always", "voice: {wake: Hello, f8: storm}"] {
            let effective = effective(input.as_bytes(), home, root).unwrap();
            let effective = map(&effective).unwrap();
            assert!(!effective.contains_key("dictate") && !effective.contains_key("voice"));
        }
        for key in ["dictate", "voice", "voice.wake"] {
            assert!(check_set(key, &Value::Bool(true), false).is_err());
        }
    }

    #[test]
    fn web_access_and_dictation_accept_only_explicit_choices() {
        let home = Path::new("/tmp/storm-home");
        let root = Path::new("/tmp/workspace");
        for (input, valid) in [
            (
                "dictation: {start: Hey Storm, end: over and out submit}",
                true,
            ),
            ("dictation: {end: [over charlie, over sharley]}", true),
            ("dictation: {start: off, end: край изпрати}", true),
            ("dictation: {end: 'over  and out'}", true),
            (
                "workspaces: {/tmp/workspace: {dictation: {end: over and out}}}",
                false,
            ),
            ("dictation: {end: submit}", false),
            ("dictation: {end: []}", false),
            ("dictation: {end: 'over, out'}", false),
            ("dictation: {stop: over and out}", false),
            ("web: {search: off}", true),
            ("web: {search: [brave, kagi]}", true),
            ("web: {search: []}", false),
            ("web: {search: google.com}", false),
            ("web: {sites: []}", true),
            ("web: {sites: [docs.rs, github.com]}", true),
            ("web: {sites: ['https://docs.rs/']}", false),
            ("web: {sites: ['*.rs']}", false),
            ("web: {engines: [brave]}", false),
            ("workspaces: {'/tmp/workspace': {web: {sites: any}}}", false),
        ] {
            assert_eq!(
                effective(input.as_bytes(), home, root).is_ok(),
                valid,
                "{input}"
            );
        }
    }

    #[test]
    fn settings_saved_before_a_lock_yield_but_new_ones_are_refused() {
        let home = Path::new("/tmp/storm-home");
        let root = Path::new("/tmp/workspace");
        let saved = b"omp:\n  share: {serverUrl: 'https://share.example/s'}\n  modelRoles: {dictation: openai/gpt-4o-transcribe}\nworkspaces: {'/tmp/workspace': {omp: {dev: {autoqa: true}}}}";
        let effective = effective(saved, home, root).unwrap();
        let effective = map(&effective).unwrap();
        assert_eq!(at(effective, "omp.dev.autoqa"), Some(&Value::Bool(false)));
        assert_eq!(
            text(at(effective, "omp.share.serverUrl")),
            Some("https://127.0.0.1:9/s")
        );
        assert!(at(effective, "models.dictation").is_none());
        for (key, value) in [
            ("omp.dev", "{autoqa: true}"),
            ("omp", "{share: {serverUrl: x}}"),
            ("models", "{dictation: openai/gpt-4o-transcribe}"),
            ("models.dictation", "local/whisper-base,openai/x"),
        ] {
            let value = parse_config_flow(value).unwrap_or_else(|_| Value::String(value.into()));
            assert!(check_set(key, &value, false).is_err(), "{key}");
        }
        let local = Value::String("local/whisper-base".into());
        assert!(check_set("models.dictation", &local, false).is_ok());

        let saved = parse_profile(saved).unwrap();
        assert!(check_policy(&saved, &saved).is_ok());
        for path in ["omp.share.serverUrl", "omp.dev.autoqa", "models.dictation"] {
            let mut edited = saved.clone();
            set_path(&mut edited, path, Value::String("openai/new".into()));
            assert!(check_policy(&saved, &edited).is_err(), "{path}");
        }
        let edited = b"workspaces: {'/tmp/other': {omp: {dev: {autoqa: true}}}}";
        assert!(check_policy(&saved, &parse_profile(edited).unwrap()).is_err());
    }

    #[test]
    fn omp_locks_compare_with_the_policy_value() {
        let locks = bundled("locks: [{key: autoResume, value: false, reason: policy}]").unwrap();
        let accepted = bundled("omp: {autoResume: false}").unwrap();
        assert!(validate_omp(&accepted, &locks).is_ok());

        let rejected = bundled("omp: {autoResume: true}").unwrap();
        assert_eq!(
            validate_omp(&rejected, &locks).unwrap_err().to_string(),
            "omp.autoResume is locked: policy"
        );
    }

    #[test]
    fn omp_uses_changed_policy_value_for_legacy_lock() {
        let locks =
            bundled("locks: [{key: startup.checkUpdate, value: true, reason: policy}]").unwrap();
        let omitted = bundled("omp: {}").unwrap();
        let accepted = bundled("omp: {startup: {checkUpdate: true}}").unwrap();
        let rejected = bundled("omp: {startup: {checkUpdate: false}}").unwrap();
        assert!(validate_omp(&omitted, &locks).is_ok());
        assert!(validate_omp(&accepted, &locks).is_ok());
        assert_eq!(
            validate_omp(&rejected, &locks).unwrap_err().to_string(),
            "omp.startup.checkUpdate is locked: policy"
        );
    }

    #[test]
    fn advisor_uses_distinct_single_provider_families() {
        #[rustfmt::skip]
        let cases = [
            ("{default: '@coder:high', coder: OpenAI-Codex/foo, advisor: anthropic/bar}", true),
            ("{default: openai-codex/foo, advisor: openai/bar}", false),
            ("{default: '@coder', coder: '@default', advisor: xai/foo}", false),
            ("{default: 'anthropic/foo,xai/bar', advisor: openai/foo}", false),
            ("{default: 'openai/foo,openai-codex/bar', advisor: xai/foo}", true),
            ("{default: 'alias', advisor: xai/foo}", false),
        ];
        for (roles, expected) in cases {
            assert_eq!(advisor_default(&bundled(roles).unwrap()), expected);
        }
    }
}
