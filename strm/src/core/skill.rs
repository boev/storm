use super::yaml::{self, Mapping, Value};
use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::is_nfc;

pub const MAX_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_FILES: usize = 200;
pub const MAX_ENTRIES: usize = 800;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub name: String,
    pub license: String,
    pub scripts: Vec<PathBuf>,
    pub requests_tools: bool,
}

const SCRIPT_SUFFIXES: &[&str] = &[
    ".sh", ".bash", ".zsh", ".py", ".js", ".mjs", ".cjs", ".ts", ".tsx", ".rb", ".pl", ".php",
    ".ps1", ".bat", ".cmd", ".lua", ".r", ".go", ".rs",
];

pub fn name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

pub fn safe_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    if text.is_empty()
        || text.chars().count() > 1024
        || text.starts_with('/')
        || text.contains('\\')
        || text
            .chars()
            .any(|character| character <= '\u{1f}' || character == '\u{7f}' || character == ':')
        || !is_nfc(text)
    {
        return false;
    }
    let components: Vec<_> = path.components().collect();
    components.len() <= 12
        && !components.is_empty()
        && components.iter().all(|component| match component {
            Component::Normal(part) => part.to_str().is_some_and(|part| !part.is_empty()),
            _ => false,
        })
        && text
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn inspect(files: &[(PathBuf, Vec<u8>)]) -> io::Result<Metadata> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid skill package");
    if files.len() > MAX_FILES {
        return Err(invalid());
    }
    let mut total = 0usize;
    let mut entries = HashSet::with_capacity(files.len());
    let mut file_paths = HashSet::with_capacity(files.len());
    let mut script_paths = Vec::new();
    let mut skill = None;
    let mut license_file = false;

    for (path, data) in files {
        if !safe_path(path) {
            return Err(invalid());
        }
        let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
        let mut prefix = PathBuf::new();
        for (index, part) in parts.iter().enumerate() {
            prefix.push(part.as_ref());
            let key = path_key(&prefix);
            let terminal = index + 1 == parts.len();
            if (terminal && entries.contains(&key)) || (!terminal && file_paths.contains(&key)) {
                return Err(invalid());
            }
            entries.insert(key.clone());
            if terminal {
                file_paths.insert(key);
            }
        }
        if entries.len() > MAX_ENTRIES {
            return Err(invalid());
        }
        total = total
            .checked_add(data.len())
            .filter(|size| *size <= MAX_BYTES)
            .ok_or_else(invalid)?;
        let text = String::from_utf8_lossy(data);
        if contains_secret(&text) || contains_secret(&path.to_string_lossy()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "potential secret detected",
            ));
        }
        if path == Path::new("SKILL.md") {
            skill = Some(data.as_slice());
        }
        if path.components().count() == 1 {
            if let Some(filename) = path.file_name().and_then(|part| part.to_str()) {
                license_file |= filename.to_ascii_uppercase().starts_with("LICENSE");
            }
        }
        if path
            .extension()
            .and_then(|part| part.to_str())
            .is_some_and(|extension| {
                let suffix = format!(".{extension}");
                SCRIPT_SUFFIXES
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(&suffix))
            })
        {
            script_paths.push(path.clone());
        }
    }

    let skill = skill.ok_or_else(invalid)?;
    let mut metadata = inspect_frontmatter(skill, license_file)?;
    script_paths.sort();
    metadata.scripts = script_paths;
    Ok(metadata)
}

pub(crate) fn inspect_frontmatter(skill: &[u8], license_file: bool) -> io::Result<Metadata> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid skill package");
    let content = std::str::from_utf8(skill).map_err(|_| invalid())?;
    let fields = frontmatter(content).map_err(|_| invalid())?;
    let name = string_field(&fields, "name")
        .filter(|value| name(value))
        .ok_or_else(invalid)?;
    let description = string_field(&fields, "description").ok_or_else(invalid)?;
    if description.is_empty() || description.chars().count() > 1024 {
        return Err(invalid());
    }
    let license = match fields.get("license") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(value)) if !value.trim().is_empty() => value.clone(),
        _ => return Err(invalid()),
    };
    if let Some(compatibility) = fields
        .get("compatibility")
        .filter(|value| **value != Value::Null)
    {
        if !matches!(compatibility, Value::String(value) if value.chars().count() <= 500) {
            return Err(invalid());
        }
    }
    if let Some(metadata) = fields.get("metadata") {
        let Value::Mapping(metadata) = metadata else {
            return Err(invalid());
        };
        if metadata
            .iter()
            .any(|(key, value)| key.is_empty() || !matches!(value, Value::String(_)))
        {
            return Err(invalid());
        }
    }
    let requests_tools = match fields.get("allowed-tools") {
        None | Some(Value::Null) => false,
        Some(Value::String(tools)) => !tools.trim().is_empty(),
        _ => return Err(invalid()),
    };
    if license.is_empty() && !license_file {
        return Err(io::Error::other("Missing license field or LICENSE file"));
    }
    Ok(Metadata {
        name,
        license,
        scripts: Vec::new(),
        requests_tools,
    })
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn string_field(fields: &Mapping, key: &str) -> Option<String> {
    match fields.get(key)? {
        Value::String(value) => Some(value.clone()),
        _ => None,
    }
}

