use std::{
    fs::{self, File, OpenOptions},
    io::{self, Cursor, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::files::SystemFiles;
use crate::ports::Files;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const ENGINE_ARCHIVE_BYTES: u64 = 24_013_075;
const ENGINE_ARCHIVE_HASH: &str =
    "6e3e355dff3a1e96550d63445dc1ba4a881c2e63fe93be6a4f5ed946a204be27";
pub(crate) const ENGINE_HASH: &str =
    "0582c69c866bd20fa8cbef015009e6b1393766fe5d4bcce5bb5ae0732326843e";
const ENGINE_BYTES: u64 = 77_248_920;
const ENGINE_MEMBER: &[u8] = b"whisper-server-linux-x64-vulkan";
const ENGINE_URL: &str = "https://github.com/OpenWhispr/whisper.cpp/releases/download/0.0.8/whisper-server-linux-x64-vulkan.zip";
const MODEL_BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-";
const OPENWHISPR_ENGINE: &str =
    ".config/open-whispr/bin/whisper-vulkan/whisper-server-linux-x64-vulkan";
const OPENWHISPR_MODELS: &str = ".cache/openwhispr/whisper-models";
const STORE_RELATIVE: &str = "storm/voice";
const CURL: &str = "/usr/bin/curl";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Source {
    OpenWhispr,
    Storm,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::OpenWhispr => "openwhispr",
            Self::Storm => "storm",
        }
    }
}

struct Artifact {
    path: PathBuf,
    bytes: u64,
    source: Source,
}

struct Inspection {
    engine: Option<Artifact>,
    model: Option<Artifact>,
}

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct ZipMember {
    start: usize,
    compressed: usize,
    uncompressed: u64,
    method: u16,
    crc: u32,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::other(message)
}

pub(crate) fn model_hash(model: &str) -> Option<&'static str> {
    match model {
        "large-v3-turbo" => {
            Some("1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69")
        }
        "base" => Some("60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"),
        _ => None,
    }
}

fn model_bytes(model: &str) -> Option<u64> {
    match model {
        "large-v3-turbo" => Some(1_624_555_275),
        "base" => Some(147_951_465),
        _ => None,
    }
}

fn supported_platform() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

fn require_support(model: &str) -> io::Result<(&'static str, u64)> {
    if !supported_platform() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "voice packs are supported only on Linux x86_64",
        ));
    }
    let hash = model_hash(model)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unsupported voice model"))?;
    let bytes = model_bytes(model)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unsupported voice model"))?;
    Ok((hash, bytes))
}

fn store_dir(home: &Path) -> PathBuf {
    super::profile::data(home).join(STORE_RELATIVE)
}

fn verified_file(path: &Path, size: u64, hash: &str, executable: bool) -> io::Result<bool> {
    let links = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !links.file_type().is_file() || links.len() != size {
        return Ok(false);
    }
    let mut file = SystemFiles::open_regular(path)?;
    let before = file.metadata()?;
    if !before.file_type().is_file()
        || before.dev() != links.dev()
        || before.ino() != links.ino()
        || before.len() != size
        || (executable && before.mode() & 0o111 == 0)
    {
        return Ok(false);
    }

    let mut digest = Sha256::new();
    let mut read = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        read = read
            .checked_add(count as u64)
            .ok_or_else(|| invalid("voice pack file size overflow"))?;
        if read > size {
            return Ok(false);
        }
        digest.update(&buffer[..count]);
    }
    let after = file.metadata()?;
    Ok(read == size
        && after.dev() == before.dev()
        && after.ino() == before.ino()
        && after.len() == size
        && format!("{:x}", digest.finalize()) == hash)
}

fn candidate(
    path: PathBuf,
    source: Source,
    size: u64,
    hash: &str,
    executable: bool,
) -> io::Result<Option<Artifact>> {
    if verified_file(&path, size, hash, executable)? {
        Ok(Some(Artifact {
            path,
            bytes: size,
            source,
        }))
    } else {
        Ok(None)
    }
}

fn choose(
    openwhispr: PathBuf,
    storm: PathBuf,
    size: u64,
    hash: &str,
    executable: bool,
) -> io::Result<Option<Artifact>> {
    // OpenWhispr is optional. Refuse an untrusted path without disabling the private store.
    if let Ok(Some(artifact)) = candidate(openwhispr, Source::OpenWhispr, size, hash, executable) {
        return Ok(Some(artifact));
    }
    candidate(storm, Source::Storm, size, hash, executable)
}

