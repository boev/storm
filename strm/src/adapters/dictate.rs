//! The terminal owns stdin for the lifetime of a single capture job. Audio never goes to disk.
use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    os::fd::AsFd,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    process::{self, Resource, Rlimit},
};

const ENGINE: &str = ".config/open-whispr/bin/whisper-vulkan/whisper-server-linux-x64-vulkan";
const MODEL: &str = ".cache/openwhispr/whisper-models/ggml-large-v3-turbo.bin";
const FRAME: usize = 640; // 20 ms of signed 16-bit mono at 16 kHz
const WINDOW: Duration = Duration::from_secs(30);
const WINDOW_FRAMES: usize = WINDOW.as_secs() as usize * 50;
const MIN_VOICED: usize = 8;

enum Failure {
    Stop,
    Timeout,
    Backlog,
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

fn decoder() -> Result<(Process, ChildStdout)> {
    let home = env::home_dir().ok_or(Failure::Unavailable)?;
    let exe = env::current_exe().map_err(|_| Failure::Unavailable)?;
    let wake = env::var("STORM_VOICE_WAKE").map_err(|_| Failure::Unavailable)?;
    let close = env::var("STORM_VOICE_CLOSE").map_err(|_| Failure::Unavailable)?;
    crate::core::voice::validate(&wake, &close).map_err(|_| Failure::Unavailable)?;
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
        .args(["--setenv", "STORM_VOICE_WAKE", &wake])
        .args(["--setenv", "STORM_VOICE_CLOSE", &close])
        .args(["--setenv", "HOME", "/tmp", "--ro-bind"])
        .arg(exe)
        .args(["/strm", "--ro-bind"])
        .arg(home.join(ENGINE))
        .args(["/whisper", "--ro-bind"])
        .arg(home.join(MODEL))
        .arg("/speech.bin");
    command.args(["/strm", "--internal-dictate-decode"]);
    launch(command.stdin(Stdio::piped()))
}

fn recorder() -> Result<(Process, ChildStdout)> {
    let uid = process::geteuid().as_raw();
    let mut command = Command::new("/usr/bin/setpriv");
    command
        .args(["--pdeathsig=KILL", "--", "/usr/bin/pw-record", "--raw"])
        .args(["--rate", "16000", "--channels", "1", "--format", "s16"]);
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
fn ready(pipe: &impl AsFd, event: PollFlags, deadline: Instant) -> Result<()> {
    let control = io::stdin();
    let mut fds = [
        PollFd::new(&control, PollFlags::IN),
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
    Ok(())
}

fn reply(worker: &mut ChildStdout) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(70);
    let mut bytes = vec![];
    let mut block = [0; 1024];
    while bytes.len() < 16_384 {
        ready(worker, PollFlags::IN, deadline)?;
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

fn capture(mut stream: ChildStdout, phrases: mpsc::SyncSender<(Instant, Vec<u8>)>) -> Result<()> {
    let mut deadline = Instant::now() + WINDOW;
    let mut phrase = Phrase::default();
    let mut frame = [0; FRAME];
    let mut window = VoiceWindow::default();
    let mut meter = Meter::default();
    loop {
        let mut filled = 0;
        while filled < FRAME {
            ready(&stream, PollFlags::IN, deadline)?;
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

fn emit(line: &str) -> Result<()> {
    writeln!(io::stdout().lock(), "{line}").map_err(|_| Failure::Stop)
}

fn send(input: &mut ChildStdin, audio: &[u8]) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    for mut bytes in [&(audio.len() as u32).to_le_bytes()[..], audio] {
        while !bytes.is_empty() {
            ready(input, PollFlags::OUT, deadline)?;
            let n = input.write(bytes).map_err(|_| Failure::Unavailable)?;
            if n == 0 {
                return Err(Failure::Unavailable);
            }
            bytes = &bytes[n..];
        }
    }
    Ok(())
}

fn listen(input: &mut ChildStdin, output: &mut ChildStdout) -> Result<()> {
    let (mic, stream) = recorder()?;
    emit("listening")?;
    // Keep draining PipeWire during transcription; never splice speech after queue overflow.
    let (tx, rx) = mpsc::sync_channel(8);
    thread::scope(|scope| {
        let reader = scope.spawn(move || capture(stream, tx));
        let _mic = mic;
        for (captured, audio) in rx {
            if captured.elapsed() >= WINDOW {
                return Err(Failure::Backlog);
            }
            if !audio.is_empty() {
                emit("transcribing")?;
            }
            send(input, &audio)?;
            let line = reply(output)?;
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
    let (mut child, mut output) = decoder()?;
    let mut input = child.0.stdin.take().ok_or(Failure::Unavailable)?;
    let flags = fcntl_getfl(&input).map_err(|_| Failure::Unavailable)?;
    fcntl_setfl(&input, flags | OFlags::NONBLOCK).map_err(|_| Failure::Unavailable)?;
    if reply(&mut output)? != "ready" {
        return Err(Failure::Unavailable);
    }
    listen(&mut input, &mut output)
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
        Err(Failure::Backlog) => {
            let _ =
                emit("error Hey Storm stopped. Local transcription fell behind. F9 to restart.");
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
}
