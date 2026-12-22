use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::Path,
    process::{ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use rustix::{
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    process::{self, Pid, WaitId, WaitIdOptions},
};
use serde_json::{json, Value};

use super::sessions;

const MAX_FRAME: usize = 1024 * 1024;
const MAX_PROMPT: usize = 4096;
const POLL: Duration = Duration::from_millis(15);

/// The provider refused the work, so another one may still do it.
#[derive(Debug)]
pub(super) struct ProviderDown {
    reason: &'static str,
    /// US dollars this attempt had already used, as OMP counts them.
    pub spent: f64,
}

impl std::fmt::Display for ProviderDown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason)
    }
}

impl std::error::Error for ProviderDown {}

impl ProviderDown {
    // Never repeat the provider's own text: it can name the account.
    fn from_message(message: &Value, spent: f64) -> Option<Self> {
        if message["stopReason"] != "error" {
            return None;
        }
        let reason = match message["errorStatus"].as_u64() {
            Some(401 | 403) => "sign-in was refused",
            Some(402 | 429) => "usage limit reached",
            None | Some(408 | 500..) => "provider did not answer",
            _ => return None,
        };
        Some(Self { reason, spent })
    }
}

pub(super) fn run(
    mut command: Command,
    seconds: u64,
    directory: &Path,
    card: (&str, u32),
    prompt: &str,
    transcript: Option<&Path>,
    is_epic: bool,
    ready: impl FnOnce() -> io::Result<()>,
    mut admit: impl FnMut(&str) -> io::Result<()>,
    mut checkpoint: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut log = events(directory)?;
    let (repo, story) = card;
    let number = match super::board_auto::topic(directory)? {
        Some((_, parent, true)) => parent,
        _ => story,
    };
    writeln!(log, "{repo} #{number} · starting")?;
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    writeln!(log, "Started at {started}")?;
    if story != number {
        writeln!(log, "Story #{story}")?;
    }
    let mut child = command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let group = Pid::from_child(&child);
    let mut takeover = false;
    let outcome = (|| {
        let stdin = child.stdin.take().ok_or_else(protocol_error)?;
        let stdout = child.stdout.take().ok_or_else(protocol_error)?;
        fcntl_setfl(&stdin, fcntl_getfl(&stdin)? | OFlags::NONBLOCK)?;
        fcntl_setfl(&stdout, fcntl_getfl(&stdout)? | OFlags::NONBLOCK)?;
        let mut rpc = Rpc {
            stdin,
            stdout: BufReader::new(stdout),
            line: Vec::new(),
            deadline,
            checkpoint: &mut checkpoint,
        };
        let id = directory
            .file_name()
            .and_then(|id| id.to_str())
            .ok_or_else(protocol_error)?;
        rpc.state(id, transcript, transcript.is_none())?;
        ready()?;
        if transcript.is_some() && !is_epic {
            rpc.call("clear_context")?;
            rpc.state(id, transcript, true)?;
            writeln!(log, "Context cleared")?;
        }
        let control = Control::bind(directory)?;
        rpc.send(json!({"type":"prompt", "id":"card", "message":prompt}))?;
        writeln!(log, "waiting: board run #{number}")?;
        let result = drive(
            &mut rpc,
            &control.listener,
            &mut log,
            &mut |input| {
                admit(input)?;
                // A crash between delivery and acknowledgement must never
                // resume operator steering as part of a future board task.
                super::board_auto::begin_archive(directory)
            },
            &mut takeover,
        );
        writeln!(
            log,
            "{}",
            if takeover {
                "Operator took over"
            } else if result.is_ok() {
                "Card finished"
            } else {
                "Card stopped"
            }
        )?;
        result
    })();
    let wait = if outcome.is_ok() {
        (|| {
            while process::waitid(
                WaitId::Pid(group),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
            )?
            .is_none()
            {
                step(deadline, &mut checkpoint)?;
                thread::sleep(POLL);
            }
            Ok::<_, io::Error>(())
        })()
    } else {
        Ok(())
    };
    // Keep the leader waitable until the group is signaled; its PID cannot be reused.
    let stopped = process::kill_process_group(group, process::Signal::KILL);
    if stopped.is_err_and(|error| error != rustix::io::Errno::SRCH) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Could not stop the board process group",
        ));
    }
    let status = child.wait()?;
    if takeover {
        super::board_auto::archive_generation(directory).map_err(|_| {
            io::Error::new(
                io::ErrorKind::Interrupted,
                "Auto session taken over; archive incomplete",
            )
        })?;
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Auto session taken over; automatic publication stopped",
        ));
    }
    outcome?;
    wait?;
    if !status.success() {
        return Err(io::Error::other(
            "OMP automatic session exited unsuccessfully",
        ));
    }
    Ok(())
}