fn inspect(home: &Path, store: &Path, model: &str) -> io::Result<Inspection> {
    let (model_hash, model_bytes) = require_support(model)?;
    let engine = choose(
        home.join(OPENWHISPR_ENGINE),
        store.join("whisper-server-linux-x64-vulkan"),
        ENGINE_BYTES,
        ENGINE_HASH,
        true,
    )?;
    let openwhispr_model = home
        .join(OPENWHISPR_MODELS)
        .join(format!("ggml-{model}.bin"));
    let model = choose(
        openwhispr_model,
        store.join(format!("ggml-{model}.bin")),
        model_bytes,
        model_hash,
        false,
    )?;
    Ok(Inspection { engine, model })
}

pub(crate) fn resolve(home: &Path, model: &str) -> io::Result<(PathBuf, PathBuf)> {
    let found = inspect(home, &store_dir(home), model)?;
    match (found.engine, found.model) {
        (Some(engine), Some(model)) => Ok((engine.path, model.path)),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "verified voice engine and model are not installed",
        )),
    }
}

fn planned_download_bytes(found: &Inspection, model_size: u64) -> u64 {
    let engine = if found.engine.is_none() {
        ENGINE_ARCHIVE_BYTES
    } else {
        0
    };
    let model = if found.model.is_none() { model_size } else { 0 };
    engine + model
}

fn inspection_source(found: &Inspection) -> &'static str {
    match (
        found.engine.as_ref().map(|artifact| artifact.source),
        found.model.as_ref().map(|artifact| artifact.source),
    ) {
        (Some(engine), Some(model)) if engine != model => "mixed",
        (Some(source), _) | (_, Some(source)) => source.name(),
        (None, None) => "none",
    }
}

pub(crate) fn status(home: &Path, model: &str) -> Value {
    status_at(home, &store_dir(home), model)
}

fn status_at(home: &Path, store: &Path, model: &str) -> Value {
    let supported = supported_platform() && model_hash(model).is_some();
    if !supported {
        let error = if supported_platform() {
            "unsupported voice model"
        } else {
            "voice packs are supported only on Linux x86_64"
        };
        return json!({
            "model": model,
            "ready": false,
            "source": "none",
            "download_bytes": 0,
            "installed_bytes": 0,
            "supported": false,
            "error": error,
        });
    }

    match inspect(home, store, model) {
        Ok(found) => {
            let missing_download = planned_download_bytes(&found, model_bytes(model).unwrap_or(0));
            let installed_bytes = found.engine.as_ref().map_or(0, |artifact| artifact.bytes)
                + found.model.as_ref().map_or(0, |artifact| artifact.bytes);
            let ready = found.engine.is_some() && found.model.is_some();
            json!({
                "model": model,
                "ready": ready,
                "source": inspection_source(&found),
                "download_bytes": missing_download,
                "installed_bytes": installed_bytes,
                "supported": true,
            })
        }
        Err(error) => json!({
            "model": model,
            "ready": false,
            "source": "none",
            "download_bytes": 0,
            "installed_bytes": 0,
            "supported": supported,
            "error": error.to_string(),
        }),
    }
}

pub(crate) fn install(home: &Path, model: &str, confirmed_bytes: u64) -> io::Result<()> {
    install_at(home, &store_dir(home), model, confirmed_bytes)
}

fn install_at(home: &Path, store: &Path, model: &str, confirmed_bytes: u64) -> io::Result<()> {
    let (hash, bytes) = require_support(model)?;
    let found = inspect(home, store, model)?;
    if planned_download_bytes(&found, bytes) != confirmed_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "voice pack download size changed; check the selected model again",
        ));
    }
    let _lock = prepare_store(store)?;
    if found.engine.is_none() {
        install_engine(store)?;
    }
    if found.model.is_none() {
        install_model(store, model, bytes, hash)?;
    }
    Ok(())
}

