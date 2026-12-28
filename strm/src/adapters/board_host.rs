use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use super::{
    board_auto, board_cargo,
    board_github::Gh,
    board_publish::{Checkout, ExcludedPaths},
    board_runtime,
    board_skills::{self, Selection},
    files::SystemFiles,
    launch::{self, auxiliary, field, setting},
    omp,
    profile::{self, Location},
    setup, setup_catalog,
};
use crate::{
    core::{
        board::{Card, Policy},
        board_card::{heading_title, level_two_title, section_value, strip_comments_and_fences},
        setup::string,
        yaml::{self, Mapping, Value},
    },
    ports::{
        BoardHost, BoardProgress, BoardTopic, Files, LandingNotice, PickupHolder, SettingsLock,
    },
    usecases::board::Outcome,
};

const DEFAULT_ORCHESTRATOR: &str = "openai-codex/gpt-6.2-sol";

pub(crate) struct Host<'a> {
    location: &'a Location,
    settings: &'a Value,
    policy: &'a Policy,
    repo: &'a str,
    state: PathBuf,
    prepared: RefCell<Option<Prepared>>,
    progress: Option<&'a dyn Fn(String)>,
    cancelled: Option<&'a AtomicBool>,
}

struct Prepared {
    is_epic: bool,
    skills: Selection,
    allow_agents: bool,
    model: String,
    /// The owner's other choices for the lead model, for when its provider is down.
    spares: Vec<String>,
    cost: Option<String>,
    model_roles: Value,
    execution: String,
    checks: Vec<Check>,
    deadline: Instant,
    topic: Option<BoardTopic>,
}

struct Check {
    cwd: String,
    argv: Vec<String>,
}

pub(crate) fn policy(home: &Path, settings: &Value) -> io::Result<Policy> {
    let path = omp::data_home(home).join("packs/board/contract.yml");
    let mut value = match setup::read(&path)? {
        Some(bytes) => yaml::parse_bytes(&bytes).map_err(invalid)?,
        None => Value::Mapping(Mapping::default()),
    };
    if let Value::Mapping(contract) = &mut value {
        for key in ["needs_label", "chat_cards", "question_recipient"] {
            if let (None, Some(value)) = (contract.get(key), board_value(settings, key)) {
                contract.insert(key.into(), value.clone());
            }
        }
        if contract.get("agent_room").is_none() {
            if let Some(room) = board_value(settings, "agent_room") {
                if setting(room, &["repo"]) == setting(settings, &["board", "repo"]) {
                    if let Some(issue) = field(room, "issue") {
                        contract.insert("agent_room".into(), issue.clone());
                    }
                }
            }
        }
    }
    Policy::parse(&value)
}

pub(crate) fn user_settings(location: &Location) -> io::Result<Value> {
    // Board-wide permissions never come from the caller's working directory.
    let bytes = setup::read(&location.profile)?.unwrap_or_default();
    crate::core::config::effective(&bytes, &location.home, Path::new("")).map_err(invalid)
}

pub(crate) fn agent_settings(
    location: &Location,
    number: Option<u32>,
) -> io::Result<serde_json::Value> {
    use crate::usecases::dash::safe_label;
    use serde_json::json;

    let (settings, body) = if let Some(number) = number {
        let settings = user_settings(location)?;
        let body = super::board_launch::card_body(&settings, number)?;
        (settings, body)
    } else {
        let settings = crate::usecases::config::read(
            &SystemFiles,
            &location.profile,
            &location.home,
            &location.root,
        )
        .map_err(|_| invalid("Settings unavailable"))?;
        (settings, String::new())
    };
    let empty = Value::Mapping(Mapping::default());
    let models = field(&settings, "models").unwrap_or(&empty);
    let Value::Mapping(roles) = models else {
        return Err(invalid("Invalid roles"));
    };
    let card = card_model(&body, models)?;
    let catalog = launch::Tools::resolve(&location.home)
        .and_then(|tools| setup_catalog::snapshot(&tools.omp, &location.home))
        .ok();
    // Requested choices, not a claim that execution has passed board policy.
    let mut rows = Vec::new();
    for role in std::iter::once("orchestrator").chain(
        roles
            .keys()
            .filter(|r| *r != "orchestrator" && card.allow_agents),
    ) {
        let (choices, source) = if let Some(pin) = card.pins.get(role) {
            (vec![pin.clone()], "card")
        } else if role == "orchestrator" && !roles.contains_key(role) {
            if number.is_some() {
                (vec![DEFAULT_ORCHESTRATOR.to_owned()], "default")
            } else {
                (model_choices(models, "default", &mut Vec::new()), "config")
            }
        } else {
            (model_choices(models, role, &mut Vec::new()), "config")
        };
        let mut entries = Vec::new();
        for choice in choices {
            if !safe_label(&choice) {
                continue;
            }
            let selector = setup_catalog::model_selector(&choice);
            let status = selector
                .split_once('/')
                .and_then(|(provider, _)| {
                    catalog
                        .as_ref()
                        .map(|snapshot| setup_catalog::auth_status(snapshot, provider))
                })
                .unwrap_or("unknown");
            let effort = choice
                .strip_prefix(selector)
                .and_then(|s| s.strip_prefix(':'))
                .unwrap_or("OMP default");
            entries.push(json!({"model":selector, "effort":effort, "status":status}));
        }
        let name = if safe_label(role) { role } else { "[REDACTED]" };
        rows.push(json!({"role":name, "source":source, "choices":entries}));
    }
    Ok(json!({"roles":rows, "enabled":card.allow_agents}))
}

impl<'a> Host<'a> {
    pub(crate) fn new(
        location: &'a Location,
        settings: &'a Value,
        policy: &'a Policy,
        repo: &'a str,
    ) -> Self {
        Self {
            location,
            settings,
            policy,
            repo,
            state: profile::state(&location.home)
                .join("board")
                .join(repo.to_ascii_lowercase()),
            prepared: RefCell::new(None),
            progress: None,
            cancelled: None,
        }
    }

