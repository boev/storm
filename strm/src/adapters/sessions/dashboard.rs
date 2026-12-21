use super::{list, Session, SystemFiles};
use crate::{
    adapters::{auto_ui, automation::Status, board_auto, launch::Tools, profile::Location},
    usecases::dash::safe_label,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

fn millis(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

// Probe OMP's ownership leases without taking one or opening the session.
fn leases(home: &Path, sessions: &[Session]) -> Option<Value> {
    let output = Command::new("/usr/bin/timeout")
        .args(["-k", "1", "10"])
        .arg(Tools::resolve(home).ok()?.omp)
        .args(["session", "lease", "--json", "--"])
        .args(sessions.iter().map(|s| &s.id))
        .current_dir(home)
        .env("PI_CONFIG_FILES", "")
        .env("OMP_SKIP_SETUP", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let report: Value = serde_json::from_slice(&output.stdout).ok()?;
    report["held"].as_array()?;
    report["unknown"].as_array()?;
    Some(report)
}

fn tail(mut file: File) -> io::Result<Vec<u8>> {
    let offset = file.metadata()?.len().saturating_sub(65536);
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(65536).read_to_end(&mut bytes)?;
    if offset > 0 {
        let skip = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |i| i + 1);
        bytes.drain(..skip);
    }
    Ok(bytes)
}

// Only fixed activity labels cross the HTTP boundary. No titles, prompts, tool
// arguments, paths or model replies, including on malformed or partial writes.
fn activity(session: &Session) -> io::Result<Vec<&'static str>> {
    let file = SystemFiles::open_regular(&session.path)?;
    if super::fingerprint(&file.metadata()?) != session.identity {
        return Err(super::unsafe_session());
    }
    let bytes = tail(file)?;
    let mut events = Vec::new();
    for line in bytes.split_inclusive(|b| *b == b'\n').rev() {
        if !line.ends_with(b"\n") {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let label = match entry["type"].as_str() {
            Some("session") => "Session opened",
            Some("model_change") => "Model changed",
            Some("compaction") => "Context compacted",
            Some("message") => match entry["message"]["role"].as_str() {
                Some("user") => "Prompt submitted",
                Some("assistant") => "Assistant response",
                Some("toolResult") => "Tool result",
                _ => continue,
            },
            _ => continue,
        };
        events.push(label);
        if events.len() == 8 {
            break;
        }
    }
    events.reverse();
    Ok(events)
}

fn auto_rows(home: &Path, owner: Option<Option<u32>>, history: bool) -> (Vec<Value>, bool) {
    let (topics, incomplete) = auto_ui::topics(home, owner, history);
    let rows = topics.into_iter().take(if history { usize::MAX } else { 1 }).map(|topic| {
        let latest = &topic.runs[0];
        let recent: Vec<_> = topic.runs.iter().take(12).map(|r| (r.started, r.detail())).collect();
        json!({"kind":"Auto", "label":topic.label, "repo":topic.repo, "card":topic.number, "live":topic.live,
            "model":topic.model, "result":latest.result, "end":latest.started.map(|s| s * 1000),
            "count":topic.runs.len(), "recent":recent})
    }).collect();
    (rows, incomplete)
}

pub(crate) fn snapshot(home: &Path) -> Value {
    let sessions = list(home);
    let mut seen = BTreeSet::new();
    let duplicates: BTreeSet<_> = sessions
        .iter()
        .filter_map(|s| (!seen.insert(&s.id)).then_some(&s.id))
        .collect();
    let mut rows = Vec::new();
    for chunk in sessions.chunks(256) {
        let report = leases(home, chunk);
        for session in chunk {
            let live = report.as_ref().and_then(|r| {
                let includes = |key: &str| {
                    r[key]
                        .as_array()
                        .is_some_and(|ids| ids.iter().any(|id| id == &session.id))
                };
                (!includes("unknown")).then(|| includes("held"))
            });
            let resume = (live == Some(false)
                && !duplicates.contains(&session.id)
                && safe_label(&session.id))
            .then_some(&session.id);
            let model = session
                .saved_model()
                .ok()
                .flatten()
                .filter(|s| safe_label(s));
            rows.push(json!({"kind":"Manual", "live":live, "start":session.timestamp, "end":millis(session.modified),
                "model":model,"steps":activity(session).unwrap_or_default(), "resume":resume}));
        }
    }
    let (auto, incomplete) = auto_rows(home, board_auto::pickup_owner(home).ok(), true);
    rows.extend(auto);
    rows.sort_by_key(|row| std::cmp::Reverse((row["live"].as_bool(), row["end"].as_u64())));
    json!({"sessions":rows, "incomplete":incomplete, "now":millis(SystemTime::now())})
}

pub(crate) fn history(home: &Path) -> Value {
    let (rows, incomplete) = auto_rows(home, board_auto::pickup_owner(home).ok(), true);
    json!({"sessions":rows, "incomplete":incomplete})
}

pub(crate) fn automation(location: &Location) -> Value {
    let status = Status::read(location);
    let (rows, incomplete) = auto_rows(&location.home, status.worker, false);
    json!({
        "pickup":status.pickup, "timer":status.timer, "last":status.last, "next":status.next,
        "checking":status.checking, "busy":status.worker.map(|pid| pid.is_some()),
        "outcome":status.outcome, "problem":status.problem, "action":status.action,
        "recent":status.recent, "lastPick":status.last_pick, "incomplete":incomplete,
        "session":rows.first(), "now":millis(SystemTime::now())
    })
}
