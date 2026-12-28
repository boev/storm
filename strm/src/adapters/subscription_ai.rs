use crate::{
    adapters::{files::SystemFiles, profile},
    core::{
        config,
        yaml::{Mapping, Value},
    },
};
use serde_json::{json, Value as JsonValue};
use std::collections::BTreeSet;

pub(crate) fn snapshot(profile: &profile::Location, catalog: Option<&Value>) -> JsonValue {
    let settings = match crate::usecases::config::read(
        &SystemFiles,
        &profile.profile,
        &profile.home,
        &profile.root,
    ) {
        Ok(settings) => settings,
        Err(_) => return json!({"error": "Model settings unavailable"}),
    };
    let Some(settings) = as_mapping(&settings) else {
        return json!({"error": "Model settings unavailable"});
    };
    if config::validate_local_ai(settings).is_err() {
        return json!({"error": "Local model settings are invalid"});
    }

    let providers: Vec<_> = sequence(
        catalog
            .and_then(as_mapping)
            .and_then(|row| row.get("providers")),
    )
    .into_iter()
    .flatten()
    .filter_map(as_mapping)
    .filter_map(|row| {
        let provider = text(row.get("provider"))?;
        Some(json!({
            "provider": provider,
            "label": text(row.get("label")).unwrap_or(provider),
            "auth_status": text(row.get("auth_status")).unwrap_or("unknown")
        }))
    })
    .collect();
    let signed_in: BTreeSet<_> = providers
        .iter()
        .filter(|row| row["auth_status"] == "signed in")
        .filter_map(|row| row["provider"].as_str())
        .collect();
    let models: Vec<_> = sequence(
        catalog
            .and_then(as_mapping)
            .and_then(|row| row.get("models")),
    )
    .into_iter()
    .flatten()
    .filter_map(as_mapping)
    .filter_map(|row| {
        let provider = text(row.get("provider"))?;
        if !signed_in.contains(provider) {
            return None;
        }
        let selector = text(row.get("selector"))?;
        let efforts: Vec<_> = sequence(row.get("efforts"))
            .into_iter()
            .flatten()
            .filter_map(|effort| text(Some(effort)))
            .collect();
        Some(json!({
            "provider": provider,
            "selector": selector,
            "name": text(row.get("name")).unwrap_or(selector),
            "efforts": efforts
        }))
    })
    .collect();
    let mut local_models = std::collections::BTreeMap::new();
    for row in sequence(settings.get("local_ai")).unwrap_or_default() {
        let Some(row) = as_mapping(row) else { continue };
        let Some(model) = text(row.get("model")) else {
            continue;
        };
        let name = text(row.get("name")).unwrap_or(model);
        local_models
            .entry(model.to_owned())
            .or_insert_with(|| name.to_owned());
    }
    let local_models: Vec<_> = local_models
        .into_iter()
        .map(|(id, name)| {
            json!({
                "selector": format!("llama.cpp/{id}"),
                "id": id,
                "name": name
            })
        })
        .collect();
    json!({
        "providers": providers,
        "models": models,
        "local_models": local_models,
        "catalog_error": catalog.is_none().then_some("Model catalog unavailable")
    })
}

fn as_mapping(value: &Value) -> Option<&Mapping> {
    if let Value::Mapping(map) = value {
        Some(map)
    } else {
        None
    }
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
