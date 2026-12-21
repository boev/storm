use std::{
    io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    core::{
        config_format,
        version::Freshness,
        yaml::{self, Mapping, Value},
    },
    ports::Files,
};

use super::{files::SystemFiles, launch::field, release_source::git};

pub(crate) fn dev_freshness() -> Freshness {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    compare_checkout(&root, env!("STRM_DEV_TREE")).unwrap_or(Freshness::DevUnverified)
}

fn compare_checkout(root: &Path, built: &str) -> Option<Freshness> {
    if built.is_empty() {
        return None;
    }
    let read = |args: &[&str]| {
        let output = git(root, args)
            .env("GIT_NO_LAZY_FETCH", "1")
            .output()
            .ok()?;
        output.status.success().then_some(output.stdout)
    };
    // Compare the installed code, its runtime assets and local main, never the caller's repo.
    let trees = read(&["rev-parse", "HEAD:./", "refs/heads/main:./"])?;
    let mut ids = std::str::from_utf8(&trees).ok()?.lines();
    let head = ids.next()?;
    let main = ids.next()?;
    if main != built {
        return Some(Freshness::DevDifferent);
    }
    if head != built
        || !read(&[
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
            "--",
            ".",
        ])?
        .is_empty()
    {
        return None;
    }
    Some(Freshness::DevCurrent)
}

pub(super) fn reserve_check(state: &Path, key: &str) -> io::Result<bool> {
    let _lock = SystemFiles.install_lock(&state.join(".update.lock"))?;
    let path = state.join("update-check.json");
    let previous = match SystemFiles.read(&path) {
        Ok(data) => Some(data),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let existing = previous
        .as_deref()
        .and_then(|data| yaml::parse_bytes(data).ok());
    let mut fresh = Mapping::default();
    if let Some(Value::Mapping(checked)) =
        existing.as_ref().and_then(|value| field(value, "checked"))
    {
        for (old_key, value) in checked.iter() {
            if let Value::Integer(stamp) = value {
                if stamp
                    .parse::<u128>()
                    .ok()
                    .and_then(|ts| now.checked_sub(ts))
                    .is_some_and(|age| age < 86400000)
                {
                    fresh.insert(old_key.to_owned(), value.clone());
                }
            }
        }
    }
    if fresh.contains_key(key) {
        return Ok(false);
    }
    fresh.insert(key.to_owned(), Value::Integer(now.to_string()));
    let record = [
        ("schema".into(), Value::Integer("2".into())),
        ("checked".into(), Value::Mapping(fresh)),
    ]
    .into_iter()
    .collect();
    let body = config_format::flow(&Value::Mapping(record), true);
    SystemFiles.replace(&path, previous.as_deref(), body.as_bytes(), 0o600)?;
    Ok(true)
}
