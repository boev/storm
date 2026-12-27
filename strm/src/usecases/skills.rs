use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{core::skill::Metadata, ports::SkillHost};

pub(crate) struct Checked {
    pub metadata: Metadata,
    pub files: Vec<(PathBuf, Vec<u8>)>,
    pub executables: Vec<PathBuf>,
}

pub(crate) struct Intake {
    pub skills: Vec<Checked>,
    pub collection: Option<String>,
    pub from_server: bool,
}

pub(crate) struct Review<'a> {
    pub intake: &'a Intake,
    pub source: &'a str,
    pub replace: bool,
    pub warnings: Vec<(&'a str, &'a Path, &'static str)>,
}

impl<'a> Review<'a> {
    fn new(intake: &'a Intake, source: &'a str, replace: bool) -> Self {
        let mut warnings = Vec::new();
        for skill in &intake.skills {
            let name = skill.metadata.name.as_str();
            if skill.metadata.requests_tools {
                warnings.push((name, Path::new("SKILL.md"), "Requests tool access"));
            }
            for (path, data) in &skill.files {
                let reason = if skill.metadata.scripts.contains(path) || data.starts_with(b"#!") {
                    Some("Script or executable")
                } else {
                    document_warning(path, data)
                };
                if let Some(reason) = reason {
                    warnings.push((name, path.as_path(), reason));
                }
            }
        }
        Self {
            intake,
            source,
            replace,
            warnings,
        }
    }

    pub fn name(&self) -> &str {
        self.intake
            .collection
            .as_deref()
            .unwrap_or(&self.intake.skills[0].metadata.name)
    }
}

pub(crate) fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' |
        '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' |
        '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' |
        '\u{fe00}'..='\u{fe0e}' | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' |
        '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

// Only ordinary documentation qualifies for one-key approval. These are indicators,
// not proof that arbitrary natural-language instructions are trustworthy.
fn document_warning(path: &Path, bytes: &[u8]) -> Option<&'static str> {
    if path.to_string_lossy().chars().any(hidden) {
        return Some("Hidden characters in filename");
    }
    let filename = path.file_name()?.to_str()?;
    if !filename.eq_ignore_ascii_case("LICENSE")
        && !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("txt"))
    {
        return Some("Non-document file");
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Some("Binary content");
    };
    let mut lower = String::with_capacity(text.len());
    for c in text.chars() {
        if hidden(c) && !matches!(c, '\n' | '\r' | '\t') {
            return Some("Hidden control characters");
        }
        if c.is_whitespace() {
            if !lower.ends_with(' ') {
                lower.push(' ');
            }
        } else {
            lower.push(c.to_ascii_lowercase());
        }
    }
    if [
        "ignore previous instructions",
        "ignore all previous instructions",
        "ignore prior instructions",
        "ignore the system prompt",
        "bypass approval",
        "without user consent",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return Some("Possible instruction override");
    }
    if [
        "sudo ",
        "rm -rf ",
        "curl ",
        "wget ",
        "powershell ",
        "bash -c ",
        "sh -c ",
        "~/.ssh/",
        "~/.aws/",
        "printenv",
        "process.env",
        "os.environ",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return Some("Command or sensitive access in text");
    }
    None
}

pub(crate) fn add(
    host: &impl SkillHost,
    source: &str,
    yes: bool,
    replace: bool,
) -> io::Result<PathBuf> {
    let intake = host.stage(source)?;
    let review = Review::new(&intake, source, replace);
    if !host.review(&review, yes)? || (yes && !review.warnings.is_empty()) {
        return Err(io::Error::other("Nothing saved"));
    }
    host.save(&intake, replace)
}

pub(crate) fn remove(host: &impl SkillHost, name: &str) -> io::Result<()> {
    host.remove(name)
}
