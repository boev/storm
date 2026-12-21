//! The terminal owns stdin for the lifetime of a single capture job. Audio never goes to disk.
use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use rustix::{
    event::{eventfd, poll, EventfdFlags, PollFd, PollFlags, Timespec},
    fs::{fcntl_getfl, fcntl_setfl, flock, fstat, inotify, FlockOperation, OFlags},
    io::Errno,
    process::{self, Resource, Rlimit},
};

const DEFAULT_MODEL: &str = "large-v3-turbo";
const FRAME: usize = 640; // 20 ms of signed 16-bit mono at 16 kHz
const WINDOW: Duration = Duration::from_secs(30);
const WINDOW_FRAMES: usize = WINDOW.as_secs() as usize * 50;
const MIN_VOICED: usize = 8;

#[derive(Debug)]
enum Failure {
    Stop,
    Replaced,
    Busy,
    Idle,
    Timeout,
    Backlog,
    Clipped,
    VoicePack,
    Unavailable,
}

type Result<T, E = Failure> = std::result::Result<T, E>;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn launch(command: &mut Command) -> Result<(Process, ChildStdout)> {
    let mut child = Process(
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Failure::Unavailable)?,
    );
    let output = child.0.stdout.take().ok_or(Failure::Unavailable)?;
    Ok((child, output))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Chat,
    Draft,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Draft => "draft",
        }
    }
}

// One lock per PipeWire user, independent of chat, workspace and XDG overrides.
// A new chat wakes the old worker's cancellation polls, never signals a saved PID.
struct Owner<'a> {
    _lock: OwnedFd,
    control: BorrowedFd<'a>,
    revoked: OwnedFd,
    idle: OwnedFd,
}

impl<'a> Owner<'a> {
    fn claim(root: &Path, mode: Mode, control: BorrowedFd<'a>) -> Result<Self> {
        use super::files::SystemFiles;
        let unavailable = |_| Failure::Unavailable;
        // Don't let a third activation race the handoff or miss the new watch.
        let _handoff = SystemFiles::blocking_lock(&root.join("handoff")).map_err(unavailable)?;
        let mut stop = [PollFd::new(&control, PollFlags::IN)];
        if poll(&mut stop, Some(&Timespec::default())).map_err(|_| Failure::Unavailable)? != 0 {
            return Err(Failure::Stop);
        }
        let lock = SystemFiles::open_lock(&root.join("capture")).map_err(unavailable)?;
        if fstat(&lock).map_err(|_| Failure::Unavailable)?.st_nlink != 1 {
            return Err(Failure::Unavailable);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut requested = false;
        loop {
            match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => break,
                Err(Errno::WOULDBLOCK) => {
                    if mode == Mode::Draft || Instant::now() >= deadline {
                        return Err(Failure::Busy);
                    }
                    if !requested {
                        rustix::io::write(&lock, b"!").map_err(|_| Failure::Unavailable)?;
                        requested = true;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return Err(Failure::Unavailable),
            }
        }
        let revoked =
            inotify::init(inotify::CreateFlags::CLOEXEC).map_err(|_| Failure::Unavailable)?;
        inotify::add_watch(
            &revoked,
            format!("/proc/self/fd/{}", lock.as_raw_fd()),
            inotify::WatchFlags::MODIFY,
        )
        .map_err(|_| Failure::Unavailable)?;
        Ok(Self {
            _lock: lock,
            control,
            revoked,
            idle: eventfd(0, EventfdFlags::CLOEXEC).map_err(|_| Failure::Unavailable)?,
        })
    }

    // Hashing a cold voice pack can take seconds. Never let a superseded
    // request finish verification and take the microphone back. This worker
    // is a single-use process: cancellation exits it without waiting on I/O.
    fn verify<T: Send + 'static>(&self, check: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        let (wait, done) = UnixStream::pair().map_err(|_| Failure::Unavailable)?;
        let task = thread::Builder::new()
            .spawn(move || {
                let result = check();
                drop(done);
                result
            })
            .map_err(|_| Failure::Unavailable)?;
        ready(
            self,
            &wait,
            PollFlags::IN,
            Instant::now() + Duration::from_secs(70),
        )?;
        task.join().map_err(|_| Failure::Unavailable)
    }
}

struct Settings {
    model: String,
    language: String,
    microphone: Option<String>,
    mode: Mode,
}

fn setting(name: &str, default: &str) -> Result<String> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => Ok(default.to_owned()),
        Err(env::VarError::NotUnicode(_)) => Err(Failure::Unavailable),
    }
}

