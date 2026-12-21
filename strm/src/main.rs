use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;
use strm::ui;
use strm::usecases::{config::Mutation, Command, SettingsCommand};

fn parse(arguments: Vec<OsString>) -> Command {
    match arguments.as_slice() {
        [argument] if argument == "--version" => Command::Version,
        [argument] if argument == "--help" || argument == "-h" => Command::Help,
        [command, rest @ ..] if command == "ai" => parse_launch(rest),
        [command, rest @ ..] if command == "skills" => Command::Skills(rest.to_vec()),
        [command, rest @ ..] if command == "pack" => Command::Pack(rest.to_vec()),
        [command, rest @ ..] if command == "dash" => Command::Dash(rest.to_vec()),
        [command, rest @ ..] if command == "brain" => Command::Brain(match rest {
            [verb, text] if verb == "ask" => text
                .to_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= 512)
                .map(str::to_owned),
            _ => None,
        }),
        [command, lint, number] if command == "board" && lint == "lint" => {
            let number = number
                .to_str()
                .and_then(|value| value.trim_start_matches('#').parse::<u32>().ok())
                .filter(|number| *number > 0);
            Command::BoardLint(number)
        }
        [command, lint, ..] if command == "board" && lint == "lint" => Command::BoardLint(None),
        [command, rest @ ..] if command == "board" => Command::Board(rest.to_vec()),
        [command, rest @ ..] if command == "setup" => {
            Command::Setup(strm::core::setup::parse(rest))
        }
        [command, rest @ ..] if command == "doctor" || command == "models" => {
            use strm::core::setup::Request;
            let json = match rest {
                [] => false,
                [flag] if flag == "--json" => true,
                _ => return Command::Setup(Request::Usage),
            };
            Command::Setup(if command == "doctor" {
                Request::Doctor { json }
            } else {
                Request::Models { json }
            })
        }
        [command] if command == "__verify-resume" => Command::VerifyResume,
        [command, focus] if command == "__auto" => {
            Command::AutoSession(focus.to_string_lossy().into_owned())
        }
        [command, flag] if command == "__dictate" && flag == "--voice-chat" => Command::Dictate,
        [command] if command == "--internal-dictate-decode" => Command::DictateDecode,
        [command, rest @ ..] if command == "install" => install_args(rest, None),
        [command, rest @ ..] if command == "__install-archive" => match rest {
            [version, sha, path, flags @ ..] => match (version.to_str(), sha.to_str()) {
                (Some(version), Some(sha256)) => install_args(
                    flags,
                    Some(strm::usecases::install::Archive {
                        version: version.into(),
                        sha256: sha256.into(),
                        path: path.into(),
                    }),
                ),
                _ => Command::InstallUsage,
            },
            _ => Command::InstallUsage,
        },
        [command] if command == "update" => Command::Update,
        [command, flag] if command == "update" && flag == "--check" => Command::UpdateCheck,
        [command] if command == "uninstall" => Command::Uninstall,
        [command] if command == "__update-before-claim" => Command::UpdateBeforeClaim,
        [command, rest @ ..] if command == "config" => parse_config(rest, false),
        [flag, command, rest @ ..] if flag == "--json" && command == "config" => {
            parse_config(rest, true)
        }
        [command] if command == "__reconcile" => {
            Command::Settings(SettingsCommand::Reconcile { installed: false })
        }
        [command, flag] if command == "__reconcile" && flag == "--installed" => {
            Command::Settings(SettingsCommand::Reconcile { installed: true })
        }
        [] => Command::Launch(Default::default()),
        [argument, ..] => Command::Unknown(argument.to_string_lossy().into_owned()),
    }
}

fn install_args(args: &[OsString], archive: Option<strm::usecases::install::Archive>) -> Command {
    if args
        .iter()
        .all(|arg| matches!(arg.to_str(), Some("--yes" | "--no-setup" | "--system-deps")))
    {
        Command::Install {
            archive,
            system_deps: args.iter().any(|arg| arg == "--system-deps"),
        }
    } else {
        Command::InstallUsage
    }
}

fn parse_launch(args: &[OsString]) -> Command {
    let Some(args) = args
        .iter()
        .map(|arg| arg.to_str())
        .collect::<Option<Vec<_>>>()
    else {
        return Command::LaunchUsage;
    };
    if matches!(args.as_slice(), ["--help"] | ["-h"]) {
        return Command::LaunchHelp;
    }
    strm::usecases::launch::Request::parse(&args).map_or(Command::LaunchUsage, Command::Launch)
}

fn parse_config(args: &[OsString], mut json: bool) -> Command {
    let mut workspace = false;
    let mut positional = Vec::new();
    let mut literal = false;
    for arg in args {
        match (literal, arg.to_str()) {
            (false, Some("--json")) => json = true,
            (false, Some("--workspace")) => workspace = true,
            (false, Some("--")) => literal = true,
            (_, Some(text)) => positional.push(text),
            (_, None) => return Command::ConfigUsage,
        }
    }
    let mutation = match positional.as_slice() {
        [] if !workspace => return Command::Settings(SettingsCommand::Show { json }),
        ["set", key, value] => Mutation::Set {
            key: (*key).into(),
            value: (*value).into(),
            workspace,
        },
        ["unset", key] => Mutation::Unset {
            key: (*key).into(),
            workspace,
        },
        ["edit"] => Mutation::Edit { workspace },
        _ => return Command::ConfigUsage,
    };
    Command::Settings(SettingsCommand::Change { mutation, json })
}

fn main() -> ExitCode {
    let command = parse(env::args_os().skip(1).collect());
    let result = strm::wiring::execute(command);
    let rendered = ui::render(result);
    let stdout_result = io::stdout().lock().write_all(rendered.stdout.as_bytes());
    let stderr_result = io::stderr().lock().write_all(rendered.stderr.as_bytes());
    if stdout_result.is_err() || stderr_result.is_err() {
        return ExitCode::from(1);
    }
    ExitCode::from(rendered.status)
}
