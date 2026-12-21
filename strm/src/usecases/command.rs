use std::fmt;

use crate::core::{commands::public_commands, version::display_version};

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Version,
    Help,
    Launch(super::launch::Request),
    LaunchHelp,
    LaunchUsage,
    VerifyResume,
    AutoSession(String),
    Dictate,
    DictateDecode,
    Install {
        archive: Option<super::install::Archive>,
        system_deps: bool,
    },
    Update,
    UpdateCheck,
    UpdateBeforeClaim,
    Uninstall,
    InstallUsage,
    Setup(crate::core::setup::Request),
    Skills(Vec<std::ffi::OsString>),
    Pack(Vec<std::ffi::OsString>),
    Dash(Vec<std::ffi::OsString>),
    Brain(Option<String>),
    BoardLint(Option<u32>),
    Board(Vec<std::ffi::OsString>),
    Settings(SettingsCommand),
    ConfigUsage,
    Unknown(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SettingsCommand {
    Show {
        json: bool,
    },
    Change {
        mutation: super::config::Mutation,
        json: bool,
    },
    Reconcile {
        installed: bool,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum CliError {
    UnknownCommand(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCommand(name) => {
                let mut choices = String::new();
                for (index, (command, _)) in public_commands().iter().enumerate() {
                    if index > 0 {
                        choices.push_str(", ");
                    }
                    choices.push('\'');
                    choices.push_str(command);
                    choices.push('\'');
                }
                write!(
                    formatter,
                    "invalid choice: {} (choose from {})",
                    quote_argument(name),
                    choices
                )
            }
        }
    }
}

fn quote_argument(argument: &str) -> String {
    let mut quoted = String::from("'");
    for character in argument.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '\'' => quoted.push_str("\\'"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            other => quoted.push(other),
        }
    }
    quoted.push('\'');
    quoted
}

#[derive(Debug)]
pub enum ResultView {
    Version(String),
    Help,
    Failure(CliError),
    Settings(crate::core::yaml::Value, bool),
    ConfigValue(crate::core::yaml::Value, bool),
    Reconciled(super::reconcile::Outcome),
    ReconcileFailure(String),
    ConfigFailure(super::config::ReadError),
    ConfigUsage,
    Report { status: u8, output: String },
    Launch { status: u8, output: String },
}

pub fn run(
    command: Command,
    version: &str,
    build: &str,
    settings: impl FnOnce(SettingsCommand) -> ResultView,
    launch: impl FnOnce(Command) -> ResultView,
    lifecycle: impl FnOnce(Command) -> ResultView,
) -> ResultView {
    match command {
        Command::Version => ResultView::Version(display_version(version, build)),
        Command::Help => ResultView::Help,
        command @ (Command::Launch(_)
        | Command::LaunchHelp
        | Command::LaunchUsage
        | Command::VerifyResume
        | Command::AutoSession(_)
        | Command::Dictate
        | Command::DictateDecode) => launch(command),
        command @ (Command::Install { .. }
        | Command::Update
        | Command::UpdateCheck
        | Command::UpdateBeforeClaim
        | Command::Uninstall
        | Command::InstallUsage
        | Command::Setup(_)
        | Command::Skills(_)
        | Command::Pack(_)
        | Command::Dash(_)
        | Command::Brain(_)
        | Command::BoardLint(_)
        | Command::Board(_)) => lifecycle(command),
        Command::Settings(command) => settings(command),
        Command::ConfigUsage => ResultView::ConfigUsage,
        Command::Unknown(name) => ResultView::Failure(CliError::UnknownCommand(name)),
    }
}
