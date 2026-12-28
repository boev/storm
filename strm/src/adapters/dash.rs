use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::ops::RangeInclusive;
use std::os::unix::{fs::FileExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::core::{config_format::flow, yaml::Value};
use rustix::event::{poll, PollFd, PollFlags};
use rustix::fs::{flock, FlockOperation};

use super::files::SystemFiles;

const AUTH_HTML: &[u8] = include_bytes!("../../../controller/dashboard/auth.html");
const AUTH_JS: &[u8] = include_bytes!("../../../controller/dashboard/auth.js");
const AUTH_CSS: &[u8] = concat!(
    include_str!("../../../controller/themes/dashboard.css"),
    "\n",
    include_str!("../../../controller/dashboard/auth.css")
)
.as_bytes();
const INDEX_HTML: &[u8] = include_bytes!("../../../controller/dashboard/index.html");
const APP_JS: &[u8] = include_bytes!("../../../controller/dashboard/app.js");
const LOCAL_AI_MATH_JS: &[u8] = include_bytes!("../../../controller/dashboard/local-ai-math.js");
const SUBSCRIPTION_AI_JS: &[u8] =
    include_bytes!("../../../controller/dashboard/subscription-ai.js");
const APP_CSS: &[u8] = include_bytes!("../../../controller/dashboard/app.css");
const THEME_CSS: &[u8] = include_bytes!("../../../controller/themes/dashboard.css");
const ARCHIVO: &[u8] = include_bytes!("../../../controller/themes/archivo-latin.woff2");
const MARK: &[u8] = include_bytes!("../../../controller/themes/mark.svg");
const MAX_HEADERS: usize = 16 * 1024;
const MAX_FORM: usize = 8 * 1024 * 1024;
const MAX_AUTH_FORM: usize = 256;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

fn bind_loopback(ip: IpAddr, port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((ip, port)).map_err(|e| {
        if e.kind() == io::ErrorKind::AddrInUse {
            io::Error::new(
                e.kind(),
                format!("Port {port} is in use. Choose another with strm dash --port PORT."),
            )
        } else {
            e
        }
    })
}

/// Browsers may prefer ::1 for localhost. Never direct a login to a port
/// owned by a different service on the other loopback address.
fn listen(port: u16) -> io::Result<(TcpListener, Option<TcpListener>)> {
    let ipv4 = bind_loopback(Ipv4Addr::LOCALHOST.into(), port)?;
    let ipv6 = match bind_loopback(Ipv6Addr::LOCALHOST.into(), ipv4.local_addr()?.port()) {
        Ok(listener) => Some(listener),
        Err(e)
            if e.kind() == io::ErrorKind::AddrNotAvailable
                || e.raw_os_error() == Some(rustix::io::Errno::AFNOSUPPORT.raw_os_error()) =>
        {
            None
        }
        Err(e) => return Err(e),
    };
    Ok((ipv4, ipv6))
}

/// Links to a running dashboard, or serves on the first free port.
pub(crate) fn serve(
    ports: RangeInclusive<u16>,
    state_dir: &Path,
    css: &[u8],
    state: impl Fn() -> String,
    query: impl Fn(&str, Option<u32>) -> String,
    set: impl Fn(&str, &str, bool, &str) -> Result<(), String>,
) -> io::Result<()> {
    // Before any port is taken: a lower one may be free again by now.
    for port in ports.clone() {
        if let Some(code) = running_code(&code_path(state_dir, port)) {
            return show_link(&origin(port), &code);
        }
    }
    let mut port = *ports.start();
    let (ipv4, ipv6) = loop {
        match listen(port) {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse && port < *ports.end() => {
                port += 1;
            }
            other => break other?,
        }
    };
    // Nobody can ask again for a port that was picked at random.
    let code_file = (port != 0)
        .then(|| hold_code_file(&code_path(state_dir, port)))
        .flatten();
    let port = ipv4.local_addr()?.port();
    let listeners = [Some(ipv4), ipv6];
    let mut sockets: Vec<_> = listeners
        .iter()
        .flatten()
        .map(|listener| PollFd::new(listener, PollFlags::IN))
        .collect();
    let scope = format!("/private/{}", random_token::<32>()?);
    let mut login_token = random_token::<16>()?;
    let csrf = random_token::<32>()?;
    let session = random_token::<32>()?;
    let cookie_name = format!("storm_session_{port}");
    let origin = origin(port);
    let host = origin.trim_start_matches("http://");
    save_code(code_file.as_ref(), &login_token);
    show_link(&origin, &login_token)?;
    let mut styles = Vec::with_capacity(css.len() + THEME_CSS.len() + APP_CSS.len());
    styles.extend_from_slice(css);
    styles.extend_from_slice(THEME_CSS);
    styles.extend_from_slice(APP_CSS);

    loop {
        match poll(&mut sockets, None) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        for (listener, socket) in listeners.iter().flatten().zip(&sockets) {
            if socket.revents().is_empty() {
                continue;
            }
            let (mut stream, _) = match listener.accept() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            let _ = stream.set_read_timeout(Some(REQUEST_TIMEOUT));
            let _ = stream.set_write_timeout(Some(REQUEST_TIMEOUT));
            let _ = handle(
                &mut stream,
                host,
                &scope,
                &origin,
                &cookie_name,
                &session,
                &mut login_token,
                &csrf,
                &styles,
                &state,
                &query,
                &set,
            );
            if login_token.is_empty() {
                login_token = random_token::<16>()?;
                save_code(code_file.as_ref(), &login_token);
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

fn origin(port: u16) -> String {
    if port == 80 {
        "http://localhost".to_owned()
    } else {
        format!("http://localhost:{port}")
    }
}

/// Browsers never send the part after `#`, and the page removes it at once.
fn show_link(origin: &str, code: &str) -> io::Result<()> {
    let link = format!("{origin}/#code={code}");
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{link}")?;
    stdout.flush()?;
    if stdout.is_terminal() && has_desktop(|name| std::env::var_os(name)) {
        open_browser(&link);
    }
    Ok(())
}

fn code_path(state_dir: &Path, port: u16) -> PathBuf {
    state_dir.join(format!(".dash-{port}.code"))
}

/// The lock lasts as long as the dashboard, so a left-over code is never shown.
fn hold_code_file(path: &Path) -> Option<File> {
    let file = SystemFiles::open_lock(path).ok()?;
    flock(&file, FlockOperation::NonBlockingLockExclusive).ok()?;
    Some(file.into())
}

/// Every code has the same length. Without the file only a second start fails.
fn save_code(file: Option<&File>, code: &str) {
    if let Some(file) = file {
        let _ = file.write_all_at(code.as_bytes(), 0);
    }
}

fn running_code(path: &Path) -> Option<String> {
    let file = SystemFiles::open_regular(path).ok()?;
    if flock(&file, FlockOperation::NonBlockingLockShared) != Err(rustix::io::Errno::WOULDBLOCK) {
        return None;
    }
    let mut code = [0; 32];
    file.read_exact_at(&mut code, 0).ok()?;
    let code = String::from_utf8(code.into()).ok()?;
    code.bytes().all(|b| b.is_ascii_hexdigit()).then_some(code)
}

/// The process list shows the opened link to other users for a moment.
fn same_user(stream: &TcpStream) -> bool {
    let (Ok(client), Ok(server)) = (stream.peer_addr(), stream.local_addr()) else {
        return false;
    };
    let connections: String = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect();
    let user = rustix::process::geteuid().as_raw();
    owned_by(&connections, client.port(), server.port(), user)
}

/// Both address families can hold the same pair of ports, so every match counts.
fn owned_by(connections: &str, client: u16, server: u16, user: u32) -> bool {
    let port = |address: &str| u16::from_str_radix(address.rsplit(':').next()?, 16).ok();
    let mut owners = connections
        .lines()
        .filter_map(|line| {
            let row: Vec<_> = line.split_whitespace().collect();
            let established = row.get(3) == Some(&"01");
            (established && port(row[1]) == Some(client) && port(row[2]) == Some(server))
                .then(|| row.get(7).and_then(|owner| owner.parse().ok()))
        })
        .peekable();
    owners.peek().is_some() && owners.all(|owner| owner == Some(user))
}

/// Over SSH a browser would open on the other computer, or not at all.
fn has_desktop(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let set = |name| env(name).is_some_and(|value| !value.is_empty());
    (set("WAYLAND_DISPLAY") || set("DISPLAY")) && !set("SSH_CONNECTION")
}

/// The printed link stays the fallback, so a failure here is not an error.
fn open_browser(link: &str) {
    // Its own process group: Ctrl+C stops the dashboard, not the browser.
    let opener = Command::new("xdg-open")
        .arg(link)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    // It can run as long as the browser, which waits for this server.
    if let Ok(mut opener) = opener {
        std::thread::spawn(move || opener.wait());
    }
}

fn random_token<const N: usize>() -> io::Result<String> {
    let mut bytes = [0u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    Ok(output)
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> io::Result<Request> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut bytes = Vec::with_capacity(1024);
    let header_end = loop {
        if let Some(position) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
        if bytes.len() >= MAX_HEADERS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request headers too large",
            ));
        }
        set_deadline_timeout(stream, deadline)?;
        let mut chunk = [0u8; 1024];
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete request headers",
            ));
        }
        bytes.extend_from_slice(&chunk[..count]);
        if bytes.len() > MAX_HEADERS + MAX_FORM {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request too large",
            ));
        }
    };
    if header_end > MAX_HEADERS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request headers too large",
        ));
    }

    let mut parsed_headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut parsed_headers);
    match parsed.parse(&bytes[..header_end]) {
        Ok(httparse::Status::Complete(consumed)) if consumed == header_end => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete request",
            ));
        }
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid request",
            ))
        }
    }
    let method = parsed
        .method
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing method"))?
        .to_owned();
    let target = parsed
        .path
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing target"))?
        .to_owned();
    if parsed.version != Some(1) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP/1.1 required",
        ));
    }
    let mut headers = Vec::with_capacity(parsed.headers.len());
    for header in parsed.headers.iter() {
        let name = std::str::from_utf8(header.name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid header name"))?;
        let value = std::str::from_utf8(header.value)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid header value"))?;
        if headers
            .iter()
            .any(|(existing, _): &(String, String)| existing.eq_ignore_ascii_case(name))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "duplicate header",
            ));
        }
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    let content_length = header(&headers, "content-length");
    if header(&headers, "transfer-encoding").is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "transfer encoding not accepted",
        ));
    }
    let body_length = match content_length {
        Some(value) if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) => {
            value
                .parse::<usize>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid content length"))?
        }
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid content length",
            ))
        }
        None => 0,
    };
    let body_limit = match (
        method.as_str(),
        target
            .split_once('?')
            .map_or(target.as_str(), |(path, _)| path),
    ) {
        ("POST", "/auth") => MAX_AUTH_FORM,
        ("POST", _) => MAX_FORM,
        _ => 0,
    };
    if body_length > body_limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request body too large or not allowed",
        ));
    }
    if method == "POST" && content_length.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "content length required",
        ));
    }
    let mut body = bytes[header_end..].to_vec();
    if body.len() > body_length {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "extra request bytes",
        ));
    }
    while body.len() < body_length {
        set_deadline_timeout(stream, deadline)?;
        let remaining = body_length - body.len();
        let mut chunk = [0u8; 1024];
        let chunk_size = remaining.min(chunk.len());
        let count = stream.read(&mut chunk[..chunk_size])?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete request body",
            ));
        }
        body.extend_from_slice(&chunk[..count]);
    }
    Ok(Request {
        method,
        target,
        headers,
        body,
    })
}

