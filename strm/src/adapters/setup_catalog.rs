use crate::core::{
    launch_config,
    yaml::{self, Mapping, Value},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
};

fn catalog(omp: &Path, home: &Path, all: bool) -> io::Result<Value> {
    let output = super::omp::list_models(omp, home, all, None)
        .map_err(|_| catalog_error("Could not run OMP model catalog"))?;
    if !output.status.success() {
        return Err(catalog_error("OMP model catalog request failed"));
    }
    let document = yaml::parse_bytes(&output.stdout)
        .map_err(|_| catalog_error("OMP returned an invalid model catalog"))?;
    Ok(document)
}

fn models(document: &Value) -> io::Result<&[Value]> {
    as_mapping(document)
        .and_then(|document| document.get("models"))
        .and_then(as_sequence)
        .ok_or_else(|| catalog_error("OMP returned an invalid model catalog"))
}

pub(crate) fn snapshot(omp: &Path, home: &Path) -> io::Result<Value> {
    let available = catalog(omp, home, false)?;
    let signed_in: BTreeSet<_> = models(&available)?
        .iter()
        .filter_map(as_mapping)
        .filter_map(|row| text(row.get("provider")))
        .map(str::to_ascii_lowercase)
        .collect();
    let document = catalog(omp, home, true)?;
    let rows = models(&document)?;

    let mut models = Vec::new();
    let mut providers = BTreeSet::new();
    for row in rows {
        let Some(row) = as_mapping(row) else { continue };
        // OMP also lists search engines, speech, image and tiny helper models.
        if text(row.get("kind")).is_some_and(|kind| kind != "chat") {
            continue;
        }
        let (Some(provider_raw), Some(selector)) =
            (text(row.get("provider")), text(row.get("selector")))
        else {
            continue;
        };
        if !valid_provider(provider_raw)
            || selector.len() > 4096
            || selector.bytes().any(|byte| byte < 32 || byte == 127)
            || !selector
                .strip_prefix(provider_raw)
                .is_some_and(|rest| rest.starts_with('/'))
        {
            continue;
        }
        let provider = provider_raw.to_ascii_lowercase();
        if giveaway(&provider, selector, row) {
            continue;
        }
        providers.insert(provider.clone());
        models.push(model_view(&provider, selector, row));
    }

    let counts = models
        .iter()
        .filter_map(|model| {
            let provider = text(as_mapping(model)?.get("provider"))?;
            Some((provider.to_owned(), 1usize))
        })
        .fold(
            BTreeMap::<String, usize>::new(),
            |mut counts, (provider, count)| {
                *counts.entry(provider).or_default() += count;
                counts
            },
        );
    let provider_views = providers
        .into_iter()
        .map(|provider| {
            let authenticated = signed_in.contains(&provider);
            let label = match provider.as_str() {
                "openai-codex" => "ChatGPT".to_owned(),
                "anthropic" => "Claude".to_owned(),
                "openai" => "OpenAI".to_owned(),
                "google" => "Gemini".to_owned(),
                "openrouter" => "OpenRouter".to_owned(),
                _ => provider
                    .replace(['-', '_'], " ")
                    .split_whitespace()
                    .map(capitalize)
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            mapping([
                ("provider", Value::String(provider.clone())),
                ("label", Value::String(label)),
                (
                    "auth_status",
                    Value::String(
                        if authenticated {
                            "signed in"
                        } else {
                            "not signed in"
                        }
                        .into(),
                    ),
                ),
                ("auth_source", Value::String("OMP model catalog".into())),
                ("credentials_available", Value::Bool(authenticated)),
                (
                    "model_count",
                    Value::Integer(
                        counts
                            .get(&provider)
                            .copied()
                            .unwrap_or_default()
                            .to_string(),
                    ),
                ),
            ])
        })
        .collect();
    Ok(mapping([
        ("providers", Value::Sequence(provider_views)),
        ("models", Value::Sequence(models)),
    ]))
}

pub(crate) fn valid_effort(effort: &str) -> bool {
    matches!(effort, "low" | "medium" | "high" | "xhigh")
}

pub(crate) fn model_selector(model: &str) -> &str {
    launch_config::split_effort(model).0
}

pub(crate) fn contains_model(snapshot: &Value, model: &str) -> bool {
    let selector = model_selector(model);
    as_mapping(snapshot)
        .and_then(|snapshot| snapshot.get("models"))
        .and_then(as_sequence)
        .into_iter()
        .flatten()
        .filter_map(as_mapping)
        .any(|row| text(row.get("selector")) == Some(selector))
}

pub(crate) fn signed_in(snapshot: &Value, id: &str) -> bool {
    auth_status(snapshot, id) == "signed in"
}

pub(super) fn auth_status<'a>(snapshot: &'a Value, id: &str) -> &'a str {
    as_mapping(snapshot)
        .and_then(|snapshot| snapshot.get("providers"))
        .and_then(as_sequence)
        .into_iter()
        .flatten()
        .filter_map(as_mapping)
        .find(|provider| {
            text(provider.get("provider"))
                .is_some_and(|provider_id| provider_id.eq_ignore_ascii_case(id))
        })
        .and_then(|provider| text(provider.get("auth_status")))
        .unwrap_or("unknown")
}

