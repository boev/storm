use super::config::{
    choice, controls, integer, invalid, map, only, role_name, section, selector, sequence, text,
    ConfigError,
};
use super::pack;
use super::yaml::{Mapping, Value};
use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
};

type Checked = Result<(), ConfigError>;

fn require(valid: bool, message: impl Into<String>) -> Checked {
    if valid {
        Ok(())
    } else {
        Err(invalid(message))
    }
}

fn boolean(map: &Mapping, key: &str) -> bool {
    matches!(map.get(key), Some(Value::Bool(_)))
}

fn named(value: &str, max: usize, first: fn(u8) -> bool, rest: &[u8]) -> bool {
    value.len() <= max
        && value.bytes().next().is_some_and(first)
        && value
            .bytes()
            .skip(1)
            .all(|b| b.is_ascii_alphanumeric() || rest.contains(&b))
}

pub(super) fn preferences(profile: &Mapping) -> Checked {
    let web = section(profile, "web")?;
    require(
        only(web, &["search", "sites"]),
        "web accepts search and sites",
    )?;
    let names = |key, valid: fn(&str) -> bool| {
        sequence(web.get(key))
            .is_some_and(|items| items.iter().all(|item| text(Some(item)).is_some_and(valid)))
    };
    require(
        choice(web, "search", &["provider", "off"])
            || (names("search", |name| lower_name(name, 64, b"_-"))
                && sequence(web.get("search")).is_some_and(|items| !items.is_empty())),
        "web.search must be provider, off or a list of search engines such as [brave, kagi]",
    )?;
    require(
        choice(web, "sites", &["any"]) || names("sites", host),
        "web.sites must be any or a list of host names such as [docs.rs, github.com]",
    )?;
    let dictation = section(profile, "dictation")?;
    require(
        only(dictation, &["start", "end"]),
        "dictation accepts start and end",
    )?;
    for key in ["start", "end"] {
        let value = dictation.get(key);
        require(
            text(value).is_some_and(|value| value == "off" || phrase(value))
                || sequence(value).is_some_and(|items| {
                    !items.is_empty() && items.iter().all(|item| text(Some(item)).is_some_and(phrase))
                }),
            format!("dictation.{key} must be off, a phrase of two or more words such as \"over and out submit\", or a list of such phrases"),
        )?;
    }
    require(
        choice(profile, "view", &["compact", "detailed"]),
        "view must be compact or detailed",
    )?;
    let theme = text(profile.get("theme")).filter(|theme| lower_name(theme, usize::MAX, b"_-"));
    let theme = theme.ok_or_else(|| invalid("invalid theme name"))?;
    require(theme == "dusk", format!("cannot load theme '{theme}'"))?;
    let setup = profile.get("setup").and_then(map).is_some_and(valid_setup);
    require(setup, "invalid setup settings in storm.yml")
}

/// One word would trigger in ordinary sentences, so a spoken phrase needs two.
fn phrase(value: &str) -> bool {
    value.len() <= 64
        && value.split_whitespace().count() >= 2
        && value.chars().all(|c| c.is_alphanumeric() || c == ' ')
}

fn host(name: &str) -> bool {
    name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn valid_setup(setup: &Mapping) -> bool {
    let optional = |key, choices: &[&str]| !setup.contains_key(key) || choice(setup, key, choices);
    only(
        setup,
        &[
            "mode",
            "enrollment",
            "preset",
            "manual_profile",
            "desktop_icon",
            "ask_folder",
        ],
    ) && optional("mode", &["normal", "humanless"])
        && optional(
            "enrollment",
            &[
                "openai-codex",
                "anthropic",
                "openai",
                "google",
                "openrouter",
                "advanced",
                "mixed",
            ],
        )
        && (!setup.contains_key("preset")
            || text(setup.get("preset")).is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            }))
        && (!setup.contains_key("manual_profile")
            || (choice(setup, "enrollment", &["advanced"])
                && setup.get("manual_profile") == Some(&Value::Bool(true))))
        && (!setup.contains_key("desktop_icon") || boolean(setup, "desktop_icon"))
        && (!setup.contains_key("ask_folder") || boolean(setup, "ask_folder"))
}

