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
        ["--help" | "-h"] => Ok("Usage: strm skills [--json] | skills add SOURCE [--yes] [--replace] | skills remove NAME|collection:NAME|skill:NAME|skill:COLLECTION/NAME\n".into()),
        ["remove", name] => { skills::remove(&Host(store), name)?; Ok(format!("Removed {name}\n")) }
        ["add", source, flags @ ..] if flags.iter().all(|flag| matches!(*flag,"--yes"|"--replace")) => {
            let path = skills::add(&Host(store), source, flags.contains(&"--yes"), flags.contains(&"--replace"))?;
            Ok(format!("Saved to {}\n",path.display()))
        }
        _ => Err(io::Error::other("Use strm skills --help")),
    }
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