fn model_view(provider: &str, selector: &str, row: &Mapping) -> Value {
    let name = text(row.get("name"))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(selector);
    let cost = cost_values(row.get("cost"));
    let reported_cost_class = text(row.get("costClass").or_else(|| row.get("cost_class")))
        .map(str::to_ascii_lowercase)
        .filter(|value| {
            matches!(
                value.as_str(),
                "free" | "low" | "medium" | "high" | "unknown"
            )
        });
    let pricing = text(
        row.get("pricingStatus")
            .or_else(|| row.get("pricing_status")),
    )
    .unwrap_or("unknown");
    let reported_family = text(
        row.get("family")
            .or_else(|| row.get("modelFamily"))
            .or_else(|| row.get("model_family")),
    )
    .map(str::trim)
    .filter(|value| {
        !value.is_empty()
            && value.len() <= 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    })
    .map(str::to_ascii_lowercase);
    let context = context_tokens(row);
    let capabilities = capability_values(row);
    let family = reported_family
        .as_deref()
        .and_then(family_for)
        .or_else(|| family_for(provider))
        .unwrap_or_else(|| "unclassified".into());
    let size = size_class(context);
    let (traits, fit, classification) = role_fit(&family, size, &capabilities);
    let cost_class = cost_class(reported_cost_class.as_deref(), &cost);
    let efforts = row
        .get("thinking")
        .and_then(as_sequence)
        .unwrap_or_default()
        .iter()
        .filter_map(|value| text(Some(value)))
        .filter(|value| launch_config::thinking_level(value))
        .map(|value| Value::String(value.to_owned()))
        .collect();
    mapping([
        ("provider", Value::String(provider.into())),
        ("selector", Value::String(selector.into())),
        (
            "name",
            Value::String(name.trim().chars().take(160).collect()),
        ),
        (
            "reported_family",
            reported_family.map_or(Value::Null, Value::String),
        ),
        ("deprecated", Value::Bool(deprecated(row))),
        ("context_tokens", context.map_or(Value::Null, integer)),
        ("cost", Value::Mapping(cost)),
        (
            "reported_cost_class",
            reported_cost_class.map_or(Value::Null, Value::String),
        ),
        (
            "pricing_status",
            Value::String(pricing.chars().take(40).collect()),
        ),
        ("capabilities", Value::Mapping(capabilities)),
        ("efforts", Value::Sequence(efforts)),
        ("family", Value::String(family)),
        (
            "size_class",
            Value::String(size.map_or("unclassified", |(_, name)| name).into()),
        ),
        ("cost_class", Value::String(cost_class)),
        ("traits", Value::Mapping(traits)),
        ("role_fit", Value::Mapping(fit)),
        ("classification", Value::String(classification.into())),
    ])
}

