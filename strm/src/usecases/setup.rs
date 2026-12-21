use std::{io, path::Path};

use sha2::{Digest, Sha256};

use crate::{
    core::{
        config,
        config_format::{dump, flow},
        setup::{
            field, invalid, mapping, object, propose, rows, string, supports_sign_in, text,
            valid_repo,
        },
        yaml::{self, Mapping, Value},
    },
    ports::{Files, SetupHost},
};

const PLAN: &str = "next-setup-plan.json";
const UNDO: &str = "next-setup-undo.json";

pub(crate) struct Setup<'a> {
    pub host: &'a dyn SetupHost,
    pub files: &'a dyn Files,
    pub profile: &'a Path,
    pub home: &'a Path,
    pub state: &'a Path,
}

impl Setup<'_> {
    pub fn first_defaults(&self) -> io::Result<Value> {
        let _lock = self.files.settings_lock(self.profile)?;
        let status = if self.read(self.profile)?.is_none() {
            self.files.replace(
                self.profile,
                None,
                b"version: 1\nupdate:\n  on_start: off\n",
                0o600,
            )?;
            "configured"
        } else {
            "unchanged"
        };
        Ok(result(status))
    }

    pub fn plan(&self, recipe: &str, wants: &[String]) -> io::Result<Value> {
        let before = self.read(self.profile)?;
        let original =
            config::parse_profile(before.as_deref().unwrap_or_default()).map_err(invalid)?;
        let catalog = self.host.catalog()?;
        let (mut target, mut steps) = propose(original, recipe, wants, &catalog)?;
        config::prepare_write(&mut target, self.home).map_err(invalid)?;
        let target = Value::Mapping(target);
        for step in &mut steps {
            if field(step, "action") == Some("board") {
                let audit = self.host.board_audit(&target, step)?;
                if let Value::Mapping(fields) = step {
                    fields.insert("audit".into(), audit);
                }
            }
        }
        let mut plan = object([
            ("schema", Value::Integer("1".into())),
            ("profile", string(recipe)),
            ("base_fingerprint", string(fingerprint(before.as_deref()))),
            (
                "target_fingerprint",
                string(plan_fingerprint(&target, &steps)),
            ),
            ("found", catalog),
            ("config", target),
            ("steps", Value::Sequence(steps)),
            ("requirements", Value::Sequence(Vec::new())),
        ]);
        let path = self.state.join(PLAN);
        self.save(&path, &plan)?;
        if let Value::Mapping(plan) = &mut plan {
            plan.insert("plan_path".into(), string(path.to_string_lossy()));
        }
        Ok(plan)
    }

    pub fn reviewed(&self, path: Option<&Path>) -> io::Result<Value> {
        let default_path = self.state.join(PLAN);
        let bytes = self.files.read(path.unwrap_or(&default_path))?;
        let plan = parse(&bytes)?;
        self.validate(&plan)?;
        Ok(plan)
    }

    fn validate<'a>(&self, plan: &'a Value) -> io::Result<&'a Mapping> {
        let map = mapping(plan).ok_or_else(|| invalid("Invalid setup plan"))?;
        if !exact_fields(
            map,
            &[
                "schema",
                "profile",
                "base_fingerprint",
                "target_fingerprint",
                "found",
                "config",
                "steps",
                "requirements",
            ],
            Some("plan_path"),
        ) {
            return Err(invalid("Setup plan has unexpected or missing fields"));
        }
        if map.get("schema") != Some(&Value::Integer("1".into()))
            || !matches!(map.get("requirements"), Some(Value::Sequence(requirements)) if requirements.is_empty())
            || !matches!(map.get("steps"), Some(Value::Sequence(_)))
        {
            return Err(invalid(
                "Setup plan is invalid or has unresolved requirements",
            ));
        }
        let found = map
            .get("found")
            .ok_or_else(|| invalid("Missing setup catalog"))?;
        let target = map
            .get("config")
            .ok_or_else(|| invalid("Missing setup configuration"))?;
        let settings = mapping(target).ok_or_else(|| invalid("Invalid setup configuration"))?;
        let steps = rows(plan, "steps");
        config::validate_profile(settings, self.home).map_err(invalid)?;
        if field(plan, "target_fingerprint") != Some(plan_fingerprint(target, steps).as_str()) {
            return Err(invalid(
                "The setup plan configuration or actions changed; generate a new plan",
            ));
        }
        let mut board_seen = false;
        for step in steps {
            let fields = mapping(step).ok_or_else(|| invalid("Invalid setup plan step"))?;
            match field(step, "action") {
                Some("sign_in")
                    if exact_fields(fields, &["action", "provider", "how"], None)
                        && field(step, "provider").zip(field(step, "how")).is_some_and(
                            |(provider, how)| {
                                supports_sign_in(provider, how)
                                    && rows(found, "providers")
                                        .iter()
                                        .any(|row| field(row, "provider") == Some(provider))
                            },
                        ) => {}
                Some("board")
                    if exact_fields(
                        fields,
                        &[
                            "action", "mode", "repo", "project", "adopt", "pickup", "audit",
                        ],
                        None,
                    ) =>
                {
                    let repo = required(step, "repo")?;
                    let project = required(step, "project")?;
                    let configured = settings.get("board").and_then(mapping);
                    if std::mem::replace(&mut board_seen, true)
                        || !valid_repo(repo)
                        || project.trim().is_empty()
                        || project.len() > 80
                        || project.chars().any(char::is_control)
                        || !matches!(field(step, "mode"), Some("join" | "create"))
                        || !matches!(fields.get("adopt"), Some(Value::Bool(_)))
                        || fields.get("audit").and_then(mapping).is_none()
                        || field(step, "pickup") != Some("paused")
                        || configured.and_then(|board| text(board.get("repo"))) != Some(repo)
                        || configured.and_then(|board| text(board.get("project"))) != Some(project)
                        || configured.and_then(|board| board.get("paused"))
                            != Some(&Value::Bool(true))
                    {
                        return Err(invalid(
                            "Board action does not match the reviewed paused configuration",
                        ));
                    }
                }
                _ => return Err(invalid("Invalid setup plan action")),
            }
        }
        Ok(settings)
    }

    pub fn apply(&self, plan: &Value) -> io::Result<Value> {
        let target = self.validate(plan)?;
        let _lock = self.files.settings_lock(self.profile)?;
        let before = self.read(self.profile)?;
        if field(plan, "base_fingerprint") != Some(fingerprint(before.as_deref()).as_str()) {
            return Err(invalid(
                "Storm settings changed since planning; generate and review a new plan",
            ));
        }
        let steps = rows(plan, "steps");
        let original =
            config::parse_profile(before.as_deref().unwrap_or_default()).map_err(invalid)?;
        if changed_board(&original, target)
            && !steps
                .iter()
                .any(|step| field(step, "action") == Some("board"))
        {
            return Err(invalid(
                "Changing the board requires a reviewed board action",
            ));
        }
        let undo = self.state.join(UNDO);
        if let Some(receipt) = self.read(&undo)? {
            let previous = parse(&receipt)?;
            let fields = mapping(&previous).ok_or_else(|| invalid("Invalid setup undo record"))?;
            // Older receipts did not distinguish a finished apply from the gap
            // between an external action and writing its configuration.
            let finished = match fields.get("applied") {
                Some(Value::Bool(true)) => true,
                None => {
                    matches!(fields.get("completed"), Some(Value::Sequence(steps)) if steps.is_empty())
                        || field(&previous, "after")
                            == Some(fingerprint(before.as_deref()).as_str())
                }
                _ => false,
            };
            if !finished
                || fields.get("attempted") != Some(&Value::Null)
                || fields.get("schema") != Some(&Value::Integer("2".into()))
            {
                return Err(invalid(
                    "Undo the incomplete setup plan before applying another",
                ));
            }
        }
        let after = dump(target, "");
        let before_text = before
            .as_deref()
            .map(|bytes| std::str::from_utf8(bytes).map(str::to_owned))
            .transpose()
            .map_err(invalid)?;
        let mut completed = Vec::new();
        let has_actions = !steps.is_empty();
        let settings_change = before.as_deref() != Some(after.as_bytes());
        if !has_actions && !settings_change {
            return Ok(result("applied"));
        }
        let target_fingerprint = fingerprint(Some(after.as_bytes()));
        let proposed = Value::Mapping(target.clone());
        self.save(
            &undo,
            &undo_record(
                before_text.as_deref(),
                &target_fingerprint,
                &completed,
                None,
            ),
        )?;
        for step in steps {
            let summary = action_summary(step)?;
            let irreversible = action_irreversible(step);
            let attempt = object([
                ("action", string(&summary)),
                ("irreversible", Value::Bool(irreversible)),
            ]);
            self.save(
                &undo,
                &undo_record(
                    before_text.as_deref(),
                    &target_fingerprint,
                    &completed,
                    Some(&attempt),
                ),
            )?;
            let effect = match field(step, "action") {
                Some("sign_in") => self
                    .host
                    .sign_in(required(step, "provider")?, required(step, "how")?),
                Some("board") => self.host.board(&proposed, step),
                _ => return Err(invalid("Invalid setup plan action")),
            };
            let evidence = match effect {
                Ok(evidence) => evidence,
                Err(error) => {
                    let failed = action_error(attempt, &error.to_string());
                    let receipt_saved = self
                        .save(
                            &undo,
                            &undo_record(
                                before_text.as_deref(),
                                &target_fingerprint,
                                &completed,
                                Some(&failed),
                            ),
                        )
                        .is_ok();
                    return Ok(partial_apply(
                        completed,
                        Some(failed),
                        "not_written",
                        receipt_saved,
                        error.to_string(),
                    ));
                }
            };
            completed.push(object([
                ("action", string(&summary)),
                ("irreversible", Value::Bool(irreversible)),
                ("evidence", evidence),
            ]));
            if self
                .save(
                    &undo,
                    &undo_record(
                        before_text.as_deref(),
                        &target_fingerprint,
                        &completed,
                        None,
                    ),
                )
                .is_err()
            {
                let message =
                    "The external step completed, but its undo evidence could not be saved.";
                return Ok(partial_apply(
                    completed,
                    Some(action_error(attempt, message)),
                    "not_written",
                    false,
                    message.into(),
                ));
            }
        }
        if settings_change {
            if let Err(error) =
                self.files
                    .replace(self.profile, before.as_deref(), after.as_bytes(), 0o600)
            {
                if completed.is_empty() {
                    return Err(error);
                }
                let state = match self.read(self.profile) {
                    Ok(Some(observed)) if observed == after.as_bytes() => "applied",
                    Ok(observed) if observed.as_deref() == before.as_deref() => "not_written",
                    _ => "unknown",
                };
                return Ok(partial_apply(
                    completed,
                    None,
                    state,
                    true,
                    error.to_string(),
                ));
            }
        }
        let mut receipt = undo_record(
            before_text.as_deref(),
            &target_fingerprint,
            &completed,
            None,
        );
        if let Value::Mapping(fields) = &mut receipt {
            fields.insert("applied".into(), Value::Bool(true));
        }
        if let Err(error) = self.save(&undo, &receipt) {
            return Ok(partial_apply(
                completed,
                None,
                "applied",
                false,
                error.to_string(),
            ));
        }
        if completed.is_empty() {
            Ok(result("applied"))
        } else {
            Ok(object([
                ("status", string("applied")),
                ("completed", Value::Sequence(completed)),
                (
                    "undo_note",
                    string("Undo restores Storm settings only; external actions are not reversed."),
                ),
            ]))
        }
    }

    pub fn undo(&self) -> io::Result<Value> {
        let _lock = self.files.settings_lock(self.profile)?;
        let path = self.state.join(UNDO);
        let Some(receipt) = self.read(&path)? else {
            return Ok(result("nothing_to_undo"));
        };
        let record = parse(&receipt)?;
        let fields = mapping(&record).ok_or_else(|| invalid("Invalid setup undo record"))?;
        let legacy = fields.get("schema").is_none();
        let (before, after, completed, attempted) = if legacy {
            if !exact_fields(fields, &["before", "after"], None) {
                return Err(invalid("Invalid setup undo record"));
            }
            (
                recorded_before(&record)?,
                required(&record, "after")?,
                Vec::new(),
                None,
            )
        } else {
            if !exact_fields(
                fields,
                &["schema", "before", "after", "completed", "attempted"],
                Some("applied"),
            ) || fields.get("schema") != Some(&Value::Integer("2".into()))
            {
                return Err(invalid("Invalid setup undo record"));
            }
            let completed = match fields.get("completed") {
                Some(Value::Sequence(steps)) => steps.clone(),
                _ => return Err(invalid("Invalid setup undo record")),
            };
            let attempted = match fields.get("attempted") {
                Some(Value::Null) => None,
                Some(Value::Mapping(_)) => fields.get("attempted").cloned(),
                _ => return Err(invalid("Invalid setup undo record")),
            };
            (
                recorded_before(&record)?,
                required(&record, "after")?,
                completed,
                attempted,
            )
        };
        let current = self.read(self.profile)?;
        if current.as_deref() != before {
            if after != fingerprint(current.as_deref()) {
                return Err(invalid(
                    "Storm settings changed after setup; undo did not overwrite them",
                ));
            }
            match (before, current.as_deref()) {
                (Some(bytes), old) => self.files.replace(self.profile, old, bytes, 0o600)?,
                (None, Some(old)) => self.files.remove_matching(self.profile, old)?,
                (None, None) => (),
            }
        }
        self.files.remove_matching(&path, &receipt)?;
        let mut irreversible = completed
            .iter()
            .filter_map(irreversible_action)
            .collect::<Vec<_>>();
        if let Some(attempted) = attempted.as_ref().and_then(irreversible_action) {
            irreversible.push(attempted);
        }
        if legacy {
            irreversible.push(string(
                "External actions from the older setup receipt were not recorded or reversed",
            ));
        }
        Ok(object([
            ("status", string("undone")),
            ("cannot_reverse", Value::Sequence(irreversible)),
            (
                "undo_note",
                string("Only Storm settings were restored; provider sign-ins and GitHub changes remain."),
            ),
        ]))
    }
    fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        match self.files.read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn save(&self, path: &Path, value: &Value) -> io::Result<()> {
        let old = self.read(path)?;
        self.files
            .replace(path, old.as_deref(), flow(value, true).as_bytes(), 0o600)
    }
}

