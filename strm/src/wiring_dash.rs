use std::{cell::RefCell, ffi::OsString, io, thread};

use serde_json::{json, Value};

use crate::{
    adapters::{dash as http, files::SystemFiles, launch::setting, profile, voice_pack},
    core::launch_config,
    usecases::{
        config::{self, Location},
        dash, ResultView,
    },
};

pub(crate) fn execute(args: &[OsString]) -> ResultView {
    const USAGE: &str = "Usage: strm dash [--port PORT]\nDefault: http://localhost:7876/ · --port 0 picks a free port\n";
    let (port, status) = match args {
        [] => (Some(7876), 0),
        [flag] if flag == "--help" || flag == "-h" => (None, 0),
        [flag, port] if flag == "--port" => (port.to_str().and_then(|s| s.parse().ok()), 2),
        _ => (None, 2),
    };
    let Some(port) = port else {
        return ResultView::Report {
            status,
            output: USAGE.into(),
        };
    };
    match serve(port) {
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

fn serve(port: u16) -> io::Result<()> {
    let profile = profile::locate()?;
    let location = || Location {
        path: &profile.profile,
        home: &profile.home,
        root: &profile.root,
    };
    let css =
        launch_config::dashboard_css().map_err(|error| io::Error::other(error.to_string()))?;
    let voice = RefCell::new(VoiceJobs::default());
    http::serve(
        port,
        &css,
        || dash::state(&SystemFiles, &location()),
        |path, card, install| {
            match path {
                "/api/voice-status" | "/api/voice-install" => {
                    voice.borrow_mut().request(&profile, install)
                }
                "/api/sessions" => crate::adapters::sessions::dashboard::snapshot(&profile.home),
                "/api/automation" => crate::adapters::sessions::dashboard::automation(&profile),
                "/api/auto-history" => crate::adapters::sessions::dashboard::history(&profile.home),
                "/api/skills" => crate::adapters::skills::inventory(&profile)
                    .unwrap_or_else(|_| serde_json::json!({"error":"Skill inventory unavailable"})),
                "/api/agents" => crate::adapters::board_host::agent_settings(&profile, card)
                    .unwrap_or_else(|_| serde_json::json!({"error":"Agent settings unavailable"})),
                "/api/usage" => crate::adapters::usage::snapshot(&profile.home)
                    .unwrap_or_else(|_| serde_json::json!({"error": "Provider usage unavailable"})),
                "/api/update-check" => match crate::wiring::check_update() {
                    Ok(status) => serde_json::json!({"status": status}),
                    Err(_) => serde_json::json!({"error": "Update check unavailable"}),
                },
                _ => unreachable!(),
            }
            .to_string()
        },
        |key, value, workspace| {
            if key == "voice.model" && voice.borrow().installing() {
                return Err("Wait for the voice download to finish".into());
            }
            dash::set(&SystemFiles, location(), key, value, workspace)?;
            if key == "models" {
                crate::wiring_setup::refresh_models(&profile)?;
            }
            Ok(())
        },
    )
}

// The dashboard accepts connections serially. Hash and download off that thread;
// a POST must match the last completed size check for the current model.
#[derive(Default)]
struct VoiceJobs {
    worker: Option<thread::JoinHandle<Value>>,
    quote: Option<(String, u64)>,
    downloading: bool,
}

impl VoiceJobs {
    fn installing(&self) -> bool {
        self.downloading && self.worker.as_ref().is_some_and(|job| !job.is_finished())
    }

    fn request(
        &mut self,
        profile: &profile::Location,
        install: Option<http::VoiceInstall<'_>>,
    ) -> Value {
        let Ok(settings) =
            config::read(&SystemFiles, &profile.profile, &profile.home, &profile.root)
        else {
            return json!({"error": "Check storm.yml before setting up voice"});
        };
        let Some(model) = setting(&settings, &["voice", "model"]) else {
            return json!({"error": "No voice model selected"});
        };
        if install.as_ref().is_some_and(|request| {
            self.worker.is_some()
                || request.model != model
                || request.bytes == 0
                || self
                    .quote
                    .as_ref()
                    .is_none_or(|(name, bytes)| name != model || *bytes != request.bytes)
        }) {
            return json!({"error": "Check the selected voice model and download size again"});
        }
        let busy = || json!({"model":model, "busy":true});
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return busy();
        }
        if let Some(worker) = self.worker.take() {
            let Ok(result) = worker.join() else {
                return json!({"error":"Voice check failed"});
            };
            if result["model"] == model {
                self.quote = result["download_bytes"]
                    .as_u64()
                    .map(|size| (model.into(), size));
                return result;
            }
        }
        self.quote = None;
        self.downloading = install.is_some();
        let home = profile.home.clone();
        let selected = model.to_owned();
        let bytes = install.map(|request| request.bytes);
        let work = move || {
            if bytes.is_some_and(|limit| voice_pack::install(&home, &selected, limit).is_err()) {
                return json!({"model":selected, "error":"Voice installation failed. Check the connection, disk space and file permissions."});
            }
            voice_pack::status(&home, &selected)
        };
        match thread::Builder::new().spawn(work) {
            Ok(worker) => {
                self.worker = Some(worker);
                busy()
            }
            Err(_) => json!({"error":"Could not start voice setup"}),
        }
    }
}