    pub(crate) fn with_progress(
        mut self,
        progress: &'a dyn Fn(String),
        cancelled: &'a AtomicBool,
    ) -> Self {
        self.progress = Some(progress);
        self.cancelled = Some(cancelled);
        self
    }

    fn progress(&self, phase: BoardProgress, number: u32) {
        let Some(progress) = self.progress else {
            return;
        };
        let phase = match phase {
            BoardProgress::RunningWorker => "Running worker",
            BoardProgress::Checks => "Checks",
            BoardProgress::Publishing => "Publishing",
            BoardProgress::Landed => "Landed",
            BoardProgress::Blocked => "Blocked",
            BoardProgress::Review => "Review",
        };
        progress(format!("{phase} #{number}"));
    }

    fn scan(&self, cwd: &Path, bytes: Option<&[u8]>) -> io::Result<()> {
        let data = omp::data_home(&self.location.home);
        let (package, tools) = omp::locations(&data)?;
        let lock =
            yaml::parse_bytes(&SystemFiles.read(&package.join("lock.json"))?).map_err(invalid)?;
        let scanner = auxiliary(&lock, &tools, "gitleaks")
            .ok_or_else(|| invalid("Pinned Gitleaks is unavailable; no card claimed"))?;
        let mut command = Command::new("/usr/bin/timeout");
        command
            .args(["60s"])
            .arg(scanner)
            .arg(if bytes.is_some() { "stdin" } else { "dir" })
            .args(["--redact=100", "--no-banner", "--log-level", "error"])
            .current_dir(&self.location.home)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = if let Some(bytes) = bytes {
            let mut child = command.stdin(Stdio::piped()).spawn()?;
            let write = child
                .stdin
                .take()
                .ok_or_else(|| invalid("Secret scan input unavailable"))?
                .write_all(bytes);
            let status = child.wait()?;
            write?;
            status
        } else {
            command.arg(cwd).status()?
        };
        if !status.success() {
            return Err(invalid(
                "Secret scan did not clear the board input or output; inspect it locally",
            ));
        }
        Ok(())
    }

    fn plan(
        &self,
        card: &Card,
        skills: Selection,
        topic: Option<&BoardTopic>,
    ) -> io::Result<Prepared> {
        let hours = integer(self.settings, "safety_ceiling_hours").unwrap_or(3);
        let deadline = Instant::now() + Duration::from_secs(hours * 3600);
        let omp = launch::Tools::resolve(&self.location.home)?.omp;
        let available = setup_catalog::snapshot(&omp, &self.location.home)?;
        let cost = setting(self.settings, &["board", "max_cost"]);
        let models = field(self.settings, "models")
            .ok_or_else(|| invalid("No board model roles configured"))?;
        let CardModel {
            pins: card_models,
            allow_agents,
            ..
        } = card_model(&card.body, models)?;
        let card_model = card_models.get("orchestrator").map(String::as_str);
        let (model, model_source) = select_model(
            models,
            card_model,
            self.settings,
            &available,
            cost,
            omp_version(&omp),
        )?;
        let permit = |model: &str| permitted_model(model, self.settings, &available, cost);
        for (role, model) in &card_models {
            if role != "orchestrator" {
                validate_card_model(
                    role,
                    model,
                    self.settings,
                    &available,
                    cost,
                    omp_version(&omp),
                )?;
            }
        }
        let mut execution_roles = BTreeMap::new();
        let mut model_roles = Mapping::default();
        if let (true, Value::Mapping(roles)) = (allow_agents, models) {
            for role in roles.keys() {
                let (choices, source) = if let Some(model) = card_models.get(role) {
                    (vec![model.clone()], "card")
                } else {
                    let requested = model_choices(models, role, &mut Vec::new());
                    let fallback = requested.first().is_some_and(|model| !permit(model));
                    let choices = requested
                        .into_iter()
                        .filter(|model| permit(model))
                        .collect();
                    (
                        choices,
                        if fallback {
                            "config fallback"
                        } else {
                            "config"
                        },
                    )
                };
                if !choices.is_empty() {
                    model_roles.insert(role.to_owned(), string(choices.join(",")));
                    execution_roles.insert(role.to_owned(), (choices, source));
                }
            }
        }
        let execution = model_execution_line(&model, model_source, &execution_roles);
        let spares = if model_source == "config" {
            model_choices(models, "orchestrator", &mut Vec::new())
                .into_iter()
                .filter(|spare| permit(spare))
                .collect()
        } else {
            Vec::new()
        };
        let is_epic = crate::core::board_epic::is_epic(card);
        let (topic_number, topic_is_epic, topic_node) = topic
            .map_or((card.number, is_epic, card.node.as_str()), |topic| {
                (topic.number, true, topic.node.as_str())
            });
        board_auto::preflight(
            &self.location.home,
            (self.repo, topic_number, topic_is_epic),
            topic_node,
        )?;
        let checks = checks(self.settings, self.repo);
        if checks.is_empty() {
            return Err(invalid(
                "Pin board.required_checks for this repository before pickup",
            ));
        }
        Ok(Prepared {
            is_epic,
            skills,
            allow_agents,
            model,
            spares,
            cost: cost.map(str::to_owned),
            model_roles: Value::Mapping(model_roles),
            execution,
            checks,
            deadline,
            topic: topic.cloned(),
        })
    }

