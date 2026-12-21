use super::yaml::{self, Value};

const CHECKBOX: &str = "[ ]";

pub(crate) struct Rule(Vec<Section>);

struct Section {
    name: String,
    required: bool,
    minimum: Option<usize>,
}

impl Rule {
    pub(crate) fn parse(text: &str) -> Result<Self, &'static str> {
        let invalid =
            "expected a version 1 rule with unique section names and text/checklist kinds";
        let Value::Mapping(rule) = yaml::parse(text).map_err(|_| invalid)? else {
            return Err(invalid);
        };
        if rule.keys().count() != 2 || rule.get("version") != Some(&Value::Integer("1".into())) {
            return Err(invalid);
        }
        let Some(Value::Sequence(rows)) = rule.get("sections") else {
            return Err(invalid);
        };
        if !(1..=32).contains(&rows.len()) {
            return Err(invalid);
        }
        let mut sections: Vec<Section> = Vec::with_capacity(rows.len());
        for row in rows {
            let Value::Mapping(row) = row else {
                return Err(invalid);
            };
            if row
                .keys()
                .any(|key| !matches!(key, "name" | "required" | "kind" | "minimum"))
            {
                return Err(invalid);
            }
            let Some(Value::String(name)) = row.get("name") else {
                return Err(invalid);
            };
            let Some(Value::Bool(required)) = row.get("required") else {
                return Err(invalid);
            };
            if name.trim() != name
                || name.is_empty()
                || name.chars().count() > 80
                || name.chars().any(char::is_control)
                || sections
                    .iter()
                    .any(|section| section.name.eq_ignore_ascii_case(name))
            {
                return Err(invalid);
            }
            let minimum = match (row.get("kind"), row.get("minimum")) {
                (Some(Value::String(kind)), None) if kind == "text" => None,
                (Some(Value::String(kind)), None) if kind == "checklist" => Some(1),
                (Some(Value::String(kind)), Some(Value::Integer(value))) if kind == "checklist" => {
                    Some(
                        value
                            .parse::<usize>()
                            .ok()
                            .filter(|n| *n <= 100)
                            .ok_or("checklist minimum must be 0–100")?,
                    )
                }
                _ => return Err(invalid),
            };
            sections.push(Section {
                name: name.clone(),
                required: *required,
                minimum,
            });
        }
        Ok(Self(sections))
    }

    fn section_line<'a>(&self, line: &'a str) -> (Option<(usize, &'a str)>, bool) {
        let heading = heading_title(line);
        let value = heading.map_or_else(|| line.trim(), |title| title.trim_end_matches('#').trim());
        let matched = self
            .0
            .iter()
            .enumerate()
            .filter_map(|(index, section)| {
                section_value(value, &section.name).map(|inline| (index, inline))
            })
            .max_by_key(|(index, _)| self.0[*index].name.len());
        (matched, heading.is_some())
    }
}

/// Extract names from the single level-two Skills section, or use the supplied template.
pub fn skill_names(body: &str, template: &str) -> Result<Vec<String>, &'static str> {
    let prose = strip_comments_and_fences(body);
    let mut section: Option<String> = None;
    let mut active = false;
    for line in prose.lines() {
        if let Some(title) = heading_title(line) {
            let h2 = line
                .trim_start()
                .strip_prefix("##")
                .is_some_and(|rest| rest.starts_with([' ', '\t']));
            let title = title.trim_end_matches('#').trim();
            active = h2 && skills_heading(title);
            if active {
                if section.is_some() {
                    return Err("Skills: use only one ## Skills section.");
                }
                section = Some(
                    title
                        .split_once(':')
                        .map_or(String::new(), |(_, names)| format!("{names}\n")),
                );
            }
        } else if active {
            if let Some(section) = &mut section {
                section.push_str(line);
                section.push('\n');
            }
        }
    }
    Ok(parse_names(section.as_deref().unwrap_or(template)))
}
/// Apply the same declarative rule to manual lint and before pickup.
pub(crate) fn lint(body: &str, rule: &Rule) -> Vec<String> {
    let mut content = vec![None; rule.0.len()];
    let mut active = None;
    let prose = strip_comments_and_fences(body);
    for line in prose.lines() {
        let (matched, is_heading) = rule.section_line(line);
        if let Some((index, inline)) = matched {
            active = Some(index);
            content[index].get_or_insert_with(Vec::new).push(inline);
        } else if is_heading {
            active = None;
        } else if let Some(index) = active {
            content[index].get_or_insert_with(Vec::new).push(line);
        }
    }
    let mut problems = Vec::new();
    for (section, lines) in rule.0.iter().zip(content) {
        let name = &section.name;
        let Some(lines) = lines else {
            if section.required {
                problems.push(format!("{name} is missing"));
            }
            continue;
        };
        let text = visible(&lines);
        match section.minimum {
            None if section.required && text.trim().is_empty() => {
                problems.push(format!("{name} is empty"));
            }
            Some(minimum) if text.lines().filter(|line| checklist_item(line)).count() < minimum => {
                problems.push(if minimum == 1 {
                    format!("{name} has no checklist items")
                } else {
                    format!("{name} needs at least {minimum} checklist items")
                });
            }
            _ => {}
        }
    }
    problems
}

