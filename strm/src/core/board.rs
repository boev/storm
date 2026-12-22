use std::io;

use super::yaml::{Mapping, Value};

const REPORT_MARKER: &str = "<!-- storm-board-report -->";
const CONTRACT: &str = include_str!("../../../packs/board/contract.yml");
const DEFAULT_MANUAL_LABEL: &str = "manual";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum Lane {
    Backlog,
    Ready,
    Running,
    Review,
    Blocked,
    Done,
}

impl Lane {
    pub(crate) const ALL: [Lane; 6] = [
        Lane::Backlog,
        Lane::Ready,
        Lane::Running,
        Lane::Review,
        Lane::Blocked,
        Lane::Done,
    ];

    fn key(self) -> &'static str {
        match self {
            Lane::Backlog => "Backlog",
            Lane::Ready => "Ready",
            Lane::Running => "Running",
            Lane::Review => "Review",
            Lane::Blocked => "Blocked",
            Lane::Done => "Done",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Card {
    pub(crate) number: u32,
    pub(crate) node: String,
    pub(crate) body: String,
    pub(crate) title: String,
    pub(crate) labels: Vec<String>,
    pub(crate) assignees: Vec<String>,
    pub(crate) closed: bool,
}

impl Card {
    pub(crate) fn parse(value: &Value) -> io::Result<Card> {
        let map = mapping(value, "card")?;
        let number = positive_u32(required(map, "number")?, "card.number")?;
        let node = nonempty_text(required(map, "node_id")?, "card.node_id", 255)?;
        let title = safe_text(optional(map, "title"), "card.title", 1024)?;
        let body = safe_text(optional(map, "body"), "card.body", 65536)?;
        let labels = names(optional(map, "labels"), "labels", "name")?;
        let assignees = names(optional(map, "assignees"), "assignees", "login")?;
        let closed = match optional(map, "state") {
            Some(Value::String(state)) if state.eq_ignore_ascii_case("open") => false,
            Some(Value::String(state)) if state.eq_ignore_ascii_case("closed") => true,
            Some(Value::Bool(closed)) => *closed,
            _ => return Err(invalid("card.state must be open, closed, or a boolean")),
        };
        Ok(Card {
            number,
            node,
            body,
            title,
            labels,
            assignees,
            closed,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Policy {
    pub(crate) card_rule: String,
    pub(crate) statuses: Vec<String>,
    pub(crate) labels: Vec<Option<String>>,
    pub(crate) manual_label: Option<String>,
    pub(crate) needs_label: Option<String>,
    pub(crate) chat_cards: Vec<u32>,
    pub(crate) agent_room: Option<u32>,
    pub(crate) question_recipient: Option<String>,
}

impl Policy {
    pub(crate) fn parse(value: &Value) -> io::Result<Policy> {
        let defaults = super::yaml::parse(CONTRACT).map_err(|error| invalid(error.to_string()))?;
        let defaults = mapping(&defaults, "shipped contract")?;
        let input = mapping(value, "board contract")?;
        for (key, _) in input.iter() {
            if !matches!(
                key,
                "version"
                    | "card_rule"
                    | "lanes"
                    | "roles"
                    | "wip_limit"
                    | "chat_issue"
                    | "status_issue"
                    | "manual_label"
                    | "needs_label"
                    | "chat_cards"
                    | "agent_room"
                    | "question_recipient"
                    | "review_pool"
                    | "review_count"
                    | "review_focus"
            ) {
                return Err(invalid(format!("unknown board contract key {key}")));
            }
        }
        let merged = merge_mapping(defaults, input);
        let version = positive_u32(required(&merged, "version")?, "version")?;
        if version != 1 {
            return Err(invalid("contract version must be 1"));
        }
        let card_rule = nonempty_text(required(&merged, "card_rule")?, "card_rule", 255)?;
        if card_rule.starts_with('/')
            || card_rule.contains('\\')
            || card_rule
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(invalid("card_rule must be a safe relative path"));
        }

        let lanes = mapping(required(&merged, "lanes")?, "lanes")?;
        only_keys(
            lanes,
            &["Backlog", "Ready", "Running", "Review", "Blocked", "Done"],
            "lanes",
        )?;
        let mut statuses = Vec::with_capacity(6);
        let mut labels = Vec::with_capacity(6);
        let mut seen_status = Vec::new();
        let mut seen_labels = Vec::new();
        for lane in Lane::ALL {
            let entry = mapping(required(lanes, lane.key())?, lane.key())?;
            only_keys(entry, &["status", "label"], lane.key())?;
            let status =
                required(entry, "status").and_then(|v| nonempty_text(v, "lane status", 80))?;
            if seen_status
                .iter()
                .any(|seen: &String| seen.eq_ignore_ascii_case(&status))
            {
                return Err(invalid("lane statuses must be unique"));
            }
            seen_status.push(status.clone());
            let label = match required(entry, "label")? {
                Value::Null => None,
                value => Some(nonempty_text(value, "lane label", 50)?),
            };
            if let Some(label) = &label {
                if seen_labels
                    .iter()
                    .any(|seen: &String| seen.eq_ignore_ascii_case(label))
                {
                    return Err(invalid("lane labels must be unique"));
                }
                seen_labels.push(label.clone());
            } else if matches!(
                lane,
                Lane::Ready | Lane::Running | Lane::Review | Lane::Blocked
            ) {
                return Err(invalid(format!("{} lane requires a label", lane.key())));
            }
            statuses.push(status);
            labels.push(label);
        }

        let roles = mapping(required(&merged, "roles")?, "roles")?;
        only_keys(roles, &["owner", "builders"], "roles")?;
        if let Some(owner) = roles.get("owner") {
            if !matches!(owner, Value::Null) {
                nonempty_text(owner, "roles.owner", 80)?;
            }
        } else {
            return Err(invalid("roles.owner is required"));
        }
        let builders = string_list(required(roles, "builders")?, "roles.builders", 100, 80)?;
        unique_strings(&builders, "roles.builders")?;

        let chat_issue = required(&merged, "chat_issue")?;
        if !matches!(chat_issue, Value::String(s) if s == "agent_room") {
            positive_u32(chat_issue, "chat_issue")?;
        }
        if let Some(issue) = optional(&merged, "status_issue") {
            if !matches!(issue, Value::Null) {
                positive_u32(issue, "status_issue")?;
            }
        }

        let manual_label = optional_text(&merged, "manual_label", Some(DEFAULT_MANUAL_LABEL), 50)?;
        let needs_label = optional_text(&merged, "needs_label", None, 50)?;
        let chat_cards = match optional(&merged, "chat_cards") {
            None => Vec::new(),
            Some(value) => number_list(value, "chat_cards", 100)?,
        };
        unique_numbers(&chat_cards, "chat_cards")?;
        let agent_room = match optional(&merged, "agent_room") {
            None | Some(Value::Null) => None,
            Some(value) => Some(positive_u32(value, "agent_room")?),
        };
        let question_recipient = optional_text(&merged, "question_recipient", None, 80)?;
        if manual_label.as_ref().is_some_and(|manual| {
            seen_labels
                .iter()
                .any(|label: &String| label.eq_ignore_ascii_case(manual))
        }) || needs_label.as_ref().is_some_and(|needs| {
            seen_labels
                .iter()
                .any(|label: &String| label.eq_ignore_ascii_case(needs))
        }) {
            return Err(invalid("workflow labels must be distinct from lane labels"));
        }

        Ok(Policy {
            card_rule,
            statuses,
            labels,
            manual_label,
            needs_label,
            chat_cards,
            agent_room,
            question_recipient,
        })
    }

    pub(crate) fn status(&self, lane: Lane) -> &str {
        &self.statuses[Lane::ALL
            .iter()
            .position(|candidate| *candidate == lane)
            .unwrap_or(0)]
    }

    pub(crate) fn label(&self, lane: Lane) -> Option<&str> {
        self.labels[Lane::ALL
            .iter()
            .position(|candidate| *candidate == lane)
            .unwrap_or(0)]
        .as_deref()
    }

    pub(crate) fn lane(&self, card: &Card) -> io::Result<Lane> {
        if card.closed {
            return Ok(Lane::Done);
        }
        let matching = Lane::ALL
            .iter()
            .filter(|lane| {
                self.label(**lane).is_some_and(|label| {
                    card.labels
                        .iter()
                        .any(|found| found.eq_ignore_ascii_case(label))
                })
            })
            .copied()
            .collect::<Vec<_>>();
        if matching.len() > 1 {
            return Err(invalid("card has more than one configured lane label"));
        }
        Ok(matching.first().copied().unwrap_or(Lane::Backlog))
    }

    pub(crate) fn is_chat(&self, number: u32) -> bool {
        self.agent_room == Some(number) || self.chat_cards.contains(&number)
    }

    pub(crate) fn skip(&self, card: &Card, login: &str) -> Option<String> {
        if card.closed {
            return Some("not an open issue".into());
        }
        if self.is_chat(card.number) {
            return Some("reserved chat card".into());
        }
        if !card
            .assignees
            .iter()
            .any(|assignee| assignee.eq_ignore_ascii_case(login))
        {
            return Some("not assigned to the pickup account".into());
        }
        if self.manual_label.as_ref().is_some_and(|manual| {
            card.labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(manual))
        }) {
            return Some("reserved for manual work".into());
        }
        let lane = match self.lane(card) {
            Ok(lane) => lane,
            Err(_) => return Some("card has overlapping lane labels".into()),
        };
        if lane != Lane::Ready {
            return Some("Ready label is no longer present".into());
        }
        if self.needs_label.as_ref().is_some_and(|needs| {
            card.labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(needs))
        }) || self.label(Lane::Blocked).is_some_and(|blocked| {
            card.labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(blocked))
        }) {
            return Some("waiting on the owner or blocked".into());
        }
        None
    }
}

pub(crate) fn ready_event(
    events: &[Value],
    ready: &str,
    members: &[String],
) -> Result<(String, u64), String> {
    let mut latest: Option<(&Value, &str, u64)> = None;
    for event in events {
        let Some(map) = as_mapping(event) else {
            continue;
        };
        let action = map.get("event").and_then(as_str);
        if !matches!(action, Some("labeled" | "unlabeled")) {
            continue;
        }
        let Some(label) = map
            .get("label")
            .and_then(as_mapping)
            .and_then(|label| label.get("name"))
            .and_then(as_str)
        else {
            continue;
        };
        if !label.eq_ignore_ascii_case(ready) {
            continue;
        }
        let Some(date) = map
            .get("created_at")
            .and_then(as_str)
            .filter(|date| !date.is_empty())
        else {
            return Err("invalid ready-label event timestamp".into());
        };
        let Some(id) = map.get("id").and_then(as_u64).filter(|id| *id != 0) else {
            return Err("invalid ready-label event id".into());
        };
        if latest.is_none_or(|(_, latest_date, latest_id)| (date, id) > (latest_date, latest_id)) {
            latest = Some((event, date, id));
        }
    }
    let Some((event, date, id)) = latest else {
        return Err("no ready-label event was recorded".into());
    };
    let map = as_mapping(event).ok_or_else(|| "invalid ready-label event".to_owned())?;
    if map.get("event").and_then(as_str) != Some("labeled") {
        return Err("latest ready-label event removed readiness".into());
    }
    let actor = map
        .get("actor")
        .and_then(as_mapping)
        .and_then(|actor| actor.get("login"))
        .and_then(as_str)
        .ok_or_else(|| "ready label was not applied by a trusted team member".to_owned())?;
    if !members
        .iter()
        .any(|member| member.eq_ignore_ascii_case(actor))
    {
        return Err("ready label was not applied by a trusted team member".into());
    }
    Ok((date.to_owned(), id))
}

pub(crate) fn report(state: &str, summary: &str, evidence: &[String]) -> String {
    let (state_title, mark) = match state {
        "success" => ("DONE", "✅"),
        "partial" => ("PARTIAL", "⚠️"),
        "blocked" => ("BLOCKED", "⛔"),
        "question" => ("Question", "❓"),
        "requeued" => ("BACK TO READY", "🔁"),
        _ => ("BLOCKED", "⛔"),
    };
    let header = if state == "question" {
        "❓ Storm → team".to_owned()
    } else {
        format!("⚡ Storm → reviewer · REPORT {mark}")
    };
    let mut result = format!(
        "{header}\n{REPORT_MARKER}\n\n{state_title}\n\n{}",
        safe_report_text(summary, 4000)
    );
    for item in evidence
        .iter()
        .map(|item| safe_report_text(item, 1000))
        .filter(|item| !item.is_empty())
    {
        result.push_str("\n\n- ");
        result.push_str(&item);
    }
    result
}

fn safe_report_text(text: &str, max: usize) -> String {
    text.chars()
        .filter(|ch| *ch == '\n' || *ch == '\t' || !ch.is_control())
        .take(max)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn merge_mapping(defaults: &Mapping, input: &Mapping) -> Mapping {
    let mut merged = defaults.clone();
    for (key, value) in input.iter() {
        merged.insert(key.to_owned(), value.clone());
    }
    merged
}

fn only_keys(map: &Mapping, expected: &[&str], name: &str) -> io::Result<()> {
    if map.keys().any(|key| !expected.contains(&key))
        || expected.iter().any(|key| !map.contains_key(key))
    {
        return Err(invalid(format!("{name} has missing or unknown keys")));
    }
    Ok(())
}
fn mapping<'a>(value: &'a Value, name: &str) -> io::Result<&'a Mapping> {
    as_mapping(value).ok_or_else(|| invalid(format!("{name} must be an object")))
}

fn as_mapping(value: &Value) -> Option<&Mapping> {
    if let Value::Mapping(map) = value {
        Some(map)
    } else {
        None
    }
}

fn required<'a>(map: &'a Mapping, key: &str) -> io::Result<&'a Value> {
    map.get(key)
        .ok_or_else(|| invalid(format!("missing {key}")))
}

