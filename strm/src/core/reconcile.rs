use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const PATH_BEGIN: &str = "# >>> Storm AI managed PATH >>>";
const PATH_END: &str = "# <<< Storm AI managed PATH <<<";
const PATH_BLOCK: &str = concat!(
    "# >>> Storm AI managed PATH >>>\n",
    "case \"$PATH\" in \"$HOME/.local/bin\"|\"$HOME/.local/bin\":*) ;; *) export PATH=\"$HOME/.local/bin:$PATH\" ;; esac\n",
    "# <<< Storm AI managed PATH <<<\n",
);
const FISH_BLOCK: &str = concat!(
    "# >>> Storm AI managed PATH >>>\n",
    "fish_add_path --global \"$HOME/.local/bin\"\n",
    "# <<< Storm AI managed PATH <<<\n",
);
const LOGIN_BEGIN: &str = "# >>> Storm AI login >>>";
const LOGIN_END: &str = "# <<< Storm AI login <<<";
const LOGIN_BLOCK: &str = concat!(
    "# >>> Storm AI login >>>\n",
    "if [ -n \"${BASH_VERSION:-}\" ] && [ -r \"$HOME/.bashrc\" ]; then . \"$HOME/.bashrc\"; fi\n",
    "# <<< Storm AI login <<<\n",
);
const EDITED_PATH: &str = "managed PATH block was edited; merge it explicitly before rerunning";
const EDITED_FISH: &str =
    "managed Fish PATH block was edited; merge it explicitly before rerunning";
const EDITED_LOGIN: &str = "managed login block differs; preserve edits and merge it explicitly";

#[derive(Clone, Copy)]
pub(crate) enum Target {
    Overlay,
    Theme,
    Css,
    Shell,
    Desktop,
}

impl Target {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Overlay => "overlay",
            Self::Theme => "Storm theme",
            Self::Css => "dashboard CSS",
            Self::Shell => "shell PATH",
            Self::Desktop => "desktop launcher",
        }
    }

    pub(crate) fn required(self) -> bool {
        matches!(self, Self::Overlay | Self::Theme)
    }
}

pub(crate) struct Artifact {
    pub path: PathBuf,
    pub contents: Vec<u8>,
    pub mode: u32,
}

pub(crate) struct Desired {
    pub generated: [Artifact; 3],
    pub shell: Option<Shell>,
    pub desktop: Option<(bool, Artifact)>,
}

pub(crate) type Actual = BTreeMap<PathBuf, Observed>;

#[derive(Default)]
pub(crate) enum Observed {
    #[default]
    Missing,
    Present(Vec<u8>),
    Refused(String),
}

pub(crate) enum Action {
    Write(Target, Artifact, Option<Vec<u8>>),
    Remove(Target, PathBuf, Vec<u8>),
    Issue(Target, String),
}

pub(crate) fn plan(desired: Desired, mut actual: Actual) -> Vec<Action> {
    let mut actions = Vec::new();
    for (target, artifact) in [Target::Overlay, Target::Theme, Target::Css]
        .into_iter()
        .zip(desired.generated)
    {
        match actual.remove(&artifact.path).unwrap_or_default() {
            Observed::Missing => actions.push(Action::Write(target, artifact, None)),
            Observed::Present(previous) if previous != artifact.contents => {
                // Generated names are content hashes. Different settings get a
                // different path; different bytes here are never a stale copy.
                actions.push(Action::Issue(
                    target,
                    "damaged generated file; inspect it with `strm doctor`".into(),
                ))
            }
            Observed::Refused(message) => actions.push(Action::Issue(target, message)),
            Observed::Present(_) => (),
        }
    }
    if let Some(shell) = desired.shell {
        match shell.actions(&mut actual) {
            Ok(shell_actions) => actions.extend(shell_actions),
            Err(message) => actions.push(Action::Issue(Target::Shell, message)),
        }
    }
    if let Some((enabled, desktop)) = desired.desktop {
        let observed = actual.remove(&desktop.path).unwrap_or_default();
        actions.extend(desktop_action(enabled, desktop, observed));
    }
    actions
}

