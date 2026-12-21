use crate::{
    core::reconcile::{self, Action, Actual, Artifact, Desired, Observed, Shell, Target},
    ports::{Files, SettingsLock},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, io,
    path::{Path, PathBuf},
};

pub(crate) struct Integrations {
    pub(crate) shell: Shell,
    pub(crate) lock: PathBuf,
    pub(crate) desktop_icon: Option<bool>,
}

#[derive(Default)]
struct IntegrationTargets {
    shell: Option<Shell>,
    desktop: Option<(bool, Artifact)>,
    lock: Option<Box<dyn SettingsLock>>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub launch_overlay: PathBuf,
    pub(crate) theme_overlay: PathBuf,
    pub changed: BTreeSet<&'static str>,
    pub issues: BTreeMap<&'static str, String>,
}

#[derive(Debug)]
pub(crate) struct ReconcileError(&'static str, String);

impl fmt::Display for ReconcileError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}: {}", self.0, self.1)
    }
}

pub(crate) fn run(
    files: &dyn Files,
    state: &Path,
    contents: [Vec<u8>; 3],
    integrations: Option<Integrations>,
) -> Result<Outcome, ReconcileError> {
    let [overlay, theme, css] = contents;
    let generated = [
        addressed(state, overlay, ".json"),
        addressed(state, theme, ".theme.json"),
        addressed(state, css, ".css"),
    ];
    let mut outcome = Outcome {
        launch_overlay: generated[0].path.clone(),
        theme_overlay: generated[1].path.clone(),
        ..Outcome::default()
    };
    let mut actual = BTreeMap::new();
    for artifact in &generated {
        observe(&mut actual, files, artifact.path.clone());
    }
    let IntegrationTargets {
        shell,
        desktop,
        lock: _lock,
    } = integrations
        .map(|integrations| integration_targets(files, integrations, &mut actual, &mut outcome))
        .unwrap_or_default();
    let desired = Desired {
        generated,
        shell,
        desktop,
    };
    apply(files, reconcile::plan(desired, actual), &mut outcome)?;
    Ok(outcome)
}

fn addressed(state: &Path, contents: Vec<u8>, suffix: &str) -> Artifact {
    let digest = Sha256::digest(&contents);
    let path = state
        .join("omp-overlay")
        .join(format!("{digest:x}{suffix}"));
    Artifact {
        path,
        contents,
        mode: 0o600,
    }
}

fn integration_targets(
    files: &dyn Files,
    integrations: Integrations,
    actual: &mut Actual,
    outcome: &mut Outcome,
) -> IntegrationTargets {
    let desktop = integrations.desktop_icon.and_then(|enabled| {
        match reconcile::desktop(&integrations.shell.home) {
            Ok(artifact) => {
                observe(actual, files, artifact.path.clone());
                Some((enabled, artifact))
            }
            Err(error) => {
                outcome.issues.insert(Target::Desktop.label(), error);
                None
            }
        }
    });
    match files.install_lock(&integrations.lock) {
        Ok(lock) => {
            for path in integrations.shell.paths() {
                observe(actual, files, path);
            }
            IntegrationTargets {
                shell: Some(integrations.shell),
                desktop,
                lock: Some(lock),
            }
        }
        Err(error) => {
            outcome
                .issues
                .insert(Target::Shell.label(), error.to_string());
            IntegrationTargets {
                desktop,
                ..IntegrationTargets::default()
            }
        }
    }
}

fn observe(actual: &mut Actual, files: &dyn Files, path: PathBuf) {
    let observed = match files.read(&path) {
        Ok(data) => Observed::Present(data),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Observed::Missing,
        Err(error) => Observed::Refused(error.to_string()),
    };
    actual.insert(path, observed);
}

fn apply(
    files: &dyn Files,
    actions: Vec<Action>,
    outcome: &mut Outcome,
) -> Result<(), ReconcileError> {
    for action in actions {
        let (target, result) = match action {
            Action::Write(target, artifact, previous) => (
                target,
                files.replace(
                    &artifact.path,
                    previous.as_deref(),
                    &artifact.contents,
                    artifact.mode,
                ),
            ),
            Action::Remove(target, path, previous) => {
                (target, files.remove_matching(&path, &previous))
            }
            Action::Issue(target, message) => (target, Err(io::Error::other(message))),
        };
        let label = target.label();
        match result {
            Ok(()) => {
                outcome.changed.insert(label);
            }
            Err(error) if target.required() => {
                return Err(ReconcileError(label, error.to_string()))
            }
            Err(error) => {
                outcome.issues.insert(label, error.to_string());
            }
        }
    }
    outcome
        .changed
        .retain(|label| !outcome.issues.contains_key(label));
    Ok(())
}
