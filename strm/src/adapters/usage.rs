use super::launch::Tools;
use crate::core::skill::contains_secret;
use serde_json::{json, Value};
use std::{
    io,
    path::Path,
    process::{Command, Stdio},
};

// The OMP document includes account identities, credentials' metadata and provider
// notes. Only project numeric usage and short public window/provider names.
pub(crate) fn snapshot(home: &Path) -> io::Result<Value> {
    let output = Command::new("/usr/bin/timeout")
        .args(["-k", "1", "20"])
        .arg(Tools::resolve(home)?.omp)
        .args(["usage", "--json", "--redact", "--no-extensions"])
        .current_dir(home)
        .env("PI_CONFIG_FILES", "")
        .env("OMP_SKIP_SETUP", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other("Usage unavailable"));
    }
    let data: Value = serde_json::from_slice(&output.stdout)?;
    project(&data)
}

fn project(data: &Value) -> io::Result<Value> {
    let reports = data["reports"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing reports"))?;
    let disabled: Vec<_> = data["disabledCredentials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|account| label(&account["provider"]))
        .collect();
    let active: std::collections::BTreeSet<_> = reports
        .iter()
        .chain(
            data["accountsWithoutUsage"]
                .as_array()
                .into_iter()
                .flatten(),
        )
        .filter_map(|account| label(&account["provider"]))
        .collect();
    let mut providers = Vec::new();
    for report in reports.iter().chain(
        data["accountsWithoutUsage"]
            .as_array()
            .into_iter()
            .flatten(),
    ) {
        let Some(provider) = label(&report["provider"]) else {
            continue;
        };
        let metadata = &report["metadata"];
        let plan = label(&metadata["planType"]).or_else(|| label(&metadata["subscriptionPlan"]));
        let windows: Vec<_> = report["limits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(window)
            .collect();
        let expired = !active.contains(provider)
            && disabled
                .iter()
                .any(|value| value.eq_ignore_ascii_case(provider));
        providers.push(json!({
            "provider": provider,
            "plan": plan,
            "sign_in": if expired { "expired" } else { "signed_in" },
            "windows": windows
        }));
    }
    for provider in disabled {
        if providers.iter().any(|account| {
            account["provider"]
                .as_str()
                .is_some_and(|existing| existing.eq_ignore_ascii_case(provider))
        }) {
            continue;
        }
        providers.push(json!({
            "provider": provider,
            "plan": null,
            "sign_in": "expired",
            "windows": []
        }));
    }
    Ok(json!({"providers": providers}))
}

fn label(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 48
            && !contains_secret(s)
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" -_().".contains(&c))
    })
}

fn window(limit: &Value) -> Value {
    let amount = &limit["amount"];
    let fraction = amount["usedFraction"]
        .as_f64()
        .or_else(|| amount["remainingFraction"].as_f64().map(|n| 1.0 - n))
        .or_else(|| {
            let total = amount["limit"].as_f64().filter(|n| *n > 0.0)?;
            Some(
                amount["used"]
                    .as_f64()
                    .or_else(|| amount["remaining"].as_f64().map(|n| total - n))?
                    / total,
            )
        })
        .or_else(|| {
            (amount["unit"] == "percent")
                .then(|| amount["used"].as_f64())
                .flatten()
                .map(|n| n / 100.0)
        });
    let name = label(&limit["label"])
        .or_else(|| label(&limit["window"]["label"]))
        .or_else(|| label(&limit["window"]["id"]))
        .unwrap_or("Quota");
    json!({"label": name, "percent": fraction.filter(|n| *n >= 0.0).map(|n| (100.0 * n).round()),
        "reset": limit["window"]["resetsAt"].as_u64().filter(|t| *t > 0 && *t <= 8_640_000_000_000_000)})
}

#[cfg(test)]
mod tests {
    use super::project;

    #[test]
    fn snapshot_keeps_plan_and_expiry_without_account_identity() {
        let data = serde_json::json!({
            "reports": [{
                "provider": "anthropic",
                "metadata": {
                    "subscriptionPlan": "Max 5x",
                    "email": "private@example.test",
                    "accountId": "private-account",
                    "orgName": "Private Org",
                    "orgId": "private-org"
                },
                "limits": []
            }],
            "accountsWithoutUsage": [],
            "disabledCredentials": [{
                "provider": "openai-codex",
                "email": "hidden@example.test",
                "credentialId": "private-credential"
            }]
        });
        let result = project(&data).unwrap();
        assert_eq!(result["providers"][0]["plan"], "Max 5x");
        assert_eq!(result["providers"][0]["sign_in"], "signed_in");
        assert_eq!(result["providers"][1]["sign_in"], "expired");
        assert_eq!(result["providers"][1]["provider"], "openai-codex");
        let text = result.to_string();
        for private in [
            "private@example.test",
            "private-account",
            "Private Org",
            "private-org",
            "hidden@example.test",
            "private-credential",
        ] {
            assert!(!text.contains(private));
        }
    }

    #[test]
    fn disabled_account_does_not_expire_another_active_account() {
        let data = serde_json::json!({
            "reports": [{"provider": "anthropic", "metadata": {}, "limits": []}],
            "accountsWithoutUsage": [],
            "disabledCredentials": [{"provider": "anthropic"}]
        });
        assert_eq!(
            project(&data).unwrap()["providers"][0]["sign_in"],
            "signed_in"
        );
    }

    #[test]
    fn plan_labels_use_only_short_safe_metadata() {
        let data = serde_json::json!({
            "reports": [{
                "provider": "openai-codex",
                "metadata": {"planType": "prolite"},
                "limits": []
            }]
        });
        assert_eq!(project(&data).unwrap()["providers"][0]["plan"], "prolite");
    }
}
