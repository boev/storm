use std::{ffi::OsString, io, ops::RangeInclusive};

use crate::{
    adapters::{dash as http, files::SystemFiles, profile},
    core::launch_config,
    ports::SetupHost,
    usecases::{config::Location, dash, ResultView},
};

pub(crate) fn execute(args: &[OsString]) -> ResultView {
    const USAGE: &str = "Usage: strm dash [--port PORT]\nDefault: http://localhost:7876/ or the next free port · --port 0 picks a random one\n";
    let (ports, status) = match args {
        [] => (Some(7876..=7895), 0),
        [flag] if flag == "--help" || flag == "-h" => (None, 0),
        [flag, port] if flag == "--port" => {
            let port = port.to_str().and_then(|s| s.parse().ok());
            (port.map(|port: u16| port..=port), 2)
        }
        _ => (None, 2),
    };
    let Some(ports) = ports else {
        return ResultView::Report {
            status,
            output: USAGE.into(),
        };
    };
    match serve(ports) {
        Ok(()) => ResultView::Report {
            status: 0,
            output: String::new(),
        },
        Err(error) => ResultView::Launch {
            status: 1,
            output: format!("Dashboard: {error}\n"),
        },
    }
}

fn serve(ports: RangeInclusive<u16>) -> io::Result<()> {
    let profile = profile::locate()?;
    let location = || Location {
        path: &profile.profile,
        home: &profile.home,
        root: &profile.root,
    };
    let css =
        launch_config::dashboard_css().map_err(|error| io::Error::other(error.to_string()))?;
    http::serve(
        ports,
        &profile::state(&profile.home),
        &css,
        || dash::state(&SystemFiles, &location()),
        |path, card| {
            match path {
                "/api/sessions" => crate::adapters::sessions::dashboard::snapshot(&profile.home),
                "/api/automation" => crate::adapters::sessions::dashboard::automation(&profile),
                "/api/auto-history" => crate::adapters::sessions::dashboard::history(&profile.home),
                "/api/skills" => crate::adapters::skills::inventory(&profile)
                    .unwrap_or_else(|_| serde_json::json!({"error":"Skill inventory unavailable"})),
                "/api/agents" => crate::adapters::board_host::agent_settings(&profile, card)
                    .unwrap_or_else(|_| serde_json::json!({"error":"Agent settings unavailable"})),
                "/api/usage" => crate::adapters::usage::snapshot(&profile.home)
                    .unwrap_or_else(|_| serde_json::json!({"error": "Provider usage unavailable"})),
                "/api/main-model" => {
                    let host = crate::adapters::setup::Host { location: &profile };
                    let catalog = host.catalog().ok();
                    crate::adapters::subscription_ai::snapshot(&profile, catalog.as_ref())
                }
                "/api/local-ai" => crate::adapters::local_ai::snapshot(&profile.profile),
                "/api/update-check" => match crate::wiring::check_update() {
                    Ok(status) => serde_json::json!({"status": status}),
                    Err(_) => serde_json::json!({"error": "Update check unavailable"}),
                },
                _ => serde_json::json!({"error":"Dashboard data unavailable"}),
            }
            .to_string()
        },
        |key, value, workspace, role| {
            if key == "main-model" {
                let catalog = if value.starts_with("llama.cpp/") {
                    None
                } else {
                    let host = crate::adapters::setup::Host { location: &profile };
                    host.catalog().ok()
                };
                dash::set_main_model(
                    &SystemFiles,
                    location(),
                    role,
                    value,
                    catalog.as_ref().unwrap_or(&crate::core::yaml::Value::Null),
                )?;
            } else {
                dash::set(&SystemFiles, location(), key, value, workspace)?;
            }
            if key == "models" || key == "main-model" {
                crate::wiring_setup::refresh_models(&profile)?;
            }
            Ok(())
        },
    )
}
