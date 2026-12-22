use super::{
    board_auto, board_host,
    files::SystemFiles,
    launch,
    profile::{self, Location},
};
use crate::{
    core::yaml::Value,
    ports::Files,
    usecases::board::{PickupDecision, Skips},
};
use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const HISTORY_FILE: &str = "board/pickup-checks.json";
const MAX_RECENT: usize = 24;
const MAX_HISTORY_BYTES: u64 = 64 * 1024;
const MAX_UNIX_SECONDS: u64 = 253_402_300_799;

#[derive(serde::Serialize, serde::Deserialize)]
struct Check {
    at: u64,
    repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    epic: Option<u32>,
    decision: PickupDecision,
}

pub(crate) fn pickup_on(settings: &Value) -> bool {
    launch::field(settings, "board").and_then(|board| launch::field(board, "paused"))
        != Some(&Value::Bool(true))
}
pub(crate) fn stamp(seconds: u64) -> String {
    if seconds > MAX_UNIX_SECONDS {
        return "Out of range UTC".into();
    }
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    let hour = day_seconds / 3_600;
    let minute = day_seconds % 3_600 / 60;
    let second = day_seconds % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

// Capture check time before contacting GitHub. A confirmed claim is already a
// complete pickup decision, independent of how long the worker subsequently runs.
pub(crate) fn record(
    home: &Path,
    started: SystemTime,
    repo: Option<&str>,
    decision: PickupDecision,
) -> io::Result<()> {
    let repo = repo
        .filter(|r| visible_repo(r))
        .map(str::to_ascii_lowercase);
    let at = started
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    append(
        home,
        Check {
            at,
            repo,
            epic: None,
            decision,
        },
    )
}

pub(crate) fn foreground_decision(
    home: &Path,
    started: SystemTime,
    repo: &str,
    epic: Option<u32>,
    decision: PickupDecision,
) -> String {
    let check = Check {
        at: started
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        repo: Some(repo.to_ascii_lowercase()),
        epic,
        decision,
    };
    let mut line = describe(&check, false);
    if append(home, check).is_err() {
        line.push_str(" · History not saved");
    }
    line
}

pub(crate) fn visible_repo(repo: &str) -> bool {
    super::board_launch::valid_repo(repo) && crate::usecases::dash::safe_label(repo)
}

fn history(home: &Path) -> io::Result<(Vec<Check>, Option<Vec<u8>>)> {
    let path = profile::state(home).join(HISTORY_FILE);
    let file = match board_auto::private_file(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), None)),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_HISTORY_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_HISTORY_BYTES {
        return Err(io::Error::other("Pickup history too large"));
    }
    let checks: Vec<Check> = serde_json::from_slice(&bytes)?;
    if checks.len() > MAX_RECENT
        || checks
            .iter()
            .any(|c| !(1..=MAX_UNIX_SECONDS).contains(&c.at))
    {
        return Err(io::Error::other("Invalid pickup history"));
    }
    Ok((checks, Some(bytes)))
}

fn append(home: &Path, check: Check) -> io::Result<()> {
    let root = profile::state(home);
    let _lock = SystemFiles::blocking_lock(&root.join("board/pickup-checks.lock"))?;
    let (mut checks, before) = history(home)?;
    let position = checks.partition_point(|c| c.at > check.at);
    checks.insert(position, check);
    // Keep the most recent actual pick even through a long idle period.
    if checks.len() > MAX_RECENT {
        let last_pick = checks
            .iter()
            .position(|c| matches!(c.decision, PickupDecision::Picked { .. }));
        checks.remove(if last_pick == Some(MAX_RECENT) {
            MAX_RECENT - 1
        } else {
            MAX_RECENT
        });
    }
    let data = serde_json::to_vec(&checks)?;
    if data.len() as u64 > MAX_HISTORY_BYTES {
        return Err(io::Error::other("Pickup history too large"));
    }
    SystemFiles.replace(&root.join(HISTORY_FILE), before.as_deref(), &data, 0o600)
}

