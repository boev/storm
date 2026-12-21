use std::{
    ffi::OsString,
    io::{self, IsTerminal},
};

use crate::{
    adapters::{files::SystemFiles, packs::Store, profile},
    core::{pack, yaml::Value},
    ui::setup::confirm,
    usecases::{self, packs::Checked, ResultView},
};

const USAGE: &str = "Usage: strm pack add SOURCE [--yes] | pack list | pack remove NAME\n";

pub(crate) fn execute(args: &[OsString]) -> ResultView {
    match run(args) {
        Ok(output) => ResultView::Report { status: 0, output },
        Err(error) => ResultView::Launch {
            status: 1,
            output: format!("BLOCKED: {error}\n"),
        },
    }
}

fn run(args: &[OsString]) -> io::Result<String> {
    let args = args
        .iter()
        .map(|arg| {
            arg.to_str()
                .ok_or_else(|| io::Error::other("Invalid pack argument"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let location = profile::locate()?;
    let store = Store::new(&location.home);
    match args.as_slice() {
        [] | ["--help" | "-h"] => Ok(USAGE.into()),
        ["list"] => list(&store, &location),
        ["remove", name] => remove(&store, &location, name),
        ["add", source, flags @ ..] if flags.iter().all(|flag| *flag == "--yes") => {
            add(&store, &location, source, flags.contains(&"--yes"))
        }
        _ => Err(io::Error::other("Use strm pack --help")),
    }
}

fn add(store: &Store, location: &profile::Location, source: &str, yes: bool) -> io::Result<String> {
    let (checked, install) = store.stage_source(source)?;
    if active_packs(location)?
        .iter()
        .any(|name| name == &checked.name)
    {
        return Err(io::Error::other("That pack is already active"));
    }
    preview(&checked)?;
    if !yes
        && !(io::stdin().is_terminal() && confirm("Save and activate this checked pack?", false)?)
    {
        return Err(io::Error::other("Pack add not confirmed"));
    }
    let _lock = store.lock()?;
    let mut active = active_packs(location)?;
    if active.iter().any(|name| name == &checked.name) {
        return Err(io::Error::other("That pack is already active"));
    }
    let expected = active.clone();
    if install {
        store.save(&checked)?;
    } else {
        let (current, needs_install) = store.stage_source(source)?;
        if needs_install || current != checked {
            return Err(io::Error::other(
                "Saved pack changed after review; re-run pack add",
            ));
        }
    }
    active.push(checked.name.clone());
    active.sort();
    save_active_packs(location, &expected, &active)
        .map_err(|error| io::Error::other(format!("{error}; check pack list before retrying")))?;
    Ok(format!("Added {} {}\n", checked.name, checked.version))
}

fn list(store: &Store, location: &profile::Location) -> io::Result<String> {
    let _lock = store.lock()?;
    let active = active_packs(location)?;
    let packs = store.list()?;
    for name in &active {
        if !packs.iter().any(|pack| &pack.name == name) {
            return Err(io::Error::other("An active pack is unavailable"));
        }
    }
    let mut output = String::new();
    for item in packs {
        let status = if active.iter().any(|name| name == &item.name) {
            "active"
        } else {
            "inactive"
        };
        let kind = if item.built_in { "builtin" } else { "stored" };
        output.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            item.name, item.version, kind, status
        ));
    }
    Ok(output)
}

fn remove(store: &Store, location: &profile::Location, name: &str) -> io::Result<String> {
    if !pack::name(name) {
        return Err(io::Error::other("Invalid pack name"));
    }
    let _lock = store.lock()?;
    let mut active = active_packs(location)?;
    let expected = active.clone();
    let was_active = active.iter().any(|item| item == name);
    active.retain(|item| item != name);
    let stored = name != "board" && store.check_removal(name)?;
    if !was_active && name != "board" && !stored {
        return Err(io::Error::other("That pack is not installed"));
    }
    if was_active {
        save_active_packs(location, &expected, &active)?;
    }
    if stored {
        store.remove(name)?;
    }
    Ok(format!("Removed {name}\n"))
}

fn active_packs(location: &profile::Location) -> io::Result<Vec<String>> {
    let settings = usecases::config::read(
        &SystemFiles,
        &location.profile,
        &location.home,
        std::path::Path::new(""),
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let Value::Mapping(settings) = settings else {
        return Err(io::Error::other("Storm profile must be a mapping"));
    };
    match settings.get("packs") {
        None => Ok(Vec::new()),
        Some(Value::Sequence(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(name) if pack::name(name) => Ok(name.clone()),
                _ => Err(io::Error::other(
                    "Storm profile contains an invalid pack name",
                )),
            })
            .collect(),
        Some(_) => Err(io::Error::other("Storm profile packs must be a list")),
    }
}

fn save_active_packs(
    location: &profile::Location,
    expected: &[String],
    names: &[String],
) -> io::Result<()> {
    usecases::packs::update_activation(
        &SystemFiles,
        usecases::config::Location {
            path: &location.profile,
            home: &location.home,
            root: std::path::Path::new(""),
        },
        expected,
        names,
    )
}

fn preview(pack: &Checked) -> io::Result<()> {
    eprintln!(
        "Pack: {} {}{}",
        pack.name,
        pack.version,
        if pack.built_in { " (built-in)" } else { "" }
    );
    for file in &pack.files {
        let extension = file
            .path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        let script_like = file.contents.starts_with(b"#!")
            || matches!(
                extension.to_ascii_lowercase().as_str(),
                "sh" | "bash"
                    | "zsh"
                    | "py"
                    | "js"
                    | "jsx"
                    | "ts"
                    | "tsx"
                    | "rb"
                    | "pl"
                    | "php"
                    | "rs"
                    | "go"
                    | "c"
                    | "cc"
                    | "cpp"
                    | "java"
                    | "swift"
                    | "lua"
                    | "bat"
                    | "ps1"
            );
        let label = if script_like {
            " (script-like; not executed)"
        } else {
            ""
        };
        eprintln!("  {}{label}", file.path.display());
        if extension.eq_ignore_ascii_case("md") {
            if let Ok(contents) = std::str::from_utf8(&file.contents) {
                let visible: String = contents
                    .chars()
                    .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
                    .collect();
                eprintln!("{visible}");
            }
        }
    }
    Ok(())
}
