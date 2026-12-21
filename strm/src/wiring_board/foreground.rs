use super::{
    automation, board_host, connected, pickup_on, profile::Location, setting, Host, PickupDecision,
};
use crate::{
    adapters::{board_auto, prompt},
    ui::pulse::Pulse,
};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use std::{
    io::{self, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const INTERVAL: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Any,
    Epic(u32),
}

impl Focus {
    fn parse(value: &str) -> Option<Self> {
        let text = value.trim().to_ascii_lowercase();
        let text = text
            .strip_prefix("auto-pick ")
            .or_else(|| text.strip_prefix("auto pick "))
            .unwrap_or(&text)
            .trim();
        if text == "any" {
            return Some(Self::Any);
        }
        let id = text.strip_prefix("epic ").unwrap_or(text).trim();
        let id = id.strip_prefix('#').unwrap_or(id);
        if !id.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        id.parse().ok().filter(|n| *n > 0).map(Self::Epic)
    }

    fn number(self) -> Option<u32> {
        match self {
            Self::Any => None,
            Self::Epic(n) => Some(n),
        }
    }
}

struct BoardSession<'a> {
    location: &'a Location,
    repo: &'a str,
    project: &'a str,
    identity: Option<(super::board_protocol::Context, crate::core::board::Policy)>,
}

enum Update {
    Line(String),
    Claimed(u32),
    End(Action),
}

impl BoardSession<'_> {
    fn check(&mut self, focus: Focus, cancel: &AtomicBool, tx: &mpsc::Sender<Update>) -> Action {
        let start = SystemTime::now();
        let progress = |line| {
            let _ = tx.send(Update::Line(line));
        };
        let mut outcome = None;
        let mut record = |decision| {
            outcome = Some(match &decision {
                PickupDecision::Picked { number, .. } => {
                    let _ = tx.send(Update::Claimed(*number));
                    Action::Check
                }
                PickupDecision::Cancelled | PickupDecision::Paused => Action::Pause,
                _ => Action::Wait,
            });
            progress(automation::foreground_decision(
                &self.location.home,
                start,
                self.repo,
                focus.number(),
                decision,
            ));
        };
        let result = (|| {
            let settings = board_host::user_settings(self.location)?;
            if !pickup_on(&settings) {
                record(PickupDecision::Paused);
                progress("Automatic Board Pickup off · enable in settings".into());
                return Ok(Action::Pause);
            }
            if setting(&settings, &["board", "repo"]) != Some(self.repo)
                || setting(&settings, &["board", "project"]) != Some(self.project)
            {
                progress("Board changed · reopen Auto session".into());
                record(PickupDecision::Cancelled);
                return Ok(Action::Pause);
            }
            // Connecting only reads. Once pickup starts, an error may mean an
            // unacknowledged write and needs an operator, not another attempt.
            let Ok(board) = connected(&self.location.home, &settings, self.repo, self.project)
            else {
                if cancel.load(Ordering::Acquire) {
                    record(PickupDecision::Cancelled);
                    return Ok(Action::Pause);
                }
                progress("Board unavailable · check connection and access".into());
                record(PickupDecision::Failed);
                return Ok(Action::Wait);
            };
            let (context, policy) = self
                .identity
                .get_or_insert_with(|| (board.context.clone(), board.policy.clone()));
            if *context != board.context || *policy != board.policy {
                progress("Board identity or policy changed · reopen Auto session".into());
                record(PickupDecision::Cancelled);
                return Ok(Action::Pause);
            }
            let host = Host::new(self.location, &settings, &board.policy, &board.context.repo)
                .with_progress(&progress, cancel);
            board.tick_locked(&host, focus.number(), &mut record)?;
            Ok::<_, io::Error>(Action::Wait)
        })();
        if outcome.is_none() {
            let decision = if cancel.load(Ordering::Acquire) {
                PickupDecision::Cancelled
            } else {
                PickupDecision::Failed
            };
            progress(automation::foreground_decision(
                &self.location.home,
                start,
                self.repo,
                focus.number(),
                decision,
            ));
        }
        match result {
            Ok(next) => outcome.unwrap_or(next),
            Err(_) if matches!(outcome, Some(Action::Check)) => {
                progress("Run interrupted · check the board before resuming".into());
                Action::Pause
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidInput && focus != Focus::Any => {
                progress("Epic unavailable · check the number and epic label".into());
                Action::Pause
            }
            Err(_) if cancel.load(Ordering::Acquire) => Action::Pause,
            Err(_) if matches!(outcome, Some(Action::Pause)) => {
                progress("Settings changed or unavailable · check pickup settings".into());
                Action::Pause
            }
            Err(_) => {
                progress("Pickup stopped · check board access and state".into());
                Action::Pause
            }
        }
    }
}

struct Terminal;
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = write!(io::stdout(), "\r\x1b[2K\x1b[?25h");
        let _ = io::stdout().flush();
        let _ = terminal::disable_raw_mode();
    }
}

