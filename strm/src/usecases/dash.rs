use super::config::{self, Location, ReadError};
use crate::{
    core::{
        config::OMP_FEATURES,
        config_format::{dump, flow},
        skill::contains_secret,
        yaml::{as_mapping, as_sequence, mapping, text, Mapping, Value},
    },
    ports::Files,
};

// Owner preferences, not a dump of generated overlays, onboarding state or auth.
// Maps here are deliberately whole settings: users can add roles and workspace keys.
#[rustfmt::skip]
const SETTINGS: &[(&str, &str, bool)] = &[
    ("models", "Model selectors and effort by Storm role.", true),
    ("providers", "Provider families shown in the OMP model picker.", true),
    ("codex_weekly_fallback", "Saved fallback selector for Codex coding roles.", true),
    ("claude_code_skills", "Include skills from the user’s Claude Code skill directory.", true),
    ("rtk", "Opt in to the RTK tool filter.", true),
    ("workspace_commands", "Named commands with workspace-relative executable paths.", true),
    ("setup.mode", "Default mode for new chats: normal or humanless.", true),
    ("setup.ask_folder", "Ask for another folder when selecting New session.", true),
    ("setup.desktop_icon", "Desktop launcher preference for installation reconciliation.", true),
    ("view", "Compact or detailed tool activity in chats.", true),
    ("web.search", "Who may search the web: provider, off or a list of engines.", true),
    ("web.sites", "Websites the agent may open: any or a list of host names.", true),
    ("dictation.start", "Say this to begin a message while dictating, for example Hey Storm; off takes everything you say.", true),
    ("dictation.end", "Say this to send the message, for example over and out submit; off keeps it as a draft.", true),
    ("omp.skills.includeSkills", "Load only these skills; empty loads every installed one.", true),
    ("theme", "Storm palette; Dusk is the packaged theme.", true),
    ("packs", "Enabled installed pack names.", true),
    ("workspaces", "Registered folders. Edit this workspace’s overrides on each setting.", false),
    ("update.source", "Release, Git branch or local source used for updates.", true),
    ("update.on_start", "Check and activate automatically, ask, or skip startup updates.", true),
    ("update.check", "Check at every start or once per day.", true),
    ("board.repo", "Private GitHub repository that owns the board cards.", true),
    ("board.project", "GitHub Project linked to the board repository.", true),
    ("board.paused", "Allow scheduled checks to claim eligible Ready cards.", true),
    ("board.max_cost", "Owner-approved US dollar ceiling for a board run.", true),
    ("board.safety_ceiling_hours", "Maximum elapsed time for an automatic board run.", true),
    ("board.source_paths", "Repository paths allowed in the worker checkout and publication.", true),
    ("board.private_roots", "Repository roots excluded from board work.", true),
    ("board.required_checks", "Owner-pinned checks; command arguments are not shown in the dashboard.", false),
    ("board.chat_cards", "Conversation issues excluded from automatic pickup.", true),
    ("board.needs_label", "Label that holds a card for an owner answer.", true),
    ("board.question_recipient", "Recipient used for owner questions.", true),
    ("board.agent_room", "Saved repository, issue and comment count for the agent room.", true),
    ("board.auto_sessions", "Legacy Python board session limit; native ticks run one card.", true),
    ("board.session_idle_hours", "Legacy Python board session idle threshold.", true),
    ("review.larger_work.count", "Required independent reviews for larger work.", false),
    ("review.larger_work.focuses", "Focus areas for independent reviews.", true),
    ("review.larger_work.pool", "Owner-selected reviewer roles and frontier preference.", true),
    ("omp.advisor.enabled", "Enable the advisor for OMP sessions.", true),
    ("omp.task.enableEffort", "Allow effort selection for delegated tasks.", true),
    ("omp.task.agentAdvisor", "Advisor mode overrides by OMP agent role.", true),
    ("omp.task.maxEffort", "Highest effort OMP may use for delegated tasks.", true),
    ("omp.task.maxConcurrency", "Concurrent delegated tasks within an OMP session.", true),
    ("omp.task.agentIdleTtlMs", "Idle lifetime of a delegated agent in milliseconds.", true),
    ("omp.task.disabledAgents", "Additional disabled agents; native exclusions still apply.", true),
    ("omp.task.agentModelOverrides", "Per-agent model overrides for Storm sessions.", true),
    ("omp.display.toolActivity", "OMP tool activity detail.", true),
    ("omp.display.pinnedAgents", "OMP’s pinned-agent display.", true),
    ("omp.display.subagentLivePreview", "Show live child output in OMP.", true),
    ("omp.async.enabled", "Enable background operations in OMP.", true),
    ("omp.ask.enabled", "Enable OMP’s question form.", true),
    ("omp.startup.quiet", "Reduce OMP startup output.", true),
    ("omp.retry.fallbackChains", "Ordered fallback models by role or selector.", true),
    ("omp.disabledProviders", "Additional exclusions alongside provider scope and native settings.", true),
    ("omp.skills.customDirectories", "Additional directories OMP reads skills from.", true),
    ("omp.autoResume", "Prevent chats from reopening without a choice.", false),
    ("omp.update.auto", "Keep OMP auto-updates off; Storm manages its pinned engine.", false),
    ("omp.startup.checkUpdate", "Keep OMP startup update checks off.", false),
    ("omp.startup.setupWizard", "Storm owns startup setup.", false),
    ("omp.task.maxRecursionDepth", "Maximum nested agent depth under Storm policy.", false),
    ("omp.extensionRenderers.transcriptPresenters", "Enable trusted Storm transcript renderers.", false),
];