fn step(deadline: Instant, checkpoint: &mut dyn FnMut() -> io::Result<()>) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Automatic session exceeded its time limit",
        ));
    }
    checkpoint()
}

struct Rpc<'a> {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    line: Vec<u8>,
    deadline: Instant,
    checkpoint: &'a mut dyn FnMut() -> io::Result<()>,
}

impl Rpc<'_> {
    fn send(&mut self, message: Value) -> io::Result<()> {
        let mut frame = serde_json::to_vec(&message).map_err(|_| protocol_error())?;
        frame.push(b'\n');
        if frame.len() > MAX_FRAME {
            return Err(protocol_error());
        }
        let mut bytes = &frame[..];
        while !bytes.is_empty() {
            step(self.deadline, self.checkpoint)?;
            match self.stdin.write(bytes) {
                Ok(0) => return Err(protocol_error()),
                Ok(n) => bytes = &bytes[n..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn frame(&mut self) -> io::Result<Option<Value>> {
        step(self.deadline, self.checkpoint)?;
        loop {
            let bytes = match self.stdout.fill_buf() {
                Ok([]) => return Err(io::Error::other("OMP RPC output closed unexpectedly")),
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(error) => return Err(error),
            };
            let newline = bytes.iter().position(|byte| *byte == b'\n');
            let len = newline.map_or(bytes.len(), |index| index + 1);
            if self.line.len() + len > MAX_FRAME {
                return Err(protocol_error());
            }
            self.line.extend_from_slice(&bytes[..len]);
            self.stdout.consume(len);
            if newline.is_some() {
                let value = serde_json::from_slice(&self.line).map_err(|_| protocol_error());
                self.line.clear();
                return value.map(Some);
            }
        }
    }

    fn call(&mut self, name: &str) -> io::Result<Value> {
        self.send(json!({"type":name,"id":name}))?;
        loop {
            match self.frame()? {
                Some(frame) if frame["type"] == "response" && frame["id"] == name => {
                    if frame["command"] != name || frame["success"] != true {
                        return Err(protocol_error());
                    }
                    return Ok(frame);
                }
                None => thread::sleep(POLL),
                _ => (),
            }
        }
    }

    fn state(&mut self, id: &str, transcript: Option<&Path>, empty: bool) -> io::Result<()> {
        let state = self.call("get_state")?;
        let state = &state["data"];
        let file = state["sessionFile"].as_str().map(Path::new);
        if state["sessionId"] != id
            || (transcript.is_some() && file != transcript)
            || (empty && state["messageCount"] != 0)
        {
            return Err(io::Error::other(
                "OMP automatic session identity or context did not match",
            ));
        }
        Ok(())
    }
}

fn drive(
    rpc: &mut Rpc<'_>,
    listener: &UnixListener,
    log: &mut File,
    admit: &mut dyn FnMut(&str) -> io::Result<()>,
    takeover: &mut bool,
) -> io::Result<bool> {
    let mut card_done = false;
    let mut operator = None;
    let mut done = false;
    let mut down = None;
    let mut spent = 0.0;
    loop {
        let frame = rpc.frame()?;
        if let Some(frame) = frame.as_ref() {
            match frame["type"].as_str() {
                Some("response") if frame["id"] == "operator" => {
                    let accepted = frame["command"] == "prompt" && frame["success"] == true;
                    if let Some(mut stream) = operator.take() {
                        reply(&mut stream, accepted);
                    }
                    if !accepted {
                        return Err(protocol_error());
                    }
                }
                Some("response") if frame["id"] == "card" && frame["success"] != true => {
                    return Err(protocol_error())
                }
                Some("message_end") if frame["message"]["role"] == "assistant" => {
                    let message = &frame["message"];
                    spent += message["usage"]["cost"]["total"].as_f64().unwrap_or(0.0);
                    down = ProviderDown::from_message(message, spent);
                }
                Some("prompt_result") if frame["id"] == "card" || frame["id"] == "operator" => {
                    if frame["id"] == "card" {
                        card_done = true;
                    }
                    if frame["id"] == if *takeover { "operator" } else { "card" } {
                        if !*takeover
                            && (frame["agentInvoked"] != true || frame["status"] != "completed")
                        {
                            return Err(down.take().map_or_else(
                                || io::Error::other("Automatic card prompt failed"),
                                io::Error::other,
                            ));
                        }
                        done = true;
                        if frame["sessionSettled"] == true {
                            return Ok(*takeover);
                        }
                    }
                }
                Some("session_settled") if done => return Ok(*takeover),
                _ => (),
            }
        }
        if !card_done && !*takeover && frame.is_none() {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let remaining = rpc.deadline.saturating_duration_since(Instant::now());
                    let input =
                        read_operator(&mut stream, remaining.min(Duration::from_millis(200)));
                    if let Ok(input) = input {
                        if admit(&input).is_ok() {
                            // Once input may have reached OMP, no automatic result may publish.
                            *takeover = true;
                            rpc.send(json!({"type":"prompt", "id":"operator", "streamingBehavior":"steer", "message":input}))
                                .map_err(|_| io::Error::new(io::ErrorKind::Interrupted, "Auto takeover acknowledgement lost"))?;
                            operator = Some(stream);
                            writeln!(log, "Operator steering submitted")?;
                            continue;
                        }
                    }
                    reply(&mut stream, false);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                Err(error) => return Err(error),
            }
        }
        if frame.is_none() {
            thread::sleep(POLL);
        }
    }
}

fn read_operator(stream: &mut UnixStream, timeout: Duration) -> io::Result<String> {
    if timeout.is_zero()
        || rustix::net::sockopt::socket_peercred(&*stream)?.uid != process::geteuid()
    {
        return Err(protocol_error());
    }
    let deadline = Instant::now() + timeout;
    stream.set_nonblocking(true)?;
    let mut bytes = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        if Instant::now() >= deadline {
            return Err(protocol_error());
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) if bytes.len() + n <= MAX_PROMPT + 1 => bytes.extend_from_slice(&chunk[..n]),
            Ok(_) => return Err(protocol_error()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(error) => return Err(error),
        }
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| protocol_error())?
        .strip_suffix('\n')
        .ok_or_else(protocol_error)?;
    if text.trim().is_empty()
        || text.len() > MAX_PROMPT
        || text.trim_start().starts_with(['/', '{', '['])
        || text.chars().any(char::is_control)
    {
        return Err(protocol_error());
    }
    Ok(format!("Operator instruction for the current card: {text}"))
}

fn reply(stream: &mut UnixStream, accepted: bool) {
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.write_all(if accepted {
        b"accepted\n"
    } else {
        b"rejected\n"
    });
}

struct Control<'a> {
    listener: UnixListener,
    path: &'a Path,
}

