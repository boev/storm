use crate::{
    adapters::{
        auto_ui, automation, board_launch, editor::SystemEditor, files::SystemFiles,
        launch as native, launch_update, notes, omp, profile, prompt, release_prereqs,
        release_store, sessions,
    },
    core::{config as profile_config, launch_config, version, yaml::Value},
    ports::{Files, LaunchHost, ReleaseHost},
    usecases::{self, config, launch, reconcile, Command, ResultView, SettingsCommand},
};
use std::{
    cell::Cell,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub fn execute(command: Command) -> ResultView {
    usecases::run(
        command,
        env!("CARGO_PKG_VERSION"),
        version::BUILD_LABEL,
        execute_config,
        execute_launch,
        execute_release,
    )
}

pub(crate) fn check_update() -> io::Result<String> {
    if version::is_dev_build() {
        let (selected, tested) = omp::dev_omp(&profile::locate()?.home, false)?;
        let status = crate::ui::launch::status_text(
            launch_update::dev_freshness(),
            selected.as_deref() == Some(&tested),
        );
        let tools = crate::ui::launch::omp_status(selected.as_deref(), &tested);
        let guide = crate::ui::launch::DEV_UPDATE;
        return Ok(format!("{status}\n{tools}\n{guide}"));
    }
    let location = profile::locate()?;
    release_store::Store::open(location.home, location.profile)?.check_update()
}

fn execute_release(command: Command) -> ResultView {
    if let Command::Setup(request) = command {
        return crate::wiring_setup::execute(request);
    }
    if let Command::Skills(args) = command {
        return crate::wiring_skills::execute(&args);
    }
    if let Command::Pack(args) = command {
        return crate::wiring_packs::execute(&args);
    }
    if let Command::Dash(args) = command {
        return crate::wiring_dash::execute(&args);
    }
    if let Command::Brain(question) = command {
        let Some(question) = question else {
            return ResultView::Launch {
                status: 2,
                output: "Usage: strm brain ask \"question\"\n".into(),
            };
        };
        return match crate::adapters::brain::ask(&question) {
            Ok(output) => ResultView::Report { status: 0, output },
            Err(_) => ResultView::Launch {
                status: 1,
                output:
                    "Cannot read Brain: check workspace evidence files and transaction integrity.\n"
                        .into(),
            },
        };
    }
    if let Command::Board(args) = command {
        return crate::wiring_board::execute(&args);
    }
    if let Command::BoardLint(number) = command {
        let Some(number) = number else {
            return ResultView::Launch {
                status: 2,
                output: "Usage: strm board lint <n>\n".into(),
            };
        };
        let result = profile::locate().and_then(|location| {
            let settings = crate::adapters::board_host::user_settings(&location)?;
            board_launch::lint(&location.home, &settings, number)
        });
        return match result {
            Ok(output) => ResultView::Report {
                status: 0,
                output: format!("{output}\n"),
            },
            Err(error) => ResultView::Launch {
                status: 1,
                output: format!("BLOCKED: {error}\n"),
            },
        };
    }
    use usecases::{
        install::{self, Summary},
        update,
    };
    if matches!(command, Command::InstallUsage) {
        return ResultView::Launch {
            status: 2,
            output: "usage: strm install [--yes] [--no-setup] [--system-deps]\n".into(),
        };
    }
    let response = (|| {
        if command == Command::UpdateCheck {
            return Ok(Summary::Message(format!("{}\n", check_update()?)));
        }
        if let Command::Install { system_deps, .. } = &command {
            release_prereqs::require_bwrap(*system_deps)?;
        }
        let location = profile::locate()?;
        if version::is_dev_build()
            && matches!(command, Command::Update | Command::UpdateBeforeClaim)
        {
            let mut message = String::new();
            if command == Command::Update {
                release_prereqs::require_bwrap(false)?;
                let (selected, tested) = omp::dev_omp(&location.home, true)?;
                message.push_str(&crate::ui::launch::omp_status(selected.as_deref(), &tested));
                message.push('\n');
            }
            message.push_str(crate::ui::launch::DEV_UPDATE);
            message.push('\n');
            return Ok(Summary::Message(message));
        }
        let store = release_store::Store::open(location.home, location.profile)?;
        match command {
            Command::Install { archive, .. } => install::install(&store, archive.as_ref()),
            Command::Update => update::apply(&store, update::Intent::Manual),
            Command::UpdateBeforeClaim if store.update_mode()? != "off" => {
                update::apply(&store, update::Intent::StartupAuto)
            }
            Command::UpdateBeforeClaim => {
                store
                    .installed()?
                    .ok_or_else(|| io::Error::other("No verified STRM installation"))?;
                Ok(Summary::Message("Update checks are off.\n".into()))
            }
            Command::Uninstall => install::uninstall(&store),
            _ => unreachable!("not a lifecycle command"),
        }
    })();
    match response {
        Ok(Summary::Switch { before, after }) => ResultView::Launch {
            status: 0,
            output: crate::ui::release::versions(before.as_ref(), &after),
        },
        Ok(Summary::Current(version)) => ResultView::Launch {
            status: 0,
            output: format!("STRM {version} is up to date.\n"),
        },
        Ok(Summary::Message(output)) => ResultView::Launch { status: 0, output },
        Err(error) => ResultView::Launch {
            status: 1,
            output: format!("⚠ {error}\n"),
        },
    }
}

fn execute_config(command: SettingsCommand) -> ResultView {
    let location = match profile::locate() {
        Ok(location) => location,
        Err(error) => return ResultView::ConfigFailure(config::ReadError::Read(error)),
    };
    let profile::Location {
        profile,
        home,
        root,
    } = &location;
    match command {
        SettingsCommand::Show { json } => match config::read(&SystemFiles, profile, home, root) {
            Ok(value) => ResultView::Settings(value, json),
            Err(error) => ResultView::ConfigFailure(error),
        },
        SettingsCommand::Change { mutation, json } => {
            let change = config::Location {
                path: profile,
                home,
                root,
            };
            let refresh = matches!(&mutation,
                config::Mutation::Set { key, .. } | config::Mutation::Unset { key, .. }
                    if key == "models" || key.starts_with("models."));
            match config::change(&SystemFiles, &SystemEditor, change, mutation) {
                Ok(value) => {
                    if refresh {
                        if let Err(message) = crate::wiring_setup::refresh_models(&location) {
                            return ResultView::ReconcileFailure(message);
                        }
                    }
                    ResultView::ConfigValue(value, json)
                }
                Err(error) => ResultView::ConfigFailure(error),
            }
        }
        SettingsCommand::Reconcile { installed } => match sync(&location, installed) {
            Ok(outcome) => ResultView::Reconciled(outcome),
            Err(error) => ResultView::ReconcileFailure(error),
        },
    }
}

fn sync(location: &profile::Location, installed: bool) -> Result<reconcile::Outcome, String> {
    let profile::Location {
        profile: path,
        home,
        root,
    } = location;
    let settings =
        config::read(&SystemFiles, path, home, root).map_err(|error| error.to_string())?;
    let inputs = omp::inputs(&settings, home, root).map_err(|error| error.to_string())?;
    let artifacts =
        launch_config::artifacts(&settings, &inputs).map_err(|error| error.to_string())?;
    let integrations = installed.then(|| reconcile::Integrations {
        shell: profile::shell(home),
        lock: profile::install_lock(home),
        desktop_icon: desktop_icon(&settings),
    });
    reconcile::run(&SystemFiles, &profile::state(home), artifacts, integrations)
        .map_err(|error| error.to_string())
}

const RESUME_SESSIONS: &str = "Resume previous sessions";

struct SystemLaunch {
    location: profile::Location,
    up_to_date: Cell<bool>,
    initial: Value,
    tools: native::Tools,
    state: PathBuf,
}

enum Target {
    Fresh(PathBuf),
    Resume(Box<sessions::Session>),
}

fn loading<T>(label: &str, action: impl FnOnce() -> T) -> T {
    if !prompt::terminal() {
        return action();
    }
    print!("  {label}…");
    let _ = io::stdout().flush();
    let result = action();
    print!("\r\x1b[2K");
    let _ = io::stdout().flush();
    result
}

fn execute_launch(command: Command) -> ResultView {
    let response: io::Result<launch::Output> = match command {
        Command::LaunchHelp => {
            return ResultView::Launch {
                status: 0,
                output: launch::USAGE.into(),
            }
        }
        Command::LaunchUsage => {
            return ResultView::Launch {
                status: 2,
                output: launch::USAGE.into(),
            }
        }
        Command::Dictate => {
            return ResultView::Launch {
                status: crate::adapters::dictate::run(),
                output: String::new(),
            }
        }
        Command::AutoSession(focus) => profile::locate()
            .and_then(|location| crate::wiring_board::foreground::open(&location, &focus))
            .map(|()| launch::Output::success(String::new())),
        Command::DictateDecode => {
            crate::adapters::dictate_decode::run().map(|()| launch::Output::success(String::new()))
        }
        Command::VerifyResume => std::env::home_dir()
            .ok_or_else(|| io::Error::other("Home folder unavailable"))
            .and_then(|home| native::verify(&home))
            .map(|()| launch::Output::success(String::new())),
        Command::Launch(request) => {
            let host = if request.dry_run {
                SystemLaunch::locate()
            } else {
                loading("Loading Storm", SystemLaunch::locate)
            };
            host.and_then(|host| launch::run(&host, &request))
        }
        _ => unreachable!("not a launch command"),
    };
    match response {
        Ok(output) => ResultView::Launch {
            status: output.status,
            output: output.output,
        },
        Err(error) => ResultView::Launch {
            status: 1,
            output: format!("⚠ {error}\n"),
        },
    }
}

impl SystemLaunch {
    fn locate() -> io::Result<Self> {
        let location = profile::locate()?;
        let profile = match SystemFiles.read(&location.profile) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut initial = profile_config::effective(&profile, &location.home, &location.root)
            .map_err(|error| io::Error::other(error.to_string()))?;
        if let (Value::Mapping(initial), Ok(mut raw)) =
            (&mut initial, profile_config::parse_profile(&profile))
        {
            if let Some(workspaces) = raw.remove("workspaces") {
                initial.insert("workspaces".into(), workspaces);
            }
        }
        let tools = native::Tools::resolve(&location.home)?;
        let state = profile::state(&location.home);
        Ok(Self {
            location,
            up_to_date: Cell::new(false),
            initial,
            tools,
            state,
        })
    }

    fn fresh_root(&self) -> io::Result<PathBuf> {
        native::owned_directory(&self.location.root).or_else(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                native::owned_directory(&self.location.home)
            } else {
                Err(error)
            }
        })
    }

    fn chooser(&self, request: &launch::Request) -> io::Result<Option<Target>> {
        if !prompt::terminal() {
            return Err(io::Error::other(
                "The strm ai menu needs an interactive terminal. Use --new or --resume ID.",
            ));
        }
        let model = native::Handoff::Fresh.model(request, &self.initial);
        prompt::show_logo()?;
        if !request.dry_run && self.tools.is_current_native_binary(&self.location.home) {
            self.check_native_update(true);
        }
        prompt::show_versions(&self.tools, model, self.freshness(request))?;
        loop {
            let mut rows = vec![
                "New session".into(),
                RESUME_SESSIONS.into(),
                "Advanced ›".into(),
            ];
            if !request.dry_run {
                rows.push("Auto session · Epic or any Ready story".into());
            }
            match prompt::choose(&[("", rows)])? {
                Some(0) => {
                    let ask = native::field(&self.initial, "setup")
                        .and_then(|setup| native::field(setup, "ask_folder"))
                        == Some(&Value::Bool(true));
                    if !ask {
                        return self.fresh_root().map(Target::Fresh).map(Some);
                    }
                    if let Some(target) = self.choose_folder()? {
                        return Ok(Some(target));
                    }
                }
                Some(1) => {
                    if let Some(selected) = self.choose_recent(request)? {
                        return Ok(Some(Target::Resume(Box::new(selected))));
                    }
                }
                Some(2) => {
                    if let Some(target) = self.choose_advanced(request.dry_run)? {
                        return Ok(Some(target));
                    }
                }
                Some(3) if !request.dry_run => {
                    if let Err(error) = crate::wiring_board::foreground::open(&self.location, "") {
                        eprintln!("Auto session: {error}");
                    }
                }
                _ => return Ok(None),
            }
        }
    }

    fn choose_folder(&self) -> io::Result<Option<Target>> {
        let Some(folder) = prompt::folder()? else {
            return Ok(None);
        };
        let path = folder.strip_prefix("~/").map_or_else(
            || PathBuf::from(&folder),
            |path| self.location.home.join(path),
        );
        if !path.is_absolute() {
            eprintln!("⚠ Enter an absolute folder path");
            return Ok(None);
        }
        let path = path.canonicalize().map(|directory| {
            directory
                .ancestors()
                .find(|ancestor| {
                    !self.location.home.starts_with(ancestor) && ancestor.join(".git").exists()
                })
                .unwrap_or(&directory)
                .to_path_buf()
        });
        match path.and_then(|path| native::owned_directory(&path)) {
            Ok(path) => Ok(Some(Target::Fresh(path))),
            Err(error) => {
                eprintln!("⚠ {error}");
                Ok(None)
            }
        }
    }

    fn choose_advanced(&self, dry_run: bool) -> io::Result<Option<Target>> {
        let pickup = crate::adapters::board_host::user_settings(&self.location)
            .as_ref()
            .ok()
            .map(automation::pickup_on);
        let mode = match pickup {
            Some(true) => "On",
            Some(false) => "Off",
            None => "Unknown",
        };
        let rooms = if dry_run {
            Vec::new()
        } else {
            board_launch::rooms()
        };
        let mut rows = vec!["Automation · Checks and sessions".into()];
        if !dry_run {
            rows.insert(0, format!("Automatic Board Pickup · {mode} ›"));
            rows.extend(["Dashboard and Configs".into(), "Setup".into()]);
            rows.extend(rooms.iter().map(|room| room.label.clone()));
        }
        rows.push("Back".into());
        match prompt::choose(&[("Advanced", rows)])? {
            Some(index) if index == usize::from(!dry_run) => {
                if dry_run {
                    automation::Status::read(&self.location).print();
                } else {
                    auto_ui::choose(&self.location)?;
                }
                Ok(None)
            }
            Some(0) if !dry_run => {
                let Some(on) = pickup else {
                    automation::Status::read(&self.location).print();
                    return Ok(None);
                };
                let other = if on { "Off" } else { "On" };
                let choices = vec![format!("{mode} · current"), other.into(), "Back".into()];
                if prompt::choose(&[("Automatic Board Pickup", choices)])? == Some(1) {
                    let location = config::Location {
                        path: &self.location.profile,
                        home: &self.location.home,
                        root: &self.location.root,
                    };
                    usecases::dash::set(
                        &SystemFiles,
                        location,
                        "board.paused",
                        if on { "true" } else { "false" },
                        false,
                    )
                    .map_err(io::Error::other)?;
                    println!("Automatic Board Pickup · {other}");
                    automation::Status::read(&self.location).print();
                }
                Ok(None)
            }
            Some(2) if !dry_run => self.open_command("dash"),
            Some(3) if !dry_run => self.open_command("setup"),
            Some(index) if (4..4 + rooms.len()).contains(&index) => {
                let room = &rooms[index - 4];
                match prompt::choose(&[(
                    &room.tag,
                    vec![
                        "Watch (read-only)".into(),
                        "Take over".into(),
                        "Back".into(),
                    ],
                )])? {
                    Some(action @ 0..=1) => Err(board_launch::attach(room, action == 1)),
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    fn open_command(&self, name: &str) -> io::Result<Option<Target>> {
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command.arg(name);
        Err(native::exec(command))
    }

    fn choose_recent(&self, request: &launch::Request) -> io::Result<Option<sessions::Session>> {
        let mut recent = loading("Reading sessions", || {
            sessions::choices(&self.location.home, !request.dry_run)
        });
        if recent.is_empty() {
            eprintln!("No recent sessions");
            return Ok(None);
        }
        let size = if request.mode == launch::Mode::Pick {
            recent.len()
        } else {
            8
        };
        let mut start = 0;
        loop {
            let end = (start + size).min(recent.len());
            let mut rows = loading("Reading models", || {
                recent[start..end]
                    .iter()
                    .map(|(session, restore)| {
                        let model = session.saved_model().ok().flatten();
                        let mut row = crate::ui::launch::session_row(
                            &session.title,
                            &session.root,
                            &self.location.root,
                            &self.location.home,
                            session.modified,
                            model.as_deref(),
                        );
                        if *restore {
                            row.push_str(" · reconnect");
                        }
                        row
                    })
                    .collect::<Vec<_>>()
            });
            let count = rows.len();
            if end < recent.len() {
                rows.push("Older ›".into());
            }
            if start != 0 {
                rows.push("Newer ‹".into());
            }
            let heading = format!(
                "{RESUME_SESSIONS} · {}–{} of {}",
                start + 1,
                end,
                recent.len()
            );
            match prompt::choose(&[(&heading, rows)])? {
                Some(index) if index < count => {
                    let (selected, restore) = &recent[start + index];
                    if *restore
                        && !sessions::restore_workspace(&self.location.home, selected, || {
                            let count = recent
                                .iter()
                                .filter(|(s, old)| *old && s.root == selected.root)
                                .count();
                            prompt::confirm_restore(&selected.root, count)
                        })?
                    {
                        continue;
                    }
                    return Ok(Some(recent.swap_remove(start + index).0));
                }
                Some(index) if index == count && end < recent.len() => start = end,
                Some(_) => start -= size,
                None => return Ok(None),
            }
        }
    }

    fn resume(&self, selected: sessions::Session) -> io::Result<(PathBuf, native::Handoff)> {
        let model = selected
            .saved_model()?
            .ok_or_else(|| io::Error::other("Session model is unknown; start a new session"))?;
        let receipt = sessions::prepare_resume(&self.location.home, &self.tools.omp, &selected)?;
        Ok((
            selected.root,
            native::Handoff::Resume {
                path: selected.path,
                receipt,
                model,
            },
        ))
    }
}

impl SystemLaunch {
    fn freshness(&self, request: &launch::Request) -> Option<version::Freshness> {
        if self.up_to_date.get() {
            return Some(version::Freshness::ReleaseCurrent);
        }
        if version::is_dev_build()
            && !request.dry_run
            && prompt::terminal()
            && native::setting(&self.initial, &["update", "on_start"]) != Some("off")
            && std::env::var_os("STORM_UPDATE_REEXEC").is_none_or(|flag| flag != "1")
        {
            return Some(launch_update::dev_freshness());
        }
        None
    }

    fn check_native_update(&self, menu: bool) {
        if let Err(error) = self.startup_update(menu) {
            eprintln!("Update skipped: {error}");
        }
    }

    fn startup_update(&self, menu: bool) -> io::Result<()> {
        use usecases::{
            install::Summary,
            update::{self, Intent},
        };
        if version::is_dev_build()
            || !prompt::terminal()
            || std::env::var_os("STORM_UPDATE_REEXEC").is_some_and(|flag| flag == "1")
        {
            return Ok(());
        }
        let mut store =
            release_store::Store::open(self.location.home.clone(), self.location.profile.clone())?;
        let intent = match store.update_mode()? {
            "ask" | "auto" if menu => Intent::StartupAsk,
            "auto" => Intent::StartupAuto,
            "ask" => Intent::StartupAsk,
            _ => return Ok(()),
        };
        if !store.startup_due(native::setting(&self.initial, &["update", "check"]))? {
            return Ok(());
        }
        let (old, after) = match update::apply(&store, intent)? {
            Summary::Current(_) => {
                self.up_to_date.set(true);
                return Ok(());
            }
            Summary::Switch {
                before: Some(old),
                after,
            } => (old, after),
            _ => return Ok(()),
        };
        store.discard_stage();
        if intent != Intent::StartupAsk {
            eprint!("{}", crate::ui::release::versions(Some(&old), &after));
        }
        let mut command = std::process::Command::new(after.path.join("bin/strm"));
        command
            .args(std::env::args_os().skip(1))
            .env("STORM_UPDATE_REEXEC", "1");
        let error = native::exec(command);
        store
            .rollback(&old, &after)
            .map_err(|rollback| io::Error::other(format!("{error}; rollback: {rollback}")))?;
        Err(error)
    }
}

impl LaunchHost for SystemLaunch {
    type Target = Target;

    fn check_update(&self, request: &launch::Request) {
        let shows_menu = matches!(request.mode, launch::Mode::Choose | launch::Mode::Pick)
            && request.name.is_none();
        if !shows_menu && self.tools.is_current_native_binary(&self.location.home) {
            self.check_native_update(false);
        }
    }

    fn select(&self, request: &launch::Request) -> io::Result<Option<Target>> {
        use launch::Mode;
        match &request.mode {
            Mode::Card(number) => {
                board_launch::card_root(&self.location.home, &self.initial, *number)
                    .map(Target::Fresh)
                    .map(Some)
            }
            Mode::Resume(id) => {
                let mut matches = sessions::list(&self.location.home)
                    .into_iter()
                    .filter(|session| session.id == *id);
                let selected = matches.next().ok_or_else(|| io::Error::other("Session ID does not belong to an eligible top-level session; use --pick or --new"))?;
                if matches.next().is_some() {
                    return Err(io::Error::other("Session ID is ambiguous; use --pick"));
                }
                Ok(Some(Target::Resume(Box::new(selected))))
            }
            Mode::New => self.fresh_root().map(Target::Fresh).map(Some),
            Mode::Choose if request.dry_run || request.name.is_some() => {
                self.fresh_root().map(Target::Fresh).map(Some)
            }
            Mode::Choose | Mode::Pick => self.chooser(request),
        }
    }

    fn start(&self, request: &launch::Request, target: Target) -> io::Result<launch::Output> {
        let (root, handoff) = match target {
            Target::Fresh(root) => (root, native::Handoff::Fresh),
            Target::Resume(selected) => loading("Opening session", || self.resume(*selected))?,
        };
        let root = native::owned_directory(&root)?;
        let mut settings = self.settings(&root)?;
        if let launch::Mode::Card(number) = request.mode {
            crate::adapters::board_host::apply_card_models(
                &self.location,
                &mut settings,
                number,
                &self.tools.omp,
            )?;
        }
        let (inputs, warnings) = loading("Preparing OMP", || {
            let inputs = self.tools.inputs(&settings, &self.location.home, &root)?;
            let warnings = self.tools.sign_in_warnings(&self.location.home, &settings);
            Ok::<_, io::Error>((inputs, warnings))
        })?;
        let artifacts = launch_config::artifacts(&settings, &inputs)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let synced = reconcile::run(&SystemFiles, &self.state, artifacts, None)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let command = self.tools.command(
            &root,
            &self.state,
            &settings,
            &self.location.home,
            request,
            &synced,
            &handoff,
        )?;
        for warning in warnings {
            eprintln!("⚠ {warning} · /login");
        }
        if request.dry_run {
            return Ok(launch::Output::success(native::preview(&command)));
        }
        if matches!(handoff, native::Handoff::Fresh) {
            sessions::prepare_fresh(&self.location.home, &root)?;
        }
        if !matches!(request.mode, launch::Mode::Choose | launch::Mode::Pick)
            || request.name.is_some()
        {
            prompt::show_logo()?;
            prompt::show_versions(
                &self.tools,
                handoff.model(request, &settings),
                self.freshness(request),
            )?;
        }
        if request.verbose {
            eprintln!("OMP workspace: {}", root.display());
        }
        if let launch::Mode::Card(number) = request.mode {
            crate::wiring_board::hand_start(&self.location, number)?;
        }
        let folders = notes::configured_folders(&settings)?;
        if folders.is_empty() {
            return Err(native::exec(command));
        }
        let status = native::wait(command)?;
        if let Err(error) = notes::publish(&root, &self.state, &folders) {
            eprintln!("⚠ Notes were not committed and pushed: {error}");
        }
        use std::os::unix::process::ExitStatusExt;
        let status = status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
            .unwrap_or(1)
            .clamp(0, 255) as u8;
        Ok(launch::Output {
            status,
            output: String::new(),
        })
    }
}

impl SystemLaunch {
    fn settings(&self, root: &Path) -> io::Result<Value> {
        config::read(
            &SystemFiles,
            &self.location.profile,
            &self.location.home,
            root,
        )
        .map_err(|error| io::Error::other(error.to_string()))
    }
}

fn desktop_icon(settings: &Value) -> Option<bool> {
    let Value::Mapping(settings) = settings else {
        return None;
    };
    let Some(Value::Mapping(setup)) = settings.get("setup") else {
        return None;
    };
    match setup.get("desktop_icon") {
        Some(Value::Bool(enabled)) => Some(*enabled),
        _ => None,
    }
}