fn set_deadline_timeout(stream: &TcpStream, deadline: Instant) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "request timed out"));
    }
    stream.set_read_timeout(Some(remaining))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn handle(
    stream: &mut TcpStream,
    host: &str,
    scope: &str,
    origin: &str,
    cookie_name: &str,
    session: &str,
    login_token: &mut String,
    csrf: &str,
    css: &[u8],
    state: &impl Fn() -> String,
    query: &impl Fn(&str, Option<u32>) -> String,
    set: &impl Fn(&str, &str, bool, &str) -> Result<(), String>,
) -> io::Result<()> {
    let request = match read_request(stream) {
        Ok(request) => request,
        Err(_) => {
            return response(
                stream,
                400,
                "application/json",
                br#"{"error":"invalid request"}"#,
                None,
            )
        }
    };
    if header(&request.headers, "host") != Some(host) {
        return response(
            stream,
            403,
            "application/json",
            br#"{"error":"loopback Host required"}"#,
            None,
        );
    }
    let target = request.target.as_str();
    if !target.starts_with('/') || target.starts_with("//") || target.contains('#') {
        return response(
            stream,
            400,
            "application/json",
            br#"{"error":"invalid target"}"#,
            None,
        );
    }
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    let is_post = request.method == "POST";
    if request.method != "GET" && !is_post {
        return response(
            stream,
            405,
            "application/json",
            br#"{"error":"method not allowed"}"#,
            None,
        );
    }
    if is_post && header(&request.headers, "origin") != Some(origin) {
        return response(
            stream,
            403,
            "application/json",
            br#"{"error":"same loopback Origin required"}"#,
            None,
        );
    }
    if is_post
        && header(&request.headers, "content-type") != Some("application/x-www-form-urlencoded")
    {
        return response(
            stream,
            400,
            "application/json",
            br#"{"error":"bounded form body required"}"#,
            None,
        );
    }

    if is_post && path == "/auth" {
        let fields = match form(&request.body) {
            Ok(fields) => fields,
            Err(()) => {
                return response(
                    stream,
                    400,
                    "application/json",
                    br#"{"error":"invalid form body"}"#,
                    None,
                )
            }
        };
        let submitted = fields
            .iter()
            .find(|(key, _)| key == "token")
            .map(|(_, value)| value.as_str())
            .unwrap_or("");
        let valid =
            fields.len() == 1 && !login_token.is_empty() && constant_eq(submitted, login_token);
        if !same_user(stream) {
            return response(
                stream,
                403,
                "application/json",
                br#"{"error":"dashboard belongs to another user"}"#,
                None,
            );
        }
        if !valid {
            return response(
                stream,
                401,
                "application/json",
                br#"{"error":"invalid or already used dashboard token"}"#,
                None,
            );
        }
        login_token.clear();
        return response(
            stream,
            204,
            "text/plain",
            b"",
            Some((scope, cookie_name, session)),
        );
    }

    if !is_post {
        let public = match path {
            "/" => Some(("text/html; charset=utf-8", AUTH_HTML)),
            "/auth.js" => Some(("text/javascript; charset=utf-8", AUTH_JS)),
            "/auth.css" => Some(("text/css; charset=utf-8", AUTH_CSS)),
            "/archivo-latin.woff2" => Some(("font/woff2", ARCHIVO)),
            "/mark.svg" => Some(("image/svg+xml", MARK)),
            _ => None,
        };
        if let Some((kind, body)) = public {
            return response(stream, 200, kind, body, None);
        }
    }
    let Some(relative) = path.strip_prefix(scope).filter(|suffix| {
        suffix.starts_with('/') && authorized(&request.headers, cookie_name, session)
    }) else {
        return response(
            stream,
            401,
            "application/json",
            br#"{"error":"dashboard authentication required"}"#,
            None,
        );
    };
    match (request.method.as_str(), relative) {
        ("GET", "/") => {
            let html = String::from_utf8_lossy(INDEX_HTML)
                .replace("__CSRF__", csrf)
                .replace("__BASE__", scope);
            response(
                stream,
                200,
                "text/html; charset=utf-8",
                html.as_bytes(),
                None,
            )
        }
        ("GET", "/app.js") => response(stream, 200, "text/javascript; charset=utf-8", APP_JS, None),
        ("GET", "/local-ai-math.js") => response(
            stream,
            200,
            "text/javascript; charset=utf-8",
            LOCAL_AI_MATH_JS,
            None,
        ),
        ("GET", "/subscription-ai.js") => response(
            stream,
            200,
            "text/javascript; charset=utf-8",
            SUBSCRIPTION_AI_JS,
            None,
        ),
        ("GET", "/app.css") => response(stream, 200, "text/css; charset=utf-8", css, None),
        ("GET", "/archivo-latin.woff2") => response(stream, 200, "font/woff2", ARCHIVO, None),
        ("GET", "/mark.svg") => response(stream, 200, "image/svg+xml", MARK, None),
        ("GET", "/session") => response(stream, 204, "text/plain", b"", None),
        ("GET", "/api/state") => response(
            stream,
            200,
            "application/json; charset=utf-8",
            state().as_bytes(),
            None,
        ),
        ("GET", "/api/main-model") => response(
            stream,
            200,
            "application/json; charset=utf-8",
            query("/api/main-model", None).as_bytes(),
            None,
        ),
        (
            "POST",
            "/api/config" | "/api/update-check" | "/api/usage" | "/api/local-ai"
            | "/api/main-model" | "/api/agents" | "/api/skills" | "/api/sessions"
            | "/api/automation" | "/api/auto-history",
        ) => {
            let fields = match form(&request.body) {
                Ok(fields) => fields,
                Err(()) => {
                    return response(
                        stream,
                        400,
                        "application/json",
                        br#"{"error":"invalid form body"}"#,
                        None,
                    )
                }
            };
            let config = relative == "/api/config";
            let main_model = relative == "/api/main-model";
            let get = |key: &str| {
                fields
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value.as_str())
            };
            let card = fields
                .iter()
                .find(|(key, _)| relative == "/api/agents" && key == "card")
                .and_then(|(_, value)| value.parse::<u32>().ok())
                .filter(|number| *number > 0);
            if fields.len()
                != if config {
                    4
                } else if main_model {
                    3
                } else {
                    1 + usize::from(card.is_some())
                }
                || !fields
                    .iter()
                    .any(|(key, value)| key == "csrf" && constant_eq(value, csrf))
            {
                return response(
                    stream,
                    403,
                    "application/json",
                    br#"{"error":"invalid CSRF token or form"}"#,
                    None,
                );
            }
            if main_model {
                let Some(selector) = get("selector") else {
                    return response(
                        stream,
                        400,
                        "application/json",
                        br#"{"error":"selector required"}"#,
                        None,
                    );
                };
                let Some(role) = get("role") else {
                    return response(
                        stream,
                        400,
                        "application/json",
                        br#"{"error":"role required"}"#,
                        None,
                    );
                };
                return match set("main-model", selector, false, role) {
                    Ok(()) => response(stream, 200, "application/json", br#"{"ok":true}"#, None),
                    Err(error) => {
                        let body = format!("{{\"error\":{}}}", flow(&Value::String(error), true));
                        response(stream, 400, "application/json", body.as_bytes(), None)
                    }
                };
            }
            if !config {
                return response(
                    stream,
                    200,
                    "application/json",
                    query(relative, card).as_bytes(),
                    None,
                );
            }
            let (Some(key), Some(value), Some(scope_value)) =
                (get("key"), get("value"), get("scope"))
            else {
                return response(
                    stream,
                    400,
                    "application/json",
                    br#"{"error":"key, value and scope required"}"#,
                    None,
                );
            };
            let workspace = match scope_value {
                "user" => false,
                "workspace" => true,
                _ => {
                    return response(
                        stream,
                        400,
                        "application/json",
                        br#"{"error":"invalid scope"}"#,
                        None,
                    )
                }
            };
            match set(key, value, workspace, "") {
                Ok(()) => response(stream, 200, "application/json", br#"{"ok":true}"#, None),
                Err(error) => {
                    let body = format!("{{\"error\":{}}}", flow(&Value::String(error), true));
                    response(stream, 400, "application/json", body.as_bytes(), None)
                }
            }
        }
        _ => response(
            stream,
            404,
            "application/json",
            br#"{"error":"not found"}"#,
            None,
        ),
    }
}

fn authorized(headers: &[(String, String)], cookie_name: &str, session: &str) -> bool {
    let Some(cookie) = header(headers, "cookie") else {
        return false;
    };
    cookie
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .any(|(name, value)| name.trim() == cookie_name && constant_eq(value.trim(), session))
}

fn constant_eq(left: &str, right: &str) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..right.len() {
        difference |=
            usize::from(left.as_bytes().get(index).copied().unwrap_or(0) ^ right.as_bytes()[index]);
    }
    difference == 0
}