pub(crate) fn state(files: &dyn Files, location: &Location<'_>) -> String {
    let settings = SETTINGS.iter().chain(OMP_FEATURES);
    let keys: Vec<_> = settings.clone().map(|(key, _, _)| *key).collect();
    let configuration: Mapping = match config::descriptions(files, location, &keys) {
        Ok(rows) => [(
            "settings".into(),
            Value::Sequence(rows.into_iter().zip(settings).map(present).collect()),
        )]
        .into_iter()
        .collect(),
        Err(error) => [("error".into(), Value::String(safe_error(&error)))]
            .into_iter()
            .collect(),
    };
    flow(
        &Value::Mapping(
            [("configuration".into(), Value::Mapping(configuration))]
                .into_iter()
                .collect(),
        ),
        true,
    )
}

pub(crate) fn set(
    files: &dyn Files,
    location: Location<'_>,
    key: &str,
    value: &str,
    workspace: bool,
) -> Result<(), String> {
    if !SETTINGS
        .iter()
        .chain(OMP_FEATURES)
        .any(|(name, _, editable)| *name == key && *editable)
    {
        return Err("This setting cannot be edited in the dashboard".into());
    }
    config::set_visible(files, location, key, value, workspace, visible)
        .map_err(|error| safe_error(&error))
}

