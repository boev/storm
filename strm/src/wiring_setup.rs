use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};

use crate::{
    adapters::{
        files::SystemFiles,
        launch::Tools,
        profile::{self, Location},
        setup::{self, Host},
    },
    core::{
        config,
        config_format::flow,
        launch_config,
        setup::{
            field, invalid, mapping, model_parts, object, rows, sign_in_methods, string,
            supports_reasoning, text, Request,
        },
        yaml::Value,
    },
    ports::SetupHost,
    ui::setup::{choose, confirm, table},
    usecases::{
        reconcile,
        setup::{result, Setup},
        ResultView,
    },
};

const USAGE: &str = concat!(
    "Usage: strm setup [--yes] | setup plan [--json] [--profile NAME] [--want CHOICE] | setup apply [PLAN] [--yes] | setup undo\n\n",
    "`setup --yes` applies only safe first-run defaults; it never signs in or provisions a GitHub board.\n",
    "`setup apply --yes` applies the exact reviewed plan, including listed sign-ins and approved board changes.\n",
    "For an unlisted provider, run interactive setup → Sign in to another provider with OMP, or use `/login` and `/model` in `strm ai`.\n",
    "Provider sign-ins and GitHub actions are external; setup undo restores Storm settings only.\n",
);

pub(crate) fn execute(request: Request) -> ResultView {
    match run(request) {
        Ok((status, output)) => ResultView::Report { status, output },
        Err(error) => ResultView::Launch {
            status: 1,
            output: format!("⚠ {error}\n"),
        },
    }
}

fn run(request: Request) -> io::Result<(u8, String)> {
    if matches!(request, Request::Help | Request::Usage) {
        return Ok((if request == Request::Help { 0 } else { 2 }, USAGE.into()));
    }
    let location = profile::locate()?;
    let state = profile::state(&location.home);
    let host = Host {
        location: &location,
    };
    let setup = Setup {
        host: &host,
        files: &SystemFiles,
        profile: &location.profile,
        home: &location.home,
        state: &state,
    };
    let (value, json) = match request {
        Request::Wizard { yes } => (wizard(&setup, &location, yes)?, false),
        Request::Plan {
            recipe,
            wants,
            json,
        } => (setup.plan(&recipe, &wants)?, json),
        Request::Apply { path, yes, json } => {
            let plan = setup.reviewed(path.as_deref())?;
            if !yes && !approve(&plan)? {
                return Err(invalid("Setup plan was not applied"));
            }
            (apply_and_overlay(&setup, &location, &plan)?, json)
        }
        Request::Undo { json } => (setup.undo()?, json),
        Request::Models { json } => (host.catalog()?, json),
        Request::Doctor { json } => return doctor(&location, &state, &host, json),
        Request::Help | Request::Usage => unreachable!(),
    };
    let status = u8::from(matches!(
        field(&value, "status"),
        Some("partial_apply" | "applied_overlay_failed")
    ));
    Ok((status, display(&value, json)))
}

fn approve(plan: &Value) -> io::Result<bool> {
    let plan = crate::core::setup::mapping(plan).ok_or_else(|| invalid("Invalid setup plan"))?;
    for key in ["config", "steps"] {
        let value = plan
            .get(key)
            .ok_or_else(|| invalid("Incomplete setup plan"))?;
        eprintln!("{key}: {}", flow(value, true));
    }
    confirm("Apply this setup plan?", false)
}