fn role_fit(
    family: &str,
    size: Option<(usize, &'static str)>,
    capabilities: &Mapping,
) -> (Mapping, Mapping, &'static str) {
    const TRAITS: [&str; 5] = ["coding", "review", "research", "speed", "general"];
    const ROLES: [(&str, &str); 5] = [
        ("default", "general"),
        ("coder", "coding"),
        ("reviewer", "review"),
        ("researcher", "research"),
        ("advisor", "review"),
    ];
    let family_traits = match family {
        "openai" => [0.88, 0.84, 0.82, 0.62, 0.84],
        "anthropic" => [0.82, 0.90, 0.84, 0.58, 0.85],
        "google" => [0.76, 0.78, 0.90, 0.78, 0.84],
        "xai" => [0.74, 0.72, 0.76, 0.82, 0.76],
        _ => [0.0; 5],
    };
    let size_traits = size.map(|(index, _)| match index {
        0 => [0.44, 0.48, 0.42, 0.96, 0.45],
        1 => [0.70, 0.72, 0.70, 0.78, 0.72],
        _ => [0.92, 0.92, 0.96, 0.56, 0.92],
    });
    let trait_values = TRAITS
        .iter()
        .enumerate()
        .map(|(index, trait_name)| {
            let value = capability_trait(capabilities, trait_name)
                .and_then(|explicit| {
                    size_traits.map_or(Some(explicit), |size| Some((explicit + size[index]) / 2.0))
                })
                .or_else(|| match (family_traits[index] > 0.0, size_traits) {
                    (true, Some(size)) => Some((family_traits[index] + size[index]) / 2.0),
                    _ => None,
                });
            ((*trait_name).to_owned(), Value::String(grade(value).into()))
        })
        .collect::<Vec<_>>();
    let traits: Mapping = trait_values.into_iter().collect();
    let fit: Mapping = ROLES
        .iter()
        .map(|(role, capability)| {
            let index = TRAITS
                .iter()
                .position(|name| name == capability)
                .unwrap_or_default();
            let explicit = capability_trait(capabilities, capability);
            let value = explicit
                .and_then(|score| {
                    size_traits.map_or(Some(score), |size| Some((score + size[index]) / 2.0))
                })
                .or_else(|| match (family_traits[index] > 0.0, size_traits) {
                    (true, Some(size)) => Some((family_traits[index] + size[index]) / 2.0),
                    _ => None,
                });
            ((*role).to_owned(), Value::String(grade(value).into()))
        })
        .collect();
    let classification = if fit
        .iter()
        .any(|(_, grade)| text(Some(grade)) != Some("unclassified"))
    {
        "classified"
    } else {
        "unclassified"
    };
    (traits, fit, classification)
}

fn capability_trait(capabilities: &Mapping, name: &str) -> Option<f64> {
    let value = if name == "coding" {
        ["coding", "tool_use"]
            .iter()
            .filter_map(|key| number(capabilities.get(key)))
            .max_by(f64::total_cmp)
    } else {
        number(capabilities.get(name))
    };
    value.or_else(|| {
        (name == "review")
            .then(|| number(capabilities.get("reasoning")))
            .flatten()
    })
}

fn grade(value: Option<f64>) -> &'static str {
    match value {
        Some(value) if value >= 0.8 => "strong",
        Some(value) if value >= 0.65 => "good",
        Some(value) if value >= 0.45 => "possible",
        Some(_) => "limited",
        None => "unclassified",
    }
}