    fn run_candidate(
        &self,
        card: &Card,
        milestone: Option<&str>,
        plan: &Prepared,
        confirm: &dyn Fn() -> io::Result<()>,
        confirm_retention: &dyn Fn() -> io::Result<()>,
        announce: &LandingNotice<'_>,
    ) -> io::Result<Outcome> {
        let workflow = plan
            .skills
            .workflow
            .as_ref()
            .ok_or_else(|| invalid("Select a workflow skill before pickup"))?;
        if workflow.branch != format!("card/{}", card.number) {
            return Err(invalid("Workflow must use this issue's card branch"));
        }
        confirm()?;
        let checkout = Checkout::create(
            &self.state,
            self.repo,
            workflow,
            milestone,
            board_list(self.settings, "source_paths"),
            board_list(self.settings, "private_roots"),
        )?;
        self.scan(&checkout.work, None)?;
        let cargo = match board_cargo::prepare(
            &self.location.home,
            self.repo,
            &checkout.work,
            plan.deadline,
        ) {
            Ok(cache) => cache,
            Err(error) => return Ok(Outcome::infrastructure_blocked(error)),
        };
        let evidence_only = board_runtime::evidence_only(&card.body);
        if !evidence_only {
            checkout.keep(&Gh, checkout.base(), checkout.retained_tip(), confirm)?;
        }
        let retained = RefCell::new(checkout.base().to_owned());
        let last_excluded = RefCell::new(ExcludedPaths::default());
        let preserve = |patch: &[u8], title: &str| -> io::Result<String> {
            self.scan(&checkout.work, Some(patch))?;
            let mut retained = retained.borrow_mut();
            let next = checkout.checkpoint(&retained, title)?;
            if next != *retained {
                checkout.keep(&Gh, &next, Some(&retained), confirm_retention)?;
                *retained = next;
            }
            Ok(retained.clone())
        };
        let checkpoint = || {
            let (patch, excluded) = checkout.freeze()?;
            preserve(&patch, "Checkpoint Storm card")?;
            *last_excluded.borrow_mut() = excluded;
            Ok(())
        };
        let branch = format!("https://github.com/{}/tree/{}", self.repo, workflow.branch);
        let (topic_number, topic_is_epic, topic_node) = plan
            .topic
            .as_ref()
            .map_or((card.number, plan.is_epic, card.node.as_str()), |topic| {
                (topic.number, true, topic.node.as_str())
            });
        let auto = board_auto::ensure(
            &self.location.home,
            &plan.model,
            (self.repo, topic_number, topic_is_epic),
            topic_node,
        )?;
        board_auto::workspace(&auto)?;
        board_auto::transcript(&auto)?;
        self.progress(BoardProgress::RunningWorker, card.number);
        let result = board_runtime::run(board_runtime::Request {
            home: &self.location.home,
            work: &checkout.work,
            state: checkout.runtime_state(),
            cargo_home: cargo.as_deref(),
            settings: self.settings,
            question_recipient: self.policy.question_recipient.as_deref(),
            number: card.number,
            repo: self.repo,
            body: &card.body,
            skills: &plan.skills.sources,
            model_roles: &plan.model_roles,
            model: &plan.model,
            allow_agents: plan.allow_agents,
            seconds: seconds(plan.deadline)?,
            max_cost: plan.cost.as_deref(),
            auto: &auto,
            is_epic: topic_is_epic,
            checkpoint: &checkpoint,
        });
        let (mut outcome, blocker) = match result {
            Ok(result) => (
                Outcome {
                    state: result.state,
                    summary: result.summary,
                    recipient: result.recipient,
                    evidence: result.evidence,
                    followups: result.followups,
                    infrastructure_failure: false,
                    landed: None,
                },
                result.blocker,
            ),
            Err(error)
                if error.kind() == io::ErrorKind::Interrupted
                    || provider_down(&error).is_some() =>
            {
                return Err(error)
            }
            Err(error) => {
                let mut outcome = Outcome::blocked(error);
                if !evidence_only {
                    outcome
                        .evidence
                        .push(format!("Last retained checkpoint: {branch}"));
                }
                outcome.evidence.push(plan.execution.clone());
                return Ok(outcome);
            }
        };
        outcome.evidence.push(plan.execution.clone());
        if !evidence_only {
            outcome.evidence.push(format!("Kept branch: {branch}"));
        }
        // After the worker exits, use only Git objects acknowledged while its
        // writable shell was idle. A signal is not a shutdown barrier.
        if evidence_only {
            return Ok(outcome);
        }
        let ExcludedPaths { refused, dropped } = last_excluded.into_inner();
        if !dropped.is_empty() {
            outcome.evidence.push(format!(
                "Dropped untracked scratch paths: {}",
                dropped.join(", ")
            ));
        }
        if !refused.is_empty() {
            outcome.state = "blocked".into();
            outcome
                .evidence
                .push(format!("Refused paths: {}", refused.join(", ")));
        }
        let candidate = retained.into_inner();
        if outcome.state == "question" {
            return Ok(outcome);
        }
        if crate::core::board_epic::is_epic(card) && outcome.state == "partial" {
            outcome
                .evidence
                .push("Incomplete epic milestone; the candidate was retained, not landed".into());
            return Ok(outcome);
        }
        if !checkout.changes_target(&candidate)? {
            outcome.state = "blocked".into();
            outcome
                .evidence
                .push("No candidate changes against the workflow target; nothing landed".into());
            return Ok(outcome);
        }
        if blocker || !matches!(outcome.state.as_str(), "success" | "partial") {
            outcome.state = "blocked".into();
            return Ok(outcome);
        }
        let snapshot = checkout.check_projection(&candidate)?;
        self.progress(BoardProgress::Checks, card.number);
        for check in &plan.checks {
            let require_host_scenarios = self.repo.eq_ignore_ascii_case(env!("STRM_REPOSITORY"))
                && check.cwd == "strm"
                && check.uses_check_script();
            let result = if check.uses_check_script() {
                checkout.verify_check_script(&candidate, &Path::new(&check.cwd).join("check.sh"))
            } else {
                Ok(())
            };
            if let Err(error) = result.and_then(|()| {
                check.run(
                    &snapshot,
                    plan.deadline,
                    cargo.as_deref(),
                    require_host_scenarios,
                )
            }) {
                outcome.summary = error.to_string();
                outcome.state = "blocked".into();
                return Ok(outcome);
            }
            let result = if require_host_scenarios {
                "passed, including required host scenarios"
            } else {
                "passed"
            };
            outcome.evidence.push(format!(
                "Offline check: {} ({result})",
                check.argv.join(" ")
            ));
        }
        let notify = |target: &str, landed: &str, retained: &str| {
            announce(target, landed, retained, &outcome.followups)
        };
        self.progress(BoardProgress::Publishing, card.number);
        match checkout.land(&Gh, &candidate, &outcome.summary, confirm, &notify) {
            Ok(landed) => {
                outcome
                    .evidence
                    .retain(|line| !line.starts_with("Kept branch: "));
                outcome
                    .evidence
                    .push(format!("Published {landed} to {}", workflow.target));
                outcome.landed = Some(landed);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => {
                outcome.evidence.push(error.to_string());
                outcome.state = "blocked".into();
            }
        }
        Ok(outcome)
    }
}

impl BoardHost for Host<'_> {
    fn lock(&self) -> io::Result<Box<dyn SettingsLock>> {
        board_auto::lock(&self.location.home)
    }