fn describe(check: &Check, details: bool) -> String {
    use PickupDecision::*;
    let (mut text, skips) = match &check.decision {
        Paused => ("No pick · pickup paused".into(), None),
        Cancelled => ("No pick · check cancelled".into(), None),
        Waiting(minutes) => (
            format!("No pick · no AI provider available · next try in {minutes} min"),
            None,
        ),
        Busy => ("No pick · pickup already busy".into(), None),
        Running(n) => (format!("No pick · #{n} already running"), None),
        BoardChanged(n) => (
            format!("No pick · board changed before claiming #{n}"),
            None,
        ),
        PreparationBlocked(n) => (
            format!("No pick · #{n} blocked before claim · see board report"),
            None,
        ),
        Picked {
            number,
            milestone,
            skipped,
            ..
        } => {
            let mut line = format!("Picked #{number} · oldest eligible Ready card");
            if let Some((position, total)) = milestone {
                line.push_str(&format!(" · epic milestone {position}/{total}"));
            }
            (line, Some(skipped))
        }
        NoPick(skips) if skips.cards.is_empty() => ("No pick · no Ready cards".into(), None),
        NoPick(skips) => ("No pick".into(), Some(skips)),
        Reconciled(n) => (format!("No pick · #{n} already reported"), None),
        Failed => ("Check failed · no confirmed pickup".into(), None),
    };
    if let Some(Skips { cards, omitted }) = skips {
        let limit = if details { 3 } else { 1 };
        for card in cards.iter().take(limit) {
            text.push_str(&format!(
                " · skipped #{}: {}",
                card.number,
                card.constraint.cli_reason()
            ));
        }
        let more = cards.len().saturating_sub(limit).saturating_add(*omitted);
        if more > 0 {
            text.push_str(&format!(" · {more} more skipped"));
        }
    }
    if let Some(epic) = check.epic {
        text.push_str(&format!(" · Epic #{epic}"));
    }
    if let Some(repo) = check.repo.as_deref().filter(|r| visible_repo(r)) {
        text.push_str(" · ");
        text.push_str(repo);
    }
    text
}

pub(crate) struct Status {
    pub pickup: Option<bool>,
    pub worker: Option<Option<u32>>,
    pub checking: bool,
    pub timer: &'static str,
    pub last: Option<u64>,
    pub next: Option<u64>,
    pub outcome: Option<String>,
    pub problem: Option<&'static str>,
    pub action: Option<&'static str>,
    pub recent: Vec<(u64, String)>,
    pub last_pick: Option<(u64, String)>,
}

impl Status {
    pub(crate) fn read(location: &Location) -> Self {
        let settings = board_host::user_settings(location).ok();
        let report = output(&[
            "/usr/bin/systemctl", "--user", "show", "strm-board.timer", "strm-board.service",
            "--no-pager", "--timestamp=unix",
            "--property=Id,LoadState,ActiveState,Unit,NextElapseUSecRealtime,LastTriggerUSec,Result,ExecMainStartTimestamp,ExecMainExitTimestamp,InvocationID,ExecStart",
        ]);
        let standard_profile = location.profile == location.home.join(".config/storm/storm.yml")
            && super::profile::state(&location.home) == location.home.join(".local/state/storm");
        let launcher = location.home.join(".local/bin/strm");
        let command = format!("argv[]={} board tick ;", launcher.display());
        let report = report.as_deref().unwrap_or_default();
        let exec = property(report, "ExecStart");
        let different = !report.is_empty()
            && (!standard_profile || (!exec.is_empty() && !exec.contains(&command)));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let history = history(&location.home);
        let mut status = Self::from_units(
            settings.as_ref(),
            if different { "" } else { report },
            now,
            |id| {
                if matches!(&history, Ok((checks, _)) if checks.is_empty()) {
                    last_result(id)
                } else {
                    None
                }
            },
        );
        if different {
            status.timer = "Unverified";
            if status.pickup == Some(true)
                && status.action == Some("systemctl --user status strm-board.timer")
            {
                status.problem = Some("Cannot match timer to this profile");
                status.action = Some("systemctl --user status strm-board.service");
            }
        }
        status.worker = board_auto::pickup_owner(&location.home).ok();
        match history {
            Ok((checks, _)) => {
                let latest = checks
                    .first()
                    .filter(|c| status.last.is_none_or(|at| c.at >= at));
                if let Some(check) = latest {
                    status.last = Some(check.at);
                    status.outcome = Some(describe(check, false));
                }
                if !latest.is_some_and(|c| matches!(c.decision, PickupDecision::Picked { .. })) {
                    status.last_pick = checks
                        .iter()
                        .find(|c| matches!(c.decision, PickupDecision::Picked { .. }))
                        .map(|c| (c.at, describe(c, false)));
                }
                status.recent = checks.iter().map(|c| (c.at, describe(c, true))).collect();
            }
            Err(_) => {
                status.problem = Some("Pickup history unavailable");
                status.action = Some("strm doctor");
            }
        }
        status
    }

