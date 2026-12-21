use std::io::{self, Write};

pub(crate) fn choose(question: &str, labels: &[&str], default: usize) -> io::Result<usize> {
    if labels.is_empty() || default >= labels.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "choice default must identify one of the available labels",
        ));
    }

    let stderr = io::stderr();
    let mut output = stderr.lock();
    loop {
        writeln!(output, "{question}")?;
        for (index, label) in labels.iter().enumerate() {
            writeln!(output, "  {}. {label}", index + 1)?;
        }
        write!(output, "Choice [{}]: ", default + 1)?;
        output.flush()?;

        let mut input = String::new();
        if io::stdin().read_line(&mut input)? == 0 || input.trim().is_empty() {
            return Ok(default);
        }
        match input.trim().parse::<usize>() {
            Ok(choice) if (1..=labels.len()).contains(&choice) => return Ok(choice - 1),
            _ => writeln!(output, "Enter a number from 1 to {}.", labels.len())?,
        }
    }
}

pub(crate) fn confirm(question: &str, default: bool) -> io::Result<bool> {
    let stderr = io::stderr();
    let mut output = stderr.lock();
    let prompt = if default { "Y/n" } else { "y/N" };
    loop {
        write!(output, "{question} [{prompt}]: ")?;
        output.flush()?;

        let mut input = String::new();
        if io::stdin().read_line(&mut input)? == 0 || input.trim().is_empty() {
            return Ok(default);
        }
        match input.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => writeln!(output, "Enter yes or no.")?,
        }
    }
}

pub(crate) fn table(checks: &[(&str, &str, String)]) -> String {
    let mut output = String::new();
    for (name, status, fix) in checks {
        let marker = match *status {
            "ok" => "✓",
            "warn" => "!",
            "fail" => "✗",
            _ => "?",
        };
        output.push_str(marker);
        output.push_str("  ");
        output.push_str(name);
        if !fix.is_empty() {
            output.push_str(" — ");
            output.push_str(fix);
        }
        output.push('\n');
    }
    output
}