    fn hand_pickup_holder(&self) -> Option<PickupHolder> {
        board_auto::hand_pickup_holder(&self.location.home)
    }

    fn machine(&self) -> u32 {
        board_auto::machine(&self.location.home)
    }

    fn cancelled(&self) -> bool {
        if self
            .cancelled
            .is_some_and(|cancelled| cancelled.load(Ordering::Acquire))
        {
            return true;
        }
        self.cancelled.is_some()
            && !user_settings(self.location).is_ok_and(|settings| {
                settings == *self.settings && super::automation::pickup_on(&settings)
            })
    }

    fn progress(&self, phase: BoardProgress, number: u32) {
        Host::progress(self, phase, number);
    }

    fn prepare(&self, card: &Card, topic: Option<&BoardTopic>) -> io::Result<()> {
        let skills = board_skills::checked(
            &self.location.home,
            self.settings,
            &card.body,
            card.number,
            &self.policy.card_rule,
        )?;
        if crate::core::board_epic::is_epic(card)
            && (!skills
                .sources
                .iter()
                .any(|(name, _)| name == "trunk-based-dev")
                || !skills.workflow.as_ref().is_some_and(|workflow| {
                    workflow.base == "main" && workflow.target == "main" && workflow.rebase
                }))
        {
            return Err(invalid("Epic milestones require trunk-based-dev on main"));
        }
        if skills.workflow.is_none() {
            return Err(invalid("Select an installed workflow skill before pickup"));
        }
        if skills
            .workflow
            .as_ref()
            .is_some_and(|workflow| !workflow.delete_branch)
        {
            return Err(invalid(
                "Board landing requires a workflow that deletes the exact card ref atomically",
            ));
        }
        self.scan(&self.location.home, Some(card.body.as_bytes()))?;
        for (_, text) in &skills.sources {
            self.scan(&self.location.home, Some(text.as_bytes()))?;
        }
        *self.prepared.borrow_mut() = Some(self.plan(card, skills, topic)?);
        Ok(())
    }

    fn run(
        &self,
        card: &Card,
        milestone: Option<&str>,
        confirm: &dyn Fn() -> io::Result<()>,
        confirm_retention: &dyn Fn() -> io::Result<()>,
        announce: &LandingNotice<'_>,
    ) -> io::Result<Outcome> {
        let mut plan = self
            .prepared
            .borrow_mut()
            .take()
            .ok_or_else(|| invalid("Board candidate was not prepared"))?;
        let mut down: Vec<(String, String)> = Vec::new();
        loop {
            let result =
                self.run_candidate(card, milestone, &plan, confirm, confirm_retention, announce);
            let error = match result {
                Err(error) if provider_down(&error).is_some() => error,
                result => {
                    board_auto::release(&self.location.home);
                    return result;
                }
            };
            let name = provider(&plan.model).to_owned();
            let reason = format!("{name}: {error}");
            down.push((name, reason));
            let next = plan
                .spares
                .iter()
                .find(|spare| !down.iter().any(|(name, _)| name == provider(spare)))
                .cloned();
            let reasons = down
                .iter()
                .map(|(_, reason)| reason.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            let Some(next) = next else {
                board_auto::hold(&self.location.home)?;
                return Ok(Outcome::requeued(format!(
                    "No AI provider could work on this card ({reasons}). It stays Ready."
                )));
            };
            // One limit covers the whole card. Specialists' spending is not reported here, so
            // their third counts as used.
            if let Some(limit) = plan
                .cost
                .as_deref()
                .and_then(|cost| cost.parse::<f64>().ok())
            {
                let spent = provider_down(&error).map_or(limit, |down| down.spent);
                let specialists = if plan.allow_agents { limit / 3.0 } else { 0.0 };
                let left = ((limit - spent - specialists) * 1e6).floor() / 1e6;
                if left <= 0.0 {
                    return Ok(Outcome::infrastructure_blocked(invalid(format!(
                        "The run limit was used up before another provider could continue ({reasons})"
                    ))));
                }
                plan.cost = Some(format!("{left:.6}"));
            }
            // The kept branch carries the work so far to the next model.
            plan.execution = format!(
                "{}; continued with {} ({reasons})",
                plan.execution,
                report_model(&next)
            );
            plan.model = next;
        }
    }

    fn waiting(&self) -> Option<u64> {
        // A check by hand means the owner has fixed the sign-in or plan.
        (self.progress.is_some() || board_auto::from_timer())
            .then(|| board_auto::held_minutes(&self.location.home))
            .flatten()
    }

    fn origin_tips(&self, branches: &[&str]) -> io::Result<Vec<Option<String>>> {
        super::board_publish::origin_tips(self.repo, branches)
    }

    fn scan_report(&self, report: &str) -> io::Result<()> {
        self.scan(&self.location.home, Some(report.as_bytes()))
    }
}

fn board_value<'a>(settings: &'a Value, key: &str) -> Option<&'a Value> {
    field(field(settings, "board")?, key)
}
fn integer(settings: &Value, key: &str) -> Option<u64> {
    if let Value::Integer(value) = board_value(settings, key)? {
        value.parse().ok()
    } else {
        None
    }
}
fn text(value: &Value) -> Option<&str> {
    if let Value::String(value) = value {
        Some(value)
    } else {
        None
    }
}
fn rows(value: Option<&Value>) -> &[Value] {
    if let Some(Value::Sequence(values)) = value {
        values
    } else {
        &[]
    }
}
fn board_list(settings: &Value, key: &str) -> Vec<String> {
    rows(board_value(settings, key))
        .iter()
        .filter_map(text)
        .map(str::to_owned)
        .collect()
}

