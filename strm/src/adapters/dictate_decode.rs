//! Inside the private network namespace only. No host microphone or user profile here.
use crate::core::voice::{Progress, Turn};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const ENDPOINT: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8080);
const MAX_PCM: usize = 30 * 16_000 * 2;
const ENGINE: &str = "0582c69c866bd20fa8cbef015009e6b1393766fe5d4bcce5bb5ae0732326843e";
const WEIGHTS: &str = "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69";

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start() -> io::Result<Server> {
    let mut server = Server(
        Command::new("/whisper")
            .args(["-m", "/speech.bin", "-ng", "-t", "6", "-nt", "-l", "en"])
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                &ENDPOINT.port().to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let deadline = Instant::now() + Duration::from_secs(40);
    while TcpStream::connect(ENDPOINT).is_err() {
        if server.0.try_wait()?.is_some() || Instant::now() >= deadline {
            return Err(io::Error::other("Whisper startup failed"));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(server)
}

pub(crate) fn run() -> io::Result<()> {
    // Check exactly the files mounted by Bubblewrap, before launching the server.
    let interfaces = fs::read_to_string("/proc/net/dev")?;
    if !interfaces
        .lines()
        .skip(2)
        .map(|line| line.split(':').next().unwrap_or_default().trim())
        .eq(["lo"])
        || super::release_bundle::digest(Path::new("/whisper"))? != ENGINE
        || super::release_bundle::digest(Path::new("/speech.bin"))? != WEIGHTS
    {
        return Err(io::Error::other("Offline decoder unavailable"));
    }
    let wake = std::env::var("STORM_VOICE_WAKE").map_err(io::Error::other)?;
    let close = std::env::var("STORM_VOICE_CLOSE").map_err(io::Error::other)?;
    let _speech = start()?;
    decode(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        &wake,
        &close,
    )
}

fn decode(
    input: &mut impl Read,
    output: &mut impl Write,
    wake: &str,
    close: &str,
) -> io::Result<()> {
    let mut turn = Turn::new(wake, close);
    writeln!(output, "ready")?;
    output.flush()?;
    let mut pcm = Vec::new();
    loop {
        let mut size = [0; 4];
        if input.read(&mut size[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut size[1..])?;
        let len = u32::from_le_bytes(size) as usize;
        if len == 0 {
            turn = Turn::new(wake, close);
            writeln!(output, "waiting")?;
            output.flush()?;
            continue;
        }
        if len > MAX_PCM || !len.is_multiple_of(2) {
            return Err(io::Error::other("Invalid PCM length"));
        }
        pcm.resize(len, 0);
        input.read_exact(&mut pcm)?;
        let phrase = transcribe(&pcm)?;
        let phrase = phrase.replace(char::is_control, " ");
        match turn.hear(&phrase) {
            Progress::Waiting => writeln!(output, "waiting")?,
            Progress::Missed => writeln!(output, "missed")?,
            Progress::Listening => writeln!(output, "pending")?,
            Progress::Cancelled => writeln!(output, "cancelled")?,
            Progress::Question(question) => writeln!(output, "question {question}")?,
        }
        output.flush()?;
    }
}

fn wav_header(len: u32) -> [u8; 44] {
    // PCM, mono, 16 kHz, signed 16-bit little-endian.
    let mut header =
        *b"RIFF....WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data....";
    header[4..8].copy_from_slice(&(len + 36).to_le_bytes());
    header[40..].copy_from_slice(&len.to_le_bytes());
    header
}

fn transcribe(pcm: &[u8]) -> io::Result<String> {
    const START: &[u8] = b"--storm\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n";
    const END: &[u8] = b"\r\n--storm--\r\n";
    let header = wav_header(pcm.len() as u32);
    let mut stream = TcpStream::connect(ENDPOINT)?;
    let timeout = Some(Duration::from_secs(60));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let bytes = START.len() + header.len() + pcm.len() + END.len();
    write!(stream, "POST /inference HTTP/1.1\r\nHost: {ENDPOINT}\r\nConnection: close\r\nContent-Type: multipart/form-data; boundary=storm\r\nContent-Length: {bytes}\r\n\r\n")?;
    for part in [START, &header, pcm, END] {
        stream.write_all(part)?;
    }
    let mut response = Vec::new();
    stream.take(65_537).read_to_end(&mut response)?;
    let mut fields = [httparse::EMPTY_HEADER; 32];
    let mut http = httparse::Response::new(&mut fields);
    let Ok(httparse::Status::Complete(offset)) = http.parse(&response) else {
        return Err(io::Error::other("Invalid model response"));
    };
    if http.code != Some(200) || response.len() > 65_536 {
        return Err(io::Error::other("Local inference failed"));
    }
    let mut body: Value = serde_json::from_slice(&response[offset..])?;
    match body["text"].take() {
        Value::String(text) => Ok(text),
        _ => Err(io::Error::other("Missing transcription")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_oversized_and_unaligned_audio_before_transcription() {
        for frame in [
            vec![2, 0],
            vec![4, 0, 0, 0, 0, 0],
            vec![255; 4],
            vec![3, 0, 0, 0],
        ] {
            let mut out = Vec::new();
            assert!(decode(&mut frame.as_slice(), &mut out, "Hello", "Send now").is_err());
            assert_eq!(out, b"ready\n");
        }
    }
}