struct Screen {
    pulse: Pulse,
    motion: bool,
    color: bool,
    width: usize,
    line: String,
}

impl Screen {
    fn toggle(&mut self) -> io::Result<()> {
        self.motion = self.color && !self.motion;
        self.log(if self.motion {
            "Motion on"
        } else {
            "Motion off"
        })
    }

    fn show(&self, line: &str) -> io::Result<()> {
        let mut out = io::stdout().lock();
        write!(out, "\r{line}\x1b[K")?;
        out.flush()
    }

    fn log(&self, text: &str) -> io::Result<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut out = io::stdout().lock();
        write!(
            out,
            "\r\x1b[2K{:02}:{:02}:{:02}  {text}\r\n",
            now / 3600 % 24,
            now / 60 % 60,
            now % 60
        )?;
        out.flush()
    }

    fn header(&mut self, focus: Focus, repo: &str) -> io::Result<()> {
        self.line.clear();
        self.pulse.accent(&mut self.line, "AUTO");
        let scope = match focus {
            Focus::Any => "Any Ready story".to_owned(),
            Focus::Epic(n) => format!("Epic #{n}"),
        };
        let keys = if self.width >= 60 {
            "P Pause/resume   F Focus   Enter Check   M Motion   Esc Leave"
        } else {
            "P Pause/resume   F Focus\r\nEnter Check   M Motion   Esc Leave"
        };
        write!(
            io::stdout(),
            "\r\x1b[2K{}  ·  {scope}  ·  {repo}  ·  UTC\r\n{keys}\r\n",
            self.line
        )
    }

    fn key(&mut self, timeout: Duration) -> io::Result<Option<KeyCode>> {
        if !event::poll(timeout)? {
            return Ok(None);
        }
        match event::read()? {
            Event::Resize(w, _) => self.width = usize::from(w.saturating_sub(1)),
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    return Ok(Some(KeyCode::Esc));
                }
                return Ok(Some(match key.code {
                    KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
                    other => other,
                }));
            }
            _ => (),
        }
        Ok(None)
    }

    fn choose(&mut self, initial: &str) -> io::Result<Option<Focus>> {
        let mut input = initial.to_string();
        loop {
            let prompt = if self.width >= input.len() + 29 {
                "Auto-pick · epic # or any › "
            } else if self.width >= input.len() + 12 {
                "# or any › "
            } else {
                ""
            };
            let start = input.len().saturating_sub(self.width.saturating_sub(1));
            self.show(&format!("{prompt}{}▏", &input[start..]))?;
            match self.key(Duration::from_secs(60))? {
                Some(KeyCode::Esc) => return Ok(None),
                Some(KeyCode::Enter) => {
                    if let Some(focus) = Focus::parse(&input) {
                        return Ok(Some(focus));
                    }
                    self.log("Enter a positive epic number or any")?;
                    input.clear();
                }
                Some(KeyCode::Backspace) => {
                    input.pop();
                }
                Some(KeyCode::Char(c)) if input.len() < 36 => {
                    input.push(if c.is_ascii_graphic() || c == ' ' {
                        c
                    } else {
                        '?'
                    })
                }
                _ => (),
            }
        }
    }

    fn idle(&mut self, paused: bool) -> io::Result<Action> {
        let start = Instant::now();
        loop {
            let elapsed = start.elapsed();
            if !paused && elapsed >= INTERVAL {
                return Ok(Action::Check);
            }
            self.line.clear();
            if paused {
                let label = "Paused  ·  P Resume   F Focus   Esc Leave";
                self.line.extend(label.chars().take(self.width));
            } else {
                self.pulse.draw(
                    &mut self.line,
                    self.width,
                    elapsed,
                    Some(INTERVAL),
                    self.motion,
                );
            }
            self.show(&self.line)?;
            let delay = if paused {
                Duration::from_secs(60)
            } else {
                let until_second =
                    Duration::from_secs(1) - Duration::from_nanos(elapsed.subsec_nanos().into());
                if self.motion {
                    until_second.min(Duration::from_millis(75))
                } else {
                    until_second
                }
            };
            match self.key(delay)? {
                Some(KeyCode::Esc) => return Ok(Action::Exit),
                Some(KeyCode::Char('p')) if !paused => return Ok(Action::Pause),
                Some(KeyCode::Char('p')) => return Ok(Action::Check),
                Some(KeyCode::Enter) if !paused => return Ok(Action::Check),
                Some(KeyCode::Char('f')) => return Ok(Action::Focus { paused }),
                Some(KeyCode::Char('m')) => self.toggle()?,
                _ => (),
            }
        }
    }

    fn run(&mut self, board: &mut BoardSession<'_>, focus: Focus) -> io::Result<Action> {
        let cancel = AtomicBool::new(false);
        let (tx, rx) = mpsc::channel();
        thread::scope(|scope| {
            let stop = &cancel;
            scope.spawn(move || {
                let next = board.check(focus, stop, &tx);
                let _ = tx.send(Update::End(next));
            });
            let result = self.observe(rx, &cancel);
            if result.is_err() {
                cancel.store(true, Ordering::Release);
            }
            result
        })
    }

    fn observe(&mut self, rx: mpsc::Receiver<Update>, cancel: &AtomicBool) -> io::Result<Action> {
        let start = Instant::now();
        let mut pending = None;
        let mut running = None;
        let mut last_frame = None;
        loop {
            loop {
                match rx.try_recv() {
                    Ok(Update::Line(text)) => {
                        self.log(&text)?;
                        last_frame = None;
                    }
                    Ok(Update::Claimed(n)) => running = Some((n, Instant::now())),
                    Ok(Update::End(next)) => {
                        return Ok(match (pending, next) {
                            (Some(Action::Focus { .. }), Action::Pause) if running.is_some() => {
                                Action::Focus { paused: true }
                            }
                            _ => pending.unwrap_or(next),
                        })
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return Err(io::Error::other("Board worker stopped"))
                    }
                }
            }
            let frame = (
                self.width,
                running.map(|(n, at)| (n, at.elapsed().as_secs())),
            );
            if last_frame != Some(frame) || (running.is_none() && self.motion) {
                self.line.clear();
                if let Some((n, secs)) = frame.1 {
                    let text = format!("Running #{n}  ·  {}:{:02}", secs / 60, secs % 60);
                    let end = text
                        .char_indices()
                        .nth(self.width)
                        .map_or(text.len(), |(i, _)| i);
                    self.pulse.accent(&mut self.line, &text[..end]);
                } else {
                    self.pulse.draw(
                        &mut self.line,
                        self.width,
                        start.elapsed(),
                        None,
                        self.motion,
                    );
                }
                self.show(&self.line)?;
                last_frame = Some(frame);
            }
            let action = match self.key(Duration::from_millis(75))? {
                Some(KeyCode::Esc) => Action::Exit,
                Some(KeyCode::Char('p')) => Action::Pause,
                Some(KeyCode::Char('f')) => Action::Focus { paused: false },
                Some(KeyCode::Char('m')) => {
                    self.toggle()?;
                    last_frame = None;
                    continue;
                }
                _ => continue,
            };
            if pending.is_some() && !matches!(action, Action::Exit) {
                continue;
            }
            cancel.store(true, Ordering::Release);
            pending = Some(action);
            last_frame = None;
            self.log(match action {
                Action::Exit => "Leaving after current work",
                Action::Focus { .. } => "Switching focus after current work",
                _ => "Pausing after current work",
            })?;
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Check,
    Wait,
    Pause,
    Focus { paused: bool },
    Exit,
}

pub(crate) fn open(location: &Location, initial: &str) -> io::Result<()> {
    if !prompt::terminal()
        || initial.len() > 36
        || !initial.is_ascii()
        || initial.chars().any(char::is_control)
        || (!initial.is_empty() && Focus::parse(initial).is_none())
    {
        return Err(io::Error::other(
            "Auto requires an interactive terminal and a valid focus",
        ));
    }
    let settings = board_host::user_settings(location)?;
    let repo = setting(&settings, &["board", "repo"])
        .filter(|r| automation::visible_repo(r))
        .ok_or_else(|| io::Error::other("No valid board repository configured"))?;
    let project = setting(&settings, &["board", "project"])
        .ok_or_else(|| io::Error::other("No board project configured"))?;
    let mut board = BoardSession {
        location,
        repo,
        project,
        identity: None,
    };
    let (color, truecolor) = prompt::colors(true);
    let mut screen = Screen {
        pulse: Pulse::new(color, truecolor),
        color,
        motion: color,
        line: String::with_capacity(1500),
        width: terminal::size().map_or(79, |(w, _)| if w == 0 { 79 } else { usize::from(w - 1) }),
    };
    terminal::enable_raw_mode()?;
    let _terminal = Terminal;
    write!(
        io::stdout(),
        "\x1b[?25l\r\nAuto session  ·  {repo}  ·  Enter Start   Esc Back\r\n"
    )?;
    let Some(mut focus) = screen.choose(initial)? else {
        return Ok(());
    };
    // Reserve pickup through idle periods, pauses and focus changes. No change to the timer or user settings.
    let _lease = board_auto::lock(&location.home)?;
    screen.header(focus, repo)?;
    let mut next = Action::Check;
    loop {
        next = match next {
            Action::Check => screen.run(&mut board, focus)?,
            Action::Wait => screen.idle(false)?,
            Action::Pause => screen.idle(true)?,
            Action::Focus { paused } => {
                if let Some(selected) = screen.choose("")? {
                    focus = selected;
                    screen.header(focus, repo)?;
                    if paused {
                        Action::Pause
                    } else {
                        Action::Check
                    }
                } else {
                    Action::Pause
                }
            }
            Action::Exit => return Ok(()),
        };
    }
}