fn prepare_store(path: &Path) -> io::Result<Box<dyn crate::ports::SettingsLock>> {
    let lock_path = path.join(".install.lock");
    let (dir, _) = super::files::parent(&lock_path, true)?;
    rustix::fs::fchmod(&dir, rustix::fs::Mode::from_raw_mode(0o700))?;
    let lock = SystemFiles.install_lock(&lock_path)?;
    // A killed dashboard cannot run Drop. Reclaim only our three reserved staging files.
    for suffix in ["zip", "engine", "model"] {
        let partial = path.join(format!(".voice-partial.{suffix}"));
        match fs::symlink_metadata(&partial) {
            Ok(meta) if meta.is_file() => fs::remove_file(partial)?,
            Ok(_) => return Err(invalid("unexpected voice staging path")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(lock)
}

fn temporary(path: &Path, suffix: &str) -> io::Result<(Temporary, File)> {
    let staged = path.join(format!(".voice-partial.{suffix}"));
    let file = OpenOptions::new()
        .write(true)
        .read(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)?;
    Ok((Temporary(staged), file))
}

fn stream_download(url: &str, expected: u64, output: &mut File) -> io::Result<()> {
    let mut child = Command::new("/usr/bin/setpriv")
        .args(["--pdeathsig=KILL", "--", CURL])
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--globoff",
            "--max-time",
            "900",
            "--max-filesize",
            &expected.to_string(),
            "--",
            url,
        ])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;

    let result = match child.stdout.take() {
        Some(mut input) => copy_bounded(&mut input, output, expected),
        None => Err(invalid("voice pack download stream is unavailable")),
    };
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err(invalid("voice pack download failed"));
    }
    output.sync_all()
}

fn copy_bounded(input: &mut impl Read, output: &mut impl Write, expected: u64) -> io::Result<()> {
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count as u64)
            .ok_or_else(|| invalid("voice pack download size overflow"))?;
        if total > expected {
            return Err(invalid("voice pack download exceeds pinned size"));
        }
        output.write_all(&buffer[..count])?;
    }
    if total != expected {
        return Err(invalid("voice pack download does not match pinned size"));
    }
    Ok(())
}

fn install_engine(store: &Path) -> io::Result<()> {
    let (archive_stage, mut archive) = temporary(store, "zip")?;
    stream_download(ENGINE_URL, ENGINE_ARCHIVE_BYTES, &mut archive)?;
    drop(archive);
    if !verified_file(
        &archive_stage.0,
        ENGINE_ARCHIVE_BYTES,
        ENGINE_ARCHIVE_HASH,
        false,
    )? {
        return Err(invalid("voice engine archive failed its pinned digest"));
    }
    let archive_bytes = read_exact_file(&archive_stage.0, ENGINE_ARCHIVE_BYTES)?;
    let member = parse_engine_zip(&archive_bytes)?;
    if member.uncompressed != ENGINE_BYTES {
        return Err(invalid("voice engine ZIP member has an unexpected size"));
    }

    let (engine_stage, mut engine) = temporary(store, "engine")?;
    extract_member(&archive_bytes, &member, &mut engine)?;
    engine.sync_all()?;
    drop(engine);
    if !verified_file(&engine_stage.0, ENGINE_BYTES, ENGINE_HASH, false)? {
        return Err(invalid("voice engine failed its pinned digest"));
    }
    fs::set_permissions(&engine_stage.0, fs::Permissions::from_mode(0o700))?;
    publish(
        &engine_stage,
        &store.join("whisper-server-linux-x64-vulkan"),
    )
}

fn install_model(store: &Path, model: &str, size: u64, hash: &str) -> io::Result<()> {
    let (stage, mut output) = temporary(store, "model")?;
    let url = format!("{MODEL_BASE_URL}{model}.bin");
    stream_download(&url, size, &mut output)?;
    drop(output);
    if !verified_file(&stage.0, size, hash, false)? {
        return Err(invalid("voice model failed its pinned digest"));
    }
    publish(&stage, &store.join(format!("ggml-{model}.bin")))
}

