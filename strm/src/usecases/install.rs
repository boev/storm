use std::{io, path::PathBuf};

use crate::ports::ReleaseHost;

#[derive(Debug, PartialEq, Eq)]
pub struct Archive {
    pub version: String,
    pub sha256: String,
    pub path: PathBuf,
}

#[derive(Clone, Copy)]
pub(crate) enum Milestone {
    Check,
    Download,
    Verify,
    Activate,
}

pub(crate) enum Summary {
    Switch {
        before: Option<crate::core::release::Installed>,
        after: crate::core::release::Installed,
    },
    Current(String),
    Message(String),
}

pub(crate) fn install(host: &dyn ReleaseHost, archive: Option<&Archive>) -> io::Result<Summary> {
    host.progress(Milestone::Check)?;
    let before = host.installed()?;
    if before.is_some() && archive.is_none() {
        return Err(io::Error::other(
            "STRM is already installed; use strm update",
        ));
    }
    host.progress(Milestone::Download)?;
    let candidate = host.acquire(archive)?;
    if let Some(old) = &before {
        if crate::core::release::version_cmp(&candidate.version, &old.version)
            .is_none_or(|value| value.is_lt())
        {
            return Err(io::Error::other(
                "Refusing to install an older release over current",
            ));
        }
    }
    host.progress(Milestone::Verify)?;
    let after = host.activate(candidate, before.as_ref())?;
    Ok(Summary::Switch { before, after })
}

pub(crate) fn uninstall(host: &dyn ReleaseHost) -> io::Result<Summary> {
    let Some(active) = host.installed()? else {
        return Ok(Summary::Message(
            "No verified STRM installation to uninstall.\n".into(),
        ));
    };
    host.detach(&active)?;
    Ok(Summary::Message(
        "Uninstalled STRM launcher. Settings, releases, tools and sessions retained.\n".into(),
    ))
}
