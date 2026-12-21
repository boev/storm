use std::io;

use crate::ports::LaunchHost;

pub(crate) const USAGE: &str = "usage: strm ai [--new | --pick | --resume ID] [--model MODEL] [--dry-run] [--verbose] [--name NAME] [N]\n";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub(crate) mode: Mode,
    pub(crate) model: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) dry_run: bool,
    pub(crate) verbose: bool,
}

pub(crate) struct Output {
    pub(crate) status: u8,
    pub(crate) output: String,
}

impl Output {
    pub(crate) fn success(output: String) -> Self {
        Self { status: 0, output }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Choose,
    New,
    Pick,
    Resume(String),
    Card(u32),
}

impl Request {
    pub fn parse(args: &[&str]) -> Option<Self> {
        let mut request = Self::default();
        let mut args = args.iter().copied();
        while let Some(arg) = args.next() {
            match arg {
                "--new" if request.mode == Mode::Choose => request.mode = Mode::New,
                "--pick" if request.mode == Mode::Choose => request.mode = Mode::Pick,
                "--resume" if request.mode == Mode::Choose => {
                    request.mode = Mode::Resume(clean(args.next()?)?);
                }
                "--model" => request.model = Some(clean(args.next()?)?),
                "--name" => request.name = Some(clean(args.next()?)?),
                "--dry-run" => request.dry_run = true,
                "--verbose" => request.verbose = true,
                _ if matches!(request.mode, Mode::Choose | Mode::New) => {
                    let number = arg.strip_prefix('#').unwrap_or(arg);
                    if number.is_empty() || !number.bytes().all(|c| c.is_ascii_digit()) {
                        return None;
                    }
                    let number = number.parse().ok().filter(|value| *value > 0)?;
                    request.mode = Mode::Card(number);
                }
                _ => return None,
            }
        }
        if request.name.is_some() && matches!(request.mode, Mode::Pick | Mode::Resume(_)) {
            return None;
        }
        Some(request)
    }
}

fn clean(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && !value.starts_with('-') && !value.chars().any(char::is_control))
        .then(|| value.to_owned())
}

pub(crate) fn run(host: &impl LaunchHost, request: &Request) -> io::Result<Output> {
    if !request.dry_run {
        host.check_update(request);
    }
    let Some(target) = host.select(request)? else {
        return Ok(Output::success(String::new()));
    };
    host.start(request, target)
}