pub(crate) fn identity(content: &str) -> Option<(String, Option<String>)> {
    let fields = frontmatter(content).ok()?;
    let name = string_field(&fields, "name").filter(|value| self::name(value))?;
    let version = match fields.get("metadata") {
        Some(Value::Mapping(metadata)) => string_field(metadata, "version"),
        _ => None,
    }
    .or_else(|| string_field(&fields, "version"));
    Some((name, version))
}

fn frontmatter(content: &str) -> io::Result<Mapping> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid skill package");
    let mut lines = content.lines();
    if lines.next().is_none_or(|line| line.trim() != "---") {
        return Err(invalid());
    }
    let mut fields = Mapping::default();
    let mut lines = lines.peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed == "---" {
            return Ok(fields);
        }
        if trimmed.is_empty() || trimmed.starts_with('#') || line.starts_with(char::is_whitespace) {
            continue;
        }
        let (key, raw) = field_pair(trimmed).ok_or_else(invalid)?;
        let value = match raw {
            "|" | "|-" | ">" | ">-" => {
                let mut block = Vec::new();
                while lines.peek().is_some_and(|line| {
                    line.trim().is_empty() || line.starts_with(char::is_whitespace)
                }) {
                    if let Some(line) = lines.next() {
                        block.push(line.trim());
                    }
                }
                Value::String(
                    block
                        .join(if raw.starts_with('>') { " " } else { "\n" })
                        .trim()
                        .into(),
                )
            }
            "" if key == "metadata" => {
                let mut metadata = Mapping::default();
                while lines.peek().is_some_and(|line| {
                    line.trim().is_empty() || line.starts_with(char::is_whitespace)
                }) {
                    let line = lines.next().unwrap_or_default().trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    let (key, raw) = field_pair(line).ok_or_else(invalid)?;
                    if metadata.insert(key.into(), skill_scalar(raw)?).is_some() {
                        return Err(invalid());
                    }
                }
                Value::Mapping(metadata)
            }
            _ => skill_scalar(raw)?,
        };
        if fields.insert(key.into(), value).is_some() {
            return Err(invalid());
        }
    }
    Err(invalid())
}

fn field_pair(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(':')?;
    let key = key.trim();
    (!key.is_empty()).then_some((key, value.trim()))
}

fn skill_scalar(raw: &str) -> io::Result<Value> {
    let value = if raw.starts_with(['\'', '"']) {
        raw
    } else {
        scalar_without_comment(raw)
    };
    if value.starts_with(['\'', '"', '[', '{']) {
        return yaml::parse_flow(value)
            .map_err(|_| io::Error::other("invalid skill frontmatter value"));
    }
    let unsigned = value.strip_prefix(['+', '-']).unwrap_or(value);
    Ok(match value.to_ascii_lowercase().as_str() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "~" | "null" => Value::Null,
        _ if decimal_digits(unsigned) && (!unsigned.starts_with('0') || unsigned.len() == 1) => {
            Value::Integer(value.into())
        }
        _ if decimal_float(unsigned) => Value::Float(value.parse().map_err(io::Error::other)?),
        _ => Value::String(value.into()),
    })
}

fn scalar_without_comment(raw: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut whitespace = false;
    for (offset, ch) in raw.char_indices() {
        match (quote, ch) {
            (Some('"'), _) if escaped => escaped = false,
            (Some('"'), '\\') => escaped = true,
            (Some(start), end) if start == end => quote = None,
            (None, '\'' | '"') if depth > 0 => quote = Some(ch),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth = depth.saturating_sub(1),
            (None, '#') if depth == 0 && whitespace => return raw[..offset].trim_end(),
            _ => (),
        }
        whitespace = ch.is_whitespace();
    }
    raw
}

fn decimal_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn decimal_float(value: &str) -> bool {
    let mantissa = match value.split_once(['e', 'E']) {
        Some((mantissa, exponent))
            if decimal_digits(exponent.strip_prefix(['+', '-']).unwrap_or(exponent)) =>
        {
            mantissa
        }
        Some(_) => return false,
        None => value,
    };
    mantissa.split_once('.').is_some_and(|(whole, fraction)| {
        (decimal_digits(whole) && (fraction.is_empty() || decimal_digits(fraction)))
            || (whole.is_empty() && decimal_digits(fraction))
    })
}

