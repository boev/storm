use std::{
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::{board_github::Gh, files::SystemFiles, launch::Tools, profile, setup_catalog};
use crate::{
    core::{
        board::Policy,
        config,
        config_format::flow,
        setup::{field, invalid, mapping, object, string},
        yaml::{self, Value},
    },
    ports::{Files, SetupHost},
    usecases::{board::Board, board_protocol as github},
};

pub(crate) struct Host<'a> {
    pub location: &'a profile::Location,
}

impl Host<'_> {
    pub fn omp(&self) -> io::Result<PathBuf> {
        Ok(Tools::resolve(&self.location.home)?.omp)
    }

    pub fn login_picker(&self) -> io::Result<bool> {
        Ok(Command::new(self.omp()?)
            .arg("login")
            .current_dir(&self.location.home)
            .status()?
            .success())
    }
}

impl SetupHost for Host<'_> {
    fn catalog(&self) -> io::Result<Value> {
        setup_catalog::snapshot(&self.omp()?, &self.location.home)
    }

    fn sign_in(&self, provider: &str, how: &str) -> io::Result<Value> {
        if setup_catalog::signed_in(&self.catalog()?, provider) {
            return Ok(object([
                ("provider", string(provider)),
                ("method", string(how)),
                ("status", string("already_signed_in")),
            ]));
        }
        let omp = self.omp()?;
        match (provider, how) {
            ("openai-codex" | "anthropic", "browser") => {
                let alias =
                    if provider == "openai-codex" && std::env::var_os("SSH_CONNECTION").is_some() {
                        "openai-codex-device"
                    } else {
                        provider
                    };
                if !Command::new(omp)
                    .args(["login", alias])
                    .current_dir(&self.location.home)
                    .status()?
                    .success()
                {
                    return Err(invalid("Provider sign-in did not finish"));
                }
            }
            ("anthropic" | "openai" | "google" | "openrouter", "api_key") => {
                import_key(&omp, &self.location.home, provider)?;
            }
            _ => return Err(invalid("Unsupported provider sign-in action")),
        }
        if !setup_catalog::signed_in(&self.catalog()?, provider) {
            return Err(invalid(
                "Provider sign-in did not appear in the model catalog",
            ));
        }
        Ok(object([
            ("provider", string(provider)),
            ("method", string(how)),
            ("status", string("signed_in")),
        ]))
    }

    fn board_audit(&self, settings: &Value, step: &Value) -> io::Result<Value> {
        let target = BoardTarget::from_step(step)?;
        let policy = self.board_policy(settings)?;
        if target.create {
            require_unused_title(target.repo, target.project)?;
            let identity = github::require_team_file(&Gh, target.repo, target.project)?;
            return Ok(board_audit(&policy, identity));
        }
        let context = github::context(&Gh, target.repo, target.project)?;
        let board = Board {
            remote: &Gh,
            context,
            policy,
        };
        board.verify()?;
        Ok(board_audit(&board.policy, join_identity(&board.context)))
    }

    fn board(&self, settings: &Value, step: &Value) -> io::Result<Value> {
        let target = BoardTarget::from_step(step)?;
        let policy = self.board_policy(settings)?;
        let BoardTarget {
            repo,
            project,
            create,
            adopt,
        } = target;
        let gh = Gh;
        let reviewed = mapping(step)
            .and_then(|step| step.get("audit"))
            .map(|audit| flow(audit, true));
        let changed = || {
            invalid("The board identity or contract changed since planning; generate and review a new plan")
        };
        let mut lanes_added = Vec::new();
        let context = if create {
            require_unused_title(repo, project)?;
            let identity = github::require_team_file(&gh, repo, project)?;
            let audit = board_audit(&policy, identity);
            if reviewed.as_deref() != Some(flow(&audit, true).as_str()) {
                return Err(changed());
            }
            let identity = mapping(&audit)
                .and_then(|audit| audit.get("identity"))
                .ok_or_else(changed)?;
            let created_id = github::create_private_project(&gh, repo, project, identity)?;
            let recovery = || {
                invalid(format!(
                    "GitHub created Project {project} ({created_id}) for {repo}. Inspect its private link and Status lanes before joining it; do not retry Create."
                ))
            };
            let initial = github::context(&gh, repo, project).map_err(|_| recovery())?;
            if initial.project_id != created_id
                || !initial
                    .members
                    .iter()
                    .any(|member| member.eq_ignore_ascii_case(&initial.login))
            {
                return Err(recovery());
            }
            lanes_added =
                github::add_missing_status_options(&gh, &initial, &created_id, &policy.statuses)
                    .map_err(|_| recovery())?;
            let audited = github::context(&gh, repo, project).map_err(|_| recovery())?;
            if audited.project_id != created_id {
                return Err(recovery());
            }
            audited
        } else {
            let context = github::context(&gh, repo, project)?;
            if reviewed.as_deref()
                != Some(flow(&board_audit(&policy, join_identity(&context)), true).as_str())
            {
                return Err(changed());
            }
            context
        };
        let board = Board {
            remote: &gh,
            context,
            policy,
        };
        board.verify().map_err(|error| {
            if create {
                invalid(format!(
                    "Project {project} ({}) was created for {repo}, but verification failed: {error}. Inspect it before joining; do not retry Create.",
                    board.context.project_id
                ))
            } else {
                error
            }
        })?;
        if adopt {
            board.adopt().map_err(|_| invalid(format!(
                "Project {project} ({}) for {repo} passed verification, but label provisioning was not confirmed. Inspect the repository labels before retrying; join an existing Project, do not recreate it.",
                board.context.project_id
            )))?;
        }
        Ok(object([
            ("repo", string(&board.context.repo)),
            ("project", string(&board.context.project)),
            ("project_id", string(&board.context.project_id)),
            ("repository_private", Value::Bool(true)),
            ("project_private", Value::Bool(true)),
            ("repository_linked", Value::Bool(true)),
            ("lanes", board_lanes(&board.policy)),
            (
                "lanes_added",
                Value::Sequence(lanes_added.into_iter().map(string).collect()),
            ),
            ("pickup", string("paused")),
            (
                "manual_label_provisioned",
                Value::Bool(adopt && board.policy.manual_label.is_some()),
            ),
        ]))
    }
}