impl<'a> Control<'a> {
    fn bind(directory: &'a Path) -> io::Result<Self> {
        let anchor = sessions::directory(directory)?;
        let path = format!("/proc/self/fd/{}/control.sock", anchor.as_raw_fd());
        match fs::symlink_metadata(&path) {
            Ok(meta)
                if meta.file_type().is_socket()
                    && meta.uid() == process::geteuid().as_raw()
                    && meta.mode() & 0o777 == 0o600 =>
            {
                match UnixStream::connect(&path) {
                    Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                        fs::remove_file(&path)?
                    }
                    _ => return Err(io::Error::other("Automatic session control socket is busy")),
                }
            }
            Ok(_) => return Err(io::Error::other("Unsafe automatic session control socket")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let control = Self {
            listener: UnixListener::bind(&path)?,
            path: directory,
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        control.listener.set_nonblocking(true)?;
        Ok(control)
    }
}

impl Drop for Control<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path.join("control.sock"));
    }
}

fn events(directory: &Path) -> io::Result<File> {
    let path = directory.join("events.log");
    let (parent, name) = super::files::parent(&path, false)?;
    let fd = rustix::fs::openat(
        parent,
        name,
        OFlags::WRONLY
            | OFlags::APPEND
            | OFlags::NONBLOCK
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC
            | OFlags::CREATE,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
    {
        return Err(io::Error::other("Unsafe automatic session events"));
    }
    if meta.len() >= 64 * 1024 {
        file.set_len(0)?;
    }
    Ok(file)
}

fn protocol_error() -> io::Error {
    io::Error::other("Invalid OMP automatic session protocol")
}
