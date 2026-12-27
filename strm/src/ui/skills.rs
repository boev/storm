use std::{
    io::{self, IsTerminal, Write},
    path::Path,
};

use super::launch::{paint, theme, Theme};
use crate::usecases::skills::{hidden, Review};

struct Visible<'a>(&'a str);

impl std::fmt::Display for Visible<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut start = 0;
        for (index, c) in self.0.char_indices().filter(|(_, c)| hidden(*c)) {
            out.write_str(&self.0[start..index])?;
            write!(out, "{}", c.escape_unicode())?;
            start = index + c.len_utf8();
        }
        out.write_str(&self.0[start..])
    }
}

fn palette() -> Option<Theme> {
    if io::stderr().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var_os("TERM").as_deref() != Some(std::ffi::OsStr::new("dumb"))
    {
        theme()
    } else {
        None
    }
}

fn marker(text: &str, color: Option<[u8; 3]>) -> String {
    let Some(rgb) = color else {
        return text.to_owned();
    };
    let mut result = String::new();
    paint(&mut result, text, rgb, false, true);
    result
}

pub(crate) fn rejected(error: &io::Error) -> String {
    let label = marker("✗ Rejected", palette().map(|t| t.error));
    format!("{label} · {}\n", Visible(&error.to_string()))
}

fn checklist(out: &mut impl Write, review: &Review<'_>, full: bool) -> io::Result<()> {
    let palette = palette();
    let pass = marker("✓", palette.as_ref().map(|t| t.done));
    let skills = &review.intake.skills;
    let action = if review.replace { "Replace" } else { "Add" };
    writeln!(out, "\n{action} · {}", review.name())?;
    if let Some((repo, _)) = review
        .source
        .strip_prefix("https://github.com/")
        .and_then(|path| path.split_once("/tree/"))
    {
        writeln!(out, "  Source   GitHub · {repo}")?;
    } else {
        let server = review.intake.from_server;
        writeln!(
            out,
            "  Source   {}",
            if server { "Skills server" } else { "Local" }
        )?;
    }
    if review.intake.collection.is_some() {
        writeln!(out, "  Skills   {}", skills.len())?;
    }
    let count: usize = skills.iter().map(|s| s.files.len()).sum();
    let unit = if count == 1 { "file" } else { "files" };
    writeln!(
        out,
        "  {pass}  File paths and size · {count} {unit} checked"
    )?;
    writeln!(out, "  {pass}  Skill name and description present")?;
    let license = match skills.as_slice() {
        [skill] if skill.metadata.license.is_empty() => "LICENSE file",
        [skill]
            if skill.metadata.license.len() <= 40
                && skill
                    .metadata
                    .license
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c)) =>
        {
            &skill.metadata.license
        }
        [_] => "declared in SKILL.md",
        _ => "all skills",
    };
    writeln!(out, "  {pass}  License present · {license}")?;
    writeln!(out, "  {pass}  No known secret patterns found")?;
    if review.warnings.is_empty() {
        writeln!(out, "  {pass}  Documents only · no flagged patterns")?;
    } else {
        let warn = marker("⚠", palette.as_ref().map(|t| t.attention));
        let limit = if full { review.warnings.len() } else { 3 };
        for (name, path, reason) in review.warnings.iter().take(limit) {
            writeln!(
                out,
                "  {warn}  {reason} · {name}/{}",
                Visible(&path.to_string_lossy())
            )?;
        }
        if review.warnings.len() > limit {
            writeln!(
                out,
                "  {warn}  {} more · d Details",
                review.warnings.len() - limit
            )?;
        }
        let reject = marker("✗ Reject", palette.map(|t| t.error));
        writeln!(out, "\n  {reject} by default · warnings found")?;
    }
    Ok(())
}

fn details(out: &mut impl Write, review: &Review<'_>) -> io::Result<()> {
    for skill in &review.intake.skills {
        writeln!(out, "\nFiles · {}", skill.metadata.name)?;
        for (path, _) in &skill.files {
            let flag = if skill.metadata.scripts.contains(path) {
                " (script)"
            } else {
                ""
            };
            writeln!(out, "  {}{flag}", Visible(&path.to_string_lossy()))?;
        }
        for (path, bytes) in &skill.files {
            if path == Path::new("SKILL.md") {
                writeln!(out, "\nSKILL.md · untrusted text")?;
                for line in String::from_utf8_lossy(bytes).lines() {
                    writeln!(out, "  │ {}", Visible(line))?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn review(review: &Review<'_>, yes: bool) -> io::Result<bool> {
    let mut out = io::stderr().lock();
    let clean = review.warnings.is_empty();
    let mut full = false;
    loop {
        if full {
            details(&mut out, review)?;
        }
        checklist(&mut out, review, full)?;
        if yes {
            if !clean {
                writeln!(
                    out,
                    "  --yes cannot override warnings. Run without --yes in a terminal."
                )?;
            }
            return Ok(clean);
        }
        if !io::stdin().is_terminal() || !out.is_terminal() {
            writeln!(out, "  Interactive terminal required")?;
            return Ok(false);
        }
        // Discard type-ahead from staging or the untrusted details view.
        rustix::termios::tcflush(io::stdin(), rustix::termios::QueueSelector::IFlush)?;
        if clean {
            write!(out, "\n  Enter/y Save   n Reject   d Details  › ")?;
        } else {
            writeln!(out, "  Override: type OVERRIDE {}", review.name())?;
            write!(out, "  Enter Reject   d Details  › ")?;
        }
        out.flush()?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        // EOF, an incomplete line and a blank line are distinct consent events.
        let Some(answer) = line.strip_suffix('\n') else {
            return Ok(false);
        };
        if answer.eq_ignore_ascii_case("d") {
            full = true;
            continue;
        }
        return Ok(if clean {
            answer.is_empty()
                || answer.eq_ignore_ascii_case("y")
                || answer.eq_ignore_ascii_case("yes")
        } else {
            answer.strip_prefix("OVERRIDE ") == Some(review.name())
        });
    }
}
