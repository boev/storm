use std::{ffi::OsString, io, path::PathBuf};

use super::{
    config,
    yaml::{Mapping, Value},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Wizard {
        yes: bool,
    },
    Plan {
        recipe: String,
        wants: Vec<String>,
        json: bool,
    },
    Apply {
        path: Option<PathBuf>,
        yes: bool,
        json: bool,
    },
    Undo {
        json: bool,
    },
    Models {
        json: bool,
    },
    Doctor {
        json: bool,
    },
    Help,
    Usage,
}
pub fn parse(args: &[OsString]) -> Request {
    let strings: Option<Vec<_>> = args.iter().map(|arg| arg.to_str()).collect();
    let Some(args) = strings else {
        return Request::Usage;
    };
    match args.as_slice() {
        [] => Request::Wizard { yes: false },
        ["--yes"] => Request::Wizard { yes: true },
        ["--help" | "-h"] => Request::Help,
        ["plan", rest @ ..] => {
            let mut recipe = "neutral";
            let mut wants = Vec::new();
            let mut json = false;
            let mut rest = rest;
            while !rest.is_empty() {
                rest = match rest {
                    ["--profile", value, tail @ ..] => {
                        recipe = value;
                        tail
                    }
                    ["--want", value, tail @ ..] => {
                        wants.push((*value).into());
                        tail
                    }
                    ["--json", tail @ ..] => {
                        json = true;
                        tail
                    }
                    _ => return Request::Usage,
                };
            }
            Request::Plan {
                recipe: recipe.into(),
                wants,
                json,
            }
        }
        ["undo"] | ["undo", "--json"] => Request::Undo {
            json: args.len() == 2,
        },
        ["apply", rest @ ..] => {
            let (mut path, mut yes, mut json) = (None, false, false);
            for arg in rest {
                match *arg {
                    "--json" => json = true,
                    "--yes" => yes = true,
                    value if path.is_none() && !value.starts_with('-') => path = Some(value.into()),
                    _ => return Request::Usage,
                }
            }
            Request::Apply { path, yes, json }
        }
        _ => Request::Usage,
    }
}

pub(crate) fn sign_in_methods(provider: &str) -> &'static [&'static str] {
    match provider {
        "openai-codex" => &["browser"],
        "anthropic" => &["browser", "api_key"],
        "openai" | "google" | "openrouter" => &["api_key"],
        _ => &[],
    }
}

pub(crate) fn default_sign_in_method(provider: &str) -> Option<&'static str> {
    sign_in_methods(provider).first().copied()
}

pub(crate) fn supports_sign_in(provider: &str, method: &str) -> bool {
    sign_in_methods(provider).contains(&method)
}

pub(crate) fn model_parts(selector: &str) -> Option<(&str, Option<&str>)> {
    (!selector.is_empty()).then(|| crate::core::launch_config::split_effort(selector))
}

pub(crate) fn supports_reasoning(model: &Value) -> bool {
    mapping(model)
        .and_then(|model| model.get("capabilities"))
        .and_then(mapping)
        .and_then(|capabilities| capabilities.get("reasoning"))
        .is_some_and(|value| match value {
            Value::Float(score) => *score >= 0.3,
            Value::Integer(score) => score.parse::<f64>().is_ok_and(|score| score >= 0.3),
            _ => false,
        })
}

pub(crate) fn mapping(value: &Value) -> Option<&Mapping> {
    if let Value::Mapping(map) = value {
        Some(map)
    } else {
        None
    }
}

pub(crate) fn text(value: Option<&Value>) -> Option<&str> {
    if let Some(Value::String(text)) = value {
        Some(text)
    } else {
        None
    }
}

pub(crate) fn string(text: impl Into<String>) -> Value {
    Value::String(text.into())
}

pub(crate) fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Mapping(
        entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

pub(crate) fn rows<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match mapping(value).and_then(|map| map.get(key)) {
        Some(Value::Sequence(rows)) => rows,
        _ => &[],
    }
}

