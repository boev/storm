use std::{ffi::OsString, io, path::PathBuf};

use crate::{
    adapters::{profile, skills::Store},
    core::{
        config_format::flow,
        setup::{object, string},
        yaml::Value,
    },
    ports::SkillHost,
    ui::skills as skill_ui,
    usecases::{
        skills::{self, Intake},
        ResultView,
    },
};

pub(crate) fn execute(args: &[OsString]) -> ResultView {
    match run(args) {
        Ok(output) => ResultView::Report { status: 0, output },
        Err(error) => ResultView::Launch {
            status: 1,
            output: if args.first().is_some_and(|arg| arg == "add") {
                skill_ui::rejected(&error)
            } else {
                format!("⚠ {error}\n")
            },
        },
    }
}

fn run(args: &[OsString]) -> io::Result<String> {
    let home = profile::locate()?.home;
    let store = Store::new(&home)?;
    let args: Vec<_> = args
        .iter()
        .map(|arg| {
            arg.to_str()
                .ok_or_else(|| io::Error::other("Invalid skill argument"))
        })
        .collect::<io::Result<_>>()?;
    match args.as_slice() {
        [] => Ok(store.list()?.into_iter().map(|(name,_)| format!("{name}\n")).collect()),
        ["--json"] => {
            let rows = store.list()?.into_iter().map(|(name,path)| object([("name",string(name)),("source",string("yours")),("path",string(path.to_string_lossy()))])).collect();
            Ok(format!("{}\n",flow(&Value::Sequence(rows),true)))
        }
        ["--help" | "-h"] => Ok("Usage: strm skills [--json] | skills available [--json] | skills connect URL [--replace] | skills disconnect | skills add SOURCE [--yes] [--replace] | skills remove NAME|collection:NAME|skill:NAME|skill:COLLECTION/NAME\n".into()),
        ["connect", address, flags @ ..] if flags.iter().all(|flag| *flag == "--replace") => {
            let key = read_key()?;
            store.connect(address, key.as_deref(), flags.contains(&"--replace"))?;
            Ok("Connected to skills server\n".into())
        }
        ["disconnect"] => { store.disconnect()?; Ok("Disconnected from skills server\n".into()) }
        ["available"] => {
            let rows = store.available()?;
            Ok(rows.iter().map(|s| format!("{} {} {} {}\n", s.name, safe_text(&s.version), s.access, safe_text(&s.description))).collect())
        }
        ["available", "--json"] => {
            let rows = store.available()?;
            let value = rows.iter().map(|s| object([("name",string(&s.name)),("version",string(safe_text(&s.version))),("access",string(&s.access)),("description",string(safe_text(&s.description)))])).collect();
            Ok(format!("{}\n", flow(&Value::Sequence(value), true)))
        }
        ["remove", name] => { skills::remove(&Host(store), name)?; Ok(format!("Removed {name}\n")) }
        ["add", source, flags @ ..] if flags.iter().all(|flag| matches!(*flag,"--yes"|"--replace")) => {
            let path = skills::add(&Host(store), source, flags.contains(&"--yes"), flags.contains(&"--replace"))?;
            Ok(format!("Saved to {}\n",path.display()))
        }
        _ => Err(io::Error::other("Use strm skills --help")),
    }
}

fn safe_text(input: &str) -> String {
    input.chars().filter(|c| !skills::hidden(*c)).collect()
}

fn read_key() -> io::Result<Option<String>> {
    use std::io::{IsTerminal, Write};
    if !io::stdin().is_terminal() {
        let mut line = String::new();
        // An empty line means free skills only. No input at all must not drop a saved key.
        if io::stdin().read_line(&mut line)? == 0 {
            return Err(io::Error::other(
                "Enter the API key or an empty line; nothing saved",
            ));
        }
        let key = line.trim_end_matches(['\r', '\n']).to_owned();
        return Ok((!key.is_empty()).then_some(key));
    }
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")?;
    write!(tty, "API key (blank for free skills): ")?;
    tty.flush()?;
    // Ctrl+C arrives as a character here; as a signal it would leave the terminal without echo.
    use rustix::termios::{tcgetattr, tcsetattr, LocalModes, OptionalActions};
    let old = tcgetattr(&tty)?;
    let mut hidden = old.clone();
    hidden
        .local_modes
        .remove(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG);
    tcsetattr(&tty, OptionalActions::Now, &hidden)?;
    let key = read_hidden(&mut tty);
    let restored = tcsetattr(&tty, OptionalActions::Now, &old);
    writeln!(tty)?;
    restored?;
    let key = key?;
    Ok((!key.is_empty()).then_some(key))
}

fn read_hidden(input: &mut impl io::Read) -> io::Result<String> {
    let mut key = Vec::new();
    let mut byte = [0];
    loop {
        if input.read(&mut byte)? == 0 {
            return Err(io::Error::other("Nothing saved"));
        }
        match byte[0] {
            b'\r' | b'\n' => break,
            3 | 4 | 27 => return Err(io::Error::other("Nothing saved")),
            8 | 127 => {
                key.pop();
            }
            byte if key.len() < 256 => key.push(byte),
            _ => {}
        }
    }
    String::from_utf8(key).map_err(|_| io::Error::other("Invalid API key"))
}

struct Host(Store);

impl SkillHost for Host {
    fn stage(&self, source: &str) -> io::Result<Intake> {
        self.0.stage(source)
    }
    fn review(&self, review: &skills::Review<'_>, yes: bool) -> io::Result<bool> {
        skill_ui::review(review, yes)
    }
    fn save(&self, intake: &Intake, replace: bool) -> io::Result<PathBuf> {
        self.0.save(intake, replace)
    }
    fn remove(&self, name: &str) -> io::Result<()> {
        self.0.remove(name)
    }
}