/// Free tiers are often paid for with prompts, and OMP cannot say where a local server
/// forwards them. Both stay usable by name in storm.yml, never on offer.
fn giveaway(provider: &str, selector: &str, row: &Mapping) -> bool {
    matches!(
        provider,
        "ollama" | "lm-studio" | "llama.cpp" | "vllm" | "litellm" | "local"
    ) || text(row.get("costClass").or_else(|| row.get("cost_class")))
        .is_some_and(|class| class.eq_ignore_ascii_case("free"))
        || (row
            .get("pricingStatus")
            .is_some_and(|status| text(Some(status)) != Some("unknown"))
            && cost_class(None, &cost_values(row.get("cost"))) == "free")
        || selector
            .to_ascii_lowercase()
            .split(['/', ':', '-', '.'])
            .any(|part| part == "free")
}

fn family_for(provider: &str) -> Option<String> {
    match provider {
        "openai" | "openai-codex" => Some("openai".into()),
        "anthropic" | "google" | "xai" => Some(provider.into()),
        "grok" => Some("xai".into()),
        _ => None,
    }
}

fn size_class(context: Option<u64>) -> Option<(usize, &'static str)> {
    let context = context?;
    Some(if context <= 16000 {
        (0, "small")
    } else if context <= 64000 {
        (1, "medium")
    } else {
        (2, "large")
    })
}

fn cost_class(reported: Option<&str>, cost: &Mapping) -> String {
    if let Some(reported) = reported {
        return reported.into();
    }
    let values = cost
        .iter()
        .filter_map(|(_, value)| number(Some(value)))
        .collect::<Vec<_>>();
    if !values.is_empty() && values.iter().all(|value| *value == 0.0) {
        return "free".into();
    }
    if values.is_empty() {
        return "unknown".into();
    }
    let average = values.iter().sum::<f64>() / values.len() as f64;
    if average <= 1.0 {
        "low"
    } else if average <= 10.0 {
        "medium"
    } else {
        "high"
    }
    .into()
}

fn cost_values(value: Option<&Value>) -> Mapping {
    let Some(cost) = value.and_then(as_mapping) else {
        return Mapping::default();
    };
    cost.iter()
        .filter_map(|(key, value)| {
            let number = number(Some(value))?;
            (number >= 0.0).then(|| (key.to_owned(), value.clone()))
        })
        .collect()
}

fn capability_values(row: &Mapping) -> Mapping {
    const STRENGTH: [(&str, f64); 6] = [
        ("strong", 0.9),
        ("good", 0.75),
        ("medium", 0.6),
        ("fair", 0.5),
        ("weak", 0.3),
        ("", 0.0),
    ];
    let mut output = Mapping::default();
    if let Some(raw) = row.get("capabilities") {
        if let Some(capabilities) = as_mapping(raw) {
            for (key, value) in capabilities.iter() {
                if !valid_capability(key) {
                    continue;
                }
                let mut normalized = String::new();
                for character in key.chars() {
                    if character.is_ascii_uppercase() {
                        normalized.push('_');
                        normalized.push(character.to_ascii_lowercase());
                    } else {
                        normalized.push(character.to_ascii_lowercase());
                    }
                }
                normalized = normalized.replace('-', "_");
                if matches!(
                    normalized.as_str(),
                    "tools" | "tooluse" | "supports_tools" | "function_call" | "function_calling"
                ) {
                    normalized = "tool_use".into();
                }
                if let Some(score) = capability_score(value, &STRENGTH) {
                    output.insert(normalized, Value::Float(score));
                }
            }
        } else if let Some(items) = as_sequence(raw) {
            for value in items {
                if let Some(value) = text(Some(value)).filter(|value| valid_capability(value)) {
                    output.insert(
                        value.to_ascii_lowercase().replace('-', "_"),
                        Value::Float(0.85),
                    );
                }
            }
        }
    }
    for (source, target) in [
        ("coding", "coding"),
        ("review", "review"),
        ("research", "research"),
        ("reasoning", "reasoning"),
        ("tool_use", "tool_use"),
        ("supportsTools", "tool_use"),
        ("supportsToolCalling", "tool_use"),
        ("speed", "speed"),
    ] {
        if !output.contains_key(target) {
            if let Some(score) = row
                .get(source)
                .and_then(|value| capability_score(value, &STRENGTH))
            {
                output.insert(target.into(), Value::Float(score));
            }
        }
    }
    output
}

