use std::{
    fs::{self, File},
    io::{self, BufRead, Read, Seek, SeekFrom, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        io::AsRawFd,
        net::UnixStream,
    },
    path::Path,
    time::Duration,
};

use rustix::{
    fs::{self as sys, FileType, Mode, OFlags},
    process::getuid,
};

use super::{
    automation::{stamp, Status},
    board_auto,
    profile::Location,
    prompt,
};
mod topics;
pub(super) use topics::topics;
const MAX_EVENTS: u64 = 64 * 1024;
const MAX_PROMPT: usize = 4096;

fn unsafe_auto() -> io::Error {
    io::Error::other("Auto session is not a private, owned installation session")
}

fn private_directory(path: &Path) -> io::Result<()> {
    let _ = super::sessions::directory(path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != getuid().as_raw() || metadata.mode() & 0o777 != 0o700
    {
        return Err(unsafe_auto());
    }
    Ok(())
}

fn generation(path: &Path) -> io::Result<()> {
    private_directory(path)?;
    let parent = path.parent().ok_or_else(unsafe_auto)?;
    private_directory(parent)?;
    Ok(())
}

fn private_events(generation: &Path) -> io::Result<File> {
    let path = generation.join("events.log");
    let before = fs::symlink_metadata(&path)?;
    if !before.is_file() || before.uid() != getuid().as_raw() || before.mode() & 0o077 != 0 {
        return Err(unsafe_auto());
    }
    let (parent, name) = super::files::parent(&path, false)?;
    let fd = sys::openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?;
    let info = sys::fstat(&fd)?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_uid != getuid().as_raw()
        || info.st_mode & 0o077 != 0
        || info.st_nlink != 1
        || info.st_dev != before.dev()
        || info.st_ino != before.ino()
    {
        return Err(unsafe_auto());
    }
    Ok(File::from(fd))
}

fn watch(home: &Path, path: &Path, offset: u64) -> io::Result<()> {
    generation(path)?;
    let mut file = private_events(path)?;
    if let Some(pid) = board_auto::pickup_owner(home)?.filter(|&pid| {
        file.metadata()
            .is_ok_and(|meta| board_auto::live_writer(pid, &meta) == Some(true))
    }) {
        file.seek(SeekFrom::Start(offset))?;
        follow_events(pid, &mut file)?;
    } else {
        println!("Worker no longer running.");
    }
    Ok(())
}

fn follow_events(pid: u32, file: &mut File) -> io::Result<()> {
    use crossterm::{event, terminal};
    println!("Esc · Back");
    terminal::enable_raw_mode()?;
    let follow = (|| {
        let mut bytes = Vec::new();
        let meta = file.metadata()?;
        loop {
            let live = board_auto::live_writer(pid, &meta) == Some(true);
            (&mut *file).take(MAX_EVENTS).read_to_end(&mut bytes)?;
            let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
            if end == 0 && bytes.len() >= MAX_EVENTS as usize {
                return Err(unsafe_auto());
            }
            let text = std::str::from_utf8(&bytes[..end]).map_err(|_| unsafe_auto())?;
            let mut stdout = io::stdout().lock();
            for line in text.lines() {
                if let Some(result) = topics::outcome(line) {
                    write!(stdout, "{result}\r\n")?;
                } else if line == "Operator steering submitted" {
                    write!(stdout, "Operator steering submitted\r\n")?;
                }
            }
            stdout.flush()?;
            drop(stdout);
            bytes.drain(..end);
            if !live
                || (event::poll(Duration::from_millis(200))?
                    && matches!(event::read()?, event::Event::Key(key) if key.code == event::KeyCode::Esc
                        || key.code == event::KeyCode::Char('c') && key.modifiers.contains(event::KeyModifiers::CONTROL)))
            {
                return Ok(());
            }
        }
    })();
    follow.and(terminal::disable_raw_mode())
}

fn socket(path: &Path, directory: &Path, before: &fs::Metadata) -> io::Result<UnixStream> {
    if !before.file_type().is_socket()
        || before.uid() != getuid().as_raw()
        || before.mode() & 0o777 != 0o600
    {
        return Err(unsafe_auto());
    }
    let anchor = super::sessions::directory(directory)?;
    let stream = UnixStream::connect(format!("/proc/self/fd/{}/control.sock", anchor.as_raw_fd()))?;
    let after = fs::symlink_metadata(path)?;
    if !after.file_type().is_socket()
        || after.uid() != getuid().as_raw()
        || after.mode() & 0o777 != 0o600
        || after.dev() != before.dev()
        || after.ino() != before.ino()
    {
        return Err(unsafe_auto());
    }
    if rustix::net::sockopt::socket_peercred(&stream)?.uid != getuid() {
        return Err(unsafe_auto());
    }
    generation(directory)?;
    Ok(stream)
}

fn takeover(generation_path: &Path) -> io::Result<()> {
    generation(generation_path)?;
    let path = generation_path.join("control.sock");
    let expected = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            println!("No running card is available to take over.");
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    print!("Operator prompt (blank to cancel): ");
    io::stdout().flush()?;
    let mut prompt = Vec::new();
    if io::stdin()
        .lock()
        .take((MAX_PROMPT + 2) as u64)
        .read_until(b'\n', &mut prompt)?
        == 0
    {
        return Ok(());
    }
    let prompt = std::str::from_utf8(&prompt)
        .map_err(|_| unsafe_auto())?
        .trim_end_matches(['\r', '\n']);
    if prompt.trim().is_empty() {
        return Ok(());
    }
    if prompt.len() > MAX_PROMPT
        || prompt.trim_start().starts_with(['/', '{', '['])
        || prompt.chars().any(char::is_control)
    {
        println!("Prompt rejected: enter one plain-text operator prompt (maximum 4096 bytes; no slash commands or control characters).");
        return Ok(());
    }
    let mut stream = match socket(&path, generation_path, &expected) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            println!("No running card is available to take over. No model was started.");
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(prompt.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.shutdown(std::net::Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reply = Vec::with_capacity(16);
    io::BufReader::new(stream)
        .take(64)
        .read_until(b'\n', &mut reply)?;
    match reply.as_slice() {
        b"accepted\n" => println!("Prompt queued for the running card."),
        b"rejected\n" => println!("The running card rejected this prompt; no model was started."),
        _ => {
            return Err(io::Error::other(
                "Auto session returned an invalid control response",
            ))
        }
    }
    Ok(())
}

fn rotate(home: &Path, path: &Path) -> io::Result<()> {
    print!("Rotate the auto session? The current transcript will become read-only. Type ROTATE to confirm: ");
    io::stdout().flush()?;
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer)? == 0 || answer.trim_end_matches(['\r', '\n']) != "ROTATE"
    {
        println!("Rotation cancelled.");
        return Ok(());
    }
    board_auto::rotate(home, path)?;
    println!("Auto session rotated.");
    Ok(())
}

const PAGE: usize = 8;

fn detail(home: &Path, topic: &topics::Topic) -> io::Result<()> {
    for (page, runs) in topic.runs.chunks(PAGE).enumerate() {
        println!("{}", topic.label);
        for run in runs {
            println!("{}", run.summary());
        }
        let mut actions = vec!["Back".into()];
        let path = topic.current.as_deref().filter(|_| page == 0);
        if path.is_some() {
            if topic.live == Some(true) {
                actions.insert(0, "Watch live (read-only)".into());
                actions.insert(1, "Take over".into());
            } else {
                actions.push("Rotate session".into());
            }
        }
        let older = actions.len();
        if (page + 1) * PAGE < topic.runs.len() {
            actions.push("Older runs ›".into());
        }
        match (prompt::choose(&[("Session", actions)])?, path) {
            (Some(i), _) if i == older => continue,
            (Some(0), Some(path)) if topic.live == Some(true) => {
                return watch(home, path, topic.runs[0].offset)
            }
            (Some(1), Some(path)) if topic.live == Some(true) => return takeover(path),
            (Some(1), Some(path)) => return rotate(home, path),
            _ => break,
        }
    }
    Ok(())
}

pub(crate) fn choose(location: &Location) -> io::Result<()> {
    let home = &location.home;
    let mut start = 0;
    loop {
        let status = Status::read(location);
        status.print();
        let (topics, incomplete) = topics(home, status.worker, true);
        if incomplete {
            println!("Some auto sessions could not be read.");
        }
        if start >= topics.len() {
            start = 0;
        }
        let end = (start + PAGE).min(topics.len());
        let mut rows = Vec::new();
        for topic in &topics[start..end] {
            let count = topic.runs.len();
            let runs = if count > 1 {
                format!(" · {count} runs")
            } else {
                String::new()
            };
            rows.push(format!(
                "{} · {}{runs}",
                topic.label,
                topic.runs[0].summary()
            ));
        }
        let count = rows.len();
        if end < topics.len() {
            rows.push("Older ›".into());
        }
        if start > 0 {
            rows.push("Newer ‹".into());
        }
        rows.push("Back".into());
        let back = rows.len();
        let heading = if topics.is_empty() {
            "No auto sessions".into()
        } else {
            format!("Auto sessions · {}–{} of {}", start + 1, end, topics.len())
        };
        match prompt::choose(&[("Pickup", vec!["Check history".into()]), (&heading, rows)])? {
            Some(0) => {
                if status.recent.is_empty() {
                    println!("No recorded checks.");
                }
                for (page, checks) in status.recent.chunks(PAGE).enumerate() {
                    for (time, decision) in checks {
                        println!("{} · {decision}", stamp(*time));
                    }
                    let mut actions = vec!["Back".into()];
                    if (page + 1) * PAGE < status.recent.len() {
                        actions.push("Older checks ›".into());
                    }
                    if prompt::choose(&[("Check history", actions)])? != Some(1) {
                        break;
                    }
                }
            }
            Some(index) if index <= count => detail(home, &topics[start + index - 1])?,
            Some(index) if index == back => return Ok(()),
            Some(index) if index == count + 1 && end < topics.len() => start = end,
            Some(_) => start -= PAGE,
            None => return Ok(()),
        }
    }
}