pub(crate) fn level_two_title(line: &str) -> Option<&str> {
    line.trim_start()
        .strip_prefix("##")
        .filter(|rest| rest.starts_with([' ', '\t']))
        .map(|title| title.trim_end().trim_end_matches('#').trim())
}

pub(crate) fn heading_title(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0
        || hashes > 6
        || !trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(u8::is_ascii_whitespace)
    {
        return None;
    }
    Some(trimmed[hashes..].trim())
}

pub(crate) fn section_value<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let value = value.strip_prefix("**").unwrap_or(value);
    if !value.get(..name.len())?.eq_ignore_ascii_case(name) {
        return None;
    }
    let rest = value[name.len()..].trim_start();
    let rest = if let Some(rest) = rest.strip_prefix('(') {
        rest.split_once(')')?.1
    } else {
        rest
    };
    let rest = rest.strip_prefix("**").unwrap_or(rest).trim();
    if rest.is_empty() {
        Some("")
    } else {
        Some(
            rest.strip_prefix(':')?
                .trim()
                .trim_matches(['*', '_', '`', ' ']),
        )
    }
}

fn skills_heading(title: &str) -> bool {
    let title = title.trim();
    let (name, rest) = title
        .split_once(':')
        .map_or((title, None), |(a, b)| (a, Some(b)));
    name.eq_ignore_ascii_case("Skills")
        && rest.is_none_or(|rest| {
            rest.is_empty() || rest.chars().next().is_some_and(|ch| ch.is_whitespace())
        })
}

fn parse_names(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '+']).trim();
        for item in line.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if !found.iter().any(|old| old == item) {
                found.push(item.to_owned());
            }
        }
    }
    found
}

// Keep line numbers stable so the epic parser can edit the original Markdown.
pub(crate) fn strip_comments_and_fences(body: &str) -> String {
    let mut output = String::with_capacity(body.len());
    let mut comment = false;
    let mut fence: Option<(char, usize)> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if comment {
            if let Some(end) = line.find("-->") {
                comment = false;
                output.push_str(&line[end + 3..]);
            }
            output.push('\n');
            continue;
        }
        if trimmed.starts_with("<!--") {
            if !trimmed.contains("-->") {
                comment = true;
            }
            output.push('\n');
            continue;
        }
        if let Some((ch, size)) = fence {
            if trimmed.chars().take_while(|c| *c == ch).count() >= size
                && trimmed.chars().all(|c| c == ch || c.is_whitespace())
            {
                fence = None;
            }
            output.push('\n');
            continue;
        }
        if let Some(open) = fence_open(trimmed) {
            fence = Some(open);
            output.push('\n');
        } else {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

pub(super) fn fence_open(line: &str) -> Option<(char, usize)> {
    let line = line.trim_start_matches(' ');
    if line.starts_with('`') || line.starts_with('~') {
        let ch = line.chars().next()?;
        let count = line.chars().take_while(|c| *c == ch).count();
        if count >= 3 {
            return Some((ch, count));
        }
    }
    None
}

fn visible(lines: &[&str]) -> String {
    let joined = lines.join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut rest = joined.as_str();
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start + 4..].find("-->") else {
            return out;
        };
        rest = &rest[start + 4 + end + 3..];
    }
    out.push_str(rest);
    out
}

fn checklist_item(line: &str) -> bool {
    let line = line.trim_start();
    let Some(rest) = line
        .strip_prefix('-')
        .or_else(|| line.strip_prefix('*'))
        .or_else(|| line.strip_prefix('+'))
    else {
        return false;
    };
    if !rest.starts_with(char::is_whitespace) {
        return false;
    }
    let rest = rest.trim_start();
    rest.starts_with(CHECKBOX)
        && rest[CHECKBOX.len()..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_whitespace())
        && !rest[CHECKBOX.len()..].trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::{lint, skill_names, Rule};

    #[test]
    fn extracts_skill_names_and_uses_template_by_default() {
        assert_eq!(
            skill_names("## Skills: alpha, beta\n- gamma, alpha\n", "default").unwrap(),
            vec!["alpha".to_owned(), "beta".to_owned(), "gamma".to_owned()]
        );
        assert_eq!(
            skill_names("## Goal\nWork\n", "alpha\nbeta").unwrap(),
            vec!["alpha".to_owned(), "beta".to_owned()]
        );
    }

    #[test]
    fn recognizes_section_titles_and_lints_required_content() {
        let rule = Rule::parse(include_str!("../../../packs/board/card-rule.json")).unwrap();
        assert_eq!(
            lint(
                "## Goal\n**What (scope)**: Change\nDone when (this run: 1):\n- [ ] Verify",
                &rule
            ),
            vec!["Goal is empty".to_owned()]
        );
        assert!(lint(
            "## Goal\nChange\n## What\nUpdate the worker\n## Done when\n- [ ] Run it\n## Model\norchestrator: openai-codex/model:high",
            &rule
        )
        .is_empty());
    }
}
