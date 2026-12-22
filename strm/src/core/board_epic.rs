use std::{io, ops::Range};

use sha2::{Digest, Sha256};

use super::{
    board::Card,
    board_card::{fence_open, heading_title, section_value, strip_comments_and_fences},
};

pub(crate) fn is_epic(card: &Card) -> bool {
    card.labels
        .iter()
        .any(|label| label.eq_ignore_ascii_case("epic"))
}

pub(crate) struct Epic<'a> {
    body: &'a str,
    context: Vec<Range<usize>>,
    milestones: Vec<Milestone<'a>>,
}

pub(crate) struct Milestone<'a> {
    id: String,
    line: Range<usize>,
    end: usize,
    checked: bool,
    stage: &'a str,
    stage_heading: &'a str,
}

impl Milestone<'_> {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn reference(&self) -> Option<u32> {
        self.stage
            .trim_end()
            .trim_end_matches('*')
            .strip_suffix(')')?
            .rsplit_once("(from #")?
            .1
            .parse()
            .ok()
    }
}

impl<'a> Epic<'a> {
    pub(crate) fn parse(body: &'a str) -> io::Result<Self> {
        let visible = strip_comments_and_fences(body);
        let mut offset = 0;
        let mut journey: Option<Range<usize>> = None;
        let mut context: Vec<Range<usize>> = Vec::new();
        let mut shared = false;
        let mut stage = "";
        let mut stage_heading = "";
        let mut nested = false;
        let mut milestones: Vec<Milestone<'_>> = Vec::new();
        for (raw, prose) in body.split_inclusive('\n').zip(visible.lines()) {
            let start = offset;
            offset += raw.len();
            let line = raw.trim_end_matches(['\r', '\n']);
            if nested {
                if line.trim().is_empty() {
                    continue;
                }
                if line.starts_with("  ") || line.starts_with('\t') {
                    if let Some(item) = milestones.last_mut() {
                        item.end = offset;
                    }
                    continue;
                }
                nested = false;
            }
            if line != prose {
                continue;
            }
            if let Some(heading) = heading_title(line).filter(|_| {
                !line.starts_with("### ")
                    || journey.as_ref().is_none_or(|range| range.end != body.len())
            }) {
                if let Some(range) = journey.as_mut().filter(|range| range.end == body.len()) {
                    range.end = start;
                }
                shared = [
                    "Goal",
                    "Skills",
                    "Risk",
                    "Complexity", // Preserve it for the legacy lint note.
                    "Model",
                    "Not now",
                    "Timebox",
                    "Session",
                ]
                .iter()
                .any(|name| section_value(heading.trim_end_matches('#').trim(), name).is_some());
                if shared {
                    context.push(start..offset);
                }
                if line.trim_end() == "## Journey" {
                    if journey.is_some() {
                        return Err(invalid("Epic has more than one ## Journey"));
                    }
                    journey = Some(start..body.len());
                    stage = "";
                    stage_heading = "";
                }
            } else if shared {
                if let Some(range) = context.last_mut() {
                    range.end = offset;
                }
            } else if journey
                .as_ref()
                .is_some_and(|range| range.end == body.len())
            {
                if let Some((heading, suffix)) = line
                    .strip_prefix("**")
                    .and_then(|line| line.split_once("**"))
                {
                    stage_heading = line;
                    stage = line;
                    if suffix.trim().is_empty() {
                        stage = heading;
                    }
                } else if let Some(heading) = line.strip_prefix("### ") {
                    stage_heading = line;
                    stage = heading;
                } else if let Some((checked, text)) =
                    [(false, "- [ ] "), (true, "- [x] "), (true, "- [X] ")]
                        .into_iter()
                        .find_map(|(checked, prefix)| Some((checked, line.strip_prefix(prefix)?)))
                {
                    let text = text.trim();
                    if text.is_empty() {
                        return Err(invalid("Epic has an empty milestone"));
                    }
                    let id = format!("{:x}", Sha256::digest(format!("{stage}\n{text}")));
                    if milestones.iter().any(|item| item.id == id) {
                        return Err(invalid("Epic has duplicate milestones in the same stage"));
                    }
                    milestones.push(Milestone {
                        id,
                        line: start..offset,
                        end: offset,
                        checked,
                        stage,
                        stage_heading,
                    });
                    nested = true;
                }
            }
        }
        journey.ok_or_else(|| invalid("Epic needs a ## Journey checklist"))?;
        if milestones.is_empty() {
            return Err(invalid("Epic Journey has no milestones"));
        }
        Ok(Self {
            body,
            context,
            milestones,
        })
    }