pub(super) fn profile(profile: &Mapping) -> Checked {
    let model_error = "models must map role names to non-empty OMP model selectors";
    let models = section(profile, "models").map_err(|_| invalid(model_error))?;
    require(
        models
            .iter()
            .all(|(role, model)| role_name(role) && selector(model)),
        model_error,
    )?;
    let fallback = profile.get("codex_weekly_fallback");
    let coding_role = ["coder", "coder1", "infra"]
        .iter()
        .any(|key| models.contains_key(key));
    #[rustfmt::skip]
    let checks = [
        (choice(profile, "providers", &["claude", "openai", "both", "all", "custom"]), "providers must be claude, openai, both, all or custom"),
        (valid_packs(profile), "packs must be a list of unique lowercase pack names"),
        (boolean(profile, "claude_code_skills"), "claude_code_skills must be true or false"),
        (boolean(profile, "rtk"), "rtk must be true or false"),
        (fallback == Some(&Value::Null) || (coding_role && fallback.is_some_and(selector)), "codex_weekly_fallback requires a model selector and at least one supported coding role"),
        (valid_commands(profile), "workspace_commands must map command names to relative workspace paths without empty, dot or parent components"),
        (valid_note_folders(profile), "note_folders must be a list of unique relative folder paths"),
        (valid_local_ai(profile), LOCAL_AI_ERROR),
    ];
    checks
        .into_iter()
        .try_for_each(|(ok, message)| require(ok, message))
}

fn valid_packs(profile: &Mapping) -> bool {
    sequence(profile.get("packs")).is_some_and(|packs| {
        unique(packs, 100, |item| {
            let name = text(Some(item))?;
            pack::name(name).then(|| name.into())
        })
    })
}

pub(super) const LOCAL_AI_ERROR: &str = "local_ai must be a list of up to 8 rows with unique names, loopback HTTP URLs with explicit ports, runs_on gpu/cpu/both, and optional model IDs of 1–120 ASCII letters, digits or . _ : / -";

pub(super) fn valid_local_ai(profile: &Mapping) -> bool {
    let Some(items) = sequence(profile.get("local_ai")) else {
        return false;
    };
    if items.len() > 8 {
        return false;
    }
    let mut names = BTreeSet::new();
    items.iter().all(|item| {
        let Some(row) = map(item) else { return false };
        if !only(row, &["name", "url", "runs_on", "model"]) {
            return false;
        }
        let (Some(name), Some(url), Some(runs_on)) = (
            text(row.get("name")),
            text(row.get("url")),
            text(row.get("runs_on")),
        ) else {
            return false;
        };
        let valid_model = match row.get("model") {
            None => true,
            Some(value) => text(Some(value)).is_some_and(|model| {
                (1..=120).contains(&model.len())
                    && model
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._:/-".contains(&byte))
            }),
        };
        if !(1..=40).contains(&name.chars().count())
            || name.chars().any(|character| character.is_control())
            || !valid_model
            || !names.insert(name.to_owned())
            || !["gpu", "cpu", "both"].contains(&runs_on)
        {
            return false;
        }
        loopback_http_url(url)
    })
}

fn loopback_http_url(url: &str) -> bool {
    let Some(authority) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.is_empty() || authority.contains(['/', '?', '#', '@']) {
        return false;
    }
    let (_host, port) = if let Some(ipv6) = authority.strip_prefix('[') {
        let Some((host, rest)) = ipv6.split_once(']') else {
            return false;
        };
        let Some(port) = rest.strip_prefix(':') else {
            return false;
        };
        if host != "::1" {
            return false;
        }
        (host, port)
    } else {
        let Some((host, port)) = authority.rsplit_once(':') else {
            return false;
        };
        if host.contains(':')
            || !(host == "localhost"
                || host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback()))
        {
            return false;
        }
        (host, port)
    };
    !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|number| number != 0)
}
fn valid_note_folders(profile: &Mapping) -> bool {
    sequence(profile.get("note_folders")).is_some_and(|folders| {
        unique(folders, 8, |item| {
            let path = text(Some(item))?;
            (path.len() <= 255
                && !controls(path)
                && path
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | ".." | ".git")))
            .then(|| path.to_owned())
        })
    })
}