fn form(body: &[u8]) -> Result<Vec<(String, String)>, ()> {
    if body.is_empty() || body.len() > MAX_FORM {
        return Err(());
    }
    let input = std::str::from_utf8(body).map_err(|_| ())?;
    let mut fields = Vec::new();
    for pair in input.split('&') {
        if pair.is_empty() {
            return Err(());
        }
        if fields.len() == 4 {
            return Err(());
        }
        let (key, value) = pair.split_once('=').ok_or(())?;
        let key = decode_component(key)?;
        let value = decode_component(value)?;
        if fields
            .iter()
            .any(|(existing, _): &(String, String)| existing == &key)
        {
            return Err(());
        }
        fields.push((key, value));
    }
    Ok(fields)
}

fn decode_component(value: &str) -> Result<String, ()> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hi = hex(bytes[index + 1]).ok_or(())?;
                let lo = hex(bytes[index + 2]).ok_or(())?;
                decoded.push((hi << 4) | lo);
                index += 3;
            }
            b'%' => return Err(()),
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).map_err(|_| ())
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    cookie: Option<(&str, &str, &str)>,
) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    write!(stream, "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'\r\n")?;
    if status != 204 {
        write!(
            stream,
            "Content-Type: {content_type}\r\nContent-Length: {}\r\n",
            body.len()
        )?;
    }
    if let Some((path, name, value)) = cookie {
        write!(stream, "Location: {path}/\r\nSet-Cookie: {name}={value}; Path={path}/; HttpOnly; SameSite=Strict\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    if status != 204 {
        stream.write_all(body)?;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::{has_desktop, owned_by};

    #[test]
    fn only_the_same_user_can_sign_in() {
        let row = |owner| format!("0: 0100007F:C350 0100007F:1EC4 01 0:0 00:0 0 {owner} 0 1\n");
        let own = row(1000);
        assert!(owned_by(&own, 0xC350, 0x1EC4, 1000));
        assert!(!owned_by(&own, 0xC350, 0x1EC4, 1001));
        assert!(!owned_by(&own, 0xC351, 0x1EC4, 1000));
        assert!(!owned_by(&(own + &row(1001)), 0xC350, 0x1EC4, 1000));
        assert!(!owned_by("", 0xC350, 0x1EC4, 1000));
    }

    #[test]
    fn a_browser_opens_only_on_a_local_desktop() {
        let desktop = |set: &[(&str, &str)]| {
            has_desktop(|name| {
                set.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.into())
            })
        };
        assert!(desktop(&[("WAYLAND_DISPLAY", "wayland-0")]));
        assert!(desktop(&[("DISPLAY", ":0")]));
        assert!(!desktop(&[]));
        assert!(!desktop(&[("DISPLAY", "")]));
        assert!(!desktop(&[
            ("DISPLAY", ":10"),
            ("SSH_CONNECTION", "a b c d")
        ]));
    }
}
