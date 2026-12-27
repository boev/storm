use serde::Deserialize;
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

const MAX_CATALOGUE: usize = 1024 * 1024;
const MAX_PACKAGE: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Skill {
    pub name: String,
    pub version: String,
    pub description: String,
    pub access: String,
    pub package_sha256: String,
}
#[derive(Deserialize)]
struct Catalogue {
    schema: u32,
    skills: Vec<Skill>,
}

pub(crate) fn address(input: &str) -> io::Result<String> {
    let (scheme, rest) = input
        .split_once("://")
        .ok_or_else(|| invalid("Use an HTTPS skills server address"))?;
    if !matches!(scheme, "https" | "http") || rest.contains(['?', '#', '@']) {
        return Err(invalid("Invalid skills server address"));
    }
    let split = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..split];
    let path = &rest[split..];
    validate_authority(authority)?;
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| b.is_ascii_control() || b == 92 || b == b' ')
    {
        return Err(invalid("Invalid skills server address"));
    }
    if scheme == "http"
        && !(authority == "127.0.0.1"
            || authority.starts_with("127.0.0.1:")
            || authority == "[::1]"
            || authority.starts_with("[::1]:"))
    {
        return Err(invalid(
            "HTTP is allowed only for http://127.0.0.1 or http://[::1]",
        ));
    }
    if !scheme.eq("https") && !scheme.eq("http") {
        return Err(invalid("Invalid skills server address"));
    }
    if path
        .bytes()
        .any(|b| b.is_ascii_control() || b == 92 || b == b'"')
    {
        return Err(invalid("Invalid skills server address"));
    }
    Ok(format!(
        "{scheme}://{}{}/",
        authority,
        path.trim_end_matches('/')
    ))
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
fn validate_authority(authority: &str) -> io::Result<()> {
    let bracketed = authority.starts_with('[');
    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let end = after_open
            .find(']')
            .ok_or_else(|| invalid("Invalid skills server address"))?;
        let host = &after_open[..end];
        let tail = &after_open[end + 1..];
        let port = if tail.is_empty() {
            None
        } else {
            Some(
                tail.strip_prefix(':')
                    .ok_or_else(|| invalid("Invalid skills server address"))?,
            )
        };
        (host, port)
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty()
        || host.bytes().any(|byte| {
            !(byte.is_ascii_alphanumeric()
                || matches!(byte, b'.' | b'-')
                || (bracketed && byte == b':'))
        })
    {
        return Err(invalid("Invalid skills server address"));
    }
    if let Some(port) = port {
        let port: u16 = port
            .parse()
            .map_err(|_| invalid("Invalid skills server address"))?;
        if port == 0 {
            return Err(invalid("Invalid skills server address"));
        }
    }
    Ok(())
}

pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 200
        && key
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
}

pub(crate) fn check_key(base: &str, key: &str) -> io::Result<()> {
    match status(&format!("{base}v1/key"), Some(key))? {
        204 => Ok(()),
        401 => Err(invalid("Key not valid or subscription ended")),
        _ => Err(invalid("Could not check the key right now, try again")),
    }
}

pub(crate) fn catalogue(base: &str) -> io::Result<Vec<Skill>> {
    let (bytes, code) = run(&format!("{base}v1/skills"), MAX_CATALOGUE, None)?;
    if code != 200 {
        return Err(invalid("No skills server at this address"));
    }
    let data: Catalogue =
        serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid skills catalogue"))?;
    if data.schema != 1
        || data
            .skills
            .iter()
            .any(|s| !valid_name(&s.name) || !matches!(s.access.as_str(), "free" | "subscriber"))
    {
        return Err(invalid("Invalid skills catalogue"));
    }
    Ok(data.skills)
}