pub(crate) fn propose(
    mut raw: Mapping,
    recipe: &str,
    wants: &[String],
    catalog: &Value,
) -> io::Result<(Mapping, Vec<Value>)> {
    if recipe != "neutral" {
        return Err(invalid("Unknown setup recipe"));
    }
    let mut steps = Vec::new();
    let mut group_advisor = None;
    let mut repo = None;
    let mut project = None;
    let mut board_action = "join";
    let mut board_adopt = false;
    for want in wants {
        let (kind, input) = want
            .split_once(':')
            .ok_or_else(|| invalid("Use --want kind:value"))?;
        match kind {
            "provider" => {
                let (provider, method) = input
                    .split_once('=')
                    .map_or((input, None), |(provider, method)| (provider, Some(method)));
                if !rows(catalog, "providers")
                    .iter()
                    .any(|row| field(row, "provider") == Some(provider))
                {
                    return Err(invalid("Choose a provider listed by `strm models`"));
                }
                let method = method
                    .or_else(|| default_sign_in_method(provider))
                    .filter(|method| supports_sign_in(provider, method))
                    .ok_or_else(|| invalid("Choose a provider and supported OMP sign-in method"))?;
                if let Some(existing) = steps
                    .iter()
                    .find(|row| field(row, "provider") == Some(provider))
                {
                    if field(existing, "how") != Some(method) {
                        return Err(invalid("Choose only one sign-in method per provider"));
                    }
                } else {
                    steps.push(object([
                        ("action", string("sign_in")),
                        ("provider", string(provider)),
                        ("how", string(method)),
                    ]));
                }
            }
            "group" if input == "claude-5-6" => {
                group_advisor.get_or_insert_with(|| {
                    raw.get("models")
                        .and_then(mapping)
                        .is_some_and(config::advisor_default)
                });
                for (role, selector) in [
                    ("reviewer", "anthropic/claude-opus-5-6"),
                    ("advisor", "anthropic/claude-opus-5-6"),
                    ("researcher", "anthropic/claude-sonnet-5-6"),
                ] {
                    if !rows(catalog, "models").iter().any(|row| {
                        field(row, "selector") == Some(selector)
                            && mapping(row).and_then(|m| m.get("deprecated"))
                                != Some(&Value::Bool(true))
                    }) {
                        return Err(invalid(format!("Missing current model: {selector}")));
                    }
                    config::set_path(
                        &mut raw,
                        &format!("models.{role}"),
                        string(format!("{selector}:high")),
                    );
                }
            }
            "model" => {
                let (role, selector) = input
                    .split_once('=')
                    .ok_or_else(|| invalid("Use model:role=selector"))?;
                let (base, _) = model_parts(selector)
                    .ok_or_else(|| invalid("Choose a model selector from strm models"))?;
                let model = rows(catalog, "models")
                    .iter()
                    .find(|row| field(row, "selector") == Some(selector))
                    .or_else(|| {
                        rows(catalog, "models").iter().find(|row| {
                            field(row, "selector")
                                .and_then(model_parts)
                                .is_some_and(|(available, _)| available == base)
                        })
                    })
                    .or_else(|| {
                        selector.split_once(':').and_then(|(legacy_base, _)| {
                            rows(catalog, "models").iter().find(|row| {
                                field(row, "selector").is_some_and(|available| {
                                    available
                                        .split_once(':')
                                        .map_or(available, |(model, _)| model)
                                        == legacy_base
                                })
                            })
                        })
                    });
                if model.is_none() || role.is_empty() || role.contains('.') {
                    return Err(invalid(
                        "Choose a role and an available model from strm models",
                    ));
                }
                config::set_path(&mut raw, &format!("models.{role}"), string(selector));
            }
            "set" => {
                let (key, value) = input
                    .split_once('=')
                    .ok_or_else(|| invalid("Use set:key=value"))?;
                reject_setup_state(key)?;
                let value = config::parse_config_flow(value).map_err(invalid)?;
                config::check_set(key, &value, false).map_err(invalid)?;
                config::set_path(&mut raw, key, value);
            }
            "unset" => {
                reject_setup_state(input)?;
                config::check_unset(input).map_err(invalid)?;
                config::remove_path(&mut raw, input);
            }
            "board" if valid_repo(input) => repo = Some(input),
            "project"
                if !input.trim().is_empty()
                    && input.len() <= 80
                    && !input.chars().any(char::is_control) =>
            {
                project = Some(input)
            }
            "board-mode" if matches!(input, "join" | "create") => board_action = input,
            "board-adopt" if input == "yes" => board_adopt = true,
            _ => return Err(invalid("Unknown or invalid setup choice")),
        }
    }
    if let Some(enabled) = group_advisor {
        validate_review_group(&mut raw, enabled)?;
    }
    match (repo, project) {
        (None, None) if board_adopt || board_action != "join" => {
            return Err(invalid(
                "Board adoption or creation requires a board choice",
            ));
        }
        (None, None) => (),
        (Some(repo), Some(project)) => {
            config::set_path(&mut raw, "board.repo", string(repo));
            config::set_path(&mut raw, "board.project", string(project));
            config::set_path(&mut raw, "board.paused", Value::Bool(true));
            let mut packs = match raw.remove("packs") {
                Some(Value::Sequence(packs)) => packs,
                _ => Vec::new(),
            };
            if !packs.iter().any(|pack| text(Some(pack)) == Some("board")) {
                packs.push(string("board"));
            }
            raw.insert("packs".into(), Value::Sequence(packs));
            steps.push(object([
                ("action", string("board")),
                ("mode", string(board_action)),
                ("repo", string(repo)),
                ("project", string(project)),
                ("adopt", Value::Bool(board_adopt)),
                ("pickup", string("paused")),
            ]));
        }
        _ => return Err(invalid("Choose both a board repository and Project")),
    }
    if !raw.contains_key("version") {
        raw.insert("version".into(), Value::Integer("1".into()));
    }
    Ok((raw, steps))
}

