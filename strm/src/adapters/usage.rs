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
    let reports = data["reports"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing reports"))?;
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
        let windows: Vec<_> = report["limits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(window)
            .collect();
        providers.push(json!({"provider": provider, "windows": windows}));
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