struct BoardTarget<'a> {
    repo: &'a str,
    project: &'a str,
    create: bool,
    adopt: bool,
}

impl<'a> BoardTarget<'a> {
    fn from_step(step: &'a Value) -> io::Result<Self> {
        let (Some(repo), Some(project), Some(mode)) = (
            field(step, "repo"),
            field(step, "project"),
            field(step, "mode"),
        ) else {
            return Err(invalid("Invalid board setup action"));
        };
        Ok(Self {
            repo,
            project,
            create: mode == "create",
            adopt: mapping(step).and_then(|step| step.get("adopt")) == Some(&Value::Bool(true)),
        })
    }
}

impl Host<'_> {
    fn board_policy(&self, settings: &Value) -> io::Result<Policy> {
        let proposed = config::effective(
            flow(settings, true).as_bytes(),
            &self.location.home,
            Path::new(""),
        )
        .map_err(invalid)?;
        super::board_host::policy(&self.location.home, &proposed)
    }
}

fn join_identity(context: &github::Context) -> Value {
    object([
        ("project_id", string(&context.project_id)),
        ("status_field", string(&context.status_field)),
        (
            "status_options",
            Value::Mapping(
                context
                    .status_options
                    .iter()
                    .map(|(name, id)| (name.clone(), string(id)))
                    .collect(),
            ),
        ),
    ])
}

fn board_audit(policy: &Policy, identity: Value) -> Value {
    let project_id = field(&identity, "project_id").map_or(Value::Null, string);
    object([
        ("project_id", project_id),
        ("identity", identity),
        ("lanes", board_lanes(policy)),
        ("card_rule", string(&policy.card_rule)),
        (
            "manual_label",
            policy.manual_label.as_deref().map_or(Value::Null, string),
        ),
    ])
}

