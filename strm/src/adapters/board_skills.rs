use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

use crate::core::{
    board_card,
    board_workflow::{self, Workflow},
    skill,
    yaml::{Mapping, Value},
};

use super::{files::SystemFiles, omp, skills::Store};

const MAX_SELECTED_TEXT: usize = 64 * 1024;
const MAX_SKILLS: usize = 32;
const BOARD: &str = "board";
const AUTONOMOUS: &str = "autonomous-execution";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub(crate) sources: Vec<(String, String)>,
    pub verdicts: Vec<String>,
    pub(crate) workflow: Option<Workflow>,
}

/// Produce card-rule and selected-skill verdicts without executing skill content.
pub(super) fn lint(home: &Path, settings: &Value, body: &str, number: u32) -> io::Result<String> {
    let policy = super::board_host::policy(home, settings)?;
    let selected = checked(home, settings, body, number, &policy.card_rule)?;
    Ok(format!(
        "PASS: card meets board rule\nSkills: {}",
        selected.verdicts.join(", ")
    ))
}

pub(super) fn checked(
    home: &Path,
    settings: &Value,
    body: &str,
    number: u32,
    rule: &str,
) -> io::Result<Selection> {
    let path = omp::data_home(home).join("packs/board").join(rule);
    let text = match read_skill(&path)? {
        Some(text) => std::borrow::Cow::Owned(text),
        None if rule == "card-rule.json" => {
            std::borrow::Cow::Borrowed(include_str!("../../../packs/board/card-rule.json"))
        }
        None => {
            return Err(io::Error::other(
                "The configured board card rule is missing",
            ))
        }
    };
    let rule = board_card::Rule::parse(&text)
        .map_err(|error| io::Error::other(format!("Invalid board card rule: {error}")))?;
    let problems = board_card::lint(body, &rule);
    if !problems.is_empty() {
        return Err(io::Error::other(problems.join("; ")));
    }
    selection(home, settings, body, number)
}

/// Resolve card skill names to bounded instruction text; scripts are never executed.
fn selection(home: &Path, settings: &Value, body: &str, number: u32) -> io::Result<Selection> {
    let (package, _) = omp::locations(&omp::data_home(home))?;
    let template = read_template(&package)?;
    let names = board_card::skill_names(body, &template)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    resolve(home, settings, &names, &package, number)
}

fn resolve(
    home: &Path,
    settings: &Value,
    names: &[String],
    package: &Path,
    number: u32,
) -> io::Result<Selection> {
    let data_home = omp::data_home(home);
    let empty_mapping = Mapping::default();
    let profile = profile_mapping(settings).unwrap_or(&empty_mapping);
    let active_packs = omp::active_pack_skills(profile, &data_home).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Skills: active pack skills unavailable: {error}"),
        )
    })?;
    let saved = Store::new(home)?.list().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Skills: saved skills unavailable: {error}"),
        )
    })?;
    let mut selected = Vec::new();
    let mut verdicts = Vec::new();
    let mut problems = Vec::new();
    let mut workflow = None;
    let mut total_bytes = 0usize;
    let mut unique = names.to_vec();
    for required in [BOARD, AUTONOMOUS] {
        if !unique.iter().any(|name| name == required) {
            unique.push(required.to_owned());
        }
    }
    if unique.len() > MAX_SKILLS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Skills: select at most 32 names.",
        ));
    }
    for name in unique {
        if !skill::name(&name) {
            let label = if safe_label(&name) {
                name.as_str()
            } else {
                "invalid entry"
            };
            problems.push(format!("invalid skill name {label:?} (names only)"));
            verdicts.push(format!("{label} ✗ invalid name"));
            continue;
        }
        let path = if name == AUTONOMOUS {
            Some(
                package
                    .join("templates/board/skills")
                    .join(&name)
                    .join("SKILL.md"),
            )
        } else {
            find_skill(&name, package, &saved, &active_packs)
        };
        let contents = match path {
            Some(path) => read_skill(&path),
            None if name == "board" => Ok(Some(
                include_str!("../../../packs/board/SKILL.md").to_owned(),
            )),
            None => {
                problems.push(format!("no skill named {name}"));
                verdicts.push(format!("{name} ✗ not found"));
                continue;
            }
        };
        match contents {
            Ok(Some(text)) if !text.trim().is_empty() => {
                total_bytes = total_bytes.saturating_add(text.len());
                verdicts.push(format!("{name} ✓"));
                if total_bytes > MAX_SELECTED_TEXT {
                    problems.push("selected skill text exceeds 64 KiB".to_owned());
                    break;
                }
                if let Some(declaration) = board_workflow::declaration(&text, number)? {
                    if workflow.replace(declaration).is_some() {
                        return Err(io::Error::other(
                            "Skills: select at most one workflow declaration",
                        ));
                    }
                }
                selected.push((name, text));
            }
            Ok(Some(_)) | Err(_) => {
                problems.push(format!("cannot read skill {name}"));
                verdicts.push(format!("{name} ✗ unreadable"));
            }
            Ok(None) => {
                problems.push(format!("no skill named {name}"));
                verdicts.push(format!("{name} ✗ not found"));
            }
        }
    }
    if !problems.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Skills: {}; Skills: {}",
                problems.join("; "),
                verdicts.join(", ")
            ),
        ));
    }
    Ok(Selection {
        sources: selected,
        verdicts,
        workflow,
    })
}

fn find_skill(
    name: &str,
    package: &Path,
    saved: &[(String, PathBuf)],
    active_packs: &[(String, PathBuf)],
) -> Option<PathBuf> {
    let shipped = package.join("catalog/skills").join(name).join("SKILL.md");
    if shipped.exists() {
        return Some(shipped);
    }
    if let Some((_, path)) = saved.iter().find(|(saved_name, _)| saved_name == name) {
        return Some(path.clone());
    }
    active_packs
        .iter()
        .find_map(|(skill_name, folder)| (skill_name == name).then(|| folder.join("SKILL.md")))
}

fn read_template(package: &Path) -> io::Result<String> {
    read_skill(&package.join("templates/board/coding-skills.txt"))?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Skills: coding template is unavailable",
        )
    })
}

fn read_skill(path: &Path) -> io::Result<Option<String>> {
    let file = match SystemFiles::open_regular(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take((MAX_SELECTED_TEXT + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SELECTED_TEXT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skill text exceeds 64 KiB",
        ));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "skill text is not UTF-8"))
}

fn profile_mapping(settings: &Value) -> Option<&Mapping> {
    let Value::Mapping(mapping) = settings else {
        return None;
    };
    match mapping.get("profile") {
        Some(Value::Mapping(profile)) => Some(profile),
        _ => Some(mapping),
    }
}

fn safe_label(value: &str) -> bool {
    value.len() <= 120
        && !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:/-".contains(&byte))
}