pub(crate) fn set_main_model(
    files: &dyn Files,
    location: Location<'_>,
    role: &str,
    selection: &str,
    catalog: &Value,
) -> Result<(), String> {
    if !SETTINGS
        .iter()
        .any(|(key, _, editable)| *key == "models" && *editable)
    {
        return Err("Main model cannot be edited in the dashboard".into());
    }
    if !matches!(role, "default" | "orchestrator") {
        return Err("Choose Chats or Board".into());
    }
    let local_selector = selection.starts_with("llama.cpp/");
    if local_selector && role != "default" {
        return Err("The board cannot use a local model".into());
    }
    let (selector, effort) = if local_selector {
        (selection, None)
    } else {
        crate::core::launch_config::split_effort(selection)
    };
    if selector.is_empty() || !safe_label(selector) {
        return Err("Choose a model from the available model list".into());
    }
    let mut supported_efforts = Vec::new();
    if local_selector {
        let id = selector.strip_prefix("llama.cpp/").unwrap_or_default();
        if id.is_empty() {
            return Err("Choose a configured local model".into());
        }
    } else {
        let catalog = as_mapping(catalog)
            .ok_or_else(|| "Choose a model from the available model list".to_owned())?;
        let rows = catalog.get("models").and_then(as_sequence);
        let Some(row) = rows
            .into_iter()
            .flatten()
            .filter_map(as_mapping)
            .find(|row| text(row.get("selector")) == Some(selector))
        else {
            return Err("Choose a model from the available model list".into());
        };
        let provider = text(row.get("provider"))
            .ok_or_else(|| "Choose a model from the available model list".to_owned())?;
        let signed_in = catalog
            .get("providers")
            .and_then(as_sequence)
            .into_iter()
            .flatten()
            .filter_map(as_mapping)
            .any(|entry| {
                text(entry.get("provider")) == Some(provider)
                    && text(entry.get("auth_status")) == Some("signed in")
            });
        if !signed_in {
            return Err("Sign in to this provider before choosing its model".into());
        }
        supported_efforts = row
            .get("efforts")
            .and_then(as_sequence)
            .into_iter()
            .flatten()
            .filter_map(|value| text(Some(value)))
            .collect();
    }
    if effort.is_some_and(|level| !supported_efforts.contains(&level)) {
        return Err("Choose an effort level supported by this model".into());
    }
    let saved_selector = if effort.is_some() {
        selection.to_owned()
    } else {
        selector.to_owned()
    };
    let root = location.root;
    let home = location.home;

    config::update_visible(files, location, |profile, effective| {
        let effective_value = effective;
        let effective = as_mapping(effective_value).ok_or_else(|| {
            crate::core::config::ConfigError::Invalid("Storm settings are unavailable".into())
        })?;
        let effective_models = mapping(effective, "models").ok_or_else(|| {
            crate::core::config::ConfigError::Invalid("models must be a mapping".into())
        })?;
        let choice = text(effective.get("providers")).unwrap_or("both");
        let board_connected = mapping(effective, "board")
            .and_then(|board| text(board.get("repo")))
            .is_some_and(|repo| !repo.trim().is_empty());
        let mut next_models = effective_models.clone();
        next_models.insert(role.into(), Value::String(saved_selector.clone()));

        if local_selector {
            crate::core::config::validate_local_ai(effective)?;
            let id = selector.strip_prefix("llama.cpp/").unwrap_or_default();
            let configured = effective.get("local_ai").and_then(as_sequence)
                .into_iter()
                .flatten()
                .filter_map(as_mapping)
                .any(|row| text(row.get("model")) == Some(id));
            if !configured {
                return Err(crate::core::config::ConfigError::Invalid(
                    "Choose a model configured in local_ai".into(),
                ));
            }
        }
        if role == "orchestrator"
            && (!board_connected
                || !crate::adapters::board_host::dashboard_model_permitted(
                    selector,
                    effective_value,
                    catalog,
                ))
        {
            return Err(crate::core::config::ConfigError::Invalid(
                "Choose a model accepted by the board".into(),
            ));
        }

        let mut user_models = mapping(profile, "models").cloned().unwrap_or_default();
        let previous_user_models = user_models.clone();
        user_models.insert(role.into(), Value::String(saved_selector.clone()));

        let switches_to_custom = local_selector && matches!(choice, "both" | "claude" | "openai");
        if switches_to_custom
            && crate::core::config::raw_workspace_settings(profile, root)
                .map_err(|error| crate::core::config::ConfigError::Invalid(error.to_string()))?
                .is_some_and(|workspace| workspace.contains_key("providers"))
        {
            return Err(crate::core::config::ConfigError::Invalid(
                "Workspace provider settings prevent a local model change".into(),
            ));
        }
        if switches_to_custom {
            let mut dropped = std::collections::BTreeSet::new();
            for providers in [
                crate::core::launch_config::custom_switch_drops(
                    choice,
                    effective_models,
                    &next_models,
                )?,
                crate::core::launch_config::custom_switch_drops(
                    choice,
                    &previous_user_models,
                    &user_models,
                )?,
            ] {
                dropped.extend(providers);
            }
            if !dropped.is_empty() {
                return Err(crate::core::config::ConfigError::Invalid(format!(
                    "Cannot switch providers to custom; it would disable {}",
                    dropped.into_iter().collect::<Vec<_>>().join(", ")
                )));
            }
        }

        profile.insert("models".into(), Value::Mapping(user_models));
        if switches_to_custom {
            profile.insert("providers".into(), Value::String("custom".into()));
        }
        let serialized = dump(profile, "");
        let candidate = crate::core::config::effective(serialized.as_bytes(), home, root)?;
        crate::core::launch_config::validate_launch_profile(
            &candidate,
            &crate::core::launch_config::Inputs::default(),
        )?;
        let candidate_settings = as_mapping(&candidate).ok_or_else(|| {
            crate::core::config::ConfigError::Invalid("Storm settings are unavailable".into())
        })?;
        let candidate_models = mapping(candidate_settings, "models").ok_or_else(|| {
            crate::core::config::ConfigError::Invalid("models must be a mapping".into())
        })?;
        let candidate_choice = text(candidate_settings.get("providers")).unwrap_or("both");
        let previously_admitted = crate::core::launch_config::selected_providers(
            choice,
            effective_models,
        )?;
        let admitted = crate::core::launch_config::selected_providers(candidate_choice, candidate_models)?;
        if board_connected {
            let protected_role = if role == "default" {
                "orchestrator"
            } else {
                "default"
            };
            let protected_label = if protected_role == "orchestrator" {
                "Board"
            } else {
                "Chats"
            };
            let was_admitted = |list: &Option<Vec<String>>, provider: &str| {
                list.as_ref().is_none_or(|providers| {
                    providers
                        .iter()
                        .any(|allowed| allowed.eq_ignore_ascii_case(provider))
                })
            };
            if let Some(previous_model) = effective_models
                .get(protected_role)
                .and_then(|value| text(Some(value)))
            {
                if let Some((provider, _)) = previous_model.split_once('/') {
                    let before = was_admitted(&previously_admitted, provider);
                    let after = was_admitted(&admitted, provider);
                    if before && !after {
                        return Err(crate::core::config::ConfigError::Invalid(format!(
                            "Cannot save this model because it would disable the {protected_label} model provider"
                        )));
                    }
                }
            }
        }
        let selected_provider = saved_selector.split_once('/').map(|(provider, _)| provider);
        if selected_provider.is_some_and(|provider| {
            admitted.as_ref().is_some_and(|providers| {
                !providers
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(provider))
            })
        }) {
            return Err(crate::core::config::ConfigError::Invalid(
                "The main model is not admitted by providers".into(),
            ));
        }
        Ok(())
    })
    .map_err(|error| safe_error(&error))
}