fn model_choices(models: &Value, role: &str, seen: &mut Vec<String>) -> Vec<String> {
    if seen.iter().any(|name| name == role) {
        return Vec::new();
    }
    let Some(value) = field(models, role).and_then(text) else {
        return Vec::new();
    };
    seen.push(role.into());
    let mut result = Vec::new();
    for value in value.split(',').map(str::trim) {
        if let Some(alias) = value.strip_prefix('@') {
            let (role, effort) = alias
                .split_once(':')
                .map_or((alias, None), |(role, effort)| (role, Some(effort)));
            let choices = model_choices(models, role, seen);
            for choice in choices {
                result.push(effort.map_or_else(
                    || choice.clone(),
                    |effort| format!("{}:{effort}", choice.split(':').next().unwrap_or(&choice)),
                ));
            }
        } else if value.contains('/') {
            result.push(value.into());
        }
    }
    seen.pop();
    result
}

// Manual card launches use the same scoped card, model parser and budget
// checks as board execution. Pins belong to this launch, not storm.yml.
pub(crate) fn apply_card_models(
    location: &Location,
    settings: &mut Value,
    number: u32,
    omp: &Path,
) -> io::Result<()> {
    let owner = user_settings(location)?;
    let body = super::board_launch::card_body(&owner, number)?;
    let models =
        field(&owner, "models").ok_or_else(|| invalid("No board model roles configured"))?;
    let card = card_model(&body, models)?;
    if card.pins.is_empty() && card.allow_agents {
        return Ok(());
    }
    let Value::Mapping(profile) = settings else {
        return Err(invalid("Invalid settings"));
    };
    let Some(Value::Mapping(mut config)) = profile.remove("omp") else {
        return Err(invalid("Invalid OMP settings"));
    };
    let mut task = match config.remove("task") {
        Some(Value::Mapping(t)) => t,
        _ => Mapping::default(),
    };
    if !card.pins.is_empty() {
        let available = setup_catalog::snapshot(omp, &location.home)?;
        let cost = setting(&owner, &["board", "max_cost"]);
        let Some(Value::Mapping(mut roles)) = profile.remove("models") else {
            return Err(invalid("Invalid role settings"));
        };
        let mut overrides = task.remove("agentModelOverrides");
        for (role, model) in card.pins {
            validate_card_model(&role, &model, &owner, &available, cost, omp_version(omp))?;
            if role == "orchestrator" {
                roles.insert("default".into(), string(&model));
            } else if let Some(Value::Mapping(overrides)) = &mut overrides {
                // Only the pinned specialist supersedes a per-agent preference.
                overrides.remove(&role);
            }
            roles.insert(role, string(&model));
        }
        if let Some(overrides) = overrides {
            task.insert("agentModelOverrides".into(), overrides);
        }
        profile.insert("models".into(), Value::Mapping(roles));
    }
    if !card.allow_agents {
        let mut disabled = rows(task.get("disabledAgents")).to_vec();
        for role in ["advisor", "coder", "researcher", "reviewer", "reviewer-b"] {
            if !disabled.contains(&string(role)) {
                disabled.push(string(role));
            }
        }
        task.insert("disabledAgents".into(), Value::Sequence(disabled));
    }
    config.insert("task".into(), Value::Mapping(task));
    profile.insert("omp".into(), Value::Mapping(config));
    Ok(())
}

#[derive(Debug)]
struct CardModel {
    pins: BTreeMap<String, String>,
    allow_agents: bool,
    legacy_complexity: bool,
}

fn card_model(body: &str, models: &Value) -> io::Result<CardModel> {
    let prose = strip_comments_and_fences(body);
    let mut in_model = false;
    let mut found = false;
    let mut pins = BTreeMap::new();
    let mut allow_agents = true;
    let mut legacy_complexity = false;
    for line in prose.lines() {
        if heading_title(line).is_some() {
            let title = level_two_title(line).unwrap_or_default();
            legacy_complexity |= section_value(title, "Complexity").is_some();
            in_model = title.eq_ignore_ascii_case("Model");
            if in_model && std::mem::replace(&mut found, true) {
                return Err(invalid("Use only one ## Model section"));
            }
        } else if in_model {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((role, selector)) = line.split_once(':') else {
                return Err(invalid(
                    "Model entries must use role: provider/model[:effort] or agents: none",
                ));
            };
            let role = role.trim();
            let selector = selector.trim();
            if role == "agents" {
                if selector != "none" {
                    return Err(invalid("Model agents setting must be `agents: none`"));
                }
                if !std::mem::replace(&mut allow_agents, false) {
                    return Err(invalid("Model agents setting is listed more than once"));
                }
                continue;
            }
            if role.is_empty() || role.chars().any(char::is_whitespace) {
                return Err(invalid("Model role must be one configured role name"));
            }
            let Value::Mapping(configured) = models else {
                return Err(invalid("Model roles are not configured"));
            };
            if role != "orchestrator" && !configured.contains_key(role) {
                return Err(invalid(format!(
                    "Model role {role} is not configured under models"
                )));
            }
            validate_card_selector(selector)?;
            let selector = with_configured_effort(models, role, selector);
            if pins.insert(role.to_owned(), selector).is_some() {
                return Err(invalid(format!(
                    "Model role {role} is listed more than once"
                )));
            }
        }
    }
    if found && pins.is_empty() && allow_agents {
        return Err(invalid(
            "Model section requires a role entry or agents: none",
        ));
    }
    Ok(CardModel {
        pins,
        allow_agents,
        legacy_complexity,
    })
}