    fn from_units(
        settings: Option<&Value>,
        report: &str,
        now: u64,
        result: impl FnOnce(&str) -> Option<String>,
    ) -> Self {
        let unit = |name| {
            report
                .split("\n\n")
                .find(|s| property(s, "Id") == name)
                .unwrap_or_default()
        };
        let timer = unit("strm-board.timer");
        let service = unit("strm-board.service");
        let active = property(timer, "ActiveState") == "active";
        let running = matches!(
            property(service, "ActiveState"),
            "activating" | "active" | "deactivating"
        );
        let failed = property(service, "ActiveState") == "failed"
            || (!running && !matches!(property(service, "Result"), "" | "success"));
        let scheduled = active
            && property(timer, "Unit") == "strm-board.service"
            && property(service, "LoadState") == "loaded";
        let next = timestamp(timer, "NextElapseUSecRealtime").filter(|_| scheduled && !running);
        let last = if running {
            None
        } else {
            timestamp(service, "ExecMainStartTimestamp")
                .or_else(|| timestamp(service, "ExecMainExitTimestamp"))
        };
        let missed = timestamp(timer, "LastTriggerUSec").is_some_and(|trigger| {
            !running
                && now > trigger + 60
                && last.is_none_or(|start| start + 1 < trigger)
                && timestamp(service, "ExecMainExitTimestamp").is_none_or(|exit| exit < trigger)
        });
        let pickup = settings.map(pickup_on);
        let timer_state = match property(timer, "LoadState") {
            "" => "Unavailable",
            "not-found" => "Not installed",
            "masked" => "Masked",
            "loaded" if active => "Active",
            "loaded" if property(timer, "ActiveState") == "inactive" => "Stopped",
            _ => "Failed",
        };
        let mut status = Self {
            pickup,
            worker: None,
            checking: running,
            timer: timer_state,
            last,
            next,
            outcome: if running {
                Some("Check in progress".into())
            } else if failed {
                Some("Check failed".into())
            } else if last.is_some() {
                result(property(service, "InvocationID"))
            } else {
                None
            },
            problem: None,
            action: None,
            recent: Vec::new(),
            last_pick: None,
        };
        let timer_check = "systemctl --user status strm-board.timer";
        let service_check = "systemctl --user status strm-board.service";
        let issue = match settings {
            None => ("Settings unavailable", "strm doctor"),
            Some(config) if launch::setting(config, &["board", "repo"]).is_none() => {
                status.next = None;
                ("No board configured", "strm setup")
            }
            Some(config) if launch::setting(config, &["board", "project"]).is_none() => {
                status.next = None;
                ("Board project missing", "strm setup")
            }
            _ if pickup == Some(false) => return status,
            _ if timer_state == "Unavailable" => {
                ("Schedule unknown · user service unavailable", timer_check)
            }
            _ if timer_state == "Not installed" => (
                "Timer not installed · install the board user units",
                timer_check,
            ),
            _ if timer_state == "Stopped" => ("Timer stopped", timer_check),
            _ if !active || property(timer, "Unit") != "strm-board.service" => {
                ("Timer unavailable or misconfigured", timer_check)
            }
            _ if property(service, "LoadState") != "loaded" => {
                ("Board service unavailable", service_check)
            }
            _ if failed || status.outcome.as_deref() == Some("Check blocked") => {
                ("Timer service failed", service_check)
            }
            _ if missed => ("Timer fired · service did not start", service_check),
            _ if !running && next.is_none() => ("No next check scheduled", timer_check),
            _ if !running && next.is_some_and(|at| now > at + 60) => {
                ("Board check overdue", timer_check)
            }
            _ => return status,
        };
        status.problem = Some(issue.0);
        status.action = Some(issue.1);
        status
    }

    pub(crate) fn print(&self) {
        print!("{}", self.text());
    }