fn settings() -> Result<Settings> {
    let model = setting("STORM_VOICE_MODEL", DEFAULT_MODEL)?;
    if super::voice_pack::model_hash(&model).is_none() {
        return Err(Failure::VoicePack);
    }
    let language = setting("STORM_VOICE_LANGUAGE", "en")?;
    if !crate::core::voice::valid_language(&language) {
        return Err(Failure::Unavailable);
    }
    let mode = match env::var("STORM_VOICE_MODE").as_deref() {
        Ok("chat") => Mode::Chat,
        Ok("draft") => Mode::Draft,
        _ => return Err(Failure::Unavailable),
    };
    let microphone = setting("STORM_VOICE_MICROPHONE", "default")?;
    let microphone = if microphone == "default" {
        None
    } else if crate::core::voice::valid_microphone(&microphone) {
        Some(microphone)
    } else {
        return Err(Failure::Unavailable);
    };
    Ok(Settings {
        model,
        language,
        microphone,
        mode,
    })
}

fn decoder(owner: &Owner, settings: &Settings) -> Result<(Process, ChildStdout)> {
    let home = env::home_dir().ok_or(Failure::Unavailable)?;
    let model = settings.model.clone();
    let (engine, weights) = owner
        .verify(move || super::voice_pack::resolve(&home, &model))?
        .map_err(|_| Failure::VoicePack)?;
    if !engine.is_file() || !weights.is_file() {
        return Err(Failure::VoicePack);
    }
    let exe = env::current_exe().map_err(|_| Failure::Unavailable)?;
    let (wake, close) = if settings.mode == Mode::Chat {
        let wake = env::var("STORM_VOICE_WAKE").map_err(|_| Failure::Unavailable)?;
        let close = env::var("STORM_VOICE_CLOSE").map_err(|_| Failure::Unavailable)?;
        crate::core::voice::validate(&wake, &close).map_err(|_| Failure::Unavailable)?;
        (Some(wake), Some(close))
    } else {
        (None, None)
    };
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .env_clear()
        .args([
            "--unshare-all",
            "--new-session",
            "--die-with-parent",
            "--clearenv",
        ])
        .args(["--cap-drop", "ALL", "--ro-bind", "/usr", "/usr"])
        .args([
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
        ])
        .args([
            "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--chdir", "/tmp",
        ])
        .args([
            "--setenv",
            "STORM_VOICE_MODEL",
            &settings.model,
            "--setenv",
            "STORM_VOICE_LANGUAGE",
            &settings.language,
            "--setenv",
            "STORM_VOICE_MODE",
            settings.mode.as_str(),
        ]);
    if let (Some(wake), Some(close)) = (wake, close) {
        command.args(["--setenv", "STORM_VOICE_WAKE", &wake]).args([
            "--setenv",
            "STORM_VOICE_CLOSE",
            &close,
        ]);
    }
    command
        .args(["--setenv", "HOME", "/tmp", "--ro-bind"])
        .arg(exe)
        .args(["/strm", "--ro-bind"])
        .arg(engine)
        .args(["/whisper", "--ro-bind"])
        .arg(weights)
        .arg("/speech.bin")
        .args(["/strm", "--internal-dictate-decode"]);
    launch(command.stdin(Stdio::piped()))
}

fn recorder(target: Option<&str>) -> Result<(Process, ChildStdout)> {
    let uid = process::geteuid().as_raw();
    let mut command = Command::new("/usr/bin/setpriv");
    command
        .args(["--pdeathsig=KILL", "--", "/usr/bin/pw-record", "--raw"])
        .args(["--rate", "16000", "--channels", "1", "--format", "s16"]);
    if let Some(target) = target {
        command.args(["--target", target]);
    }
    launch(
        command
            .arg("-")
            .env_clear()
            .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
            .env("HOME", "/nonexistent")
            .stdin(Stdio::null()),
    )
}