    pub(crate) fn next(&self) -> Option<&Milestone<'_>> {
        self.milestones.iter().find(|item| !item.checked)
    }

    pub(crate) fn progress(&self) -> Option<(usize, usize)> {
        self.milestones
            .iter()
            .position(|m| !m.checked)
            .map(|i| (i + 1, self.milestones.len()))
    }

    pub(crate) fn scoped_body(&self, item: &Milestone<'_>) -> String {
        let mut body = String::from("## What\nWork only this epic milestone. Do not begin any other stage or change the epic. The board updates its checklist after verified landing.\n\n");
        // Quote the selected Markdown so nested headings cannot become card policy sections.
        if !item.stage_heading.is_empty() {
            let heading = visible_details(item.stage_heading);
            body.push_str("> ");
            body.push_str(heading.trim_end_matches('\n'));
            body.push_str("\n>\n");
        }
        let details = visible_details(&self.body[item.line.start..item.end]);
        for line in details.lines() {
            body.push_str("> ");
            body.push_str(line);
            body.push('\n');
        }
        body.push_str("\n## Done when\n");
        body.push_str(details.lines().next().unwrap_or_default());
        body.push_str("\n\n");
        for range in &self.context {
            body.push_str(&self.body[range.clone()]);
            body.push('\n');
        }
        body
    }

    pub(crate) fn complete(
        &self,
        id: &str,
        landed: &str,
        findings: &[String],
    ) -> io::Result<Option<String>> {
        let item = self
            .milestones
            .iter()
            .find(|item| item.id == id)
            .ok_or_else(|| invalid("Claimed epic milestone changed"))?;
        let note = format!("  - Landed `{landed}`.");
        let (before, tail) = self.body.split_at(item.line.start);
        let (line, after) = tail.split_at(item.line.len());
        if item.checked && after.lines().next() == Some(note.as_str()) {
            return Ok(None);
        }
        if self.next().map(Milestone::id) != Some(id) {
            return Err(invalid("Claimed epic milestone is no longer next"));
        }
        let eol = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
        let text = line.trim_end_matches(['\r', '\n']);
        let mut body = format!("{before}- [x] {}{eol}{note}{eol}", &text[6..]);
        for finding in findings {
            body.push_str(&format!("  - Finding: {finding}{eol}"));
        }
        // Fold what is done, so a story that lives for weeks stays short to read.
        let (details, after) = after.split_at(item.end - item.line.end);
        if !details.trim().is_empty() {
            body.push_str(&format!(
                "  <details><summary>Details</summary>{eol}{eol}{details}{eol}  </details>{eol}"
            ));
        }
        body.push_str(after);
        if body.len() > 65536 {
            return Err(invalid("Epic body would exceed the issue size limit"));
        }
        Ok(Some(body))
    }
}

// HTML comments are not instructions. Preserve them in fenced examples.
fn visible_details(markdown: &str) -> String {
    let mut visible = String::with_capacity(markdown.len());
    let mut comment = false;
    let mut fence = None;
    for mut line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some((ch, size)) = fence {
            visible.push_str(line);
            visible.push('\n');
            if trimmed.chars().take_while(|c| *c == ch).count() >= size
                && trimmed.chars().all(|c| c == ch || c.is_whitespace())
            {
                fence = None;
            }
            continue;
        }
        if let Some(open) = (!comment).then(|| fence_open(trimmed)).flatten() {
            fence = Some(open);
            visible.push_str(line);
            visible.push('\n');
            continue;
        }
        let start = visible.len();
        let mut hidden = comment;
        loop {
            if comment {
                let Some((_, rest)) = line.split_once("-->") else {
                    break;
                };
                line = rest;
                comment = false;
            } else if let Some(at) = [line.find('`'), line.find("<!--")]
                .into_iter()
                .flatten()
                .min()
            {
                visible.push_str(&line[..at]);
                line = &line[at..];
                if line.starts_with('`') {
                    let width = line.bytes().take_while(|&b| b == b'`').count();
                    let end = inline_code_end(line, width).unwrap_or(width);
                    visible.push_str(&line[..end]);
                    line = &line[end..];
                } else {
                    line = &line["<!--".len()..];
                    hidden = true;
                    comment = true;
                }
            } else {
                visible.push_str(line);
                break;
            }
        }
        if hidden && visible[start..].trim().is_empty() {
            visible.truncate(start);
        } else {
            visible.push('\n');
        }
    }
    visible
}

fn inline_code_end(line: &str, width: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut at = width;
    while let Some(next) = bytes[at..].iter().position(|&b| b == b'`') {
        let start = at + next;
        at = start + bytes[start..].iter().take_while(|&&b| b == b'`').count();
        if at - start == width {
            return Some(at);
        }
    }
    None
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::Epic;

    #[test]
    fn scopes_epic_model_setting_without_promoting_nested_headings() {
        let epic = Epic::parse("## Model\nagents: none\n## Journey\n- [ ] First\n  ## Model\n  agents: always\n- [ ] Later\n").unwrap();
        let body = epic.scoped_body(epic.next().unwrap());
        assert!(body.contains("\n## Model\nagents: none\n"), "{body}");
        assert!(!body.contains("\n  agents: always"), "{body}");
    }
}
