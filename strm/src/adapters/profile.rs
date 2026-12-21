use std::{
    env, io,
    path::{Path, PathBuf},
};

use crate::core::reconcile::Shell;

pub struct Location {
    pub profile: PathBuf,
    pub home: PathBuf,
    pub root: PathBuf,
}

pub fn locate() -> io::Result<Location> {
    let home =
        env::home_dir().ok_or_else(|| io::Error::other("cannot locate your home directory"))?;
    let config = xdg(&home, "XDG_CONFIG_HOME", ".config");
    let directory = env::current_dir()?.canonicalize()?;
    let root = directory
        .ancestors()
        .find(|ancestor| !home.starts_with(ancestor) && ancestor.join(".git").exists())
        .unwrap_or(&directory)
        .to_path_buf();
    Ok(Location {
        profile: config.join("storm/storm.yml"),
        home,
        root,
    })
}

pub(crate) fn state(home: &Path) -> PathBuf {
    xdg(home, "XDG_STATE_HOME", ".local/state").join("storm")
}

pub(super) fn data(home: &Path) -> PathBuf {
    let root = xdg(home, "XDG_DATA_HOME", ".local/share");
    root.canonicalize().unwrap_or(root)
}

pub(crate) fn install_lock(home: &Path) -> PathBuf {
    data(home).join("storm/.install.lock")
}

pub(crate) fn shell(home: &Path) -> Shell {
    let config = xdg(home, "XDG_CONFIG_HOME", ".config");
    let name = if fish_ancestor() {
        "fish".into()
    } else {
        let value = env::var_os("SHELL").unwrap_or_else(|| "/bin/bash".into());
        Path::new(&value)
            .file_name()
            .unwrap_or(&value)
            .to_string_lossy()
            .into_owned()
    };
    Shell {
        name,
        fish: config.join("fish/conf.d/strm.fish"),
        home: home.into(),
    }
}

pub(super) fn xdg(home: &Path, key: &str, fallback: &str) -> PathBuf {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(fallback))
}

#[cfg(target_os = "linux")]
fn fish_ancestor() -> bool {
    let mut pid = rustix::process::getppid().map_or(0, |pid| pid.as_raw_pid());
    for _ in 0..8 {
        if pid <= 1 {
            break;
        }
        let Ok(line) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            break;
        };
        let Some((name, tail)) = line.rsplit_once(") ") else {
            break;
        };
        if name
            .split_once(" (")
            .is_some_and(|(_, name)| name == "fish")
        {
            return true;
        }
        let Some(parent) = tail
            .split_whitespace()
            .nth(1)
            .and_then(|part| part.parse().ok())
        else {
            break;
        };
        pid = parent;
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn fish_ancestor() -> bool {
    false
}
