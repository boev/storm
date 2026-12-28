use super::{
    config::{self, ConfigError},
    config_format,
    yaml::{Mapping, Value},
};
use std::collections::{BTreeMap, BTreeSet};

const DUSK: &str = include_str!("../../../controller/themes/dusk.json");
const COLOR_ORDER: &[&str] = &[
    "brand",
    "current",
    "done",
    "attention",
    "error",
    "secondary",
    "dim",
    "text",
    "paper",
    "back",
];

pub(crate) fn split_effort(value: &str) -> (&str, Option<&str>) {
    match value.rsplit_once(':') {
        Some((model, level)) if thinking_level(level) => (model, Some(level)),
        _ => (value, None),
    }
}

pub(crate) const THINKING_LEVELS: &[&str] = &[
    "off",
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    "persistent",
    "auto",
];

pub(crate) fn thinking_level(value: &str) -> bool {
    THINKING_LEVELS.contains(&value)
}

/// Providers in the pinned OMP. It contacts several of them at startup without a sign-in,
/// so each one that was not chosen must be named here. The pinned-engine check records
/// real traffic and fails when a new OMP adds another.
#[rustfmt::skip]
const PROVIDERS: &[&str] = &[
    "aiand", "aimlapi", "alibaba-coding-plan", "alibaba-token-plan", "amazon-bedrock",
    "anthropic", "arkanecloud", "azure", "baseten", "bedrock-mantle", "bifrost", "cerebras",
    "charm-hyper", "chutes", "cline-pass", "cloudflare-workers-ai", "commandcode", "cursor",
    "deepinfra", "deepseek", "devin", "firepass", "fireworks", "github-copilot",
    "gitlab-duo-agent", "gmi-cloud", "google", "google-vertex", "groq", "helmcode", "inception",
    "kilo", "kimi-code", "kimi-code-global", "kiro", "liquid", "litellm", "llama.cpp",
    "lm-studio", "minimax", "minimax-cn", "minimax-code", "minimax-code-cn", "mistral", "modal",
    "moonshot", "nace", "nanogpt", "novita", "nvidia", "ollama", "ollama-cloud", "openai",
    "openai-codex", "opencode-go", "opencode-zen", "openrouter", "otari", "qwen-portal",
    "refuseless", "sambanova", "scaleway", "stepfun", "string", "subq", "synthetic", "together",
    "typesafe", "umans", "venice", "vercel-ai-gateway", "verda", "vllm", "wafer-serverless",
    "xai", "xai-oauth", "xiaomi", "xiaomi-token-plan-ams", "xiaomi-token-plan-cn",
    "xiaomi-token-plan-sgp", "yolo-auto", "zai", "zenmux", "zhipu-coding-plan",
];

/// Usable without a deliberate sign-in: open catalogs, local servers and ambient cloud keys.
const UNINVITED: &[&str] = &[
    "alibaba-coding-plan",
    "alibaba-token-plan",
    "amazon-bedrock",
    "bedrock-mantle",
    "charm-hyper",
    "commandcode",
    "google-vertex",
    "kilo",
    "litellm",
    "llama.cpp",
    "lm-studio",
    "ollama",
    "typesafe",
    "venice",
    "vllm",
    "zenmux",
];

const DICTATION: &str = "local/fluid-speech-pro";

#[derive(Default)]
pub(crate) struct Inputs {
    pub(crate) native_disabled_providers: Option<Value>,
    pub(crate) native_disabled_agents: Option<Value>,
    pub(crate) native_model_roles: Option<Value>,
    pub(crate) available_providers: BTreeSet<String>,
    pub(crate) skill_directories: Vec<String>,
}

pub(crate) fn artifacts(profile: &Value, inputs: &Inputs) -> Result<[Vec<u8>; 3], ConfigError> {
    let profile =
        as_mapping(profile).ok_or_else(|| config::invalid("Storm profile must be a mapping"))?;
    let mut overlay = mapping(profile, "omp").cloned().unwrap_or_default();
    let models =
        mapping(profile, "models").ok_or_else(|| config::invalid("models must be a mapping"))?;
    apply_model_scope(&mut overlay, profile, models, inputs)?;
    merge_native_disabled(&mut overlay, inputs);
    apply_model_roles(&mut overlay, models, inputs);
    apply_web(&mut overlay, profile);
    apply_dictation(&mut overlay, models);
    apply_skill_directories(&mut overlay, inputs);

    let overlay_bytes = pretty_json(&Value::Mapping(overlay));
    let theme = theme(profile)?;
    let theme_bytes = pretty_json(&theme);
    let css_bytes = theme_css(&theme)?;
    Ok([overlay_bytes, theme_bytes, css_bytes])
}