fn wizard(setup: &Setup<'_>, location: &Location, yes: bool) -> io::Result<Value> {
    let first = setup::read(&location.profile)?.is_none();
    if yes {
        let result = setup.first_defaults()?;
        prepare_overlay(location, setup.state)?;
        return Ok(result);
    }
    if !first && choose("Storm setup", &["Keep current setup", "Change setup"], 0)? == 0 {
        return Ok(result("unchanged"));
    }

    let mut catalog = match setup.host.catalog() {
        Ok(catalog) => Some(catalog),
        Err(_) => {
            eprintln!(
                "OMP model catalog unavailable; use OMP's `/login` and `/model` commands, then rerun `strm setup`."
            );
            None
        }
    };
    let mut wants = Vec::new();
    if first {
        wants.push("set:update.on_start=off".into());
    }

    let interactive = io::stdin().is_terminal()
        && io::stderr().is_terminal()
        && std::fs::File::open("/dev/tty").is_ok_and(|tty| tty.is_terminal());
    let selected_provider = loop {
        let mut account_labels = vec!["Skip provider sign-in".to_owned()];
        let mut account_choices = vec![None];
        if let Some(catalog) = &catalog {
            for provider in rows(catalog, "providers") {
                let Some(id) = field(provider, "provider") else {
                    continue;
                };
                let label = field(provider, "label").unwrap_or(id);
                match field(provider, "auth_status") {
                    Some("signed in") => {
                        account_labels.push(format!("Reuse existing {label} sign-in"));
                        account_choices.push(Some((id, None)));
                    }
                    Some("not signed in") => {
                        for method in sign_in_methods(id) {
                            let description = match *method {
                                "browser" => "OMP browser sign-in",
                                "api_key" => "protected OMP API-key prompt",
                                _ => continue,
                            };
                            account_labels.push(format!("Sign in to {label} with {description}"));
                            account_choices.push(Some((id, Some(*method))));
                        }
                    }
                    _ => {}
                }
            }
        }
        if interactive {
            account_labels.push("Sign in to another provider with OMP (/login)".into());
        }
        let account = if account_labels.len() > 1 {
            let labels: Vec<_> = account_labels.iter().map(String::as_str).collect();
            choose("Provider sign-in", &labels, 0)?
        } else {
            0
        };
        if account == account_choices.len() {
            if confirm(
                "Open OMP login now? Setup undo cannot reverse sign-in.",
                false,
            )? {
                if !(Host { location }).login_picker()? {
                    eprintln!("OMP sign-in not completed.");
                }
                let refreshed = setup.host.catalog()?;
                if !rows(&refreshed, "providers")
                    .iter()
                    .any(|row| field(row, "auth_status") == Some("signed in"))
                {
                    eprintln!("OMP reports no signed-in providers.");
                }
                catalog = Some(refreshed);
            }
            continue;
        }
        let Some((provider, method)) = account_choices[account] else {
            break None;
        };
        if let Some(method) = method {
            wants.push(format!("provider:{provider}={method}"));
        }
        break Some(provider);
    };

    if let Some(catalog) = &catalog {
        let mut models = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for model in rows(catalog, "models") {
            let Some(selector) = field(model, "selector") else {
                continue;
            };
            if model_parts(selector).is_none()
                || mapping(model).and_then(|model| model.get("deprecated"))
                    == Some(&Value::Bool(true))
            {
                continue;
            }
            let Some(provider) = field(model, "provider") else {
                continue;
            };
            let available = if let Some(selected) = selected_provider {
                provider == selected
            } else {
                rows(catalog, "providers")
                    .iter()
                    .find(|row| field(row, "provider") == Some(provider))
                    .and_then(|row| field(row, "auth_status"))
                    == Some("signed in")
            };
            if available && seen.insert(selector) {
                models.push(model);
            }
        }

        if rows(catalog, "models").is_empty() {
            eprintln!(
                "OMP has no available models. Start `strm ai`, use OMP's `/login` and `/model` commands, then run `strm setup` again."
            );
        } else if models.is_empty() {
            eprintln!(
                "No available OMP models match this sign-in choice; keeping current model settings."
            );
        } else {
            let mut labels = vec!["Keep current model settings".to_owned()];
            for model in &models {
                let selector = field(model, "selector").unwrap_or_default();
                let name = field(model, "name").unwrap_or(selector);
                let provider = field(model, "provider").unwrap_or("unknown provider");
                let fit = mapping(model)
                    .and_then(|model| model.get("role_fit"))
                    .and_then(mapping)
                    .and_then(|fit| text(fit.get("default")))
                    .unwrap_or("unclassified");
                let cost = field(model, "cost_class").unwrap_or("unknown cost");
                labels.push(format!(
                    "{name} ({provider}) — default fit: {fit}, cost: {cost}"
                ));
            }
            let label_refs: Vec<_> = labels.iter().map(String::as_str).collect();
            let selected = choose("Default model", &label_refs, 0)?;
            if selected > 0 {
                let model = models[selected - 1];
                let selector = field(model, "selector").unwrap_or_default();
                let (base, _) = model_parts(selector)
                    .ok_or_else(|| invalid("OMP returned an invalid model selector"))?;
                let mut chosen = selector.to_owned();
                if supports_reasoning(model) {
                    let mut labels = vec!["Use model default"];
                    labels.extend_from_slice(launch_config::THINKING_LEVELS);
                    let effort = choose("Reasoning level", &labels, 0)?;
                    if effort > 0 {
                        chosen = format!("{base}:{}", labels[effort]);
                    }
                }
                wants.push(format!("model:default={chosen}"));
            }
        }
    }

    if choose(
        "Update source",
        &["Keep default source", "Choose source"],
        0,
    )? == 1
    {
        if let Some(source) = answer("Release source")? {
            wants.push(format!("set:update.source={}", flow(&string(source), true)));
        }
    }
    let board = choose("Board", &["Skip", "Join", "Create"], 0)?;
    if board > 0 {
        let repo = answer("Repository (owner/repo)")?
            .ok_or_else(|| invalid("Choose a board repository"))?;
        let project =
            answer("GitHub Project title")?.ok_or_else(|| invalid("Choose a Project title"))?;
        wants.extend([
            format!("board:{repo}"),
            format!("project:{project}"),
            format!("board-mode:{}", if board == 1 { "join" } else { "create" }),
        ]);
        if choose(
            "Manual-work label",
            &["Verify only", "Provision missing label"],
            0,
        )? == 1
        {
            wants.push("board-adopt:yes".into());
        }
    }
    if first && wants.as_slice() == ["set:update.on_start=off"] {
        let result = setup.first_defaults()?;
        prepare_overlay(location, setup.state)?;
        return Ok(result);
    }
    if wants.is_empty() {
        return Ok(result("unchanged"));
    }
    let plan = setup.plan("neutral", &wants)?;
    if !approve(&plan)? {
        return Ok(result("unchanged"));
    }
    apply_and_overlay(setup, location, &plan)
}

