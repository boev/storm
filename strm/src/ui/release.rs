use std::fmt::Write as _;

use super::launch::clean;
use crate::{core::release::Installed, usecases::install::Milestone};

pub(crate) fn milestone(step: Milestone) -> &'static str {
    match step {
        Milestone::Check => "Check",
        Milestone::Download => "Download",
        Milestone::Verify => "Verify",
        Milestone::Activate => "Activate",
    }
}

pub(crate) fn versions(before: Option<&Installed>, after: &Installed) -> String {
    let rows = changes(before, &after.version, &after.omp, after.commit.as_deref());
    format!("\n     Previous  →  Active\n{rows}")
}

pub(crate) fn changes(
    before: Option<&Installed>,
    version: &str,
    omp: &str,
    commit: Option<&str>,
) -> String {
    let old = before.map_or("—", |release| release.version.as_str());
    let mut rows = if old != version {
        format!("STRM {} → {}\n", clean(old), clean(version))
    } else if let Some(before) = before.filter(|old| old.commit.as_deref() != commit) {
        format!(
            "STRM {} ({}) → {} ({})\n",
            clean(old),
            revision(before.commit.as_deref()),
            clean(version),
            revision(commit),
        )
    } else {
        String::new()
    };
    let old_omp = before.map_or("—", |release| release.omp.as_ref());
    if old_omp != omp {
        let _ = writeln!(rows, "OMP {} → {}", clean(old_omp), clean(omp));
    }
    rows
}

fn revision(sha: Option<&str>) -> &str {
    sha.and_then(|sha| sha.get(..8))
        .filter(|short| short.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .unwrap_or("—")
}
