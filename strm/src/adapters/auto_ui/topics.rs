use super::{board_auto, private_events, unsafe_auto};
use crate::{
    adapters::{automation::stamp, board_launch},
    usecases::dash::safe_label,
};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

pub(crate) struct Topic {
    pub label: String,
    pub number: u32,
    pub repo: String,
    pub live: Option<bool>,
    pub model: Option<String>,
    pub runs: Vec<Run>,
    pub current: Option<PathBuf>,
}

pub(crate) struct Run {
    pub started: Option<u64>,
    pub result: &'static str,
    story: Option<u32>,
    pub(super) offset: u64,
}

impl Run {
    pub fn summary(&self) -> String {
        let when = self.started.map_or_else(|| "Time unknown".into(), stamp);
        format!("{when} · {}", self.detail())
    }

    pub fn detail(&self) -> std::borrow::Cow<'static, str> {
        match self.story {
            Some(n) => format!("Story #{n} · {}", self.result).into(),
            None => self.result.into(),
        }
    }
}

pub(super) fn outcome(line: &str) -> Option<&'static str> {
    match line {
        "Card finished" => Some("Worker finished"),
        "Card stopped" => Some("Stopped"),
        "Operator took over" => Some("Taken over"),
        _ => None,
    }
}

struct Entry {
    repo: String,
    number: u32,
    run: Run,
}

// Read only complete, bounded records. Older installations mixed several boards
// in one file. A waiting marker repeats the start; it isn't a second run.
fn entries(
    path: &Path,
    current: bool,
    owner: Option<Option<u32>>,
    rows: &mut Vec<Topic>,
    by_topic: &mut BTreeMap<(String, u32, bool), usize>,
) -> io::Result<()> {
    super::generation(path)?;
    let file = match private_events(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let meta = file.metadata()?;
    let topic = board_auto::topic(path)?;
    let model = board_auto::session_model(path)?.filter(|m| safe_label(m));
    let mut reader = BufReader::new(file.take(meta.len()));
    let mut line = String::new();
    let mut runs: Vec<Entry> = Vec::new();
    let mut offset = 0;
    let mut timestamp_due = false;
    while offset < meta.len() {
        line.clear();
        let len = (&mut reader).take(4096).read_line(&mut line)?;
        if !line.ends_with('\n') {
            if len == 4096 {
                return Err(unsafe_auto());
            }
            break;
        }
        offset += len as u64;
        let event = line.trim_end();
        let timestamp = std::mem::take(&mut timestamp_due);
        let start = event
            .strip_suffix(" · starting")
            .or_else(|| event.strip_suffix(" · running"));
        let number = start
            .and_then(|s| s.rsplit_once(" #")?.1.parse::<u32>().ok())
            .filter(|n| *n > 0)
            .or_else(|| board_auto::card_number(event));
        if let Some(number) = number {
            if start.is_none() && runs.last().is_some_and(|r| r.number == number) {
                continue;
            }
            let repo = start
                .and_then(|s| s.rsplit_once(" #"))
                .map(|(repo, _)| repo)
                .filter(|repo| board_launch::valid_repo(repo) && safe_label(repo));
            if let Some((expected, n, _)) = &topic {
                if *n != number
                    || repo.is_some_and(|r| !r.eq_ignore_ascii_case(expected))
                    || !safe_label(expected)
                {
                    return Err(unsafe_auto());
                }
            }
            let repo = topic
                .as_ref()
                .map(|t| t.0.as_str())
                .or(repo)
                .unwrap_or_default()
                .to_ascii_lowercase();
            runs.push(Entry {
                repo,
                number,
                run: Run {
                    started: None,
                    result: "No final event",
                    story: None,
                    offset,
                },
            });
            timestamp_due = start.is_some();
        } else if let Some(entry) = runs.last_mut() {
            if let Some(seconds) = event.strip_prefix("Started at ").filter(|_| timestamp) {
                entry.run.started = seconds
                    .parse()
                    .ok()
                    .filter(|t| (1..=253402300799).contains(t));
            } else if let Some(story) = event.strip_prefix("Story #") {
                entry.run.story = story.parse::<u32>().ok().filter(|n| *n > 0);
            } else if let Some(result) = outcome(event) {
                entry.run.result = result;
            }
        }
    }
    if let Some(entry) = runs.last_mut() {
        entry.run.offset = offset;
    }
    let epic = topic.is_some_and(|t| t.2);
    for (
        i,
        Entry {
            repo,
            number,
            mut run,
        },
    ) in runs.into_iter().rev().enumerate()
    {
        let key = (repo.clone(), number, epic);
        if let Some(index) = by_topic.get(&key) {
            rows[*index].runs.push(run);
            continue;
        }
        by_topic.insert(key, rows.len());
        let active = current && i == 0;
        let live = match (active, owner) {
            (false, _) | (_, Some(None)) => Some(false),
            (true, Some(Some(pid))) => board_auto::live_writer(pid, &meta),
            (true, None) => None,
        };
        if live == Some(true) && run.result == "No final event" {
            run.result = "Running";
        }
        let kind = if epic { "Epic" } else { "Card" };
        let mut label = format!("{kind} #{number}");
        if !repo.is_empty() {
            label.push_str(" · ");
            label.push_str(&repo);
        }
        rows.push(Topic {
            label,
            number,
            repo,
            live,
            model: model.clone(),
            runs: vec![run],
            current: (active && (owner == Some(None) || live == Some(true)))
                .then(|| path.to_owned()),
        });
    }
    Ok(())
}

pub(crate) fn topics(home: &Path, owner: Option<Option<u32>>, history: bool) -> (Vec<Topic>, bool) {
    let mut incomplete = false;
    let mut rows = Vec::new();
    let current = board_auto::current(home).unwrap_or_else(|_| {
        incomplete = true;
        None
    });
    let mut paths = if history {
        board_auto::history(home).unwrap_or_else(|_| {
            incomplete = true;
            Vec::new()
        })
    } else {
        Vec::new()
    };
    if let Some(path) = &current {
        paths.retain(|p| p != path);
        paths.push(path.clone());
    }
    paths.sort_by_cached_key(|path| {
        std::cmp::Reverse((
            Some(path) == current.as_ref(),
            path.join("events.log")
                .symlink_metadata()
                .and_then(|m| m.modified())
                .ok(),
        ))
    });
    let mut by_topic = BTreeMap::new();
    for path in paths {
        if entries(
            &path,
            current.as_ref() == Some(&path),
            owner,
            &mut rows,
            &mut by_topic,
        )
        .is_err()
        {
            incomplete = true;
        }
    }
    (rows, incomplete)
}