// Always observe cancellation before accepting audio or returning a message.
fn ready(owner: &Owner, pipe: &impl AsFd, event: PollFlags, deadline: Instant) -> Result<()> {
    let mut fds = [
        PollFd::new(&owner.control, PollFlags::IN),
        PollFd::new(&owner.revoked, PollFlags::IN),
        PollFd::new(&owner.idle, PollFlags::IN),
        PollFd::new(pipe, event),
    ];
    let timeout = Timespec::try_from(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| Failure::Timeout)?;
    if poll(&mut fds, Some(&timeout)).map_err(|_| Failure::Unavailable)? == 0 {
        return Err(Failure::Timeout);
    }
    if !fds[0].revents().is_empty() {
        return Err(Failure::Stop);
    }
    if !fds[1].revents().is_empty() {
        return Err(Failure::Replaced);
    }
    if !fds[2].revents().is_empty() {
        return Err(Failure::Idle);
    }
    Ok(())
}

fn reply(owner: &Owner, worker: &mut ChildStdout) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(70);
    let mut bytes = vec![];
    let mut block = [0; 1024];
    while bytes.len() < 16_384 {
        ready(owner, worker, PollFlags::IN, deadline)?;
        let n = worker.read(&mut block).map_err(|_| Failure::Unavailable)?;
        if n == 0 {
            return Err(Failure::Unavailable);
        }
        bytes.extend_from_slice(&block[..n]);
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            return String::from_utf8(bytes).map_err(|_| Failure::Unavailable);
        }
    }
    Err(Failure::Unavailable)
}

#[derive(Default)]
struct Phrase {
    pcm: Vec<u8>,
    voiced: usize,
    quiet: usize,
    level: u32,
}

impl Phrase {
    fn complete(&mut self, frame: &[u8; FRAME]) -> bool {
        let energy: i64 = frame
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| {
                let sample = i64::from(i16::from_le_bytes(pair));
                sample * sample
            })
            .sum();
        if energy > 280 * 280 * (FRAME / 2) as i64 {
            // Eight log-spaced display steps, reusing the silence detector's energy.
            let power = energy / (FRAME / 2) as i64;
            self.level = (power.ilog2() - 15).min(8);
            self.voiced = (self.voiced + 1).min(MIN_VOICED);
            self.quiet = 0;
        } else if self.voiced == 0 {
            return false;
        } else {
            self.level = 0;
            self.quiet += 1;
        }
        self.pcm.extend_from_slice(frame);
        if self.quiet < 40 {
            return false;
        }
        if self.voiced >= MIN_VOICED {
            return true;
        }
        // Ignore a short click followed by silence.
        self.pcm.clear();
        self.voiced = 0;
        self.quiet = 0;
        false
    }
}

#[derive(Default)]
struct VoiceWindow {
    idle: usize,
    discard: bool,
}

impl VoiceWindow {
    // An empty packet resets the decoder's unfinished message, not the microphone.
    fn push(&mut self, phrase: &mut Phrase, frame: &[u8; FRAME]) -> Option<Vec<u8>> {
        let complete = phrase.complete(frame);
        if phrase.voiced >= MIN_VOICED {
            self.idle = 0;
        } else if self.idle < WINDOW_FRAMES {
            // A click isn't a phrase and must not extend consent to an old wake word.
            self.idle += 1;
            if self.idle == WINDOW_FRAMES {
                return Some(Vec::new());
            }
        }
        if complete {
            let audio = std::mem::take(phrase).pcm;
            return (!std::mem::take(&mut self.discard)).then_some(audio);
        }
        if phrase.pcm.len() >= WINDOW_FRAMES * FRAME {
            // Ignore the rest through the next pause, never submit a clipped command.
            phrase.pcm.clear();
            if !self.discard {
                self.discard = true;
                return Some(Vec::new());
            }
        }
        None
    }
}

// Meter events don't enter the decoder queue. Keep capturing while Whisper works.
#[derive(Default)]
struct Meter {
    frames: usize,
    peak: u32,
    moving: bool,
}

impl Meter {
    fn sample(&mut self, phrase: &Phrase) -> Option<u32> {
        self.peak = self.peak.max(phrase.level);
        self.frames += 1;
        if self.frames < 5 {
            return None;
        }
        self.frames = 0;
        let peak = std::mem::take(&mut self.peak);
        if phrase.voiced >= MIN_VOICED && phrase.quiet < 10 {
            self.moving = true;
            return Some(peak.max(1));
        }
        std::mem::take(&mut self.moving).then_some(0)
    }
}