fn publish(stage: &Temporary, destination: &Path) -> io::Result<()> {
    fs::rename(&stage.0, destination)?;
    if let Some(parent) = destination.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn read_exact_file(path: &Path, expected: u64) -> io::Result<Vec<u8>> {
    let capacity = usize::try_from(expected).map_err(|_| invalid("voice archive is too large"))?;
    let input = File::open(path)?;
    let mut bytes = Vec::with_capacity(capacity);
    input.take(expected + 1).read_to_end(&mut bytes)?;
    if bytes.len() != capacity {
        return Err(invalid("voice archive size changed during extraction"));
    }
    Ok(bytes)
}

fn u16_at(data: &[u8], offset: usize) -> io::Result<u16> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| invalid("voice ZIP offset overflow"))?;
    let bytes = data
        .get(offset..end)
        .ok_or_else(|| invalid("truncated voice ZIP"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> io::Result<u32> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| invalid("voice ZIP offset overflow"))?;
    let bytes = data
        .get(offset..end)
        .ok_or_else(|| invalid("truncated voice ZIP"))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn parse_engine_zip(data: &[u8]) -> io::Result<ZipMember> {
    if data.len() < 22 {
        return Err(invalid("voice ZIP end record is missing"));
    }
    let search_from = data.len().saturating_sub(65_557);
    let eocd = (search_from..=data.len() - 22)
        .rev()
        .find(|&offset| data.get(offset..offset + 4) == Some(b"PK\x05\x06"))
        .filter(|&offset| {
            u16_at(data, offset + 20)
                .ok()
                .is_some_and(|comment| offset + 22 + comment as usize == data.len())
        })
        .ok_or_else(|| invalid("voice ZIP end record is invalid"))?;
    let disk = u16_at(data, eocd + 4)?;
    let central_disk = u16_at(data, eocd + 6)?;
    let disk_entries = u16_at(data, eocd + 8)?;
    let entries = u16_at(data, eocd + 10)?;
    let central_size = u32_at(data, eocd + 12)? as usize;
    let central_offset = u32_at(data, eocd + 16)? as usize;
    let comment = u16_at(data, eocd + 20)? as usize;
    if disk != 0
        || central_disk != 0
        || disk_entries != 1
        || entries != 1
        || eocd + 22 + comment != data.len()
        || central_offset.checked_add(central_size) != Some(eocd)
    {
        return Err(invalid("voice ZIP must contain one ordinary member"));
    }
    if u32_at(data, central_offset)? != 0x0201_4b50 {
        return Err(invalid("voice ZIP central entry is invalid"));
    }
    let needed = u16_at(data, central_offset + 6)?;
    let flags = u16_at(data, central_offset + 8)?;
    let method = u16_at(data, central_offset + 10)?;
    let crc = u32_at(data, central_offset + 16)?;
    let compressed = u32_at(data, central_offset + 20)?;
    let uncompressed = u32_at(data, central_offset + 24)?;
    let name_len = u16_at(data, central_offset + 28)? as usize;
    let extra_len = u16_at(data, central_offset + 30)? as usize;
    let comment_len = u16_at(data, central_offset + 32)? as usize;
    let start_disk = u16_at(data, central_offset + 34)?;
    let external = u32_at(data, central_offset + 38)?;
    let local_offset = u32_at(data, central_offset + 42)? as usize;
    let central_end = central_offset
        .checked_add(46)
        .and_then(|offset| offset.checked_add(name_len))
        .and_then(|offset| offset.checked_add(extra_len))
        .and_then(|offset| offset.checked_add(comment_len))
        .ok_or_else(|| invalid("voice ZIP central entry overflow"))?;
    let name = data
        .get(central_offset + 46..central_offset + 46 + name_len)
        .ok_or_else(|| invalid("truncated voice ZIP member name"))?;
    let unix_mode = if u16_at(data, central_offset + 4)? >> 8 == 3 {
        external >> 16
    } else {
        0
    };
    let file_kind = unix_mode & 0o170000;
    if central_end != eocd
        || name != ENGINE_MEMBER
        || needed > 45
        || start_disk != 0
        || compressed == u32::MAX
        || uncompressed == u32::MAX
        || flags & !0x080e != 0
        || flags & 1 != 0
        || !matches!(method, 0 | 8)
        || (method == 0 && flags & 6 != 0)
        || (file_kind != 0 && file_kind != 0o100000)
    {
        return Err(invalid("voice ZIP member is unsafe or unsupported"));
    }

    if u32_at(data, local_offset)? != 0x0403_4b50 {
        return Err(invalid("voice ZIP local entry is invalid"));
    }
    let local_flags = u16_at(data, local_offset + 6)?;
    let local_method = u16_at(data, local_offset + 8)?;
    let local_crc = u32_at(data, local_offset + 14)?;
    let local_compressed = u32_at(data, local_offset + 18)?;
    let local_uncompressed = u32_at(data, local_offset + 22)?;
    let local_name_len = u16_at(data, local_offset + 26)? as usize;
    let local_extra_len = u16_at(data, local_offset + 28)? as usize;
    let local_name_end = local_offset
        .checked_add(30)
        .and_then(|offset| offset.checked_add(local_name_len))
        .ok_or_else(|| invalid("voice ZIP local header overflow"))?;
    let payload_start = local_name_end
        .checked_add(local_extra_len)
        .ok_or_else(|| invalid("voice ZIP local header overflow"))?;
    let payload_end = payload_start
        .checked_add(compressed as usize)
        .ok_or_else(|| invalid("voice ZIP payload overflow"))?;
    let local_name = data
        .get(local_offset + 30..local_name_end)
        .ok_or_else(|| invalid("truncated voice ZIP local name"))?;
    let descriptor = flags & 8 != 0;
    if local_flags != flags
        || local_method != method
        || local_name != ENGINE_MEMBER
        || payload_end > central_offset
        || (!descriptor
            && (local_crc != crc
                || local_compressed != compressed
                || local_uncompressed != uncompressed))
        || (descriptor
            && ((local_crc != 0 && local_crc != crc)
                || (local_compressed != 0 && local_compressed != compressed)
                || (local_uncompressed != 0 && local_uncompressed != uncompressed)))
    {
        return Err(invalid(
            "voice ZIP local entry disagrees with its directory",
        ));
    }
    Ok(ZipMember {
        start: payload_start,
        compressed: compressed as usize,
        uncompressed: uncompressed as u64,
        method,
        crc,
    })
}

fn extract_member(data: &[u8], member: &ZipMember, output: &mut impl Write) -> io::Result<()> {
    let end = member
        .start
        .checked_add(member.compressed)
        .ok_or_else(|| invalid("voice ZIP payload overflow"))?;
    let compressed = data
        .get(member.start..end)
        .ok_or_else(|| invalid("voice ZIP payload is truncated"))?;
    match member.method {
        0 => write_member(Cursor::new(compressed), member, output),
        8 => write_member(
            flate2::read::DeflateDecoder::new(compressed),
            member,
            output,
        ),
        _ => Err(invalid("voice ZIP compression method is unsupported")),
    }
}

fn write_member(
    mut input: impl Read,
    member: &ZipMember,
    output: &mut impl Write,
) -> io::Result<()> {
    let mut written = 0u64;
    let mut crc = crc32fast::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        written = written
            .checked_add(count as u64)
            .ok_or_else(|| invalid("voice ZIP member size overflow"))?;
        if written > member.uncompressed {
            return Err(invalid("voice ZIP member exceeds its declared size"));
        }
        crc.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }
    if written != member.uncompressed || crc.finalize() != member.crc {
        return Err(invalid("voice ZIP member size or CRC is invalid"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;

    fn scratch() -> io::Result<PathBuf> {
        let root = std::env::temp_dir().join(super::super::files::scratch_name("voice"));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        Ok(root)
    }

    #[test]
    fn interrupted_download_is_reclaimed_only_after_the_writer_exits() -> io::Result<()> {
        let store = scratch()?;
        let lock = prepare_store(&store)?;
        let part = store.join(".voice-partial.model");
        let saved = store.join("ggml-base.bin");
        fs::write(&part, b"partial")?;
        fs::write(&saved, b"installed")?;
        assert!(prepare_store(&store).is_err());
        assert_eq!(fs::read(&part)?, b"partial");
        drop(lock);
        let _lock = prepare_store(&store)?;
        assert!(!part.exists());
        assert_eq!(fs::read(&saved)?, b"installed");
        fs::remove_dir_all(store)
    }

    #[test]
    fn unsafe_external_copy_does_not_mask_verified_private_files() -> io::Result<()> {
        let root = scratch()?;
        let external = root.join("external");
        let private = root.join("private");
        for path in [&external, &private] {
            fs::write(path, b"model")?;
        }
        fs::set_permissions(&external, fs::Permissions::from_mode(0o666))?;
        fs::set_permissions(&private, fs::Permissions::from_mode(0o600))?;
        let hash = format!("{:x}", Sha256::digest(b"model"));
        let found = choose(external, private, 5, &hash, false)?;
        assert_eq!(found.map(|file| file.source), Some(Source::Storm));
        fs::remove_dir_all(root)
    }

    fn push_u16(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn zip_member(name: &[u8], payload: &[u8]) -> Vec<u8> {
        let checksum = crc32fast::hash(payload);
        let mut bytes = Vec::new();
        push_u32(&mut bytes, 0x0403_4b50);
        push_u16(&mut bytes, 20);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u32(&mut bytes, checksum);
        push_u32(&mut bytes, payload.len() as u32);
        push_u32(&mut bytes, payload.len() as u32);
        push_u16(&mut bytes, name.len() as u16);
        push_u16(&mut bytes, 0);
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(payload);
        let central_offset = bytes.len() as u32;
        push_u32(&mut bytes, 0x0201_4b50);
        push_u16(&mut bytes, (3 << 8) | 20);
        push_u16(&mut bytes, 20);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u32(&mut bytes, checksum);
        push_u32(&mut bytes, payload.len() as u32);
        push_u32(&mut bytes, payload.len() as u32);
        push_u16(&mut bytes, name.len() as u16);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u32(&mut bytes, 0o100755 << 16);
        push_u32(&mut bytes, 0);
        bytes.extend_from_slice(name);
        let central_size = bytes.len() as u32 - central_offset;
        push_u32(&mut bytes, 0x0605_4b50);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 1);
        push_u16(&mut bytes, 1);
        push_u32(&mut bytes, central_size);
        push_u32(&mut bytes, central_offset);
        push_u16(&mut bytes, 0);
        bytes
    }

    #[test]
    fn model_pins_are_explicit_and_unknown_models_are_rejected() {
        assert_eq!(
            model_hash("large-v3-turbo"),
            Some("1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69")
        );
        assert_eq!(
            model_hash("base"),
            Some("60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe")
        );
        assert_eq!(model_hash("large"), None);
        assert_eq!(
            require_support("not-a-model")
                .err()
                .map(|error| error.kind()),
            Some(if supported_platform() {
                io::ErrorKind::InvalidInput
            } else {
                io::ErrorKind::Unsupported
            })
        );
    }

    #[test]
    fn engine_zip_extracts_only_the_named_single_member() -> io::Result<()> {
        let payload = b"pinned engine fixture";
        let archive = zip_member(ENGINE_MEMBER, payload);
        let member = parse_engine_zip(&archive)?;
        let mut decoded = Vec::new();
        extract_member(&archive, &member, &mut decoded)?;
        assert_eq!(decoded, payload);

        let traversal = zip_member(b"../whisper-server-linux-x64-vulkan", payload);
        assert!(parse_engine_zip(&traversal).is_err());
        Ok(())
    }

    #[test]
    fn engine_zip_rejects_payload_corruption() {
        let payload = b"verified member";
        let mut archive = zip_member(ENGINE_MEMBER, payload);
        let member = match parse_engine_zip(&archive) {
            Ok(member) => member,
            Err(error) => panic!("valid test ZIP failed to parse: {error}"),
        };
        archive[member.start] ^= 1;
        assert!(extract_member(&archive, &member, &mut Vec::new()).is_err());
    }

    #[test]
    fn missing_install_status_reports_pinned_transfer_sizes() -> io::Result<()> {
        let home = scratch()?;
        let result = status_at(&home, &home.join("store"), "base");
        assert_eq!(result["ready"], false);
        assert_eq!(result["supported"], supported_platform());
        assert_eq!(result["installed_bytes"], 0);
        let expected = if supported_platform() {
            ENGINE_ARCHIVE_BYTES + 147_951_465
        } else {
            0
        };
        assert_eq!(result["download_bytes"], expected);
        fs::remove_dir(home)
    }

    #[test]
    fn install_rejects_an_unconfirmed_aggregate_download() -> io::Result<()> {
        if !supported_platform() {
            return Ok(());
        }
        let home = scratch()?;
        let store = home.join("store");
        let total = ENGINE_ARCHIVE_BYTES + 147_951_465;
        for quote in [total - 1, total + 1] {
            let result = install_at(&home, &store, "base", quote);
            assert_eq!(
                result.err().map(|error| error.kind()),
                Some(io::ErrorKind::InvalidInput)
            );
            assert!(!store.exists());
        }
        fs::remove_dir(home)
    }
}