fn validate_card_selector(value: &str) -> io::Result<()> {
    let (selector, effort) = value
        .rsplit_once(':')
        .map_or((value, None), |(selector, effort)| (selector, Some(effort)));
    if let Some(effort) = effort {
        if !setup_catalog::valid_effort(effort) {
            return Err(invalid(format!(
                "Model effort {effort:?} is unsupported; use low, medium, high, or xhigh"
            )));
        }
    }
    if selector.is_empty()
        || selector.chars().any(char::is_whitespace)
        || selector.contains(':')
        || selector
            .split_once('/')
            .is_none_or(|(provider, name)| provider.is_empty() || name.is_empty())
        || value.contains(',')
    {
        return Err(invalid(
            "Model selector must be one provider/model[:effort] value",
        ));
    }
    Ok(())
}

fn with_configured_effort(models: &Value, role: &str, selector: &str) -> String {
    if selector.rsplit_once(':').is_some() {
        return selector.to_owned();
    }
    model_choices(models, role, &mut Vec::new())
        .into_iter()
        .find(|candidate| {
            setup_catalog::model_selector(candidate) == selector
                && candidate
                    .rsplit_once(':')
                    .is_some_and(|(_, effort)| setup_catalog::valid_effort(effort))
        })
        .unwrap_or_else(|| selector.to_owned())
}

pub(super) fn lint_model(body: &str, settings: &Value) -> io::Result<bool> {
    let empty = Value::Mapping(Mapping::default());
    let models = field(settings, "models").unwrap_or(&empty);
    card_model(body, models).map(|card| card.legacy_complexity)
}

fn validate_card_model(
    role: &str,
    model: &str,
    settings: &Value,
    available: &Value,
    cost: Option<&str>,
    version: &str,
) -> io::Result<()> {
    let selector = setup_catalog::model_selector(model);
    if !setup_catalog::contains_model(available, model) {
        return Err(invalid(format!(
            "Model {selector} for {role} is not in OMP {version}'s catalog"
        )));
    }
    if !permitted_model(model, settings, available, cost) {
        return Err(invalid(format!(
            "Card model for {role} is not signed in, allowed by provider policy, and within the approved budget"
        )));
    }
    Ok(())
}

fn select_model(
    models: &Value,
    card_model: Option<&str>,
    settings: &Value,
    available: &Value,
    cost: Option<&str>,
    version: &str,
) -> io::Result<(String, &'static str)> {
    if let Some(model) = card_model {
        let selector = setup_catalog::model_selector(model);
        if !setup_catalog::contains_model(available, model) {
            return Err(invalid(format!(
                "Model {selector} not in OMP {version}'s catalog"
            )));
        }
        if !permitted_model(model, settings, available, cost) {
            return Err(invalid(
                "Card orchestrator is not signed in, allowed by provider policy, and within the approved budget",
            ));
        }
        return Ok((model.to_owned(), "card"));
    }

    if field(models, "orchestrator").is_none() {
        return if setup_catalog::contains_model(available, DEFAULT_ORCHESTRATOR)
            && permitted_model(DEFAULT_ORCHESTRATOR, settings, available, cost)
        {
            Ok((DEFAULT_ORCHESTRATOR.to_owned(), "default"))
        } else {
            Err(invalid(
                "Default Sol orchestrator is unavailable; sign in or configure models.orchestrator",
            ))
        };
    }
    model_choices(models, "orchestrator", &mut Vec::new())
        .into_iter()
        .find(|model| permitted_model(model, settings, available, cost))
        .map(|model| (model, "config"))
        .ok_or_else(|| invalid("No configured board model is signed in within the approved budget"))
}

fn provider(model: &str) -> &str {
    model
        .split_once('/')
        .map_or(model, |(provider, _)| provider)
}

fn provider_down(error: &io::Error) -> Option<&super::auto_rpc::ProviderDown> {
    error.get_ref()?.downcast_ref()
}

pub(crate) fn dashboard_model_permitted(model: &str, settings: &Value, available: &Value) -> bool {
    permitted_model(
        model,
        settings,
        available,
        setting(settings, &["board", "max_cost"]),
    )
}

fn permitted_model(model: &str, settings: &Value, available: &Value, cost: Option<&str>) -> bool {
    model.split_once('/').is_some_and(|(provider, _)| {
        setup_catalog::signed_in(available, provider)
            && allowed_provider(settings, provider)
            && (cost.is_some() || provider == "openai-codex")
    })
}

fn omp_version(omp: &Path) -> &str {
    omp.parent()
        .and_then(Path::file_name)
        .and_then(|version| version.to_str())
        .unwrap_or("unknown")
}