fn capture(
    owner: &Owner,
    mut stream: ChildStdout,
    phrases: mpsc::SyncSender<(Instant, Vec<u8>)>,
) -> Result<()> {
    let mut deadline = Instant::now() + WINDOW;
    let mut phrase = Phrase::default();
    let mut frame = [0; FRAME];
    let mut window = VoiceWindow::default();
    let mut meter = Meter::default();
    loop {
        let mut filled = 0;
        while filled < FRAME {
            ready(owner, &stream, PollFlags::IN, deadline)?;
            let n = stream
                .read(&mut frame[filled..])
                .map_err(|_| Failure::Unavailable)?;
            if n == 0 {
                return Err(Failure::Unavailable);
            }
            filled += n;
        }
        let now = Instant::now();
        deadline = now + WINDOW;
        let audio = window.push(&mut phrase, &frame);
        if window.idle == WINDOW_FRAMES {
            // Interrupt an in-flight decode too, so the recorder closes now.
            rustix::io::write(&owner.idle, &1u64.to_ne_bytes())
                .map_err(|_| Failure::Unavailable)?;
            return Err(Failure::Idle);
        }
        if let Some(level) = meter.sample(&phrase) {
            writeln!(io::stdout().lock(), "level {level}").map_err(|_| Failure::Stop)?;
        }
        if let Some(audio) = audio {
            phrases
                .try_send((now, audio))
                .map_err(|_| Failure::Backlog)?;
        }
    }
}

fn draft_frame(phrase: &mut Phrase, frame: &[u8; FRAME]) -> Result<Option<Vec<u8>>> {
    let complete = phrase.complete(frame);
    if phrase.pcm.len() >= WINDOW_FRAMES * FRAME {
        return Err(Failure::Clipped);
    }
    Ok(complete.then(|| std::mem::take(phrase).pcm))
}

fn capture_draft(owner: &Owner, mut stream: ChildStdout) -> Result<Vec<u8>> {
    let mut deadline = Instant::now() + WINDOW;
    let mut phrase = Phrase::default();
    let mut frame = [0; FRAME];
    let mut meter = Meter::default();
    loop {
        let mut filled = 0;
        while filled < FRAME {
            ready(owner, &stream, PollFlags::IN, deadline)?;
            let n = stream
                .read(&mut frame[filled..])
                .map_err(|_| Failure::Unavailable)?;
            if n == 0 {
                return Err(Failure::Unavailable);
            }
            filled += n;
        }
        let audio = draft_frame(&mut phrase, &frame)?;
        if phrase.level > 0 {
            deadline = Instant::now() + WINDOW;
        }
        if let Some(level) = meter.sample(&phrase) {
            writeln!(io::stdout().lock(), "level {level}").map_err(|_| Failure::Stop)?;
        }
        if let Some(audio) = audio {
            return Ok(audio);
        }
    }
}

fn emit(line: &str) -> Result<()> {
    writeln!(io::stdout().lock(), "{line}").map_err(|_| Failure::Stop)
}

fn send(owner: &Owner, input: &mut ChildStdin, audio: &[u8]) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    for mut bytes in [&(audio.len() as u32).to_le_bytes()[..], audio] {
        while !bytes.is_empty() {
            ready(owner, input, PollFlags::OUT, deadline)?;
            let n = input.write(bytes).map_err(|_| Failure::Unavailable)?;
            if n == 0 {
                return Err(Failure::Unavailable);
            }
            bytes = &bytes[n..];
        }
    }
    Ok(())
}

