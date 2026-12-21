use std::{
    fs::{self, DirBuilder},
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    os::unix::fs::DirBuilderExt,
    thread,
};

use flate2::{write::GzEncoder, Compression};
use sha2::{Digest, Sha256};

use super::*;

#[test]
fn whole_flow_cold_locked_crate_builds_in_the_offline_board_sandbox() -> io::Result<()> {
    if std::env::var("STRM_BOARD_SANDBOX").as_deref() == Ok("1") {
        eprintln!("SKIP: the cold-cache Cargo scenario runs on the host and in CI, not inside the board sandbox");
        return Ok(());
    }
    let root = std::env::temp_dir()
        .canonicalize()?
        .join(super::super::files::scratch_name("board-cargo"));
    DirBuilder::new().mode(0o700).create(&root)?;
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let work = root.join("work");
    let cache = root.join("cache");
    let library = root.join("fixture-crate-0.1.0");
    fs::create_dir_all(work.join("src"))?;
    fs::create_dir_all(library.join("src"))?;
    fs::create_dir_all(work.join("crates/unrelated-fixture"))?;
    fs::write(
        work.join("crates/unrelated-fixture/Cargo.toml"),
        "invalid [",
    )?;
    fs::write(
        library.join("Cargo.toml"),
        "[package]\nname = 'fixture-crate'\nversion = '0.1.0'\nedition = '2021'\n",
    )?;
    fs::write(library.join("src/lib.rs"), "pub fn answer() -> u8 { 42 }\n")?;
    let tar = Command::new("/usr/bin/tar")
        .current_dir(&root)
        .args(["-cf", "-", "fixture-crate-0.1.0"])
        .output()?;
    assert!(tar.status.success());
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(&tar.stdout)?;
    let archive = gzip.finish()?;
    let checksum = format!("{:x}", Sha256::digest(&archive));
    fs::write(work.join("Cargo.toml"), "[package]\nname = 'board-fixture'\nversion = '0.1.0'\nedition = '2021'\n[dependencies]\nfixture-crate = '=0.1.0'\n[workspace]\nmembers = ['.']\nexclude = ['crates/unrelated-fixture']\n")?;
    fs::write(
        work.join("src/lib.rs"),
        "#[test]\nfn crate_works() { assert_eq!(fixture_crate::answer(), 42); }\n",
    )?;
    let lock = format!(
        r#"version = 3
[[package]]
name = "board-fixture"
version = "0.1.0"
dependencies = ["fixture-crate"]
[[package]]
name = "fixture-crate"
version = "0.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{checksum}"
"#
    );
    fs::write(work.join("Cargo.lock"), &lock)?;

    let listener = TcpListener::bind("127.0.0.1:0")?;
    rustix::net::sockopt::set_socket_timeout(
        &listener,
        rustix::net::sockopt::Timeout::Recv,
        Some(Duration::from_secs(10)),
    )?;
    let origin = format!("http://{}", listener.local_addr()?);
    let index = format!("source.fixture.registry='sparse+{origin}/'");
    let registry = [
        "--config",
        "source.crates-io.replace-with='fixture'",
        "--config",
        &index,
    ];
    let build = Check {
        cwd: String::new(),
        argv: ["cargo", "test", "--locked", "--offline"]
            .into_iter()
            .chain(registry)
            .map(str::to_owned)
            .collect(),
    };
    let build_offline = |cache| {
        build
            .command(
                &work,
                Instant::now() + Duration::from_secs(30),
                cache,
                false,
            )?
            .stderr(Stdio::piped())
            .output()
    };
    assert!(
        !build_offline(None)?.status.success(),
        "offline build unexpectedly found an uncached crate"
    );
    let server = thread::spawn(move || -> io::Result<()> {
        let config =
            serde_json::json!({"dl": format!("{origin}/crate/{{crate}}/{{version}}")}).to_string();
        let entry = serde_json::json!({"name":"fixture-crate", "vers":"0.1.0", "deps":[],
            "cksum":checksum, "features":{}, "yanked":false})
        .to_string();
        for connection in listener.incoming().take(3) {
            let mut stream = connection?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let body = match line.split_whitespace().nth(1) {
                Some("/config.json") => config.as_bytes(),
                Some("/fi/xt/fixture-crate") => entry.as_bytes(),
                Some("/crate/fixture-crate/0.1.0") => &archive,
                _ => return Err(io::Error::other("unexpected sparse registry request")),
            };
            loop {
                line.clear();
                if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )?;
            stream.write_all(body)?;
        }
        Ok(())
    });
    let cache = board_cargo::prepare_cache(
        cache,
        &work,
        Instant::now() + Duration::from_secs(10),
        &registry,
    )?;
    server
        .join()
        .map_err(|_| io::Error::other("fixture registry panicked"))??;
    let output = build_offline(cache.as_deref())?;
    assert!(
        output.status.success(),
        "Offline fixture cargo test failed ({}):\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_to_string(work.join("Cargo.lock"))?, lock);
    Ok(())
}