pub(crate) fn result(status: &str) -> Value {
    object([("status", string(status))])
}

fn parse(bytes: &[u8]) -> io::Result<Value> {
    yaml::parse_bytes(bytes).map_err(|_| invalid("Setup state is unreadable"))
}

fn fingerprint(bytes: Option<&[u8]>) -> String {
    let mut sha = Sha256::new();
    if let Some(bytes) = bytes {
        sha.update([1]);
        sha.update(bytes);
    }
    format!("{:x}", sha.finalize())
}

fn plan_fingerprint(config: &Value, steps: &[Value]) -> String {
    let mut sha = Sha256::new();
    sha.update(flow(config, true).as_bytes());
    for step in steps {
        sha.update(b"\n");
        sha.update(flow(step, true).as_bytes());
    }
    format!("{:x}", sha.finalize())
}

fn changed_board(before: &Mapping, after: &Mapping) -> bool {
    fn identity(settings: &Mapping) -> [Option<&Value>; 2] {
        let board = settings.get("board").and_then(mapping);
        ["repo", "project"].map(|key| board.and_then(|board| board.get(key)))
    }
    identity(before) != identity(after)
}

fn exact_fields(map: &Mapping, expected: &[&str], optional: Option<&str>) -> bool {
    expected.iter().all(|key| map.contains_key(key))
        && map
            .keys()
            .all(|key| expected.contains(&key) || Some(key) == optional)
}
fn undo_record(
    before: Option<&str>,
    after: &str,
    completed: &[Value],
    attempted: Option<&Value>,
) -> Value {
    object([
        ("schema", Value::Integer("2".into())),
        ("applied", Value::Bool(false)),
        ("before", before.map(string).unwrap_or(Value::Null)),
        ("after", string(after)),
        ("completed", Value::Sequence(completed.to_vec())),
        ("attempted", attempted.cloned().unwrap_or(Value::Null)),
    ])
}

