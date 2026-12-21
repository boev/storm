use std::io;

use crate::{core::release, ports::ReleaseHost};

use super::install::{Milestone, Summary};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Intent {
    Manual,
    StartupAuto,
    StartupAsk,
}

pub(crate) fn apply(host: &dyn ReleaseHost, intent: Intent) -> io::Result<Summary> {
    if intent != Intent::StartupAsk {
        host.progress(Milestone::Check)?;
    }
    let old = host
        .installed()?
        .ok_or_else(|| io::Error::other("No verified STRM install; run get.sh first"))?;
    if intent != Intent::StartupAsk {
        host.progress(Milestone::Download)?;
    }
    let Some(candidate) = host.acquire_changed(&old)? else {
        return Ok(Summary::Current(old.version));
    };
    let advances = candidate.commit.is_some() && host.advances(&old, &candidate)?;
    if !release::newer(&candidate, &old, advances)? {
        return Ok(Summary::Current(old.version));
    }
    if candidate.source != old.source {
        if intent != Intent::Manual || !advances {
            return Err(io::Error::other("Update source differs from the installed build; verified history and terminal confirmation required"));
        }
        if !host.confirm("Switch to the new update source?")? {
            return Ok(Summary::Message(
                "Source unchanged; current release retained.\n".into(),
            ));
        }
    } else if intent == Intent::StartupAsk && !host.confirm_update(&old, &candidate)? {
        return Ok(Summary::Message("Update skipped.\n".into()));
    }
    host.progress(Milestone::Verify)?;
    let after = host.activate(candidate, Some(&old))?;
    Ok(Summary::Switch {
        before: Some(old),
        after,
    })
}
