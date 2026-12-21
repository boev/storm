use std::{cmp::Ordering, io, path::PathBuf};

#[derive(Debug)]
pub(crate) struct Candidate {
    pub(crate) version: String,
    pub(crate) source: String,
    pub(crate) commit: Option<String>,
    pub(crate) package: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Installed {
    pub(crate) version: String,
    pub(crate) omp: Box<str>,
    pub(crate) source: String,
    pub(crate) commit: Option<String>,
    pub(crate) path: PathBuf,
}

pub(crate) fn component(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_+".contains(&c))
}

fn integer(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit())
}

fn number_cmp(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn parse(version: &str) -> Option<([&str; 3], Option<&str>)> {
    let (release, metadata) = version
        .split_once('+')
        .map_or((version, None), |(v, m)| (v, Some(m)));
    let (stable, suffix) = release
        .split_once('-')
        .map_or((release, None), |(a, b)| (a, Some(b)));
    let mut parts = stable.split('.');
    let core = [parts.next()?, parts.next()?, parts.next()?];
    let identifier = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    let canonical = |n: &str| n == "0" || !n.starts_with('0');
    if parts.next().is_some()
        || !core.iter().all(|n| integer(n) && canonical(n))
        || suffix.is_some_and(|s| {
            !s.split('.')
                .all(|v| identifier(v) && (!integer(v) || canonical(v)))
        })
        || metadata.is_some_and(|m| !m.split('.').all(identifier))
    {
        return None;
    }
    Some((core, suffix))
}

pub(crate) fn version_cmp(a: &str, b: &str) -> Option<Ordering> {
    let (a, left) = parse(a)?;
    let (b, right) = parse(b)?;
    let stable = a
        .into_iter()
        .zip(b)
        .map(|(a, b)| number_cmp(a, b))
        .find(|ordering| *ordering != Ordering::Equal)
        .unwrap_or(Ordering::Equal);
    if stable != Ordering::Equal {
        return Some(stable);
    }
    let (Some(left), Some(right)) = (left, right) else {
        return Some(right.is_some().cmp(&left.is_some()));
    };
    let mut left = left.split('.');
    let mut right = right.split('.');
    loop {
        let (a, b) = match (left.next(), right.next()) {
            (Some(a), Some(b)) => (a, b),
            (a, b) => return Some(a.is_some().cmp(&b.is_some())),
        };
        let cmp = match (integer(a), integer(b)) {
            (true, true) => number_cmp(a, b),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => a.cmp(b),
        };
        if cmp != Ordering::Equal {
            return Some(cmp);
        }
    }
}

pub(crate) fn stable(version: &str) -> bool {
    parse(version).is_some_and(|(_, pre)| pre.is_none()) && !version.contains('+')
}

pub(crate) fn valid_digest(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(crate) fn checksum(list: &str, name: &str) -> io::Result<String> {
    let mut matches = list.lines().filter_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then_some(hash)
    });
    match (matches.next(), matches.next()) {
        (Some(hash), None) if valid_digest(hash) => Ok(hash.into()),
        _ => Err(io::Error::other(format!(
            "Expected one SHA-256 entry for {name}"
        ))),
    }
}

pub(crate) fn check_digest(expected: &str, actual: &str) -> io::Result<()> {
    if !valid_digest(expected) || expected != actual {
        return Err(io::Error::other("SHA-256 mismatch; nothing activated"));
    }
    Ok(())
}

pub(crate) fn newer(
    candidate: &Candidate,
    current: &Installed,
    advances: bool,
) -> io::Result<bool> {
    let cmp = version_cmp(&candidate.version, &current.version)
        .ok_or_else(|| io::Error::other("Invalid installed or candidate version"))?;
    if cmp == Ordering::Less {
        return Ok(false);
    }
    match (&candidate.commit, &current.commit) {
        (None, None) => Ok(cmp == Ordering::Greater),
        (Some(candidate), Some(current)) if candidate == current => Ok(false),
        (Some(_), _) if advances => Ok(true),
        (None, Some(_)) if cmp == Ordering::Greater => Ok(true),
        _ => Err(io::Error::other(
            "Update history could not be verified; current release preserved",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prerelease_and_overflowing_components_follow_semver() {
        assert_eq!(
            version_cmp("2.0.0-rc.2", "2.0.0-rc.10"),
            Some(Ordering::Less)
        );
        assert_eq!(version_cmp("2.0.0", "2.0.0-rc.10"), Some(Ordering::Greater));
        assert_eq!(
            version_cmp("2.0.0-dev", "2.0.0-dev.1"),
            Some(Ordering::Less)
        );
        assert_eq!(
            version_cmp("100000000000000000000.0.0", "2.0.0"),
            Some(Ordering::Greater)
        );
        assert_eq!(version_cmp("2.00.0", "2.0.0"), None);
    }
}