pub(crate) fn dashboard_css() -> Result<Vec<u8>, ConfigError> {
    let theme = super::yaml::parse(DUSK).map_err(ConfigError::Yaml)?;
    theme_css(&theme)
}

struct ModelScope {
    providers: Option<Vec<String>>,
    disallowed: Vec<String>,
}

/// What to block while OMP lists models, before the launch overlay exists. A role left
/// over from an earlier choice does not invite its provider back.
pub(crate) fn catalog_block(profile: &Mapping) -> Vec<String> {
    let empty = Mapping::default();
    let models = mapping(profile, "models").unwrap_or(&empty);
    let selected = text(profile.get("providers"))
        .and_then(|choice| selected_providers(choice, models).ok())
        .flatten();
    uninvited(models, selected.as_deref())
}

fn uninvited(models: &Mapping, selected: Option<&[String]>) -> Vec<String> {
    let named = configured_providers(models);
    let invited = |provider: &str| {
        named.contains_key(provider)
            && selected.is_none_or(|list| list.iter().any(|name| name == provider))
    };
    UNINVITED
        .iter()
        .filter(|provider| !invited(provider))
        .map(|provider| (*provider).to_owned())
        .collect()
}

/// Every known provider outside the user's choice, for the chat and the board worker.
pub(crate) fn blocked_providers(
    profile: &Mapping,
    models: &Mapping,
) -> Result<(Option<Vec<String>>, Vec<String>), ConfigError> {
    let choice =
        text(profile.get("providers")).ok_or_else(|| config::invalid("providers must be text"))?;
    let selected = selected_providers(choice, models)?;
    let blocked = match &selected {
        Some(selected) => PROVIDERS
            .iter()
            .filter(|provider| !selected.iter().any(|name| name == *provider))
            .map(|provider| (*provider).to_owned())
            .collect(),
        None => uninvited(models, None),
    };
    Ok((selected, blocked))
}

fn model_scope(
    profile: &Mapping,
    models: &Mapping,
    inputs: &Inputs,
) -> Result<ModelScope, ConfigError> {
    let (providers, mut disallowed) = blocked_providers(profile, models)?;
    if let Some(providers) = &providers {
        for provider in &inputs.available_providers {
            if !providers.contains(provider) && !disallowed.contains(provider) {
                disallowed.push(provider.clone());
            }
        }
    }
    disallowed.sort_unstable();
    Ok(ModelScope {
        providers,
        disallowed,
    })
}

pub(crate) fn selected_providers(
    choice: &str,
    models: &Mapping,
) -> Result<Option<Vec<String>>, ConfigError> {
    let providers = match choice {
        "all" => return Ok(None),
        "custom" => {
            // Exactly the providers named by a model role.
            let named: Vec<_> = configured_providers(models)
                .into_keys()
                .filter(|provider| provider != "local")
                .collect();
            return Ok(Some(named));
        }
        "claude" | "openai" | "both" => {
            let mut selected = Vec::new();
            if choice == "claude" || choice == "both" {
                selected.push("anthropic".to_owned());
            }
            if choice == "openai" || choice == "both" {
                let role = if choice == "both" { "coder" } else { "default" };
                let mut openai = BTreeSet::new();
                role_providers(models, role, &mut Vec::new(), &mut openai);
                openai.retain(|provider| matches!(provider.as_str(), "openai" | "openai-codex"));
                if openai.is_empty() {
                    for role in models.keys() {
                        role_providers(models, role, &mut Vec::new(), &mut openai);
                    }
                    openai
                        .retain(|provider| matches!(provider.as_str(), "openai" | "openai-codex"));
                }
                selected.push(if openai.len() == 1 && openai.contains("openai") {
                    "openai".to_owned()
                } else {
                    "openai-codex".to_owned()
                });
            }
            selected
        }
        _ => {
            return Err(config::invalid(
                "providers must be claude, openai, both, all or custom",
            ))
        }
    };
    Ok(Some(providers))
}