fn optional<'a>(map: &'a Mapping, key: &str) -> Option<&'a Value> {
    map.get(key)
}

fn as_str(value: &Value) -> Option<&str> {
    if let Value::String(text) = value {
        Some(text)
    } else {
        None
    }
}

fn text(value: &Value, name: &str) -> io::Result<String> {
    as_str(value)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("{name} must be non-empty text")))
}

fn nonempty_text(value: &Value, name: &str, max: usize) -> io::Result<String> {
    let text = text(value, name)?;
    if text.trim() != text || text.len() > max || text.chars().any(char::is_control) {
        return Err(invalid(format!("{name} is invalid")));
    }
    Ok(text)
}

fn safe_text(value: Option<&Value>, name: &str, max: usize) -> io::Result<String> {
    let Some(value) = value else {
        return Ok(String::new());
    };
    if matches!(value, Value::Null) {
        return Ok(String::new());
    }
    let text = as_str(value).ok_or_else(|| invalid(format!("{name} must be text or null")))?;
    Ok(text
        .chars()
        .filter(|ch| *ch == '\n' || *ch == '\r' || *ch == '\t' || !ch.is_control())
        .take(max)
        .collect())
}

fn names(value: Option<&Value>, name: &str, key: &str) -> io::Result<Vec<String>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Value::Sequence(items) = value else {
        return Err(invalid(format!("{name} must be a list")));
    };
    items
        .iter()
        .map(|item| {
            let name_value = match item {
                Value::Mapping(map) => required(map, key)?,
                value => value,
            };
            nonempty_text(name_value, name, 80)
        })
        .collect()
}