fn present((mut row, &(key, description, editable)): (Mapping, &(&str, &str, bool))) -> Value {
    let user = row.remove("user_value");
    let workspace = row.remove("workspace_value");
    if matches!(key, "setup.ask_folder" | "board.paused") {
        row.insert("default".into(), Value::Bool(false));
        if row.get("value") == Some(&Value::Null) {
            row.insert("value".into(), Value::Bool(false));
        }
    }
    let changed = row.get("value") != row.get("default");
    if matches!(key, "workspaces" | "board.required_checks") {
        let count = match row.get("value") {
            Some(Value::Mapping(entries)) => entries.keys().count(),
            Some(Value::Sequence(items)) => items.len(),
            _ => 0,
        };
        row.insert("value".into(), Value::Integer(count.to_string()));
        row.insert("default".into(), Value::Integer("0".into()));
        row.insert("changed".into(), Value::Bool(changed));
        row.insert("description".into(), Value::String(description.into()));
        return Value::Mapping(row);
    }
    let sensitive = [
        row.get("value"),
        row.get("default"),
        user.as_ref(),
        workspace.as_ref(),
    ]
    .into_iter()
    .flatten()
    .any(|value| !visible(value));
    if sensitive {
        row.insert("value".into(), Value::String("[REDACTED]".into()));
        row.insert("default".into(), Value::String("[REDACTED]".into()));
        row.insert("reason".into(), Value::String("Sensitive setting".into()));
    } else if editable && row.get("locked") != Some(&Value::Bool(true)) {
        let current = row.get("value").unwrap_or(&Value::Null);
        let user_default = if workspace.is_some() {
            row.get("default").unwrap_or(&Value::Null)
        } else {
            current
        };
        let user_models = user.as_ref().unwrap_or(user_default).clone();
        let editor = flow(&user_models, false);
        let empty_map = Value::Mapping(Mapping::default());
        let inherited = if matches!(
            key,
            "models" | "workspace_commands" | "omp.task.agentAdvisor"
        ) || matches!(current, Value::Mapping(_))
        {
            &empty_map
        } else {
            current
        };
        let workspace_editor = (row.get("workspace") == Some(&Value::Bool(true)))
            .then(|| Value::String(flow(workspace.as_ref().unwrap_or(inherited), false)));
        if let Some(workspace_editor) = workspace_editor {
            row.insert("workspace_editor".into(), workspace_editor);
        }
        if key == "models" {
            row.insert("user_models".into(), user_models);
            if let Some(workspace) = workspace.as_ref() {
                row.insert("workspace_models".into(), workspace.clone());
            }
        }
        row.insert("editor".into(), Value::String(editor));
    }
    row.insert("changed".into(), Value::Bool(changed));
    row.insert("description".into(), Value::String(description.into()));
    Value::Mapping(row)
}

fn visible(value: &Value) -> bool {
    match value {
        Value::Mapping(map) => map
            .iter()
            .all(|(key, value)| !sensitive_name(key) && visible_text(key) && visible(value)),
        Value::Sequence(items) => items.iter().all(visible),
        Value::String(value) => visible_text(value),
        _ => true,
    }
}

pub(crate) fn safe_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && visible_text(value)
        && !sensitive_name(value)
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-/+:".contains(&c))
}

fn visible_text(value: &str) -> bool {
    !contains_secret(value)
        && !value.contains("github_pat_")
        && !value.to_ascii_lowercase().contains("authorization:")
}

fn sensitive_name(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    [
        "token",
        "secret",
        "password",
        "credential",
        "authorization",
        "apikey",
        "accesskey",
        "privatekey",
    ]
    .iter()
    .any(|name| normalized.contains(name))
}

fn safe_error(error: &ReadError) -> String {
    // Parser and allowlist errors can quote arbitrary keys or values from disk.
    let text = error.to_string();
    if contains_secret(&text)
        || [
            "unknown keys:",
            "unsupported top-level",
            "duplicate mapping key",
            "cannot load theme",
        ]
        .iter()
        .any(|needle| text.contains(needle))
    {
        "Invalid settings in storm.yml; check the file locally".into()
    } else {
        text
    }
}