pub(crate) fn custom_switch_drops(
    choice: &str,
    before: &Mapping,
    after: &Mapping,
) -> Result<Vec<String>, ConfigError> {
    let Some(admitted) = selected_providers(choice, before)? else {
        return Ok(Vec::new());
    };
    let custom = selected_providers("custom", after)?.unwrap_or_default();
    let mut dropped: Vec<_> = admitted
        .into_iter()
        .filter(|provider| !custom.contains(provider))
        .collect();
    dropped.sort_unstable();
    Ok(dropped)
}

fn apply_model_scope(
    overlay: &mut Mapping,
    profile: &Mapping,
    models: &Mapping,
    inputs: &Inputs,
) -> Result<(), ConfigError> {
    let scope = model_scope(profile, models, inputs)?;
    if let Some(providers) = &scope.providers {
        let enabled = providers
            .iter()
            .map(|provider| Value::String(format!("{provider}/*")))
            .collect::<Vec<_>>();
        overlay.insert("enabledModels".into(), Value::Sequence(enabled));
    } else if models.keys().next().is_some() {
        overlay.insert("enabledModels".into(), Value::Sequence(Vec::new()));
    }
    let mut disabled = sequence(overlay.get("disabledProviders"))
        .unwrap_or_default()
        .to_vec();
    for provider in scope.disallowed {
        let provider = Value::String(provider);
        if !disabled.contains(&provider) {
            disabled.push(provider);
        }
    }
    overlay.insert("disabledProviders".into(), Value::Sequence(disabled));
    Ok(())
}

pub(crate) fn local_base_url(profile: &Value) -> Result<Option<String>, ConfigError> {
    let profile =
        as_mapping(profile).ok_or_else(|| config::invalid("Storm profile must be a mapping"))?;
    local_base_url_from_mapping(profile)
}

pub(crate) fn validate_launch_profile(
    profile: &Value,
    inputs: &Inputs,
) -> Result<[Vec<u8>; 3], ConfigError> {
    let _ = local_base_url(profile)?;
    artifacts(profile, inputs)
}

pub(crate) fn local_base_url_from_mapping(
    profile: &Mapping,
) -> Result<Option<String>, ConfigError> {
    config::validate_local_ai(profile)?;
    let Some(models) = mapping(profile, "models") else {
        return Ok(None);
    };
    let mut ids = BTreeSet::new();
    for role in models.keys() {
        role_local_models(models, role, &mut Vec::new(), &mut ids);
    }
    if ids.is_empty() {
        return Ok(None);
    }
    let mut addresses = BTreeSet::new();
    for row in sequence(profile.get("local_ai")).unwrap_or_default() {
        let Some(row) = as_mapping(row) else { continue };
        let (Some(model), Some(url)) = (text(row.get("model")), text(row.get("url"))) else {
            continue;
        };
        if ids.contains(model) {
            addresses.insert(normalize_local_url(url));
        }
    }
    if addresses.len() > 1 {
        return Err(config::invalid(
            "Local AI models used by Storm roles have different addresses",
        ));
    }
    Ok(addresses.into_iter().next())
}

fn normalize_local_url(url: &str) -> String {
    let url = url.strip_suffix('/').unwrap_or(url);
    if let Some(rest) = url.strip_prefix("http://localhost") {
        format!("http://127.0.0.1{rest}")
    } else {
        url.to_owned()
    }
}

fn role_local_models(
    models: &Mapping,
    role: &str,
    seen: &mut Vec<String>,
    found: &mut BTreeSet<String>,
) {
    if seen.len() >= 32 || seen.iter().any(|item| item == role) {
        return;
    }
    let Some(value) = models.get(role).and_then(|value| text(Some(value))) else {
        return;
    };
    seen.push(role.to_owned());
    for selector in value.split(',').map(str::trim) {
        if let Some(alias) = selector.strip_prefix('@') {
            let suffix = alias.split_once(':');
            let name = suffix.map_or(alias, |(name, _)| name);
            let valid_suffix = suffix.is_none_or(|(_, suffix)| alias_token(suffix));
            if alias_token(name) && valid_suffix {
                role_local_models(models, name, seen, found);
                continue;
            }
        }
        let selector = if selector.starts_with("llama.cpp/") {
            selector
        } else {
            split_effort(selector).0
        };
        if let Some(model) = selector.strip_prefix("llama.cpp/") {
            if !model.is_empty() {
                found.insert(model.to_owned());
            }
        }
    }
    seen.pop();
}

