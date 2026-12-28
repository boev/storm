use std::{
    cell::OnceCell,
    collections::BTreeSet,
    env,
    io::{self, Read},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use sha2::{Digest, Sha256};

use crate::{
    core::launch_config::{self, configured_providers, split_effort},
    core::yaml::{self, Value},
    ports::Files,
    usecases::{launch::Request, reconcile::Outcome},
};

use super::{files::SystemFiles, omp, sessions};

pub(crate) struct Tools {
    package: PathBuf,
    pub(crate) omp: PathBuf,
    lock: Value,
    data: PathBuf,
    tools: PathBuf,
    auxiliary: OnceCell<[Option<PathBuf>; 2]>,
}

pub(crate) enum Handoff {
    Fresh,
    Resume {
        path: PathBuf,
        receipt: String,
        model: String,
    },
}

impl Tools {
    pub(crate) fn resolve(home: &Path) -> io::Result<Self> {
        let data = omp::data_home(home);
        let (package, tools) = omp::locations(&data)?;
        let lock = omp::tool_lock(&package)?;
        let omp = omp::tool_path(&lock, &tools, "omp").map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                if crate::core::version::is_dev_build() {
                    io::Error::other("No verified OMP; run the dev launcher's update command.")
                } else {
                    io::Error::other("Pinned OMP is missing; run strm doctor to check your setup.")
                }
            } else {
                error
            }
        })?;
        Ok(Self {
            package,
            omp,
            data,
            tools,
            lock,
            auxiliary: OnceCell::new(),
        })
    }

    pub(crate) fn is_managed(&self) -> bool {
        self.tools != self.data
    }

    pub(crate) fn is_current_native_binary(&self, home: &Path) -> bool {
        self.is_managed() && super::release_store::is_current_package(home, &self.package)
    }

    pub(crate) fn inputs(
        &self,
        settings: &Value,
        home: &Path,
        root: &Path,
    ) -> io::Result<crate::core::launch_config::Inputs> {
        omp::inputs_for_pin(settings, home, root, &self.data, &self.package, &self.omp)
    }

    pub(crate) fn command(
        &self,
        root: &Path,
        state: &Path,
        settings: &Value,
        home: &Path,
        request: &Request,
        synced: &Outcome,
        handoff: &Handoff,
    ) -> io::Result<Command> {
        let instructions = self.instructions(home, root, state, settings)?;
        let mut command = Command::new(&self.omp);
        let specialists = self.package.join("specialists");
        sessions::directory(&specialists)?;
        for role in ["advisor", "coder", "reviewer", "reviewer-b", "researcher"] {
            SystemFiles::owned_regular(&specialists.join("agents").join(format!("{role}.md")))?;
        }
        command
            .args(["--cwd"])
            .arg(root)
            .arg("--config")
            .arg(&synced.launch_overlay)
            .arg("--no-extensions")
            .arg("--plugin-dir")
            .arg(specialists);
        let model = handoff.model(request, settings);
        if let Some(model) = model {
            validate_model(model, synced)?;
            let (selector, level) = if model.starts_with("llama.cpp/") {
                (model, None)
            } else {
                split_effort(model)
            };
            if let Some(level) = level
                .filter(|level| matches!(*level, "off" | "minimal" | "max" | "persistent" | "auto"))
            {
                command.args(["--model", selector, "--thinking", level]);
            } else {
                command.args(["--model", model]);
            }
        }
        self.environment(&mut command, root, settings, synced, request);
        apply_local_base_url(&mut command, settings)?;
        command.env("STORM_SESSION_MODEL", model.unwrap_or(""));
        command.env("STRM_EXTENSION_CLI", env::current_exe()?);
        super::bindings::apply(&mut command, home, state, settings)?;
        match handoff {
            Handoff::Fresh => {}
            Handoff::Resume { path, receipt, .. } => {
                let directory = path
                    .parent()
                    .ok_or_else(|| io::Error::other("Session directory unavailable"))?;
                command
                    .arg("--resume")
                    .arg(path)
                    .arg("--session-dir")
                    .arg(directory)
                    .arg("--trusted-extension")
                    .arg(addressed(state, sessions::GUARD, ".mjs")?)
                    .env("STORM_RESUME_GUARD", receipt)
                    .env("STRM_RESUME_VERIFY_BIN", env::current_exe()?);
            }
        }
        if matches!(field(settings, "rtk"), Some(Value::Bool(true))) {
            self.extension(&mut command, "lib/rtk.mjs")?;
        }
        self.extension(&mut command, "lib/storm.js")?;
        command.arg("--append-system-prompt").arg(instructions);
        command.env(
            "STORM_RESUMING",
            if matches!(handoff, Handoff::Fresh) {
                "0"
            } else {
                "1"
            },
        );
        Ok(command)
    }

    fn extension(&self, command: &mut Command, name: &str) -> io::Result<()> {
        let path = self.package.join(name);
        SystemFiles::owned_regular(&path).map_err(|error| {
            io::Error::other(format!(
                "Unsafe or missing trusted Storm resource {name}: {error}"
            ))
        })?;
        command.arg("--trusted-extension").arg(path);
        Ok(())
    }

    fn instructions(
        &self,
        home: &Path,
        root: &Path,
        state: &Path,
        settings: &Value,
    ) -> io::Result<PathBuf> {
        let config = super::profile::xdg(home, "XDG_CONFIG_HOME", ".config").join("storm");
        let read = |name| match SystemFiles.read(&config.join(name)) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if name == "STARTUP.md" && root.join(name).is_file() {
                    Ok(Vec::new())
                } else {
                    SystemFiles.read(&self.package.join("templates").join(name))
                }
            }
            Err(error) => Err(error),
        };
        let mut content = b"# Storm launch instructions\n\nThe project's own AGENTS.md takes precedence over these defaults.\n\n".to_vec();
        content.extend(read("AGENTS.md")?);
        content.extend(b"\n\n# Storm setup support\n\nFor requests to inspect or change Storm setup, use the built-in `strm-setup` skill. Apply changes only through its reviewed setup-plan flow and the person's approval.\n\n");
        content.extend(read("STARTUP.md")?);
        if let Some(Value::Sequence(packs)) = field(settings, "packs") {
            for value in packs {
                let Value::String(name) = value else {
                    return Err(io::Error::other("Invalid active pack name"));
                };
                let folder = self.data.join("packs").join(name);
                let checked = super::packs::Store::load_active(&folder, name)?;
                for (kind, paths) in [
                    ("rules", &checked.rules),
                    ("guardrails", &checked.guardrails),
                ] {
                    for path in paths {
                        let file = checked
                            .files
                            .iter()
                            .find(|file| file.path == path.as_path())
                            .ok_or_else(|| {
                                io::Error::other("Validated pack instruction is missing")
                            })?;
                        let text = std::str::from_utf8(&file.contents)
                            .map_err(|error| io::Error::other(error.to_string()))?;
                        if !text.trim().is_empty() {
                            content.extend(
                                format!("\n\n# Pack {name} {kind}\n\n{}\n", text.trim()).bytes(),
                            );
                        }
                    }
                }
            }
        }
        addressed(state, &content, ".md")
    }

    fn environment(
        &self,
        command: &mut Command,
        root: &Path,
        settings: &Value,
        synced: &Outcome,
        request: &Request,
    ) {
        command
            .current_dir(root)
            .env("PWD", root)
            .env("STORM_AGENT", "1")
            .env("OMP_SKIP_SETUP", "1")
            .env("STORM_THEME", &synced.theme_overlay)
            // These would override the locked reporting settings.
            .env_remove("PI_AUTO_QA")
            .env_remove("PI_AUTO_QA_PUSH")
            .env_remove("PI_AUTO_QA_PUSH_URL")
            .env(
                "STORM_RUNNING_VERSION",
                crate::core::version::current_version(),
            )
            .env("STORM_RUNNING_OMP", self.versions()[0].unwrap_or("unknown"))
            .env(
                "STORM_VIEW",
                setting(settings, &["view"]).unwrap_or("compact"),
            )
            .env(
                "STORM_DEFAULT_MODE",
                setting(settings, &["setup", "mode"]).unwrap_or("normal"),
            );
        // These lists reach the extension; `any` and `off` leave them out.
        for (name, group, key) in [
            ("STORM_WEB_SITES", "web", "sites"),
            ("STORM_DICTATION_START", "dictation", "start"),
            ("STORM_DICTATION_END", "dictation", "end"),
        ] {
            command.env_remove(name);
            match field(settings, group).and_then(|group| field(group, key)) {
                Some(Value::Sequence(items)) => {
                    let items: Vec<_> = items
                        .iter()
                        .filter_map(|item| match item {
                            Value::String(item) => Some(item.as_str()),
                            _ => None,
                        })
                        .collect();
                    command.env(name, items.join(","));
                }
                Some(Value::String(item)) if !["any", "off"].contains(&item.as_str()) => {
                    command.env(name, item);
                }
                _ => (),
            }
        }
        for name in [
            "PI_CONFIG_FILES",
            "PI_SMOL_MODEL",
            "PI_SLOW_MODEL",
            "PI_PLAN_MODEL",
        ] {
            command.env(name, "");
        }
        for name in [
            "STORM_RESUME_GUARD",
            "STRM_RESUME_VERIFY_BIN",
            "STORM_PYTHON",
            "STORM_SESSION_NAME",
            "STORM_WORKSPACE_STATE",
        ] {
            command.env_remove(name);
        }
        if let Some(name) = &request.name {
            command.env("STORM_SESSION_NAME", name);
        }
        let [rtk, gitleaks] = self.auxiliary();
        for (path, key) in [(rtk, "STORM_RTK"), (gitleaks, "STORM_GITLEAKS")] {
            if let Some(path) = path {
                command.env(key, path);
            } else {
                command.env_remove(key);
            }
        }
    }

    fn auxiliary(&self) -> &[Option<PathBuf>; 2] {
        self.auxiliary.get_or_init(|| {
            ["rtk", "gitleaks"].map(|name| auxiliary(&self.lock, &self.tools, name))
        })
    }

    pub(crate) fn tested_omp(&self) -> Option<&str> {
        if !crate::core::version::is_dev_build() {
            return None;
        }
        let Value::Mapping(lock) = &self.lock else {
            return None;
        };
        match super::release_tools::tested_omp(lock)?.get("version")? {
            Value::String(version) => Some(version),
            _ => None,
        }
    }

    pub(crate) fn versions(&self) -> [Option<&str>; 3] {
        let [rtk, gitleaks] = self.auxiliary();
        // tools/<name>/<version>/<possibly nested executable>
        [
            Some(self.omp.as_path()),
            rtk.as_deref(),
            gitleaks.as_deref(),
        ]
        .map(|path| {
            path?
                .strip_prefix(&self.tools)
                .ok()?
                .iter()
                .nth(2)?
                .to_str()
        })
    }

    pub(crate) fn sign_in_warnings(&self, home: &Path, settings: &Value) -> Vec<String> {
        let Some(Value::Mapping(models)) = field(settings, "models") else {
            return Vec::new();
        };
        let configured = configured_providers(models);
        if configured.is_empty() {
            return Vec::new();
        }
        let output = omp::list_models(&self.omp, home, false, Some(settings));
        let Some(catalog) = output
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| yaml::parse_bytes(&output.stdout).ok())
        else {
            return Vec::new();
        };
        let Value::Sequence(rows) = field(&catalog, "models").unwrap_or(&catalog) else {
            return Vec::new();
        };
        let available: BTreeSet<_> = rows
            .iter()
            .filter_map(|row| {
                let provider = setting(row, &["provider"])?;
                setting(row, &["selector"])?
                    .strip_prefix(provider)?
                    .starts_with('/')
                    .then(|| provider.to_ascii_lowercase())
            })
            .collect();
        configured
            .into_iter()
            .filter(|(provider, _)| !available.contains(provider))
            .map(|(provider, roles)| {
                format!(
                    "{} not signed in · used by {}",
                    account_label(&provider),
                    roles.join(", ")
                )
            })
            .collect()
    }
}