fn action_summary(step: &Value) -> io::Result<String> {
    match field(step, "action") {
        Some("sign_in") => Ok(format!(
            "Sign in to {} using {}",
            required(step, "provider")?,
            required(step, "how")?
        )),
        Some("board") => Ok(format!(
            "{} GitHub Project {} for {}{}",
            if field(step, "mode") == Some("create") {
                "Create and verify"
            } else {
                "Verify"
            },
            required(step, "project")?,
            required(step, "repo")?,
            if matches!(
                mapping(step).and_then(|map| map.get("adopt")),
                Some(Value::Bool(true))
            ) {
                " and provision its manual-work label"
            } else {
                ""
            }
        )),
        _ => Err(invalid("Invalid setup plan action")),
    }
}

fn action_irreversible(step: &Value) -> bool {
    match field(step, "action") {
        Some("sign_in") => true,
        Some("board") => {
            field(step, "mode") == Some("create")
                || matches!(
                    mapping(step).and_then(|map| map.get("adopt")),
                    Some(Value::Bool(true))
                )
        }
        _ => false,
    }
}

fn action_error(mut action: Value, message: &str) -> Value {
    if let Value::Mapping(fields) = &mut action {
        fields.insert("error".into(), string(message));
    }
    action
}

fn partial_apply(
    completed: Vec<Value>,
    attempted: Option<Value>,
    settings_state: &str,
    receipt_saved: bool,
    failure: String,
) -> Value {
    object([
        ("status", string("partial_apply")),
        ("completed", Value::Sequence(completed)),
        ("attempted", attempted.unwrap_or(Value::Null)),
        ("settings_state", string(settings_state)),
        ("receipt_saved", Value::Bool(receipt_saved)),
        ("failure", string(failure)),
        (
            "recovery",
            string("Undo restores Storm settings only. Inspect any attempted GitHub creation before retrying; provider sign-ins, projects and labels are not reversed."),
        ),
    ])
}

fn irreversible_action(step: &Value) -> Option<Value> {
    let fields = mapping(step)?;
    if fields.get("irreversible") != Some(&Value::Bool(true)) {
        return None;
    }
    fields.get("action").cloned()
}

fn recorded_before(record: &Value) -> io::Result<Option<&[u8]>> {
    match mapping(record).and_then(|fields| fields.get("before")) {
        Some(Value::String(value)) => Ok(Some(value.as_bytes())),
        Some(Value::Null) => Ok(None),
        _ => Err(invalid("Invalid setup undo record")),
    }
}

fn required<'a>(value: &'a Value, key: &str) -> io::Result<&'a str> {
    field(value, key).ok_or_else(|| invalid("Incomplete setup plan action"))
}
