mod config;
pub(crate) mod launch;
pub(crate) mod pulse;
pub(crate) mod release;
pub(crate) mod setup;
pub(crate) mod skills;

use crate::core::commands::public_commands;
use crate::usecases::ResultView;

#[derive(Debug, PartialEq, Eq)]
pub struct Rendered {
    pub status: u8,
    pub stdout: String,
    pub stderr: String,
}

pub fn render(result: ResultView) -> Rendered {
    match result {
        ResultView::Version(version) => Rendered {
            status: 0,
            stdout: format!("{version}\n"),
            stderr: String::new(),
        },
        ResultView::Help => Rendered {
            status: 0,
            stdout: help(),
            stderr: String::new(),
        },
        ResultView::Settings(value, json) => Rendered {
            status: 0,
            stdout: config::settings(&value, json),
            stderr: String::new(),
        },
        ResultView::ConfigValue(value, json) => Rendered {
            status: 0,
            stdout: config::value(&value, json),
            stderr: String::new(),
        },
        ResultView::Reconciled(outcome) => {
            let mut stderr = String::new();
            if !outcome.changed.is_empty() {
                stderr.push_str(&format!(
                    "INFO Synced: {}\n",
                    outcome.changed.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
            for (target, message) in outcome.issues {
                stderr.push_str(&format!("WARN {target}: {message}\n"));
            }
            Rendered {
                status: 0,
                stdout: String::new(),
                stderr,
            }
        }
        ResultView::ReconcileFailure(message) => Rendered {
            status: 1,
            stdout: String::new(),
            stderr: format!("⚠ {message}\n"),
        },
        ResultView::ConfigFailure(error) => Rendered {
            status: 1,
            stdout: String::new(),
            stderr: format!("⚠ {error}\n"),
        },
        ResultView::ConfigUsage => Rendered {
            status: 2,
            stdout: String::new(),
            stderr:
                "usage: strm config [--json] [{set KEY VALUE, unset KEY, edit}] [--workspace]\n"
                    .into(),
        },
        ResultView::Report { status, output } => Rendered {
            status,
            stdout: output,
            stderr: String::new(),
        },
        ResultView::Launch { status, output } => {
            let (stdout, stderr) = if status == 0 {
                (output, String::new())
            } else {
                (String::new(), output)
            };
            Rendered {
                status,
                stdout,
                stderr,
            }
        }
        ResultView::Failure(error) => Rendered {
            status: 2,
            stdout: String::new(),
            stderr: format!("⚠ argument command: {error}\nRun strm --help for usage.\n"),
        },
    }
}

fn help() -> String {
    let mut output =
        String::from("usage: strm [--version] <command> ...\n\npositional arguments:\n  command\n");
    for (command, description) in public_commands() {
        output.push_str("    ");
        output.push_str(command);
        output.push_str(&" ".repeat(11 - command.len()));
        output.push_str(description);
        output.push('\n');
    }
    output.push_str("\noptions:\n  -h, --help   Show this help message and exit\n  --version    Show the installed version\n");
    output
}