fn listen(
    owner: &Owner,
    input: &mut ChildStdin,
    output: &mut ChildStdout,
    settings: &Settings,
) -> Result<()> {
    let (mic, stream) = recorder(settings.microphone.as_deref())?;
    emit("listening")?;
    if settings.mode == Mode::Draft {
        let audio = match capture_draft(owner, stream) {
            Err(Failure::Timeout) => return Ok(()),
            result => result?,
        };
        drop(mic);
        emit("transcribing")?;
        send(owner, input, &audio)?;
        let line = reply(owner, output)?;
        return match line.as_str() {
            "empty" => Ok(()),
            _ if line
                .strip_prefix("draft ")
                .is_some_and(|text| !text.is_empty()) =>
            {
                emit(&line)
            }
            _ => Err(Failure::Unavailable),
        };
    }

    // Keep draining PipeWire during transcription; never splice speech after queue overflow.
    let (tx, rx) = mpsc::sync_channel(8);
    thread::scope(|scope| {
        let reader = scope.spawn(move || capture(owner, stream, tx));
        let _mic = mic;
        for (captured, audio) in rx {
            if captured.elapsed() >= WINDOW {
                return Err(Failure::Backlog);
            }
            if !audio.is_empty() {
                emit("transcribing")?;
            }
            send(owner, input, &audio)?;
            let line = reply(owner, output)?;
            if captured.elapsed() >= WINDOW {
                return Err(Failure::Backlog);
            }
            if reader.is_finished() {
                break;
            }
            match line.as_str() {
                "waiting" if audio.is_empty() => emit("reset")?,
                "waiting" => emit("listening")?,
                "pending" | "missed" | "cancelled" => emit(&line)?,
                _ if line.starts_with("question ") && !line.contains(['\n', '\r']) => {
                    emit(&line)?;
                }
                _ => return Err(Failure::Unavailable),
            }
        }
        reader.join().map_err(|_| Failure::Unavailable)??;
        Err(Failure::Timeout)
    })
}

fn session() -> Result<()> {
    let settings = settings()?;
    let runtime = format!("/run/user/{}/storm-voice", process::geteuid().as_raw());
    let control = io::stdin();
    let owner = Owner::claim(Path::new(&runtime), settings.mode, control.as_fd())?;
    let (mut child, mut output) = decoder(&owner, &settings)?;
    let mut input = child.0.stdin.take().ok_or(Failure::Unavailable)?;
    let flags = fcntl_getfl(&input).map_err(|_| Failure::Unavailable)?;
    fcntl_setfl(&input, flags | OFlags::NONBLOCK).map_err(|_| Failure::Unavailable)?;
    match reply(&owner, &mut output)?.as_str() {
        "ready" => {}
        "voice-pack-unavailable" => return Err(Failure::VoicePack),
        _ => return Err(Failure::Unavailable),
    }
    listen(&owner, &mut input, &mut output, &settings)
}

