use super::files::SystemFiles;
use crate::core::yaml::Value;
use sha2::{Digest, Sha256};
use std::{
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

pub(crate) fn configured_folders(settings: &Value) -> io::Result<Vec<String>> {
    let Value::Mapping(settings) = settings else {
        return Err(io::Error::other("Storm settings are not a mapping"));
    };
    match settings.get("note_folders") {
        None => Ok(Vec::new()),
        Some(Value::Sequence(values)) => values
            .iter()
            .map(|value| match value {
                Value::String(path) => Ok(path.clone()),
                _ => Err(io::Error::other("Invalid note folder setting")),
            })
            .collect(),
        Some(_) => Err(io::Error::other("Invalid note folder setting")),
    }
}

pub(crate) fn publish(root: &Path, state: &Path, folders: &[String]) -> io::Result<()> {
    let output = git(root, &["rev-parse".into(), "--show-toplevel".into()])?;
    let top = std::str::from_utf8(&output.stdout)
        .map_err(|error| io::Error::other(error.to_string()))?
        .trim();
    if top.is_empty() {
        return Err(io::Error::other("Git repository root is empty"));
    }
    let repo = PathBuf::from(top).canonicalize()?;
    let digest = Sha256::digest(repo.as_os_str().as_bytes());
    let _lock = SystemFiles::blocking_lock(&state.join(format!(".notes-{digest:x}.lock")))?;
    let paths = folders
        .iter()
        .map(|path| format!(":(top,literal){path}"))
        .collect::<Vec<_>>();
    if !changed(&repo, &paths)? {
        return Ok(());
    }
    git(
        &repo,
        &[
            "-c".into(),
            "rebase.autoStash=true".into(),
            "pull".into(),
            "--rebase".into(),
        ],
    )?;
    if !changed(&repo, &paths)? {
        return Ok(());
    }
    let mut add = vec!["add".into(), "-A".into(), "--".into()];
    add.extend(paths.iter().cloned());
    git(&repo, &add)?;
    let date = Command::new("date")
        .args(["+%F"])
        .env("LC_ALL", "C")
        .output()?;
    if !date.status.success() {
        return Err(io::Error::other(
            "Could not determine the notes commit date",
        ));
    }
    let date = String::from_utf8_lossy(&date.stdout).trim().to_owned();
    if date.is_empty() {
        return Err(io::Error::other(
            "Could not determine the notes commit date",
        ));
    }
    let mut commit = vec![
        "commit".into(),
        "--only".into(),
        "-m".into(),
        format!("notes: {date}"),
        "--".into(),
    ];
    commit.extend(paths);
    git(&repo, &commit)?;
    git(&repo, &["push".into()])?;
    eprintln!("Committed and pushed notes: notes: {date}");
    Ok(())
}

fn changed(repo: &Path, paths: &[String]) -> io::Result<bool> {
    let mut args = ["status", "--porcelain", "--untracked-files=all", "--"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    args.extend(paths.iter().cloned());
    Ok(!git(repo, &args)?.stdout.is_empty())
}

fn git(repo: &Path, args: &[String]) -> io::Result<Output> {
    let mut command = Command::new("git");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_PREFIX",
    ] {
        command.env_remove(key);
    }
    let output = command
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(format!(
            "git {} failed: {}",
            args.first().map(String::as_str).unwrap_or("command"),
            reason.trim()
        )));
    }
    Ok(output)
}