pub(crate) fn configured_providers(models: &Mapping) -> BTreeMap<String, Vec<&str>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for role in models.keys() {
        let mut providers = BTreeSet::new();
        role_providers(models, role, &mut Vec::new(), &mut providers);
        for provider in providers {
            groups.entry(provider).or_default().push(role);
        }
    }
    groups
}

fn role_providers(
    models: &Mapping,
    role: &str,
    seen: &mut Vec<String>,
    found: &mut BTreeSet<String>,
) {
    if seen.len() >= 32 || seen.iter().any(|item| item == role) {
        return;
    }
    let Some(value) = models.get(role).and_then(|value| text(Some(value))) else {
        return;
    };
    seen.push(role.to_owned());
    for selector in value.split(',').map(str::trim) {
        if let Some(alias) = selector.strip_prefix('@') {
            let suffix = alias.split_once(':');
            let name = suffix.map_or(alias, |(name, _)| name);
            let valid_suffix = suffix.is_none_or(|(_, suffix)| alias_token(suffix));
            if alias_token(name) && valid_suffix {
                role_providers(models, name, seen, found);
                continue;
            }
        }
        let Some((provider, _)) = selector.split_once('/') else {
            continue;
        };
        if !provider.is_empty()
            && provider
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        {
            found.insert(provider.to_ascii_lowercase());
        }
    }
    seen.pop();
}

fn alias_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn merge_native_disabled(overlay: &mut Mapping, inputs: &Inputs) {
    let mut task = mapping(overlay, "task").cloned().unwrap_or_default();
    merge_disabled(
        overlay,
        "disabledProviders",
        inputs.native_disabled_providers.as_ref(),
    );
    merge_disabled(
        &mut task,
        "disabledAgents",
        inputs.native_disabled_agents.as_ref(),
    );
    overlay.insert("task".into(), Value::Mapping(task));
}

fn merge_disabled(overlay: &mut Mapping, key: &str, native: Option<&Value>) {
    if !overlay.contains_key(key) {
        return;
    }
    let mut values = Vec::new();
    append_unique(&mut values, native);
    append_unique(&mut values, overlay.get(key));
    overlay.insert(key.into(), Value::Sequence(values));
}

fn append_unique(target: &mut Vec<Value>, source: Option<&Value>) {
    if let Some(values) = sequence(source) {
        for value in values {
            if !target.contains(value) {
                target.push(value.clone());
            }
        }
    }
}

fn apply_model_roles(overlay: &mut Mapping, models: &Mapping, inputs: &Inputs) {
    if models.keys().next().is_none() {
        // Leave native /model choices intact until Storm manages the roles.
        return;
    }
    // OMP's task policy admits per-call model selection unless the agent
    // has an explicit override. Keep the alias so role retry policy survives.
    let mut task = mapping(overlay, "task").cloned().unwrap_or_default();
    let mut overrides = mapping(&task, "agentModelOverrides")
        .cloned()
        .unwrap_or_default();
    for role in ["advisor", "coder", "researcher", "reviewer", "reviewer-b"] {
        if !overrides.contains_key(role)
            && text(models.get(role)).is_some_and(|s| !s.trim().is_empty())
        {
            overrides.insert(role.into(), Value::String(format!("@{role}")));
        }
    }
    if overrides.keys().next().is_some() {
        task.insert("agentModelOverrides".into(), Value::Mapping(overrides));
        overlay.insert("task".into(), Value::Mapping(task));
    }
    let native = inputs.native_model_roles.as_ref().and_then(as_mapping);
    let mut roles = with_helper_roles(models, native);
    if let Some(Value::Mapping(native)) = inputs.native_model_roles.as_ref() {
        for role in native.keys() {
            if !roles.contains_key(role) {
                roles.insert(role.into(), Value::Null);
            }
        }
    }
    overlay.insert("modelRoles".into(), Value::Mapping(roles));
}

/// OMP picks its own model for an empty role. Give helpers the user's model instead.
pub(crate) fn with_helper_roles(models: &Mapping, native: Option<&Mapping>) -> Mapping {
    let mut roles = models.clone();
    let main = [Some(models), native]
        .into_iter()
        .flatten()
        .filter_map(|roles| roles.get("default"))
        .find(|model| text(Some(model)).is_some());
    let Some(main) = main.cloned() else {
        return roles;
    };
    for role in ["smol", "slow", "plan", "vision", "task", "commit"] {
        roles.set_default(role, main.clone());
    }
    let small = roles.get("smol").cloned().unwrap_or(main);
    for role in ["tiny", "memory", "widget", "judge"] {
        roles.set_default(role, small.clone());
    }
    roles
}

