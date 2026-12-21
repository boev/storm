use std::io;

use super::yaml::{self, Value};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Workflow {
    pub base: String,
    pub branch: String,
    pub target: String,
    pub rebase: bool,
    pub delete_branch: bool,
}

pub(crate) fn declaration(skill: &str, number: u32) -> io::Result<Option<Workflow>> {
    let mut found = None;
    let mut lines = skill.lines();
    while let Some(line) = lines.next() {
        let prefix = line.trim_start_matches(' ');
        if line.len() - prefix.len() > 3 {
            continue;
        }
        let Some(ch @ ('`' | '~')) = prefix.chars().next() else {
            continue;
        };
        let width = prefix.chars().take_while(|c| *c == ch).count();
        if width < 3 {
            continue;
        }
        let is_workflow = prefix[width..].trim() == "storm-board-workflow";
        let mut body = String::new();
        let mut closed = false;
        for line in lines.by_ref() {
            let end = line.trim();
            if end.len() >= width && end.chars().all(|c| c == ch) {
                closed = true;
                break;
            }
            if is_workflow {
                body.push_str(line);
                body.push('\n');
            }
        }
        if is_workflow {
            if !closed || found.is_some() {
                return Err(invalid());
            }
            found = Some(parse(&body, number)?);
        }
    }
    Ok(found)
}

fn parse(input: &str, number: u32) -> io::Result<Workflow> {
    let Value::Mapping(map) = yaml::parse(input).map_err(|_| invalid())? else {
        return Err(invalid());
    };
    if map.keys().count() != 5 {
        return Err(invalid());
    }
    let text = |key| match map.get(key) {
        Some(Value::String(value)) => Ok(value.as_str()),
        _ => Err(invalid()),
    };
    let base = text("base")?;
    let target = text("target")?;
    let pattern = text("branch")?;
    if pattern.matches("{number}").count() != 1 {
        return Err(invalid());
    }
    let branch = pattern.replace("{number}", &number.to_string());
    if ![base, target, &branch].into_iter().all(valid_ref) || branch == base || branch == target {
        return Err(invalid());
    }
    let rebase = match text("integrate")? {
        "rebase" => true,
        "none" => false,
        _ => return Err(invalid()),
    };
    let Some(Value::Bool(delete_branch)) = map.get("delete_branch") else {
        return Err(invalid());
    };
    Ok(Workflow {
        base: base.into(),
        branch,
        target: target.into(),
        rebase,
        delete_branch: *delete_branch,
    })
}

pub(crate) fn valid_ref(value: &str) -> bool {
    value.len() <= 200
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"._/-".contains(&ch))
        && !value.contains("..")
        && value.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
        })
}

fn invalid() -> io::Error {
    io::Error::other("Skills: invalid or repeated storm-board-workflow declaration")
}