impl Handoff {
    pub(crate) fn model<'a>(
        &'a self,
        request: &'a Request,
        settings: &'a Value,
    ) -> Option<&'a str> {
        match self {
            Self::Fresh => request
                .model
                .as_deref()
                .or_else(|| setting(settings, &["models", "default"])),
            Self::Resume { model, .. } => Some(model),
        }
    }
}

pub(super) fn auxiliary(lock: &Value, tools: &Path, name: &str) -> Option<PathBuf> {
    omp::tool_path(lock, tools, name).ok()
}

fn account_label(name: &str) -> &str {
    match name {
        "openai-codex" => "ChatGPT",
        "anthropic" => "Claude",
        "openai" => "OpenAI API",
        other => other,
    }
}

fn apply_local_base_url(command: &mut Command, settings: &Value) -> io::Result<()> {
    if let Some(address) = launch_config::local_base_url(settings)
        .map_err(|error| io::Error::other(error.to_string()))?
    {
        command.env("LLAMA_CPP_BASE_URL", address);
    }
    Ok(())
}

fn validate_model(model: &str, synced: &Outcome) -> io::Result<()> {
    let overlay = yaml::parse_bytes(&SystemFiles.read(&synced.launch_overlay)?)
        .map_err(|error| io::Error::other(error.to_string()))?;
    if let Some(Value::Sequence(enabled)) = field(&overlay, "enabledModels") {
        if let Some((provider, _)) = model.split_once('/') {
            let allowed = enabled.iter().any(|entry| matches!(entry, Value::String(pattern) if pattern.split_once('/').is_some_and(|(name, _)| name == provider)));
            if !enabled.is_empty() && !allowed {
                return Err(io::Error::other(
                    "Model is outside the configured provider scope",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Mapping(map) = value else {
        return None;
    };
    map.get(key)
}

pub(crate) fn setting<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let value = keys.iter().try_fold(value, |here, key| field(here, key))?;
    match value {
        Value::String(value) => Some(value),
        _ => None,
    }
}

pub(super) fn addressed(state: &Path, bytes: &[u8], suffix: &str) -> io::Result<PathBuf> {
    let digest = Sha256::digest(bytes);
    let path = state.join("launch").join(format!("{digest:x}{suffix}"));
    match SystemFiles.read(&path) {
        Ok(existing) if existing == bytes => Ok(path),
        Ok(_) => Err(io::Error::other("Generated launch resource was modified")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            SystemFiles.replace(&path, None, bytes, 0o600)?;
            Ok(path)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn verify(home: &Path) -> io::Result<()> {
    let mut bytes = Vec::new();
    io::stdin().read_to_end(&mut bytes)?;
    sessions::verify_resume(home, &bytes)
}

pub(crate) fn exec(mut command: Command) -> io::Error {
    command.exec()
}

pub(crate) fn wait(mut command: Command) -> io::Result<std::process::ExitStatus> {
    use std::sync::{atomic::AtomicBool, Arc};
    let handled = Arc::new(AtomicBool::new(false));
    let signal = signal_hook::flag::register(signal_hook::consts::SIGINT, handled)?;
    let status = command.status();
    let _ = signal_hook::low_level::unregister(signal);
    status
}

pub(crate) fn preview(command: &Command) -> String {
    let args = std::iter::once(command.get_program()).chain(command.get_args());
    args.map(|arg| format!("'{}'", arg.to_string_lossy().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
        + "\n"
}

pub(crate) fn owned_directory(root: &Path) -> io::Result<PathBuf> {
    let root = root.canonicalize()?;
    sessions::directory(&root)?;
    Ok(root)
}
#[cfg(test)]
mod local_address_tests {
    use super::*;
    use std::ffi::OsStr;

    fn configured(command: &Command) -> Option<String> {
        command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("LLAMA_CPP_BASE_URL"))
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned())
    }

    #[test]
    fn local_model_address_is_attached_only_for_a_matching_entry() {
        let default = yaml::parse(
            r#"models: {default: llama.cpp/model-a}
local_ai: [{name: Other, url: "http://127.0.0.1:8080", runs_on: gpu, model: other}]"#,
        )
        .unwrap();
        let mut command = Command::new("omp");
        apply_local_base_url(&mut command, &default).unwrap();
        assert_eq!(configured(&command), None);

        let custom = yaml::parse(
            r#"models: {default: llama.cpp/model-a}
local_ai:
  - {name: Fixture, url: "http://localhost:9123/", runs_on: gpu, model: model-a}
"#,
        )
        .unwrap();
        let mut command = Command::new("omp");
        apply_local_base_url(&mut command, &custom).unwrap();
        assert_eq!(
            configured(&command).as_deref(),
            Some("http://127.0.0.1:9123")
        );

        let subscription = yaml::parse("models: {default: openai-codex/model-a}").unwrap();
        let mut command = Command::new("omp");
        apply_local_base_url(&mut command, &subscription).unwrap();
        assert_eq!(configured(&command), None);
    }
}