pub(crate) fn package(
    base: &str,
    skill: &Skill,
    key: Option<&str>,
    destination: &Path,
) -> io::Result<()> {
    let header = if skill.access == "subscriber" {
        let key = key.ok_or_else(|| {
            invalid("This skill needs an API key; run strm skills connect URL again and enter it")
        })?;
        Some(format!("Authorization: Bearer {key}"))
    } else {
        None
    };
    let (bytes, code) = run(
        &format!("{base}v1/skills/{}.zip", skill.name),
        MAX_PACKAGE,
        header,
    )?;
    if code == 404 {
        return Err(invalid("No such skill"));
    }
    if code == 401 {
        return Err(invalid("Key not valid or subscription ended"));
    }
    if code == 503 {
        return Err(invalid("Could not check the key right now, try again"));
    }
    if code != 200 {
        return Err(invalid("Server unreachable"));
    }
    use sha2::{Digest, Sha256};
    let hash = format!("{:x}", Sha256::digest(&bytes));
    if hash != skill.package_sha256 {
        return Err(invalid("Checksum does not match, nothing saved"));
    }
    std::fs::write(destination, bytes)?;
    Ok(())
}

fn status(url: &str, key: Option<&str>) -> io::Result<u16> {
    let (_, code) = run(url, 4096, key.map(|k| format!("Authorization: Bearer {k}")))?;
    Ok(code)
}
fn run(url: &str, limit: usize, header: Option<String>) -> io::Result<(Vec<u8>, u16)> {
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--max-time",
            "30",
            "--max-filesize",
            &limit.to_string(),
            "--globoff",
            "--proto",
            "=https,http",
            "--write-out",
            "\\n%{http_code}",
            "--config",
            "-",
        ])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| invalid("Server unreachable"))?;
    let mut config = format!(
        "url = \"{}\"\n",
        url.replace('\\', "\\\\").replace('"', "\\\"")
    );
    if let Some(header) = header {
        config.push_str(&format!("header = \"{}\"\n", header));
    }
    child
        .stdin
        .take()
        .ok_or_else(|| invalid("Server unreachable"))?
        .write_all(config.as_bytes())
        .map_err(|_| invalid("Server unreachable"))?;
    let mut out = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(|| invalid("Server unreachable"))?
        .take(limit as u64 + 65)
        .read_to_end(&mut out)
        .map_err(|_| invalid("Server unreachable"))?;
    if out.len() > limit + 64 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(invalid("Server unreachable"));
    }
    if !child
        .wait()
        .map_err(|_| invalid("Server unreachable"))?
        .success()
    {
        return Err(invalid("Server unreachable"));
    }
    let marker = out
        .iter()
        .rposition(|b| *b == b'\n')
        .ok_or_else(|| invalid("Server unreachable"))?;
    let code = std::str::from_utf8(&out[marker + 1..])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| invalid("Server unreachable"))?;
    if marker > limit {
        return Err(invalid("Server unreachable"));
    }
    out.truncate(marker);
    Ok((out, code))
}
fn invalid(message: &str) -> io::Error {
    io::Error::other(message)
}

#[cfg(test)]
mod tests {
    use super::{address, valid_key, valid_name};

    #[test]
    fn address_rules_and_normalisation() {
        assert_eq!(
            address("https://skills.example/prefix///").ok().as_deref(),
            Some("https://skills.example/prefix/")
        );
        assert_eq!(
            address("http://127.0.0.1:8123").ok().as_deref(),
            Some("http://127.0.0.1:8123/")
        );
        for bad in [
            "http://skills.example",
            "https://user@skills.example",
            "https://skills.example?x=1",
            "https://skills.example/#fragment",
            "https://skills.example:bad/",
        ] {
            assert!(address(bad).is_err());
        }
    }

    #[test]
    fn names_and_keys_are_curl_safe() {
        assert!(valid_name("write-changelog"));
        assert!(!valid_name("../skill"));
        assert!(!valid_name(&"a".repeat(65)));
        assert!(valid_key("a_B-123"));
        assert!(!valid_key("key value"));
        assert!(!valid_key("a\\\"b"));
        assert!(!valid_key(&"a".repeat(201)));
    }
}