fn capability_score(value: &Value, strength: &[(&str, f64)]) -> Option<f64> {
    match value {
        Value::Bool(true) => Some(0.85),
        Value::Bool(false) => Some(0.2),
        Value::Integer(_) | Value::Float(_) => {
            number(Some(value)).filter(|value| (0.0..=1.0).contains(value))
        }
        Value::String(value) => strength
            .iter()
            .find(|(name, _)| !name.is_empty() && value.eq_ignore_ascii_case(name))
            .map(|(_, score)| *score),
        _ => None,
    }
}

fn context_tokens(row: &Mapping) -> Option<u64> {
    [
        "contextWindow",
        "contextLength",
        "context_length",
        "maxContext",
        "max_context",
        "context",
    ]
    .iter()
    .find_map(|key| {
        let value = row.get(key)?;
        let value = as_mapping(value)
            .and_then(|value| {
                value
                    .get("maxTokens")
                    .or_else(|| value.get("max_tokens"))
                    .or_else(|| value.get("limit"))
            })
            .unwrap_or(value);
        integer_number(Some(value)).filter(|value| *value > 0)
    })
}

fn deprecated(row: &Mapping) -> bool {
    ["deprecated", "isDeprecated", "is_deprecated"]
        .iter()
        .any(|key| matches!(row.get(key), Some(Value::Bool(true))))
        || text(row.get("status")).is_some_and(|status| {
            ["deprecated", "removed", "retired"]
                .iter()
                .any(|item| status.eq_ignore_ascii_case(item))
        })
}

fn valid_provider(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn valid_capability(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 40
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn capitalize(value: &str) -> String {
    let mut characters = value.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + characters.as_str()
    })
}

fn mapping<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Mapping(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn as_mapping(value: &Value) -> Option<&Mapping> {
    if let Value::Mapping(map) = value {
        Some(map)
    } else {
        None
    }
}

fn as_sequence(value: &Value) -> Option<&[Value]> {
    if let Value::Sequence(items) = value {
        Some(items)
    } else {
        None
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    if let Some(Value::String(value)) = value {
        Some(value)
    } else {
        None
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Integer(value) => value.parse().ok(),
        Value::Float(value) if value.is_finite() => Some(*value),
        _ => None,
    }
}

fn integer_number(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Integer(value) => value.parse().ok(),
        _ => None,
    }
}

fn integer(value: u64) -> Value {
    Value::Integer(value.to_string())
}

fn catalog_error(message: &'static str) -> io::Error {
    io::Error::other(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::yaml::Value;

    #[test]
    fn model_view_keeps_only_supported_efforts() {
        let row: Mapping = [
            ("provider".into(), Value::String("fixture".into())),
            ("selector".into(), Value::String("fixture/model".into())),
            (
                "thinking".into(),
                Value::Sequence(vec![
                    Value::String("low".into()),
                    Value::String("high".into()),
                    Value::String("not-supported".into()),
                ]),
            ),
        ]
        .into_iter()
        .collect();
        let Value::Mapping(model) = model_view("fixture", "fixture/model", &row) else {
            panic!("model view must be a mapping");
        };
        assert_eq!(
            model.get("efforts"),
            Some(&Value::Sequence(vec![
                Value::String("low".into()),
                Value::String("high".into()),
            ]))
        );
    }

    #[test]
    fn model_without_thinking_has_no_efforts() {
        let row: Mapping = [
            ("provider".into(), Value::String("fixture".into())),
            ("selector".into(), Value::String("fixture/model".into())),
        ]
        .into_iter()
        .collect();
        let Value::Mapping(model) = model_view("fixture", "fixture/model", &row) else {
            panic!("model view must be a mapping");
        };
        assert_eq!(model.get("efforts"), Some(&Value::Sequence(Vec::new())));
    }
}