fn apply_and_overlay(setup: &Setup<'_>, location: &Location, plan: &Value) -> io::Result<Value> {
    let mut result = setup.apply(plan)?;
    if field(&result, "status") != Some("applied") {
        return Ok(result);
    }
    if let (Err(error), Value::Mapping(fields)) =
        (prepare_overlay(location, setup.state), &mut result)
    {
        fields.insert("status".into(), string("applied_overlay_failed"));
        fields.insert("overlay_error".into(), string(error.to_string()));
        fields.insert("overlay_recovery".into(), string("Settings were applied. Run `strm doctor` and repair the overlay; do not reapply the plan."));
    }
    Ok(result)
}

fn answer(label: &str) -> io::Result<Option<String>> {
    eprint!("{label} [skip]: ");
    io::stderr().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    Ok((!input.trim().is_empty()).then(|| input.trim().to_owned()))
}

pub(crate) fn refresh_models(location: &Location) -> Result<(), String> {
    prepare_overlay(location, &profile::state(&location.home)).map_err(|_| {
        "Settings saved, but the OMP overlay could not be rebuilt. Run `strm doctor`.".to_owned()
    })
}

fn prepare_overlay(location: &Location, state: &Path) -> io::Result<()> {
    let artifacts = expected_overlays(location, &settings(location)?)?;
    reconcile::run(&SystemFiles, state, artifacts, None).map_err(invalid)?;
    Ok(())
}

fn settings(location: &Location) -> io::Result<Value> {
    let raw = setup::read(&location.profile)?.unwrap_or_default();
    config::effective(&raw, &location.home, &location.root).map_err(invalid)
}