    pub(crate) fn text(&self) -> String {
        use std::fmt::Write as _;

        let mut text = String::new();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let worker = match self.worker {
            Some(Some(_)) => "Busy",
            _ if self.checking => "Checking",
            Some(None) => "Idle",
            None => "Unknown",
        };
        if let Some(last) = self.last {
            let _ = writeln!(
                text,
                "Last check: {} · {}",
                stamp(last),
                self.outcome.as_deref().unwrap_or("Result unavailable")
            );
        } else {
            let _ = writeln!(text, "Last check: Not reported");
        }
        if let Some((at, decision)) = &self.last_pick {
            let _ = writeln!(text, "Last pick: {} · {decision}", stamp(*at));
        }
        let _ = writeln!(text, "Worker: {worker} · Timer: {}", self.timer);
        if let Some(problem) = self.problem {
            let _ = writeln!(text, "{problem} · {}", self.action.unwrap_or_default());
        }
        match (self.pickup, self.next) {
            (Some(false), _) => {
                let _ = writeln!(text, "Next check: Pickup off");
            }
            (Some(true), _) if self.checking => {
                let _ = writeln!(text, "Next check: After current run");
            }
            (Some(true), Some(next)) if next > now => {
                let _ = writeln!(
                    text,
                    "Next timer: in {}m {}s",
                    (next - now) / 60,
                    (next - now) % 60
                );
            }
            (Some(true), Some(_)) => {
                let _ = writeln!(text, "Next timer: Due");
            }
            _ => {
                let _ = writeln!(text, "Next check: Not reported");
            }
        }
        text
    }
}

fn output(args: &[&str]) -> Option<String> {
    let output = Command::new("/usr/bin/timeout")
        .args(["-k", "1", "2"])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())?
}

fn property<'a>(unit: &'a str, key: &str) -> &'a str {
    unit.lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(name, value)| (name == key).then_some(value))
        .unwrap_or_default()
}

fn timestamp(unit: &str, key: &str) -> Option<u64> {
    let stamp = property(unit, key)
        .strip_prefix('@')?
        .split('.')
        .next()?
        .parse()
        .ok()?;
    (1..=253402300799).contains(&stamp).then_some(stamp)
}

// Read only this service invocation, never an old success or an arbitrary log tail.
fn last_result(id: &str) -> Option<String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let line = output(&[
        "/usr/bin/journalctl",
        "--user",
        "_SYSTEMD_USER_UNIT=strm-board.service",
        &format!("_SYSTEMD_INVOCATION_ID={id}"),
        "_COMM=strm",
        "-n",
        "1",
        "--no-pager",
        "-o",
        "json",
        "--output-fields=MESSAGE",
    ])?;
    let entry = serde_json::from_str::<serde_json::Value>(&line).ok()?;
    outcome(entry["MESSAGE"].as_str()?)
}