fn valid_commands(profile: &Mapping) -> bool {
    profile
        .get("workspace_commands")
        .and_then(map)
        .is_some_and(|commands| {
            commands.iter().all(|(name, value)| {
                lower_name(name, 48, b"_-")
                    && text(Some(value)).is_some_and(|path| !controls(path) && relative(path))
            })
        })
}

fn lower_name(name: &str, max: usize, punctuation: &[u8]) -> bool {
    named(name, max, |b| b.is_ascii_lowercase(), punctuation)
        && !name.bytes().any(|b| b.is_ascii_uppercase())
}

fn alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn relative(path: &str) -> bool {
    path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn unique(items: &[Value], max: usize, to_key: impl Fn(&Value) -> Option<String>) -> bool {
    let mut keys = BTreeSet::new();
    items.len() <= max
        && items
            .iter()
            .all(|item| to_key(item).is_some_and(|key| keys.insert(key)))
}

pub(super) fn review(value: Option<&Value>) -> Checked {
    let top = value
        .and_then(map)
        .filter(|m| only(m, &["larger_work"]))
        .ok_or_else(|| invalid("review must contain larger_work"))?;
    let message = "review.larger_work accepts count, focuses and pool";
    let larger = section(top, "larger_work")
        .ok()
        .filter(|m| only(m, &["count", "focuses", "pool"]))
        .ok_or_else(|| invalid(message))?;
    require(
        integer(larger.get("count")) == Some(2),
        "review.larger_work.count must be 2",
    )?;
    let focuses = sequence(larger.get("focuses")).is_some_and(|items| {
        items.len() == 2
            && unique(items, 2, |value| {
                let focus = text(Some(value))?;
                (!focus.trim().is_empty() && focus.chars().count() <= 80)
                    .then(|| focus.to_lowercase())
            })
    });
    require(
        focuses,
        "review.larger_work.focuses must name two different review focuses",
    )?;
    let pool = larger.get("pool").is_none_or(|value| {
        list_value(value, 16, |row| {
            map(row).is_some_and(|row| {
                only(row, &["role", "frontier"])
                    && text(row.get("role")).is_some_and(role_name)
                    && boolean(row, "frontier")
            })
        })
    });
    require(
        pool,
        "review.larger_work.pool must map role names to frontier flags",
    )
}

type BoardRule = (&'static str, fn(&Value) -> bool, &'static str);

#[rustfmt::skip]
const BOARD_RULES: &[BoardRule] = &[
    ("repo", |v| nonblank(Some(v)), "a non-empty string"),
    ("project", |v| nonblank(Some(v)), "a non-empty string"),
    ("max_cost", |v| text(Some(v)).is_some_and(cost), "a positive USD amount as a string"),
    ("safety_ceiling_hours", |v| bounded(Some(v), 8), "an integer from 1 to 8"),
    ("auto_sessions", |v| bounded(Some(v), 8), "an integer from 1 to 8"),
    ("paused", |v| matches!(v, Value::Bool(_)), "true or false"),
    ("session_idle_hours", |v| bounded(Some(v), 168), "an integer from 1 to 168"),
    ("needs_label", |v| text(Some(v)).is_some_and(|s| named(s, 50, alnum, b"._:-")), "a valid label name"),
    ("question_recipient", question_recipient, "a short non-empty name"),
    ("chat_cards", chat_cards, "a list of unique positive issue numbers"),
    ("private_roots", private_roots, "a list of unique safe top-level folder names"),
    ("agent_room", agent_room, "specify a repository, issue number and bounded comment count"),
    ("required_checks", |v| list_value(v, 16, check_row), "contain bounded repository, cwd and argv entries"),
    ("source_paths", source_paths, "list relative source files or directories"),
];

pub(super) fn board(value: Option<&Value>) -> Checked {
    let board = value
        .and_then(map)
        .ok_or_else(|| invalid("board must be a mapping"))?;
    let unknown: BTreeSet<_> = board
        .keys()
        .filter(|key| !BOARD_RULES.iter().any(|rule| rule.0 == *key))
        .collect();
    if !unknown.is_empty() {
        return Err(invalid(format!(
            "unknown keys: {}",
            unknown.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    for (key, valid, expectation) in BOARD_RULES {
        if board.get(key).is_some_and(|v| !valid(v)) {
            let verb = if matches!(*key, "agent_room" | "required_checks" | "source_paths") {
                "must"
            } else {
                "must be"
            };
            return Err(invalid(format!("board.{key} {verb} {expectation}")));
        }
    }
    Ok(())
}

fn question_recipient(value: &Value) -> bool {
    nonblank(Some(value)) && text(Some(value)).is_some_and(|name| name.chars().count() <= 80)
}

fn chat_cards(value: &Value) -> bool {
    sequence(Some(value))
        .is_some_and(|items| unique(items, 100, |v| positive(Some(v)).map(str::to_owned)))
}

fn private_roots(value: &Value) -> bool {
    sequence(Some(value)).is_some_and(|items| {
        unique(items, 100, |v| {
            let root = text(Some(v))?;
            named(root, 64, |b| alnum(b) || b == b'_', b"_-").then(|| root.to_ascii_lowercase())
        })
    })
}

fn agent_room(value: &Value) -> bool {
    matches!(value, Value::Null)
        || map(value).is_some_and(|row| {
            only(row, &["repo", "issue", "comments"])
                && repo(row.get("repo"))
                && positive(row.get("issue")).is_some()
                && bounded(row.get("comments"), 100)
        })
}

fn source_paths(value: &Value) -> bool {
    sequence(Some(value)).is_some_and(|items| {
        !items.is_empty()
            && items.len() <= 32
            && items.iter().all(|v| {
                text(Some(v)).is_some_and(|path| {
                    named(path, 240, |b| alnum(b) || b == b'_', b"_./ -")
                        && path
                            .split('/')
                            .all(|part| !part.is_empty() && !part.starts_with('.'))
                })
            })
    })
}

fn check_row(row: &Value) -> bool {
    map(row).is_some_and(|m| {
        only(m, &["repo", "cwd", "argv"])
            && repo(m.get("repo"))
            && text(m.get("cwd")).is_some_and(|path| path.is_empty() || relative(path))
            && sequence(m.get("argv")).is_some_and(|args| {
                (1..=32).contains(&args.len())
                    && args.iter().all(|arg| {
                        text(Some(arg)).is_some_and(|s| {
                            !s.is_empty() && s.chars().count() <= 4096 && !s.contains('\0')
                        })
                    })
            })
    })
}

fn list_value(value: &Value, max: usize, valid: impl Fn(&Value) -> bool) -> bool {
    sequence(Some(value)).is_some_and(|items| items.len() <= max && items.iter().all(valid))
}

fn repo(value: Option<&Value>) -> bool {
    text(value)
        .and_then(|s| s.split_once('/'))
        .is_some_and(|(owner, name)| {
            named(owner, usize::MAX, |b| b.is_ascii_alphanumeric(), b"-")
                && !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
}

fn bounded(value: Option<&Value>, max: i64) -> bool {
    integer(value).is_some_and(|n| (1..=max).contains(&n))
}
fn positive(value: Option<&Value>) -> Option<&str> {
    if let Some(Value::Integer(s)) = value {
        (!s.starts_with('-') && s != "0").then_some(s)
    } else {
        None
    }
}
fn nonblank(value: Option<&Value>) -> bool {
    text(value).is_some_and(|s| !s.trim().is_empty() && !controls(s))
}
fn cost(s: &str) -> bool {
    let digits =
        |part: &str| (1..=6).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    s.split_once('.')
        .map_or_else(|| digits(s), |(a, b)| digits(a) && digits(b))
        && s.bytes().any(|b| (b'1'..=b'9').contains(&b))
}

pub(super) fn update_source(value: Option<&str>, home: &Path) -> Result<String, &'static str> {
    let form = "update source must be an absolute path, ~/ path, or owner/repo · ref";
    let value = value
        .filter(|value| !value.is_empty())
        .ok_or("update source must not be empty")?;
    if value.chars().any(|c| c.is_control() || matches!(c, '\u{ad}' | '\u{61c}' | '\u{70f}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}')) {
        return Err("update source must not contain control or bidirectional characters");
    }
    if value.starts_with('/') || value.starts_with("~/") {
        return local_source(value, home);
    }
    if value.starts_with('~') {
        return Err("only ~/ home paths are supported for local update sources");
    }
    let (repo, git_ref) = value
        .split_once(" · ")
        .filter(|(_, tail)| !tail.contains(" · "))
        .ok_or(form)?;
    let (owner, name) = repo
        .split_once('/')
        .filter(|(_, name)| !name.contains('/'))
        .ok_or("GitHub update source must be owner/repo · ref")?;
    let tail = |s: &str, extra| {
        s.bytes()
            .last()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == extra)
    };
    if !named(owner, 39, |b| b.is_ascii_alphanumeric(), b"-")
        || !tail(owner, 0)
        || !named(
            name,
            100,
            |b| b.is_ascii_alphanumeric() || b == b'_',
            b"._-",
        )
        || !(tail(name, b'_') || name.ends_with('-'))
        || !valid_ref(git_ref)
    {
        return Err("GitHub update source must use a valid owner/repo and Git ref");
    }
    Ok(value.into())
}

fn valid_ref(value: &str) -> bool {
    !value.is_empty()
        && value.is_ascii()
        && value != "@"
        && !value.starts_with('-')
        && !value.ends_with('.')
        && !value.contains("..")
        && !value.contains("@{")
        && !value.contains([' ', '~', '^', ':', '?', '*', '[', '\\'])
        && value
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

fn local_source(value: &str, home: &Path) -> Result<String, &'static str> {
    let path = match value.strip_prefix("~/") {
        Some(relative) if home.is_absolute() => {
            PathBuf::from(format!("{}/{}", home.display(), relative))
        }
        Some(_) => return Err("update source home path could not be expanded"),
        None => PathBuf::from(value),
    };
    let mut normalized = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::Normal(name) => normalized.push(name),
            Component::ParentDir => {
                normalized.pop();
            }
            _ => (),
        }
    }
    Ok(match normalized.strip_prefix(home) {
        Ok(relative) if relative.as_os_str().is_empty() => "~/".into(),
        Ok(relative) => format!("~/{}", relative.display()),
        Err(_) => normalized.display().to_string(),
    })
}

#[cfg(test)]
mod note_folder_tests {
    use super::*;

    #[test]
    fn note_folders_are_unique_relative_paths() {
        for (text, valid) in [
            ("note_folders: []", true),
            ("note_folders: [.brain, current, notes/daily]", true),
            ("note_folders: [../outside]", false),
            ("note_folders: [/absolute]", false),
            ("note_folders: [.git]", false),
            ("note_folders: [current, current]", false),
        ] {
            let Value::Mapping(profile) = crate::core::yaml::parse_bytes(text.as_bytes()).unwrap()
            else {
                panic!("expected mapping")
            };
            assert_eq!(valid_note_folders(&profile), valid, "{text}");
        }
    }
}