fn expected_overlays(location: &Location, config: &Value) -> io::Result<[Vec<u8>; 3]> {
    let inputs = match Tools::resolve(&location.home) {
        Ok(tools) => tools.inputs(config, &location.home, &location.root)?,
        Err(_) => launch_config::Inputs::default(),
    };
    launch_config::artifacts(config, &inputs).map_err(invalid)
}

fn doctor(
    location: &Location,
    state: &Path,
    host: &Host<'_>,
    json: bool,
) -> io::Result<(u8, String)> {
    let profile = settings(location).ok();
    let profile_ok = profile.is_some();
    let expected = profile
        .as_ref()
        .and_then(|p| expected_overlays(location, p).ok());
    let features = profile
        .as_ref()
        .map(config::omp_features)
        .unwrap_or_default();
    let overlay =
        overlays(&state.join("omp-overlay"), expected.as_ref()).unwrap_or(OverlayHealth::Damaged);
    let pinned = host.omp().is_ok();
    let catalog = pinned && host.catalog().is_ok();
    let (overlay_name, overlay_status, overlay_fix) = match overlay {
        OverlayHealth::Current => ("OMP overlay", "ok", String::new()),
        OverlayHealth::Missing => (
            "OMP overlay (missing)",
            "warn",
            "Missing; run `strm setup --yes` to create the overlay.".into(),
        ),
        OverlayHealth::Stale => (
            "OMP overlay",
            "warn",
            "stale (rebuilt at next launch)".into(),
        ),
        OverlayHealth::Damaged => (
            "OMP overlay (damaged)",
            "fail",
            "Damaged; move the damaged file aside after inspecting it, then run `strm setup --yes`."
                .into(),
        ),
        OverlayHealth::Unknown => (
            "OMP overlay (unknown)",
            "warn",
            "Repair the Storm config or OMP tool discovery, then run `strm setup --yes` to regenerate it."
                .into(),
        ),
    };
    let checks = [
        (
            "Storm config",
            if profile_ok { "ok" } else { "fail" },
            if profile_ok {
                String::new()
            } else {
                "Review a new setup plan to correct invalid settings".into()
            },
        ),
        (overlay_name, overlay_status, overlay_fix),
        (
            "Pinned OMP",
            if pinned { "ok" } else { "fail" },
            if pinned {
                String::new()
            } else {
                "Reinstall the verified Storm release".into()
            },
        ),
        (
            "Provider catalog",
            if catalog { "ok" } else { "warn" },
            if catalog {
                String::new()
            } else {
                "Check sign-in through setup".into()
            },
        ),
    ];
    let failed = checks.iter().any(|(_, status, _)| *status == "fail");
    let output = if json {
        display(
            &object([
                ("ready", Value::Bool(!failed)),
                ("omp_features", Value::Mapping(features)),
                (
                    "checks",
                    Value::Sequence(
                        checks
                            .iter()
                            .map(|(name, status, fix)| {
                                object([
                                    ("name", string(*name)),
                                    ("status", string(*status)),
                                    ("fix", string(fix)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]),
            true,
        )
    } else {
        let mut output = table(&checks);
        if profile_ok {
            output.push_str("OMP features · next launch\n");
            for (key, value) in features.iter() {
                let state = match value {
                    Value::Bool(true) => "on",
                    Value::Bool(false) => "off",
                    Value::String(mode) => mode,
                    _ => unreachable!(),
                };
                output.push_str(&format!("  {key}: {state}\n"));
            }
        }
        output
    };
    Ok((u8::from(failed), output))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayHealth {
    Current,
    Missing,
    Stale,
    Damaged,
    Unknown,
}

fn expected_overlay_paths(path: &Path, artifacts: &[Vec<u8>; 3]) -> [PathBuf; 3] {
    use sha2::{Digest, Sha256};
    let suffixes = [".json", ".theme.json", ".css"];
    std::array::from_fn(|index| {
        let digest = format!("{:x}", Sha256::digest(&artifacts[index]));
        path.join(format!("{digest}{}", suffixes[index]))
    })
}

fn overlay_suffix(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    if name.ends_with(".omp-theme.json") {
        Some(".omp-theme.json")
    } else if name.ends_with(".theme.json") {
        Some(".theme.json")
    } else if name.ends_with(".json") {
        Some(".json")
    } else if name.ends_with(".css") {
        Some(".css")
    } else {
        None
    }
}

fn valid_overlay(path: &Path, contents: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    let Some(suffix) = overlay_suffix(path) else {
        return false;
    };
    let name = format!("{:x}{suffix}", Sha256::digest(contents));
    path.file_name().and_then(|name| name.to_str()) == Some(name.as_str())
        && match suffix {
            ".json" | ".theme.json" | ".omp-theme.json" => {
                serde_json::from_slice::<serde_json::Value>(contents).is_ok_and(|v| v.is_object())
            }
            ".css" => !contents.is_empty() && std::str::from_utf8(contents).is_ok(),
            _ => false,
        }
}

fn overlays(path: &Path, expected: Option<&[Vec<u8>; 3]>) -> io::Result<OverlayHealth> {
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(OverlayHealth::Missing),
        Err(error) => return Err(error),
    };
    let expected_paths = expected.map(|artifacts| expected_overlay_paths(path, artifacts));
    let mut found = false;
    let mut prior_valid = false;
    let mut damaged = false;
    let mut expected_found = [false; 3];
    for entry in entries {
        let artifact = entry?.path();
        let Some(suffix) = overlay_suffix(&artifact) else {
            continue;
        };
        found = true;
        let index = match suffix {
            ".json" => 0,
            ".theme.json" | ".omp-theme.json" => 1,
            ".css" => 2,
            _ => continue,
        };
        let contents = match setup::read(&artifact) {
            Ok(Some(contents)) => contents,
            _ => {
                damaged = true;
                continue;
            }
        };
        let current_path = expected_paths
            .as_ref()
            .is_some_and(|paths| paths[index] == artifact);
        if current_path {
            if expected.is_some_and(|artifacts| contents == artifacts[index]) {
                expected_found[index] = true;
            } else {
                damaged = true;
            }
        } else if valid_overlay(&artifact, &contents) {
            prior_valid = true;
        } else {
            damaged = true;
        }
    }
    if expected.is_some() && expected_found.iter().all(|found| *found) {
        Ok(OverlayHealth::Current)
    } else if damaged {
        Ok(OverlayHealth::Damaged)
    } else if !found {
        Ok(OverlayHealth::Missing)
    } else if expected.is_none() {
        Ok(OverlayHealth::Unknown)
    } else if prior_valid || expected_found.iter().any(|found| *found) {
        Ok(OverlayHealth::Stale)
    } else {
        Ok(OverlayHealth::Missing)
    }
}
fn display(value: &Value, json: bool) -> String {
    if json {
        return format!("{}\n", flow(value, true));
    }
    if let Some(status) = field(value, "status") {
        if matches!(status, "partial_apply" | "applied_overlay_failed")
            || crate::core::setup::mapping(value).is_some_and(|map| {
                map.contains_key("completed") || map.contains_key("cannot_reverse")
            })
        {
            return format!(
                "Setup: {}\n{}\n",
                status.replace('_', " "),
                flow(value, true)
            );
        }
        return format!("Setup: {}\n", status.replace('_', " "));
    }
    if let Some(path) = field(value, "plan_path") {
        return format!("Setup plan: {path}\n{}\n", flow(value, true));
    }
    if crate::core::setup::mapping(value).is_some_and(|map| map.contains_key("config")) {
        return format!("{}\n", flow(value, true));
    }
    let mut output = String::new();
    for row in rows(value, "models") {
        if let Some(selector) = field(row, "selector") {
            output.push_str(selector);
            if field(row, "family") == Some("local-candidate") {
                output.push_str("  [Local candidate · endpoint unverified]");
            }
            output.push('\n');
        }
    }
    if output.is_empty() {
        return "No models available\n".into();
    }
    output
}