pub(crate) fn contains_secret(text: &str) -> bool {
    if text
        .lines()
        .any(|line| line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----"))
    {
        return true;
    }
    type Prefix = (&'static str, usize, fn(u8) -> bool);
    const PREFIXES: &[Prefix] = &[
        ("sk-", 8, token_char),
        ("AKIA", 16, upper_digit),
        ("ASIA", 16, upper_digit),
        ("ghp_", 20, alphanumeric),
        ("gho_", 20, alphanumeric),
        ("ghu_", 20, alphanumeric),
        ("ghs_", 20, alphanumeric),
        ("ghr_", 20, alphanumeric),
        ("glpat-", 12, token_char),
        ("xoxb-", 10, dash_alphanumeric),
        ("xoxp-", 10, dash_alphanumeric),
        ("xoxa-", 10, dash_alphanumeric),
        ("xoxr-", 10, dash_alphanumeric),
        ("xoxs-", 10, dash_alphanumeric),
        ("AIza", 30, token_char),
        ("sk_live_", 12, alphanumeric),
        ("rk_live_", 12, alphanumeric),
    ];
    let bytes = text.as_bytes();
    for (prefix, minimum, allowed) in PREFIXES {
        let mut start = 0;
        while let Some(found) = text[start..].find(prefix) {
            let index = start + found;
            let before_boundary = index == 0 || !word_char(bytes[index - 1]);
            let token_start = index + prefix.len();
            let token_end = bytes[token_start..]
                .iter()
                .position(|byte| !allowed(*byte))
                .map_or(bytes.len(), |offset| token_start + offset);
            let after_boundary = token_end == bytes.len() || !word_char(bytes[token_end]);
            if before_boundary && after_boundary && token_end - token_start >= *minimum {
                return true;
            }
            start = index + prefix.len();
            if start >= bytes.len() {
                break;
            }
        }
    }
    false
}

fn word_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}
fn token_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}
fn alphanumeric(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}
fn upper_digit(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}
fn dash_alphanumeric(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-'
}
#[cfg(test)]
mod tests {
    use super::{inspect, name, safe_path, Metadata};
    use std::path::{Path, PathBuf};

    fn skill(files: &[(&str, &[u8])]) -> Vec<(PathBuf, Vec<u8>)> {
        files
            .iter()
            .map(|(path, bytes)| (PathBuf::from(path), bytes.to_vec()))
            .collect()
    }

    #[test]
    fn validates_names_and_relative_paths() {
        assert!(name("code-review-2"));
        assert!(!name("Code-review"));
        assert!(!name("two--words"));
        assert!(safe_path(Path::new("helpers/check.py")));
        assert!(!safe_path(Path::new("../check.py")));
        assert!(!safe_path(Path::new("dir\\check.py")));
    }

    #[test]
    fn inspects_frontmatter_and_marks_script_files() {
        let files = skill(&[
            (
                "SKILL.md",
                b"---\nname: code-review\ndescription: Review changes\nlicense: MIT\n---\n",
            ),
            ("scripts/check.PY", b"print('ok')\n"),
            ("notes.txt", b"safe\n"),
        ]);
        let metadata = match inspect(&files) {
            Ok(metadata) => metadata,
            Err(_) => panic!("valid skill should pass inspection"),
        };
        assert_eq!(
            metadata,
            Metadata {
                name: "code-review".into(),
                license: "MIT".into(),
                scripts: vec![PathBuf::from("scripts/check.PY")],
                requests_tools: false,
            }
        );
    }

    #[test]
    fn legacy_index_compatible_frontmatter_allows_nulls_and_number_like_names() {
        let files = skill(&[
            ("SKILL.md", b"---\nname: 007\ndescription: 01\t# indexed as text\nlicense: null\ncompatibility: null\nallowed-tools: null\n---\n"),
            ("LICENSE", b"MIT\n"),
        ]);
        assert_eq!(inspect(&files).unwrap().name, "007");
        let numeric = skill(&[(
            "SKILL.md",
            b"---\nname: fixture\ndescription: 1.0e2\nlicense: MIT\n---\n",
        )]);
        assert!(inspect(&numeric).is_err());
        let tools = skill(&[(
            "SKILL.md",
            b"---\nname: fixture\ndescription: Check a fixture\nlicense: MIT\nallowed-tools: [Read] # not a string\n---\n",
        )]);
        assert!(inspect(&tools).is_err());
    }

    #[test]
    fn rejects_secrets_without_returning_the_secret() {
        let secret = b"---\nname: safe-skill\ndescription: Example\nlicense: MIT\n---\n\nsk-proj_abcdefgh123456";
        let files = skill(&[("SKILL.md", secret)]);
        let error = match inspect(&files) {
            Ok(_) => panic!("secret-bearing skill must be rejected"),
            Err(error) => error,
        };
        assert_eq!(error.to_string(), "potential secret detected");
        assert!(!error.to_string().contains("proj_abcdefgh"));
    }
}