fn string_list(
    value: &Value,
    name: &str,
    max_items: usize,
    max_text: usize,
) -> io::Result<Vec<String>> {
    let Value::Sequence(items) = value else {
        return Err(invalid(format!("{name} must be a list")));
    };
    if items.len() > max_items {
        return Err(invalid(format!("{name} has too many items")));
    }
    items
        .iter()
        .map(|item| nonempty_text(item, name, max_text))
        .collect()
}

fn number_list(value: &Value, name: &str, max_items: usize) -> io::Result<Vec<u32>> {
    let Value::Sequence(items) = value else {
        return Err(invalid(format!("{name} must be a list")));
    };
    if items.len() > max_items {
        return Err(invalid(format!("{name} has too many items")));
    }
    items.iter().map(|item| positive_u32(item, name)).collect()
}

fn unique_strings(items: &[String], name: &str) -> io::Result<()> {
    for (index, item) in items.iter().enumerate() {
        if items[..index]
            .iter()
            .any(|prior| prior.eq_ignore_ascii_case(item))
        {
            return Err(invalid(format!("{name} entries must be unique")));
        }
    }
    Ok(())
}

fn unique_numbers(items: &[u32], name: &str) -> io::Result<()> {
    for (index, item) in items.iter().enumerate() {
        if items[..index].contains(item) {
            return Err(invalid(format!("{name} entries must be unique")));
        }
    }
    Ok(())
}