pub(crate) fn run() -> u8 {
    let no_core = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    if io::stdin().is_terminal() || process::setrlimit(Resource::Core, no_core).is_err() {
        return 1;
    }
    match session() {
        Ok(()) | Err(Failure::Stop) => 0,
        Err(Failure::Replaced) => {
            let _ = emit("replaced");
            0
        }
        Err(Failure::Idle) => {
            let _ = emit("idle");
            0
        }
        Err(Failure::Busy) => {
            let _ = emit("error Another Storm session is using the microphone.");
            1
        }
        Err(Failure::Backlog) => {
            let _ =
                emit("error Hey Storm stopped. Local transcription fell behind. F9 to restart.");
            1
        }
        Err(Failure::Clipped) => {
            let _ = emit("error Voice draft was clipped. Press F8 and try again.");
            1
        }
        Err(Failure::VoicePack) => {
            let _ = emit(
                "error Offline voice pack is unavailable. Open Config → Voice to install or select a model.",
            );
            1
        }
        Err(_) => {
            let _ = emit(
                "error Check PipeWire, Bubblewrap and the pinned OpenWhispr engine and model.",
            );
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_chat_revokes_the_owner_before_listening_and_never_resumes_it() {
        let root = env::temp_dir().join(super::super::files::scratch_name("mic"));
        let (control, terminal) = UnixStream::pair().unwrap();
        let fd = control.as_fd();
        for mode in [Mode::Chat, Mode::Draft] {
            let first = Owner::claim(&root, mode, fd).unwrap();
            assert!(matches!(
                Owner::claim(&root, Mode::Draft, fd),
                Err(Failure::Busy)
            ));
            thread::scope(|scope| {
                let (started, wait) = mpsc::channel();
                let (release, stalled) = mpsc::channel();
                let target = &root;
                let next = scope.spawn(move || {
                    wait.recv().unwrap();
                    Owner::claim(target, Mode::Chat, fd)
                });
                let result = first.verify(move || {
                    started.send(()).unwrap();
                    stalled.recv_timeout(Duration::from_secs(4))
                });
                assert!(matches!(result, Err(Failure::Replaced)));
                assert!(!next.is_finished());
                drop(first);
                let second = next.join().unwrap().unwrap();
                release.send(()).unwrap();
                assert!(matches!(
                    Owner::claim(&root, Mode::Draft, fd),
                    Err(Failure::Busy)
                ));
                assert_eq!(second.verify(|| "ready").unwrap(), "ready");
                drop(second);
            });
        }
        let last = Owner::claim(&root, Mode::Draft, fd).unwrap();
        drop(terminal);
        assert!(matches!(
            Owner::claim(&root, Mode::Chat, fd),
            Err(Failure::Stop)
        ));
        assert!(matches!(last.verify(|| ()), Err(Failure::Stop)));
        drop(last);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn meter_ignores_clicks_tracks_voice_and_stops_before_decoding() {
        let mut meter = Meter::default();
        let mut phrase = Phrase::default();
        let mut window = VoiceWindow::default();
        let mut levels = Vec::new();
        for (sample, frames) in [(12, 1), (0, 49), (2, 10), (28, 10), (0, 40)] {
            for _ in 0..frames {
                let audio = window.push(&mut phrase, &[sample; FRAME]);
                levels.extend(meter.sample(&phrase));
                if audio.is_some() {
                    assert_eq!(levels.last(), Some(&0));
                }
            }
        }
        assert_eq!(levels, [3, 8, 8, 1, 0]);
    }

    #[test]
    fn clicks_do_not_keep_an_unfinished_message_open() {
        let mut window = VoiceWindow::default();
        let mut phrase = Phrase::default();
        let loud = [4; FRAME];
        let silent = [0; FRAME];
        for _ in 0..MIN_VOICED {
            assert!(window.push(&mut phrase, &loud).is_none());
        }
        for _ in 0..39 {
            assert!(window.push(&mut phrase, &silent).is_none());
        }
        assert!(window
            .push(&mut phrase, &silent)
            .is_some_and(|pcm| !pcm.is_empty()));
        for i in 1..WINDOW_FRAMES {
            let frame = if i % 100 == 0 { &loud } else { &silent };
            assert!(window.push(&mut phrase, frame).is_none());
        }
        assert_eq!(window.push(&mut phrase, &silent), Some(Vec::new()));
        assert!(window.push(&mut phrase, &silent).is_none());
    }

    #[test]
    fn clipped_speech_resets_once_and_cannot_supply_a_closing_phrase() {
        let mut window = VoiceWindow::default();
        let mut phrase = Phrase::default();
        let loud = [4; FRAME];
        let silent = [0; FRAME];
        for _ in 1..WINDOW_FRAMES {
            assert!(window.push(&mut phrase, &loud).is_none());
        }
        assert_eq!(window.push(&mut phrase, &loud), Some(Vec::new()));
        for _ in 0..WINDOW_FRAMES + 10 {
            assert!(window.push(&mut phrase, &loud).is_none());
        }
        for _ in 0..40 {
            assert!(window.push(&mut phrase, &silent).is_none());
        }
        for _ in 0..MIN_VOICED {
            assert!(window.push(&mut phrase, &loud).is_none());
        }
        for _ in 0..39 {
            assert!(window.push(&mut phrase, &silent).is_none());
        }
        assert!(window
            .push(&mut phrase, &silent)
            .is_some_and(|pcm| !pcm.is_empty()));
    }

    #[test]
    fn ignores_silence_and_clicks_then_requires_a_full_pause() {
        let mut phrase = Phrase::default();
        let silent = [0; FRAME];
        let loud = [4; FRAME];
        assert!(!phrase.complete(&loud));
        for _ in 0..100 {
            assert!(!phrase.complete(&silent));
        }
        assert!(phrase.pcm.is_empty());
        for _ in 0..8 {
            assert!(!phrase.complete(&loud));
        }
        for _ in 0..39 {
            assert!(!phrase.complete(&silent));
        }
        assert!(phrase.complete(&silent));
        assert_eq!(phrase.pcm.len(), 48 * FRAME);
    }

    #[test]
    fn draft_rejects_audio_at_the_clip_limit_without_returning_a_partial_phrase() {
        let mut phrase = Phrase::default();
        let loud = [4; FRAME];
        for _ in 0..WINDOW_FRAMES - 1 {
            assert!(draft_frame(&mut phrase, &loud).unwrap().is_none());
        }
        assert!(matches!(
            draft_frame(&mut phrase, &loud),
            Err(Failure::Clipped)
        ));
    }
}