pub(crate) fn desktop(home: &Path) -> Result<Artifact, String> {
    let path = home.join(".local/bin/strm");
    let executable = path.to_str().ok_or("desktop launcher path is not UTF-8")?;
    let escaped = executable
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`")
        .replace('%', "%%");
    let contents = format!("[Desktop Entry]\nType=Application\nName=STRM AI\nComment=Open your AI coding team\nExec=\"{escaped}\" ai\nTerminal=true\nCategories=Development;\n");
    Ok(Artifact {
        path: home.join("Desktop/STRM AI.desktop"),
        contents: contents.into_bytes(),
        mode: 0o755,
    })
}

fn desktop_action(enabled: bool, artifact: Artifact, observed: Observed) -> Option<Action> {
    let target = Target::Desktop;
    match observed {
        Observed::Missing if enabled => Some(Action::Write(target, artifact, None)),
        Observed::Present(previous) if previous != artifact.contents => Some(Action::Issue(
            target,
            "the desktop file was changed outside Storm; it was left alone".into(),
        )),
        Observed::Present(previous) if !enabled => {
            Some(Action::Remove(target, artifact.path, previous))
        }
        Observed::Refused(message) => Some(Action::Issue(target, message)),
        _ => None,
    }
}

pub(crate) struct Shell {
    pub name: String,
    pub fish: PathBuf,
    pub home: PathBuf,
}

impl Shell {
    pub(crate) fn paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        [Some(self.fish.clone()), self.rc()]
            .into_iter()
            .flatten()
            .chain(self.login_paths())
    }

    fn rc(&self) -> Option<PathBuf> {
        Some(self.home.join(match self.name.as_str() {
            "bash" => ".bashrc",
            "sh" => ".profile",
            "zsh" => ".zshrc",
            _ => return None,
        }))
    }

    fn login_paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        [".bash_profile", ".bash_login", ".profile"]
            .into_iter()
            .filter(|_| self.name == "bash")
            .map(|name| self.home.join(name))
    }

    fn actions(self, actual: &mut Actual) -> Result<Vec<Action>, String> {
        let mut actions = Vec::new();
        let fish = take_text(actual, &self.fish)?;
        let has_fish_block = fish
            .as_deref()
            .is_some_and(|text| text.contains(PATH_BEGIN) || text.contains(PATH_END));
        if self.name == "fish" || has_fish_block {
            let new = with_path_block(fish.as_deref().unwrap_or(""), FISH_BLOCK, EDITED_FISH)?;
            actions.extend(shell_write(self.fish, fish, new));
            return Ok(actions);
        }
        let rc = self.rc().ok_or("supported login shells are bash/sh, zsh and fish; configure PATH explicitly before installing with another shell")?;
        let previous = take_text(actual, &rc)?;
        let new = with_path_block(previous.as_deref().unwrap_or(""), PATH_BLOCK, EDITED_PATH)?;
        actions.extend(shell_write(rc, previous, new));
        if let Some(login) = self
            .login_paths()
            .find(|path| !matches!(actual.get(path), None | Some(Observed::Missing)))
            .or_else(|| self.login_paths().last())
        {
            let previous = take_text(actual, &login)?;
            let new = login_text(previous.as_deref().unwrap_or(""))?;
            actions.extend(shell_write(login, previous, new));
        }
        Ok(actions)
    }
}

fn take_text(actual: &mut Actual, path: &Path) -> Result<Option<String>, String> {
    match actual.remove(path).unwrap_or_default() {
        Observed::Missing => Ok(None),
        Observed::Present(contents) => String::from_utf8(contents)
            .map(Some)
            .map_err(|error| error.to_string()),
        Observed::Refused(message) => Err(message),
    }
}

fn managed(text: &str, begin: &str, end: &str, block: &str, message: &str) -> Result<bool, String> {
    let begins = text.matches(begin).count();
    let ends = text.matches(end).count();
    match (begins, ends) {
        (0, 0) => Ok(false),
        (1, 1) if text.contains(block) => Ok(true),
        _ => Err(message.into()),
    }
}

fn with_path_block(text: &str, block: &str, message: &str) -> Result<Option<String>, String> {
    let unchanged = managed(text, PATH_BEGIN, PATH_END, block, message)?;
    Ok((!unchanged).then(|| format!("{block}{text}")))
}

fn login_text(text: &str) -> Result<Option<String>, String> {
    if managed(text, LOGIN_BEGIN, LOGIN_END, LOGIN_BLOCK, EDITED_LOGIN)? {
        let unmanaged = text.replace(LOGIN_BLOCK, "");
        return Ok(unmanaged.lines().any(sources_bashrc).then_some(unmanaged));
    }
    if text.lines().any(sources_bashrc) {
        return Ok(None);
    }
    let newline = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Ok(Some(format!("{text}{newline}{LOGIN_BLOCK}")))
}

fn sources_bashrc(line: &str) -> bool {
    if line.trim_start().starts_with('#') {
        return false;
    }
    line.split([';', '&']).any(|segment| {
        sources_command(segment)
            || segment.match_indices("then").any(|(index, _)| {
                let word = |c: char| c.is_alphanumeric() || c == '_';
                !segment[..index].chars().next_back().is_some_and(word)
                    && !segment[index + 4..].chars().next().is_some_and(word)
                    && sources_command(&segment[index + 4..])
            })
    })
}

fn sources_command(command: &str) -> bool {
    let command = command.trim_start();
    let Some(rest) = command
        .strip_prefix('.')
        .or_else(|| command.strip_prefix("source"))
    else {
        return false;
    };
    if !rest.starts_with(char::is_whitespace) {
        return false;
    }
    let path = rest.trim_start();
    let path = path.strip_prefix(['"', '\'']).unwrap_or(path);
    ["$HOME/.bashrc", "${HOME}/.bashrc", "~/.bashrc"]
        .iter()
        .any(|&prefix| {
            path.strip_prefix(prefix).is_some_and(|suffix| {
                let suffix = suffix.strip_prefix(['"', '\'']).unwrap_or(suffix);
                suffix.is_empty() || suffix.starts_with(char::is_whitespace)
            })
        })
}

fn shell_write(
    path: PathBuf,
    previous: Option<String>,
    contents: Option<String>,
) -> Option<Action> {
    let artifact = Artifact {
        path,
        contents: contents?.into_bytes(),
        mode: crate::ports::PRESERVE_MODE,
    };
    Some(Action::Write(
        Target::Shell,
        artifact,
        previous.map(String::into_bytes),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_login_respects_existing_sourcing() {
        let text = "# source ~/.bashrc\nif [ -f ~/.bashrc ]; then . \"${HOME}/.bashrc\"; fi\n";
        assert_eq!(login_text(text).unwrap(), None);
        assert_eq!(
            login_text(&format!("{text}{LOGIN_BLOCK}"))
                .unwrap()
                .as_deref(),
            Some(text)
        );
        assert_eq!(
            login_text("# source ~/.bashrc").unwrap(),
            Some(format!("# source ~/.bashrc\n{LOGIN_BLOCK}"))
        );
    }

    #[test]
    fn edited_bash_login_blocks_both_shell_writes() {
        let shell = Shell {
            name: "bash".into(),
            fish: "/home/user/strm.fish".into(),
            home: "/home/user".into(),
        };
        let mut actual = BTreeMap::from([(
            shell.home.join(".profile"),
            Observed::Present(format!("{LOGIN_BEGIN}\nuser edit\n{LOGIN_END}\n").into_bytes()),
        )]);
        assert!(matches!(shell.actions(&mut actual), Err(message) if message == EDITED_LOGIN));
    }
}
