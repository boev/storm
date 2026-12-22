use std::{ffi::OsString, io};

pub(crate) mod foreground;

use crate::{
    adapters::{
        automation::{self, pickup_on},
        board_github::Gh,
        board_host::{self, Host},
        launch::setting,
        profile,
    },
    core::yaml::Value,
    usecases::{
        board::{Board, PickupDecision},
        board_protocol, ResultView,
    },
};

pub(crate) fn execute(args: &[OsString]) -> ResultView {
    if let [command, number] = args {
        if command == "start" {
            let result = number
                .to_str()
                .and_then(|n| n.trim_start_matches('#').parse::<u32>().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| io::Error::other("Usage: strm board start <n>"))
                .and_then(|n| hand_start(&profile::locate()?, n));
            return match result {
                Ok(()) => ResultView::Report {
                    status: 0,
                    output: "Running\n".into(),
                },
                Err(error) => ResultView::Launch {
                    status: 1,
                    output: format!("BLOCKED: {error}\n"),
                },
            };
        }
    }
    let command = match args {
        [command] => command.to_str(),
        _ => None,
    };
    if !matches!(
        command,
        Some("tick" | "reconcile" | "verify" | "adopt" | "status")
    ) {
        return ResultView::Launch {
            status: 2,
            output: "Usage: strm board {status|verify|adopt|reconcile|tick|start <n>}\n".into(),
        };
    }
    let command = command.unwrap_or_default();
    match run(command) {
        Ok(output) => ResultView::Report { status: 0, output },
        Err(error) if command == "tick" => ResultView::Report {
            status: 1,
            output: format!(
                "BLOCKED: {}\n",
                error.to_string().lines().collect::<Vec<_>>().join(" ")
            ),
        },
        Err(error) => ResultView::Launch {
            status: 1,
            output: format!("BLOCKED: {error}\n"),
        },
    }
}

fn run(command: &str) -> io::Result<String> {
    let location = profile::locate()?;
    let started = std::time::SystemTime::now();
    let settings = board_host::user_settings(&location);
    let mut decided = false;
    let save = |repo, decision| {
        if automation::record(&location.home, started, repo, decision).is_err() {
            eprintln!("Pickup history could not be saved.");
        }
    };
    let settings = settings.inspect_err(|_| {
        if command == "tick" {
            save(None, PickupDecision::Failed);
        }
    })?;
    let repo = setting(&settings, &["board", "repo"]);
    let result = dispatch(command, &location, &settings, |decision| {
        decided = true;
        save(repo, decision);
    });
    if command == "tick" && !decided {
        save(repo, PickupDecision::Failed);
    }
    result
}

fn dispatch(
    command: &str,
    location: &profile::Location,
    settings: &Value,
    decide: impl FnOnce(PickupDecision),
) -> io::Result<String> {
    let paused = !pickup_on(settings);
    if command == "tick" && paused {
        decide(PickupDecision::Paused);
        return Ok("Board pickup paused; no card claimed.\n".into());
    }
    let Some(repo) = setting(settings, &["board", "repo"]) else {
        if command == "status" {
            return Ok("Board: disconnected\n".into());
        }
        return Err(io::Error::other(
            "No board configured; join it in strm setup",
        ));
    };
    let project = setting(settings, &["board", "project"])
        .ok_or_else(|| io::Error::other("No board project configured"))?;
    let board = connected(&location.home, settings, repo, project)?;
    match command {
        "tick" => Ok(format!(
            "{}\n",
            board
                .tick(
                    &Host::new(location, settings, &board.policy, &board.context.repo),
                    decide
                )?
                .replace(['\r', '\n'], " ")
        )),
        "reconcile" => Ok(lines(board.reconcile(&Host::new(
            location,
            settings,
            &board.policy,
            &board.context.repo,
        ))?)),
        "adopt" | "verify" => {
            if command == "adopt" {
                board.adopt()?;
            } else {
                board.verify()?;
            }
            Ok("PASS: board matches its contract\n".into())
        }
        "status" => {
            board.verify()?;
            Ok(format!(
                "Board: {} · {}\nState: {}\n{}{}",
                board.context.repo,
                project,
                if paused { "paused" } else { "ready for ticks" },
                automation::Status::read(location).text(),
                lines(board.active()?)
            ))
        }
        _ => Err(io::Error::other("Unknown board command")),
    }
}

pub(crate) fn connected(
    home: &std::path::Path,
    settings: &Value,
    repo: &str,
    project: &str,
) -> io::Result<Board<'static>> {
    let policy = board_host::policy(home, settings)?;
    let context = board_protocol::context(&Gh, repo, project)?;
    Ok(Board {
        remote: &Gh,
        context,
        policy,
    })
}

pub(crate) fn hand_start(location: &profile::Location, number: u32) -> io::Result<()> {
    let settings = board_host::user_settings(location)?;
    let repo = setting(&settings, &["board", "repo"])
        .ok_or_else(|| io::Error::other("No board repo configured"))?;
    let project = setting(&settings, &["board", "project"])
        .ok_or_else(|| io::Error::other("No board project configured"))?;
    let board = connected(&location.home, &settings, repo, project)?;
    let host = Host::new(location, &settings, &board.policy, &board.context.repo);
    board.hand_start(&host, number)
}

fn lines(values: Vec<String>) -> String {
    if values.is_empty() {
        String::new()
    } else {
        values.join("\n") + "\n"
    }
}