// Never return arbitrary journal text, issue content, process names or errors.
fn outcome(line: &str) -> Option<String> {
    match line {
        "idle · 0 ready" => Some("No Ready cards".into()),
        "Board pickup paused; no card claimed." => Some("Pickup was off".into()),
        _ if line.starts_with("BLOCKED: ") => Some("Check blocked".into()),
        _ if line.starts_with("running · board pickup") => Some("Pickup already busy".into()),
        _ if line.starts_with("processed · #") => Some(format!(
            "Processed #{} · claim unknown",
            line.strip_prefix("processed · #")?.parse::<u32>().ok()?
        )),
        _ if line.starts_with("running · #") => Some(format!(
            "Board already running #{}",
            line.strip_prefix("running · #")?.parse::<u32>().ok()?
        )),
        _ => {
            let (number, reason) = line
                .strip_prefix("idle · 0 eligible · #")?
                .split_once(" skipped: ")?;
            let card = number.parse::<u32>().ok()?;
            let reason = match reason {
                "not assigned to the pickup account" => "Assign to the pickup account",
                "not an open issue" => "Issue closed",
                "Ready label is no longer present"
                | "latest ready-label event removed readiness"
                | "no ready-label event was recorded" => "Reapply the Ready label",
                "reserved for manual work" => "Manual work only",
                "reserved chat card" => "Reserved chat card",
                "card has overlapping lane labels" => "Conflicting lane labels",
                "waiting on the owner or blocked" => "Waiting on owner or blocked",
                "ready label was not applied by a trusted team member" => {
                    "Ready label needs a trusted team member"
                }
                "apply a fresh Ready label after retry approval" => {
                    "Reapply Ready after retry approval"
                }
                "two failed runs; repository owner approval required" => {
                    "Two failed runs · repository owner approval required"
                }
                "Epic needs a ## Journey checklist" => {
                    "Epic needs a ## Journey checklist with an unchecked milestone"
                }
                "Epic Journey has no milestones" => "Add an unchecked milestone under ## Journey",
                "Epic has more than one ## Journey" => "Keep one ## Journey section",
                "Epic has duplicate milestones in the same stage" => {
                    "Make milestones distinct within each stage"
                }
                "Epic has an empty milestone" => "Fill in the empty milestone",
                "all epic milestones are checked" => "All milestones complete",
                _ => "Not eligible · check Ready requirements",
            };
            Some(format!("Skipped #{card} · {reason}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::yaml;

    const UNITS: &str = "Id=strm-board.timer\nLoadState=loaded\nActiveState=active\nUnit=strm-board.service\nLastTriggerUSec=@100\nNextElapseUSecRealtime=@400\n\nId=strm-board.service\nLoadState=loaded\nActiveState=inactive\nResult=success\nExecMainStartTimestamp=@101\nInvocationID=fixture";

    #[test]
    fn distinguishes_pickup_permission_schedule_and_skipped_work() {
        let config = yaml::parse("board: {repo: fixture/board, project: Test, paused: false}")
            .unwrap_or_else(|e| panic!("{e}"));
        let read = |report: &str, now| {
            Status::from_units(Some(&config), report, now, |id| {
                assert_eq!(id, "fixture");
                outcome("idle · 0 eligible · #42 skipped: not assigned to the pickup account")
            })
        };
        let status = read(UNITS, 110);
        let running = read(
            &UNITS.replace("ActiveState=inactive", "ActiveState=activating"),
            600,
        );
        assert!(running.checking);
        assert_eq!(running.next, None);
        assert_eq!(running.problem, None);
        let wrong = read(
            &UNITS.replace("Unit=strm-board.service", "Unit=other.service"),
            110,
        );
        assert_eq!(wrong.next, None);
        assert_eq!(status.pickup, Some(true));
        assert_eq!(status.next, Some(400));
        assert_eq!(status.last, Some(101));
        assert_eq!(status.problem, None);
        assert_eq!(
            status.outcome.as_deref(),
            Some("Skipped #42 · Assign to the pickup account")
        );
        assert_eq!(read("", 110).timer, "Unavailable");
        assert_eq!(read(UNITS, 500).problem, Some("Board check overdue"));
        let stopped = read(
            &UNITS.replace("ActiveState=active", "ActiveState=inactive"),
            110,
        );
        assert_eq!(stopped.problem, Some("Timer stopped"));
        assert_eq!(stopped.next, None);
        assert_eq!(
            read(&UNITS.replace("Result=success", "Result=exit-code"), 110).problem,
            Some("Timer service failed")
        );
        assert_eq!(
            read(
                &UNITS.replace("ExecMainStartTimestamp=@101", "ExecMainStartTimestamp=@1"),
                199
            )
            .problem,
            Some("Timer fired · service did not start")
        );
        assert_eq!(
            read(
                &UNITS.replace("ActiveState=inactive", "ActiveState=activating"),
                110
            )
            .outcome
            .as_deref(),
            Some("Check in progress")
        );
    }

    #[test]
    fn only_known_result_labels_and_card_numbers_leave_the_journal() {
        assert_eq!(
            outcome("idle · 0 eligible · #42 skipped: Epic needs a ## Journey checklist")
                .as_deref(),
            Some("Skipped #42 · Epic needs a ## Journey checklist with an unchecked milestone")
        );
        assert_eq!(outcome("idle · 0 ready").as_deref(), Some("No Ready cards"));
        assert_eq!(
            outcome("processed · #42").as_deref(),
            Some("Processed #42 · claim unknown")
        );
        assert_eq!(
            outcome("BLOCKED: private").as_deref(),
            Some("Check blocked")
        );
        assert_eq!(outcome("processed · #42 private"), None);
        assert_eq!(
            outcome("idle · 0 eligible · #42 skipped: private").as_deref(),
            Some("Skipped #42 · Not eligible · check Ready requirements")
        );
    }
}