fn apply_web(overlay: &mut Mapping, profile: &Mapping) {
    let search = mapping(profile, "web").and_then(|web| web.get("search"));
    let chain = match search {
        Some(Value::Sequence(engines)) => {
            // Naming an engine is the consent that the keyless switch otherwise withholds.
            config::set_path(overlay, "providers.webKeyless", Value::Bool(true));
            engines
                .iter()
                .filter_map(|engine| text(Some(engine)))
                .map(|engine| format!("web/{engine}"))
                .collect::<Vec<_>>()
                .join(",")
        }
        search => {
            if text(search) == Some("off") {
                config::set_path(overlay, "web_search.enabled", Value::Bool(false));
            }
            "web/hosted".into()
        }
    };
    config::set_path(overlay, "modelRoles.web", Value::String(chain));
}

fn apply_dictation(overlay: &mut Mapping, models: &Mapping) {
    let model = text(models.get("dictation")).unwrap_or(DICTATION);
    config::set_path(overlay, "modelRoles.dictation", Value::String(model.into()));
    if mapping(overlay, "retry").is_some_and(|retry| mapping(retry, "fallbackChains").is_some()) {
        for role in ["dictation", "web"] {
            config::set_path(
                overlay,
                &format!("retry.fallbackChains.{role}"),
                Value::Sequence(Vec::new()),
            );
        }
    }
}

fn apply_skill_directories(overlay: &mut Mapping, inputs: &Inputs) {
    let mut skills = mapping(overlay, "skills").cloned().unwrap_or_default();
    let mut directories = sequence(skills.get("customDirectories"))
        .unwrap_or_default()
        .to_vec();
    let original = directories.clone();
    for folder in &inputs.skill_directories {
        let path = Value::String(folder.clone());
        if !original.contains(&path) {
            directories.push(path);
        }
    }
    skills.insert("customDirectories".into(), Value::Sequence(directories));
    overlay.insert("skills".into(), Value::Mapping(skills));
}

fn theme(profile: &Mapping) -> Result<Value, ConfigError> {
    let name = text(profile.get("theme")).ok_or_else(|| config::invalid("theme must be text"))?;
    if name != "dusk" {
        return Err(config::invalid(format!("cannot load theme '{name}'")));
    }
    let Value::Mapping(mut theme) = super::yaml::parse(DUSK).map_err(ConfigError::Yaml)? else {
        return Err(config::invalid("invalid packaged dusk theme"));
    };
    let colors =
        mapping(&theme, "colors").ok_or_else(|| config::invalid("invalid packaged dusk colors"))?;
    let stops = sequence(theme.get("gradient"))
        .ok_or_else(|| config::invalid("invalid packaged dusk gradient"))?;
    let gradient = stops
        .iter()
        .map(|stop| {
            text(Some(stop))
                .and_then(|name| colors.get(name))
                .cloned()
                .unwrap_or_else(|| stop.clone())
        })
        .collect();
    theme.insert("name".into(), Value::String(name.into()));
    theme.insert("gradient".into(), Value::Sequence(gradient));
    Ok(Value::Mapping(theme))
}

fn theme_css(theme: &Value) -> Result<Vec<u8>, ConfigError> {
    let colors = as_mapping(theme)
        .and_then(|theme| mapping(theme, "colors"))
        .ok_or_else(|| config::invalid("invalid theme colors"))?;
    let mut css = String::from(":root{");
    for role in COLOR_ORDER {
        let color =
            text(colors.get(role)).ok_or_else(|| config::invalid("invalid theme colors"))?;
        css.push_str("--");
        css.push_str(role);
        css.push_str(": ");
        css.push_str(color);
        css.push(';');
    }
    css.push_str("--ink: var(--text);--muted: var(--secondary);--accent: var(--brand);--line: color-mix(in srgb, var(--dim) 60%, var(--paper));}\n");
    Ok(css.into_bytes())
}

fn pretty_json(value: &Value) -> Vec<u8> {
    let mut output = String::new();
    write_json(&mut output, value, 0);
    output.push('\n');
    output.into_bytes()
}

