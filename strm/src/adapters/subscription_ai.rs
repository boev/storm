use crate::{
    adapters::{files::SystemFiles, profile},
    core::{
        config, launch_config,
        yaml::{as_mapping, as_sequence, mapping, text, Value},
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
    let settings_value = settings;
    let Some(settings) = as_mapping(&settings_value) else {
        return json!({"error": "Model settings unavailable"});
    };
    if config::validate_local_ai(settings).is_err() {
        return json!({"error": "Local model settings are invalid"});
    }

    let providers: Vec<_> = catalog
        .and_then(as_mapping)
        .and_then(|row| row.get("providers"))
        .and_then(as_sequence)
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
    let mut models: Vec<_> = catalog
        .and_then(as_mapping)
        .and_then(|row| row.get("models"))
        .and_then(as_sequence)
        .into_iter()
        .flatten()
        .filter_map(as_mapping)
        .filter_map(|row| {
            let provider = text(row.get("provider"))?;
            if !signed_in.contains(provider) {
                return None;
            }
            let selector = text(row.get("selector"))?;
            let efforts: Vec<_> = row
                .get("efforts")
                .and_then(as_sequence)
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
    let current_selectors = mapping(settings, "models")
        .into_iter()
        .flat_map(|models| models.iter())
        .filter_map(|(_, value)| text(Some(value)))
        .flat_map(|value| value.split(',').map(str::trim))
        .filter(|selector| !selector.is_empty())
        .map(|selector| launch_config::split_effort(selector).0.to_owned())
        .collect();
    remove_dated_duplicates(&mut models, &current_selectors);
    let board_connected = mapping(settings, "board")
        .and_then(|board| text(board.get("repo")))
        .is_some_and(|repo| !repo.trim().is_empty());
    let mut board_models = Vec::new();
    if board_connected {
        if let Some(available) = catalog {
            for model in &models {
                if model["selector"].as_str().is_some_and(|selector| {
                    crate::adapters::board_host::dashboard_model_permitted(
                        selector,
                        &settings_value,
                        available,
                    )
                }) {
                    board_models.push(model.clone());
                }
            }
        }
    }
    let mut local_models = std::collections::BTreeMap::new();
    for row in settings
        .get("local_ai")
        .and_then(as_sequence)
        .unwrap_or_default()
    {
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
    let mut snapshot = json!({
        "providers": providers,
        "models": models,
        "board_connected": board_connected,
        "local_models": local_models,
        "catalog_error": catalog.is_none().then_some("Model catalog unavailable")
    });
    if board_connected {
        snapshot["board_models"] = json!(board_models);
    }
    snapshot
}

fn remove_dated_duplicates(models: &mut Vec<JsonValue>, current: &BTreeSet<String>) {
    let selectors: BTreeSet<_> = models
        .iter()
        .filter_map(|row| row["selector"].as_str().map(str::to_owned))
        .collect();
    models.retain(|row| {
        let Some(selector) = row["selector"].as_str() else {
            return true;
        };
        let Some((base, date)) = selector.rsplit_once('-') else {
            return true;
        };
        !(date.len() == 8
            && date.bytes().all(|byte| byte.is_ascii_digit())
            && selectors.contains(base)
            && !current.contains(selector))
    });
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dated_catalog_models_keep_only_current_duplicates() {
        let mut models = vec![
            json!({"selector": "openai-codex/model"}),
            json!({"selector": "openai-codex/model-20261228"}),
            json!({"selector": "openai-codex/older-20260101"}),
            json!({"selector": "openai-codex/current-20250101"}),
        ];
        remove_dated_duplicates(
            &mut models,
            &BTreeSet::from(["openai-codex/current-20250101".to_owned()]),
        );
        assert_eq!(
            models
                .iter()
                .map(|row| row["selector"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "openai-codex/model",
                "openai-codex/older-20260101",
                "openai-codex/current-20250101"
            ]
        );
    }
}
