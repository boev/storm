use super::files::SystemFiles;
use crate::core::yaml::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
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
    // Never touch a checkout that is mid-rebase: a commit there lands on no branch.
    git(
        &repo,
        &["symbolic-ref".into(), "--quiet".into(), "HEAD".into()],
    )
    .map_err(|_| io::Error::other("no branch is checked out; finish any rebase first"))?;
    // Folders are a user-wide setting, so a repository may lack some of them.
    let mut paths = Vec::new();
    for folder in folders {
        let path = format!(":(top,literal){folder}");
        if changed(&repo, &path)? {
            paths.push(path);
        }
    }
    let committed = !paths.is_empty();
    if committed {
        commit(&repo, paths)?;
    }
    if commits(&repo, &[])?.is_empty() {
        return Ok(());
    }
    // Compare with the remote as it is now: commits removed there must not come back.
    git(&repo, &["fetch".into()]).map_err(unpushed)?;
    let outgoing = commits(&repo, &[])?;
    // Judge commits by the files they touch, not by their subjects.
    let inside: Vec<_> = folders
        .iter()
        .map(|folder| format!(":(top,literal){folder}"))
        .collect();
    let mut outside = vec![":(top)".to_owned()];
    outside.extend(
        folders
            .iter()
            .map(|folder| format!(":(top,literal,exclude){folder}")),
    );
    let (inside, outside) = (commits(&repo, &inside)?, commits(&repo, &outside)?);
    let others = outgoing
        .iter()
        .filter(|commit| !inside.contains(*commit) || outside.contains(*commit))
        .count();
    if others > 0 {
        // Pushing would publish work nobody asked Storm to publish.
        if committed {
            eprintln!("Notes committed locally. Not pushed: {others} other unpushed commits.");
        }
        return Ok(());
    }
    if push(&repo).is_err() {
        // Without autostash Git refuses a dirty tree instead of leaving conflict markers in it.
        if let Err(error) = git(
            &repo,
            &["pull".into(), "--rebase".into(), "--no-autostash".into()],
        ) {
            // HEAD was on a branch above, so a rebase in progress can only be this one.
            let _ = git(&repo, &["rebase".into(), "--abort".into()]);
            return Err(unpushed(error));
        }
        push(&repo)?;
    }
    eprintln!("Notes committed and pushed.");
    Ok(())
}

fn unpushed(error: io::Error) -> io::Error {
    io::Error::other(format!(
        "notes are committed locally but not pushed: {error}"
    ))
}

/// Unpushed commits, or those of them that touch the given paths. `-m` covers merges.
fn commits(repo: &Path, paths: &[String]) -> io::Result<BTreeSet<String>> {
    let mut args = [
        "log",
        "-m",
        "--full-history",
        "--format=%H",
        "@{upstream}..HEAD",
        "--",
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(paths.iter().cloned());
    let output = git(repo, &args)?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

fn push(repo: &Path) -> io::Result<Output> {
    let branch = git(repo, &["symbolic-ref".into(), "HEAD".into()])?;
    let branch = String::from_utf8_lossy(&branch.stdout).trim().to_owned();
    let upstream = git(
        repo,
        &[
            "for-each-ref".into(),
            "--format=%(upstream:remotename) %(upstream:remoteref)".into(),
            branch,
        ],
    )?;
    let upstream = String::from_utf8_lossy(&upstream.stdout).trim().to_owned();
    let (remote, target) = upstream
        .split_once(' ')
        .ok_or_else(|| io::Error::other("the branch has no upstream"))?;
    // One explicit ref: push settings in Git could otherwise add branches or tags.
    git(
        repo,
        &[
            "push".into(),
            "--no-follow-tags".into(),
            remote.into(),
            format!("HEAD:{target}"),
        ],
    )
}

fn commit(repo: &Path, paths: Vec<String>) -> io::Result<()> {
    let mut add = vec!["add".into(), "-A".into(), "--".into()];
    add.extend(paths.iter().cloned());
    git(repo, &add)?;
    let date = Command::new("date")
        .args(["+%F"])
        .env("LC_ALL", "C")
        .output()?;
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
    git(repo, &commit).map(drop)
}

fn changed(repo: &Path, path: &str) -> io::Result<bool> {
    let args = ["status", "--porcelain", "--untracked-files=all", "--", path].map(str::to_owned);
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
