use super::launch::Tools;
use crate::ui::launch;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::io::{self, IsTerminal, Write};

pub(crate) fn choose(sections: &[(&str, Vec<String>)]) -> io::Result<Option<usize>> {
    let choices = sections
        .iter()
        .flat_map(|(_, choices)| choices.iter())
        .count();
    if choices == 0 {
        return Ok(None);
    }
    let raw_mode = {
        let mut stdout = io::stdout().lock();
        stdout.write_all(launch::menu(sections).as_bytes())?;
        // Never invite input while the tty can still echo the first digits.
        let guard = if terminal() {
            enable_raw_mode()?;
            Some(RawMode(true))
        } else {
            None
        };
        stdout.write_all(b"Choice [1]: ")?;
        stdout.flush()?;
        guard
    };

    let Some(raw_mode) = raw_mode else {
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = clean(&line);
        let line = line.trim();
        if line.is_empty() {
            return Ok(Some(0));
        }
        return Ok(parse_choice(line, choices));
    };
    let result = read_choice(choices);
    let restore = raw_mode.restore();
    match (result, restore) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(choice), Ok(())) => {
            let mut stdout = io::stdout().lock();
            stdout.write_all(b"\r\n")?;
            stdout.flush()?;
            Ok(choice)
        }
    }
}
struct RawMode(bool);

impl RawMode {
    fn restore(mut self) -> io::Result<()> {
        let result = disable_raw_mode();
        if result.is_ok() {
            self.0 = false;
        }
        result
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if self.0 {
            let _ = disable_raw_mode();
        }
    }
}

fn read_choice(count: usize) -> io::Result<Option<usize>> {
    let mut digits = String::new();
    let mut stdout = io::stdout().lock();
    loop {
        match event::read()? {
            Event::Key(KeyEvent {
                code: KeyCode::Enter,
                ..
            })
            | Event::Key(KeyEvent {
                // Crossterm decodes a raw LF (including pasted newlines) as Ctrl-J.
                code: KeyCode::Char('j'),
                modifiers: KeyModifiers::CONTROL,
                ..
            }) => {
                if digits.is_empty() {
                    return Ok(Some(0));
                }
                if let Some(selected) = parse_choice(&digits, count) {
                    return Ok(Some(selected));
                }
                write!(
                    stdout,
                    "\r\nEnter a number from 1 to {count}.\r\nChoice [1]: "
                )?;
                stdout.flush()?;
                digits.clear();
            }
            Event::Key(KeyEvent {
                code: KeyCode::Esc, ..
            }) => return Ok(None),
            Event::Key(KeyEvent {
                code: KeyCode::Char('c'),
                modifiers,
                ..
            }) if modifiers.contains(KeyModifiers::CONTROL) => return Ok(None),
            Event::Key(KeyEvent {
                code: KeyCode::Backspace,
                ..
            }) if !digits.is_empty() => {
                digits.pop();
                stdout.write_all(b"\x08 \x08")?;
                stdout.flush()?;
            }
            Event::Key(KeyEvent {
                code: KeyCode::Char(digit),
                ..
            }) if digit.is_ascii_digit() => {
                digits.push(digit);
                write!(stdout, "{digit}")?;
                stdout.flush()?;
            }
            _ => {}
        }
    }
}

fn parse_choice(value: &str, count: usize) -> Option<usize> {
    let selected = value.parse::<usize>().ok()?;
    (selected > 0 && selected <= count).then(|| selected - 1)
}

pub(crate) fn confirm_restore(root: &std::path::Path, count: usize) -> io::Result<bool> {
    use std::io::BufRead;
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")?;
    writeln!(
        tty,
        "Device changed · {} · {count} earlier sessions",
        clean(&root.to_string_lossy())
    )?;
    write!(
        tty,
        "Same checkout? Type RESTORE to reconnect its history, or Enter to cancel: "
    )?;
    tty.flush()?;
    let mut answer = String::new();
    io::BufReader::new(tty).read_line(&mut answer)?;
    Ok(answer.trim_end() == "RESTORE")
}

pub(crate) fn folder() -> io::Result<Option<String>> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(b"Folder path (blank to cancel): ")?;
    stdout.flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let line = line.trim_end_matches(&['\r', '\n'][..]);
    if matches!(line, "\u{1b}" | "\u{3}") {
        return Ok(None);
    }
    let path = clean(line).trim().to_owned();
    if path.is_empty() {
        Ok(None)
    } else {
        Ok(Some(path))
    }
}

pub(crate) fn terminal() -> bool {
    io::stdout().is_terminal()
        && io::stdin().is_terminal()
        && std::env::var_os("TERM").as_deref() != Some(std::ffi::OsStr::new("dumb"))
}

pub(super) fn confirm_update(changes: &str) -> io::Result<bool> {
    let mut output = io::stdout().lock();
    write!(output, "{changes}Update now? [y/N] ")?;
    output.flush()?;
    drop(output);
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

pub(crate) fn show_logo() -> io::Result<()> {
    let (color, truecolor) = colors(terminal());
    if color && crossterm::terminal::size().map_or(80, |(width, _)| width) >= 80 {
        let mut stdout = io::stdout().lock();
        stdout.write_all(launch::logo(truecolor).as_bytes())?;
        stdout.flush()?;
    }
    Ok(())
}

pub(crate) fn show_versions(
    tools: &Tools,
    model: Option<&str>,
    freshness: Option<crate::core::version::Freshness>,
) -> io::Result<()> {
    let interactive = terminal();
    let (color, truecolor) = colors(interactive);
    let rendered = launch::versions(
        model,
        interactive.then(|| tools.versions()),
        tools.tested_omp(),
        freshness,
        color,
        truecolor,
    );
    let mut stdout = io::stdout().lock();
    stdout.write_all(rendered.as_bytes())?;
    stdout.flush()
}

pub(crate) fn colors(interactive: bool) -> (bool, bool) {
    let color = interactive && std::env::var_os("NO_COLOR").is_none();
    let truecolor = color
        && std::env::var("COLORTERM").is_ok_and(|value| {
            matches!(value.to_ascii_lowercase().as_str(), "truecolor" | "24bit")
        });
    (color, truecolor)
}

fn clean(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}