fn validate_review_group(raw: &mut Mapping, advisor_was_enabled: bool) -> io::Result<()> {
    let models = config::mapping(raw, "models").ok_or_else(|| invalid("Missing model roles"))?;
    let choice = text(raw.get("providers")).unwrap_or("all");
    let scope = super::launch_config::selected_providers(choice, models).map_err(invalid)?;
    let allowed = |provider: &str| {
        scope
            .as_ref()
            .is_none_or(|list| list.iter().any(|p| p == provider))
    };
    if !allowed("anthropic") {
        return Err(invalid("The provider filter excludes Anthropic"));
    }
    let providers = super::launch_config::configured_providers(models);
    let mut second = providers
        .iter()
        .filter(|(_, roles)| roles.contains(&"reviewer-b"))
        .map(|(provider, _)| provider.as_str())
        .peekable();
    if second.peek().is_none()
        || second.any(|provider| provider == "anthropic" || !allowed(provider))
    {
        return Err(invalid("Set reviewer-b to an enabled, independent provider with --want model:reviewer-b=SELECTOR"));
    }
    // A model choice alone must not start automatic, potentially billed advice.
    if config::at(raw, "omp.advisor.enabled").is_none()
        && config::advisor_default(models) != advisor_was_enabled
    {
        config::set_path(raw, "omp.advisor.enabled", Value::Bool(advisor_was_enabled));
    }
    Ok(())
}

fn reject_setup_state(key: &str) -> io::Result<()> {
    if ["setup.enrollment", "setup.preset", "setup.manual_profile"]
        .iter()
        .any(|part| key == *part || key.starts_with(&format!("{part}.")))
        || matches!(key, "setup" | "board" | "board.repo" | "board.project")
    {
        Err(invalid(
            "Use an individual owner setting or an explicit board choice",
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn valid_repo(repo: &str) -> bool {
    repo.split_once('/').is_some_and(|(owner, name)| {
        [owner, name].into_iter().all(|part| {
            part.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
    })
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    text(mapping(value)?.get(key))
}

pub(crate) fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}