fn board_lanes(policy: &Policy) -> Value {
    Value::Sequence(
        ["Backlog", "Ready", "Running", "Review", "Blocked", "Done"]
            .into_iter()
            .zip(policy.statuses.iter().zip(&policy.labels))
            .map(|(lane, (status, label))| {
                object([
                    ("lane", string(lane)),
                    ("status", string(status)),
                    ("label", label.as_deref().map_or(Value::Null, string)),
                ])
            })
            .collect(),
    )
}

fn require_unused_title(repo: &str, project: &str) -> io::Result<()> {
    let (owner, _) = repo
        .split_once('/')
        .ok_or_else(|| invalid("Invalid board repository"))?;
    let listed = Command::new("/usr/bin/timeout")
        .args([
            "30s", "gh", "project", "list", "--owner", owner, "--format", "json", "--limit", "1000",
        ])
        .current_dir("/")
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .stderr(Stdio::null())
        .output()?;
    if !listed.status.success() {
        return Err(invalid(
            "Could not list Projects; verify GitHub Project access before creating one",
        ));
    }
    let catalog = yaml::parse_bytes(&listed.stdout)
        .map_err(|_| invalid("GitHub Project list is unreadable"))?;
    let Some(Value::Sequence(projects)) = mapping(&catalog).and_then(|map| map.get("projects"))
    else {
        return Err(invalid("GitHub Project list is unreadable"));
    };
    if projects
        .iter()
        .any(|entry| field(entry, "title") == Some(project))
    {
        return Err(invalid("A Project with this title already exists under the selected owner; join it instead. Create was not retried."));
    }
    if projects.len() >= 1000 {
        return Err(invalid("Could not rule out an existing Project with this title; create it manually, then join it."));
    }
    Ok(())
}

pub(crate) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match SystemFiles.read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

struct Hidden<'a> {
    tty: &'a File,
    settings: rustix::termios::Termios,
}

impl Drop for Hidden<'_> {
    fn drop(&mut self) {
        let _ = rustix::termios::tcsetattr(
            self.tty,
            rustix::termios::OptionalActions::Now,
            &self.settings,
        );
        let _ = writeln!(&mut self.tty);
    }
}

fn import_key(omp: &Path, home: &Path, provider: &str) -> io::Result<()> {
    use rustix::{
        process::{self, Resource, Rlimit},
        termios::{self, LocalModes, OptionalActions},
    };
    process::setrlimit(
        Resource::Core,
        Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    )?;
    #[cfg(target_os = "linux")]
    process::set_dumpable_behavior(process::DumpableBehavior::NotDumpable)?;
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|_| invalid("Enter the API key in an interactive terminal"))?;
    let settings = termios::tcgetattr(&tty)?;
    let mut no_echo = settings.clone();
    no_echo
        .local_modes
        .remove(LocalModes::ECHO | LocalModes::ECHONL | LocalModes::ISIG | LocalModes::IEXTEN);
    termios::tcsetattr(&tty, OptionalActions::Flush, &no_echo)?;
    let restore = Hidden {
        tty: &tty,
        settings,
    };
    let mut terminal = &tty;
    write!(terminal, "API key for {provider} (hidden): ")?;
    terminal.flush()?;
    let mut key = String::new();
    BufReader::new(&tty)
        .read_line(&mut key)
        .map_err(|_| invalid("Could not read the API key"))?;
    drop(restore);
    let key = key.trim();
    if key.is_empty() || key.chars().any(char::is_control) {
        return Err(invalid("API key entry canceled"));
    }
    let payload = object([
        ("version", Value::Integer("1".into())),
        (
            "credentials",
            Value::Sequence(vec![object([
                ("provider", string(provider)),
                (
                    "credential",
                    object([("type", string("api_key")), ("key", string(key))]),
                ),
            ])]),
        ),
    ]);
    let mut child = Command::new(omp)
        .args(["auth", "import", "-"])
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let write = child
        .stdin
        .take()
        .ok_or_else(|| invalid("Credential import input is unavailable"))?
        .write_all(flow(&payload, true).as_bytes());
    let status = child.wait()?;
    if write.is_err() || !status.success() {
        return Err(invalid("Native credential import failed"));
    }
    Ok(())
}