fn write_json(output: &mut String, value: &Value, depth: usize) {
    match value {
        Value::Mapping(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by_key(|(key, _)| *key);
            if entries.is_empty() {
                output.push_str("{}");
                return;
            }
            output.push_str("{\n");
            for (index, (key, value)) in entries.iter().enumerate() {
                indent(output, depth + 1);
                output.push_str(&json_string(key));
                output.push_str(": ");
                write_json(output, value, depth + 1);
                if index + 1 < entries.len() {
                    output.push(',');
                }
                output.push('\n');
            }
            indent(output, depth);
            output.push('}');
        }
        Value::Sequence(items) => {
            if items.is_empty() {
                output.push_str("[]");
                return;
            }
            output.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                indent(output, depth + 1);
                write_json(output, item, depth + 1);
                if index + 1 < items.len() {
                    output.push(',');
                }
                output.push('\n');
            }
            indent(output, depth);
            output.push(']');
        }
        Value::String(text) => output.push_str(&json_string(text)),
        _ => output.push_str(&config_format::flow(value, true)),
    }
}

fn json_string(value: &str) -> String {
    config_format::flow(&Value::String(value.to_owned()), true)
}

fn indent(output: &mut String, depth: usize) {
    for _ in 0..depth * 2 {
        output.push(' ');
    }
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

fn sequence(value: Option<&Value>) -> Option<&[Value]> {
    if let Some(Value::Sequence(items)) = value {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(input: &str) -> Value {
        super::super::yaml::parse(input).unwrap()
    }

    #[test]
    fn builds_scoped_overlay_and_themed_artifacts() {
        let profile = config::effective(
            b"version: 1\ntheme: dusk\nproviders: both\nfree_models: true\nmodels: {coder: openai-codex/coder, default: anthropic/sonnet}\nomp:\n  disabledProviders: [storm-blocked]\n  task:\n    disabledAgents: [storm-agent]\n    agentAdvisor: {coder: on}\n  skills:\n    customDirectories: [/already]\n",
            std::path::Path::new("/home/test"),
            std::path::Path::new("/project"),
        ).unwrap();
        let inputs = Inputs {
            native_disabled_providers: Some(parsed("[native-blocked, storm-blocked]")),
            native_disabled_agents: Some(parsed("[native-agent, storm-agent]")),
            native_model_roles: Some(parsed("{nativeOnly: vendor/native}")),
            available_providers: ["anthropic", "openai", "openai-codex", "ollama", "zai"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            skill_directories: vec!["/catalog".into(), "/already".into(), "/user".into()],
        };

        let [overlay, theme, css] = artifacts(&profile, &inputs).unwrap();
        let overlay = super::super::yaml::parse_bytes(&overlay).unwrap();
        let overlay = as_mapping(&overlay).unwrap();
        let expected = parsed(r#"["anthropic/*", "openai-codex/*"]"#);
        assert_eq!(overlay.get("enabledModels"), Some(&expected));
        let blocked = sequence(overlay.get("disabledProviders")).unwrap();
        for name in [
            "native-blocked",
            "storm-blocked",
            "ollama",
            "openai",
            "zai",
            "kilo",
        ] {
            assert!(blocked.contains(&Value::String(name.into())), "{name}");
        }
        for name in ["anthropic", "openai-codex", "local", "web"] {
            assert!(!blocked.contains(&Value::String(name.into())), "{name}");
        }
        let roles = mapping(overlay, "modelRoles").unwrap();
        for (role, model) in [
            ("coder", "openai-codex/coder"),
            ("default", "anthropic/sonnet"),
            ("smol", "anthropic/sonnet"),
            ("tiny", "anthropic/sonnet"),
            ("web", "web/hosted"),
            ("dictation", "local/fluid-speech-pro"),
        ] {
            assert_eq!(text(roles.get(role)), Some(model), "{role}");
        }
        assert_eq!(roles.get("nativeOnly"), Some(&Value::Null));
        let task = mapping(overlay, "task").unwrap();
        let expected = parsed(r#"["native-agent", "storm-agent"]"#);
        assert_eq!(task.get("disabledAgents"), Some(&expected));
        assert_eq!(
            mapping(task, "agentAdvisor").unwrap().get("coder"),
            Some(&Value::String("on".into()))
        );
        assert_eq!(
            mapping(task, "agentAdvisor").unwrap().get("reviewer-b"),
            Some(&Value::String("off".into()))
        );
        let expected = parsed(r#"["/already", "/catalog", "/user"]"#);
        assert_eq!(
            mapping(overlay, "skills").unwrap().get("customDirectories"),
            Some(&expected)
        );
        let theme = super::super::yaml::parse_bytes(&theme).unwrap();
        let theme = as_mapping(&theme).unwrap();
        assert_eq!(theme.get("name"), Some(&Value::String("dusk".into())));
        let expected =
            parsed(r##"["#C4B5FD", "#A78BFA", "#8B5CF6", "#818CF8", "#63B3ED", "#50FA7B"]"##);
        assert_eq!(theme.get("gradient"), Some(&expected));
        assert_eq!(
            css,
            b":root{--brand: #A78BFA;--current: #818CF8;--done: #50FA7B;--attention: #FBBF24;--error: #FB7185;--secondary: #94A3B8;--dim: #64748B;--text: #E2E8F0;--paper: #101016;--back: #19191F;--ink: var(--text);--muted: var(--secondary);--accent: var(--brand);--line: color-mix(in srgb, var(--dim) 60%, var(--paper));}\n"
        );
    }

    #[test]
    fn neutral_launch_leaves_native_model_selection_to_omp() {
        let profile = parsed("theme: dusk\nproviders: all\nmodels: {}\nomp: {}\n");
        let inputs = Inputs::default();
        let [overlay, _, _] = artifacts(&profile, &inputs).unwrap();
        let overlay = super::super::yaml::parse_bytes(&overlay).unwrap();
        let overlay = as_mapping(&overlay).unwrap();
        assert!(!overlay.contains_key("enabledModels"));
        let roles = mapping(overlay, "modelRoles").unwrap();
        assert_eq!(roles.keys().count(), 2, "only web and dictation are set");
        let blocked = sequence(overlay.get("disabledProviders")).unwrap();
        assert!(blocked.contains(&Value::String("zenmux".into())));
        assert!(!blocked.contains(&Value::String("anthropic".into())));
    }

    #[test]
    fn leftover_roles_and_empty_custom_scopes_invite_nobody() {
        let leftover = parsed("providers: claude\nmodels: {default: anthropic/x, old: kilo/y}\n");
        assert!(catalog_block(as_mapping(&leftover).unwrap()).contains(&"kilo".into()));
        let chosen = parsed("providers: custom\nmodels: {default: kilo/y}\n");
        assert!(!catalog_block(as_mapping(&chosen).unwrap()).contains(&"kilo".into()));
        let empty = parsed("providers: custom\nmodels: {dictation: local/whisper-base}\n");
        let empty = as_mapping(&empty).unwrap();
        let (selected, blocked) =
            blocked_providers(empty, mapping(empty, "models").unwrap()).unwrap();
        assert_eq!(selected, Some(Vec::new()));
        assert_eq!(blocked.len(), PROVIDERS.len());
    }

    #[test]
    fn configured_local_model_without_a_matching_server_leaves_address_unset() {
        let profile = parsed(
            r#"
models:
  default: llama.cpp/model-a
local_ai:
  - {name: Other, url: "http://127.0.0.1:8080", runs_on: gpu, model: model-b}
"#,
        );
        assert_eq!(local_base_url(&profile).unwrap(), None);
    }

    #[test]
    fn launch_validation_leaves_saved_default_provider_choice_to_save() {
        let profile = parsed(
            r#"theme: dusk
providers: claude
models: {default: openai-codex/chatgpt}"#,
        );
        assert!(validate_launch_profile(&profile, &Inputs::default()).is_ok());
    }

    #[test]
    fn local_ids_ending_in_effort_names_are_kept_intact() {
        let profile = parsed(
            r#"
models:
  default: llama.cpp/demo:high
local_ai:
  - {name: Local, url: "http://127.0.0.1:8080", runs_on: gpu, model: "demo:high"}
"#,
        );
        assert_eq!(
            local_base_url(&profile).unwrap().as_deref(),
            Some("http://127.0.0.1:8080")
        );
    }

    #[test]
    fn local_model_addresses_follow_validated_role_entries() {
        let profile = parsed(
            r#"
models:
  default: llama.cpp/model-a
local_ai:
  - {name: Local, url: "http://127.0.0.1:8080", runs_on: gpu, model: model-a}
"#,
        );
        assert_eq!(
            local_base_url(&profile).unwrap().as_deref(),
            Some("http://127.0.0.1:8080")
        );
        let aliases = parsed(
            r#"
models:
  default: llama.cpp/model-a
local_ai:
  - {name: Local, url: "http://localhost:8080/", runs_on: gpu, model: model-a}
  - {name: Alias, url: "http://127.0.0.1:8080", runs_on: gpu, model: model-a}
"#,
        );
        assert_eq!(
            local_base_url(&aliases).unwrap().as_deref(),
            Some("http://127.0.0.1:8080")
        );
        let other_port = parsed(
            r#"
models:
  default: llama.cpp/model-a
local_ai:
  - {name: Local, url: "http://127.0.0.1:9123", runs_on: gpu, model: model-a}
"#,
        );
        assert_eq!(
            local_base_url(&other_port).unwrap().as_deref(),
            Some("http://127.0.0.1:9123")
        );
    }

    #[test]
    fn role_models_on_different_local_addresses_are_rejected() {
        let profile = parsed(
            r#"
models:
  default: llama.cpp/model-a
  coder: llama.cpp/model-b
local_ai:
  - {name: A, url: "http://127.0.0.1:8080", runs_on: gpu, model: model-a}
  - {name: B, url: "http://127.0.0.1:9123", runs_on: gpu, model: model-b}
"#,
        );
        assert!(local_base_url(&profile).is_err());
        assert!(validate_launch_profile(&profile, &Inputs::default()).is_err());
    }

    #[test]
    fn local_models_are_enabled_in_custom_and_all_scopes() {
        for providers in ["custom", "all"] {
            let profile = parsed(&format!(
                r#"theme: dusk
providers: {providers}
models: {{default: llama.cpp/demo, coder: openai-codex/coder, reviewer: anthropic/reviewer}}"#
            ));
            let [overlay, _, _] = artifacts(&profile, &Inputs::default()).unwrap();
            let Value::Mapping(overlay) = super::super::yaml::parse_bytes(&overlay).unwrap() else {
                panic!("overlay must be a mapping");
            };
            let disabled = sequence(overlay.get("disabledProviders")).unwrap_or_default();
            assert!(!disabled.contains(&Value::String("llama.cpp".into())));
            if providers == "custom" {
                let enabled = sequence(overlay.get("enabledModels")).unwrap();
                for provider in ["anthropic/*", "openai-codex/*", "llama.cpp/*"] {
                    assert!(enabled.contains(&Value::String(provider.into())));
                }
            }
        }
    }

    #[test]
    fn custom_switch_refuses_to_drop_currently_admitted_providers() {
        let before = parsed("{default: openai-codex/main, coder: openai-codex/coder}");
        let after = parsed("{default: llama.cpp/model, coder: openai-codex/coder}");
        let before = as_mapping(&before).unwrap();
        let after = as_mapping(&after).unwrap();
        assert_eq!(
            custom_switch_drops("both", before, after).unwrap(),
            vec!["anthropic"]
        );
    }

    #[test]
    fn custom_switch_keeps_roles_as_provider_admission() {
        let before = parsed(
            "{default: openai-codex/main, coder: openai-codex/coder, reviewer: anthropic/sonnet}",
        );
        let after = parsed(
            "{default: llama.cpp/model, coder: openai-codex/coder, reviewer: anthropic/sonnet}",
        );
        assert!(custom_switch_drops(
            "both",
            as_mapping(&before).unwrap(),
            as_mapping(&after).unwrap()
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn custom_scope_allows_only_named_providers_and_search_engines() {
        let profile = parsed(
            "theme: dusk\nproviders: custom\nmodels: {default: mistral/large, dictation: local/whisper-base}\nweb: {search: [brave, kagi], sites: any}\nomp: {}\n",
        );
        let [overlay, _, _] = artifacts(&profile, &Inputs::default()).unwrap();
        let overlay = super::super::yaml::parse_bytes(&overlay).unwrap();
        let overlay = as_mapping(&overlay).unwrap();
        assert_eq!(overlay.get("enabledModels"), Some(&parsed("[mistral/*]")));
        let blocked = sequence(overlay.get("disabledProviders")).unwrap();
        assert!(!blocked.contains(&Value::String("mistral".into())));
        assert!(blocked.contains(&Value::String("anthropic".into())));
        let roles = mapping(overlay, "modelRoles").unwrap();
        assert_eq!(text(roles.get("web")), Some("web/brave,web/kagi"));
        assert_eq!(text(roles.get("dictation")), Some("local/whisper-base"));
    }
}