fn model_execution_line(
    model: &str,
    source: &str,
    roles: &BTreeMap<String, (Vec<String>, &'static str)>,
) -> String {
    let mut entries = vec![format!("orchestrator {} ({source})", report_model(model))];
    for (role, (models, source)) in roles {
        if role == "orchestrator" {
            continue;
        }
        let models = models
            .iter()
            .map(|model| report_model(model))
            .collect::<Vec<_>>()
            .join(" or ");
        entries.push(format!("{role} {models} ({source})"));
    }
    format!("Execution: {}", entries.join("; "))
}

fn report_model(model: &str) -> String {
    match model.rsplit_once(':') {
        Some((selector, effort)) if setup_catalog::valid_effort(effort) => {
            format!("{selector} [effort {effort}]")
        }
        _ => format!("{model} [effort OMP default]"),
    }
}

fn allowed_provider(settings: &Value, provider: &str) -> bool {
    let enabled = match field(settings, "providers").and_then(text) {
        Some("all") => true,
        Some("custom") => matches!(field(settings, "models"), Some(Value::Mapping(models))
            if crate::core::launch_config::configured_providers(models).contains_key(provider)),
        Some("openai") => matches!(provider, "openai" | "openai-codex"),
        Some("claude") => provider == "anthropic",
        Some("both") => matches!(provider, "openai" | "openai-codex" | "anthropic"),
        _ => false,
    };
    enabled
        && !rows(field(settings, "omp").and_then(|omp| field(omp, "disabledProviders")))
            .iter()
            .filter_map(text)
            .any(|name| name.eq_ignore_ascii_case(provider))
}

fn checks(settings: &Value, repo: &str) -> Vec<Check> {
    let mut result = Vec::new();
    for row in rows(board_value(settings, "required_checks")) {
        if setting(row, &["repo"]).is_some_and(|name| name.eq_ignore_ascii_case(repo)) {
            result.push(Check {
                cwd: setting(row, &["cwd"]).unwrap_or("").into(),
                argv: rows(field(row, "argv"))
                    .iter()
                    .filter_map(text)
                    .map(str::to_owned)
                    .collect(),
            });
        }
    }
    result
}

impl Check {
    fn uses_check_script(&self) -> bool {
        self.argv.len() == 1 && self.argv[0] == "./check.sh"
    }

    fn run(
        &self,
        root: &Path,
        deadline: Instant,
        cargo: Option<&Path>,
        require_host_scenarios: bool,
    ) -> io::Result<()> {
        if !self
            .command(root, deadline, cargo, require_host_scenarios)?
            .status()?
            .success()
        {
            let scope = if require_host_scenarios {
                " with required host scenarios"
            } else {
                ""
            };
            return Err(invalid(format!(
                "Offline acceptance check{scope} failed: {}",
                self.argv.join(" ")
            )));
        }
        Ok(())
    }

    fn command(
        &self,
        root: &Path,
        deadline: Instant,
        cargo: Option<&Path>,
        require_host_scenarios: bool,
    ) -> io::Result<Command> {
        if !self.uses_check_script()
            && self.argv.first().is_none_or(|program| {
                !program
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                    || !program
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
                    || matches!(program.as_str(), "sh" | "bash" | "zsh" | "dash" | "env")
            })
        {
            return Err(invalid("Invalid offline acceptance command"));
        }
        let cwd = root.join(&self.cwd);
        if !cwd.starts_with(root) || cwd.canonicalize().ok().as_deref() != Some(cwd.as_path()) {
            return Err(invalid(
                "Acceptance check cwd is outside the projected checkout",
            ));
        }
        let mut command = Command::new("/usr/bin/timeout");
        command
            .arg(format!("{}s", seconds(deadline)?))
            .arg("/usr/bin/bwrap")
            .args([
                "--unshare-all",
                "--die-with-parent",
                "--new-session",
                "--clearenv",
                "--cap-drop",
                "ALL",
                "--ro-bind",
                "/usr",
                "/usr",
                "--symlink",
                "usr/bin",
                "/bin",
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib64",
                "/lib64",
                "--ro-bind-try",
                "/etc/alternatives/ld",
                "/etc/alternatives/ld",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--setenv",
                "HOME",
                "/tmp",
                "--setenv",
                "PATH",
                "/usr/bin:/bin",
                "--setenv",
                "CARGO_NET_OFFLINE",
                "true",
                "--setenv",
                "CARGO_TARGET_DIR",
                "/tmp/cargo-target",
                "--ro-bind",
            ])
            .arg(root)
            .args(["/work", "--setenv", "CARGO_HOME", "/tmp/cargo"]);
        command.args([
            "--setenv",
            "CARGO_REGISTRIES_CRATES_IO_PROTOCOL",
            "sparse",
            "--setenv",
            "LANG",
            "C.UTF-8",
            "--setenv",
            "TMPDIR",
            "/tmp",
        ]);
        // Run from the host worker, outside the agent's tool sandbox. The candidate
        // still needs the offline, read-only check sandbox: Cargo can execute its code.
        command.args([
            "--setenv",
            if require_host_scenarios {
                "STRM_BOARD_REQUIRE_HOST_SCENARIOS"
            } else {
                "STRM_BOARD_SANDBOX"
            },
            "1",
        ]);
        if let Some(cargo) = cargo {
            command.arg("--ro-bind").arg(cargo).arg("/tmp/cargo");
        }
        command
            .args(["--chdir", &format!("/work/{}", self.cwd), "--"])
            .args(&self.argv)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok(command)
    }
}

fn seconds(deadline: Instant) -> io::Result<u64> {
    let duration = deadline.saturating_duration_since(Instant::now()).as_secs();
    if duration == 0 {
        return Err(invalid("The board safety ceiling expired"));
    }
    Ok(duration)
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
#[path = "board_cargo_scenario.rs"]
mod cargo_scenario;

#[cfg(test)]
mod tests {
    use super::{card_model, field, model_execution_line, select_model};
    use crate::core::yaml;

    fn settings(providers: &str, budget: bool) -> crate::core::yaml::Value {
        let budget = if budget { "  max_cost: '1'\n" } else { "" };
        yaml::parse(&format!(
            "providers: {providers}\nmodels:\n  orchestrator: openai-codex/fallback\n  coder1: openai-codex/fallback\nboard:\n{budget}"
        ))
        .unwrap()
    }

    fn catalog(provider: &str, auth: &str, selectors: &[&str]) -> crate::core::yaml::Value {
        let models = selectors
            .iter()
            .map(|selector| format!("  - selector: {selector}\n"))
            .collect::<String>();
        yaml::parse(&format!(
            "providers:\n  - provider: {provider}\n    auth_status: {auth}\nmodels:\n{models}"
        ))
        .unwrap()
    }

    fn fallback_models() -> crate::core::yaml::Value {
        yaml::parse("orchestrator: openai-codex/fallback\ncoder1: openai-codex/fallback").unwrap()
    }

    #[test]
    fn card_orchestrator_overrides_configured_model() {
        let configured = settings("all", true);
        let available = catalog(
            "openai-codex",
            "signed in",
            &["openai-codex/gpt-6.3-astra", "openai-codex/fallback"],
        );
        let models = field(&configured, "models").unwrap();
        assert_eq!(
            select_model(
                models,
                Some("openai-codex/gpt-6.3-astra:high"),
                &configured,
                &available,
                Some("1"),
                "19.4.11",
            )
            .unwrap(),
            ("openai-codex/gpt-6.3-astra:high".into(), "card")
        );
        let roles = std::collections::BTreeMap::from([
            (
                "coder".into(),
                (vec!["anthropic/claude-opus-5-5:high".into()], "card"),
            ),
            (
                "reviewer".into(),
                (vec!["openai-codex/gpt-6-luna".into()], "config"),
            ),
        ]);
        assert_eq!(
            model_execution_line(
                "openai-codex/gpt-6.3-astra:high",
                "card",
                &roles,
            ),
            "Execution: orchestrator openai-codex/gpt-6.3-astra [effort high] (card); coder anthropic/claude-opus-5-5 [effort high] (card); reviewer openai-codex/gpt-6-luna [effort OMP default] (config)"
        );
    }

    #[test]
    fn unavailable_card_model_stops_without_configured_fallback() {
        let configured = settings("all", true);
        let available = catalog("openai-codex", "signed in", &["openai-codex/fallback"]);
        let models = field(&configured, "models").unwrap();
        let error = select_model(
            models,
            Some("openai-codex/unlisted:high"),
            &configured,
            &available,
            Some("1"),
            "19.4.11",
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Model openai-codex/unlisted not in OMP 19.4.11's catalog"
        );
    }

    #[test]
    fn card_model_requires_sign_in_provider_permission_and_budget() {
        let model = "anthropic/claude";
        let available = catalog("anthropic", "signed in", &[model]);
        let models = fallback_models();
        assert!(select_model(
            &models,
            Some(model),
            &settings("all", false),
            &available,
            None,
            "19.4.11",
        )
        .is_err());
        assert!(select_model(
            &models,
            Some(model),
            &settings("openai", true),
            &available,
            Some("1"),
            "19.4.11",
        )
        .is_err());
        let signed_out = catalog("anthropic", "not signed in", &[model]);
        assert!(select_model(
            &models,
            Some(model),
            &settings("all", true),
            &signed_out,
            Some("1"),
            "19.4.11",
        )
        .is_err());
    }

    #[test]
    fn missing_orchestrator_uses_sol_only_when_catalog_and_policy_allow_it() {
        let model = "openai-codex/gpt-6.2-sol";
        let available = catalog("openai-codex", "signed in", &[model]);
        let empty = yaml::parse("{}").unwrap();
        assert_eq!(
            select_model(
                &empty,
                None,
                &settings("all", false),
                &available,
                None,
                "19.4.11"
            )
            .unwrap(),
            (model.into(), "default")
        );
        assert!(select_model(
            &empty,
            None,
            &settings("claude", true),
            &available,
            Some("1"),
            "19.4.11"
        )
        .is_err());
        let missing = catalog("openai-codex", "signed in", &["openai-codex/other"]);
        assert!(select_model(
            &empty,
            None,
            &settings("all", false),
            &missing,
            None,
            "19.4.11"
        )
        .is_err());
    }

    #[test]
    fn no_card_model_uses_the_configured_orchestrator_and_effort() {
        let configured = yaml::parse(
            "providers: all\nmodels:\n  orchestrator: openai-codex/sol:high\n  coder1: openai-codex/coder:medium\nboard:\n  max_cost: '1'",
        )
        .unwrap();
        let available = catalog(
            "openai-codex",
            "signed in",
            &["openai-codex/sol", "openai-codex/coder"],
        );
        let models = field(&configured, "models").unwrap();
        assert_eq!(
            select_model(models, None, &configured, &available, Some("1"), "19.4.11").unwrap(),
            ("openai-codex/sol:high".into(), "config")
        );
    }

    #[test]
    fn card_model_parser_accepts_roles_and_efforts_and_rejects_unknown_values() {
        let models = yaml::parse(
            "orchestrator: openai-codex/sol:high\ncoder: anthropic/opus\nreviewer: openai-codex/luna",
        )
        .unwrap();
        let body = "## Goal\n```md\n## Model\norchestrator: ignored/model\n```\n<!--\n## Model\norchestrator: hidden/model\n-->\n## Model\norchestrator: openai-codex/astra:medium\ncoder: anthropic/opus:high\nreviewer: openai-codex/luna:xhigh\n";
        let pins = card_model(body, &models).unwrap().pins;
        assert_eq!(
            pins.get("orchestrator").map(String::as_str),
            Some("openai-codex/astra:medium")
        );
        assert_eq!(
            pins.get("coder").map(String::as_str),
            Some("anthropic/opus:high")
        );
        assert_eq!(
            pins.get("reviewer").map(String::as_str),
            Some("openai-codex/luna:xhigh")
        );
        let default = card_model("## Goal\nNo pin", &models).unwrap();
        assert!(default.allow_agents);
        assert!(default.pins.is_empty());
        assert!(card_model("## Model\nscout: openai-codex/model", &models)
            .unwrap_err()
            .to_string()
            .contains("not configured under models"));
        assert!(
            card_model("## Model\norchestrator: openai-codex/model:turbo", &models)
                .unwrap_err()
                .to_string()
                .contains("Model effort")
        );
        assert!(card_model(
            "## Model\norchestrator: openai-codex/one\n## Model\ncoder: anthropic/two",
            &models,
        )
        .is_err());
    }

    #[test]
    fn inline_card_can_keep_an_orchestrator_pin() {
        let models = yaml::parse("{}").unwrap();
        let inline = card_model(
            "## Model\nagents: none\norchestrator: openai-codex/sol:high",
            &models,
        )
        .unwrap();
        assert!(!inline.allow_agents);
        assert_eq!(inline.pins["orchestrator"], "openai-codex/sol:high");
    }

    #[test]
    fn card_model_without_effort_keeps_the_configured_effort_for_that_model() {
        let models = yaml::parse("orchestrator: openai-codex/sol:high").unwrap();
        let pins = card_model("## Model\norchestrator: openai-codex/sol", &models)
            .unwrap()
            .pins;
        assert_eq!(
            pins.get("orchestrator").map(String::as_str),
            Some("openai-codex/sol:high")
        );
    }
}