fn as_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Integer(text) => text.parse().ok(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn positive_u32(value: &Value, name: &str) -> io::Result<u32> {
    let number = as_u64(value)
        .filter(|number| *number > 0 && *number <= u32::MAX as u64)
        .ok_or_else(|| invalid(format!("{name} must be a positive 32-bit integer")))?;
    Ok(number as u32)
}

fn optional_text(
    map: &Mapping,
    key: &str,
    default: Option<&str>,
    max: usize,
) -> io::Result<Option<String>> {
    match optional(map, key) {
        None => Ok(default.map(str::to_owned)),
        Some(Value::Null) => Ok(None),
        Some(value) => nonempty_text(value, key, max).map(Some),
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_contract() -> Policy {
        let value = super::super::yaml::parse(CONTRACT).unwrap_or(Value::Null);
        Policy::parse(&value).unwrap_or_else(|error| panic!("shipped contract: {error}"))
    }

    fn value_map(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
        Value::Mapping(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    fn card(number: u32, labels: &[&str], body: &str) -> Card {
        let labels = Value::Sequence(
            labels
                .iter()
                .map(|name| value_map([("name", Value::String((*name).into()))]))
                .collect(),
        );
        let assignees = Value::Sequence(vec![value_map([(
            "login",
            Value::String("builder".into()),
        )])]);
        Card::parse(&value_map([
            ("number", Value::Integer(number.to_string())),
            ("node_id", Value::String(format!("node-{number}"))),
            ("title", Value::String("Card".into())),
            ("body", Value::String(body.into())),
            ("labels", labels),
            ("assignees", assignees),
            ("state", Value::String("open".into())),
        ]))
        .unwrap_or_else(|error| panic!("card parse: {error}"))
    }

    #[test]
    fn shipped_policy_defaults_are_generic_and_lane_mapping_is_closed_only() {
        let policy = parse_contract();
        assert_eq!(policy.manual_label.as_deref(), Some("manual"));
        assert!(policy.chat_cards.is_empty());
        assert!(policy.agent_room.is_none());
        assert_eq!(
            policy.lane(&card(42, &["agent:ready", "manual"], "")).ok(),
            Some(Lane::Ready)
        );
    }

    #[test]
    fn overlapping_ready_running_labels_are_never_pickable() {
        let policy = parse_contract();
        let card = card(42, &["agent:ready", "agent:running"], "");
        assert!(policy.skip(&card, "builder").is_some());
    }

    #[test]
    fn latest_ready_event_must_be_a_trusted_latest_label() {
        let make_event = |action: &str, id: u64, actor: &str| {
            value_map([
                ("event", Value::String(action.into())),
                ("id", Value::Integer(id.to_string())),
                (
                    "created_at",
                    Value::String(format!("2026-01-01T00:00:{id:02}Z")),
                ),
                (
                    "label",
                    value_map([("name", Value::String("agent:ready".into()))]),
                ),
                ("actor", value_map([("login", Value::String(actor.into()))])),
            ])
        };
        let members = vec!["owner".to_owned()];
        assert_eq!(
            ready_event(
                &[make_event("labeled", 1, "owner")],
                "agent:ready",
                &members
            ),
            Ok(("2026-01-01T00:00:01Z".into(), 1))
        );
        assert!(ready_event(
            &[
                make_event("labeled", 1, "owner"),
                make_event("unlabeled", 2, "owner")
            ],
            "agent:ready",
            &members
        )
        .is_err());
        assert!(ready_event(
            &[make_event("labeled", 2, "stranger")],
            "agent:ready",
            &members
        )
        .is_err());
    }
}
