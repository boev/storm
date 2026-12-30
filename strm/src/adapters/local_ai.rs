use std::{
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    path::Path,
    time::{Duration, Instant},
};

const BUDGET: Duration = Duration::from_millis(400);
const MAX_RESPONSE: usize = 256 * 1024;

#[derive(Clone)]
struct Server {
    name: String,
    url: String,
    runs_on: String,
    model: Option<String>,
}

pub(crate) fn snapshot(profile: &Path) -> serde_json::Value {
    let servers = match fs::read(profile) {
        Ok(bytes) => configured_servers(&bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.to_string()),
    };
    let servers = match servers {
        Ok(servers) => servers,
        Err(_) => {
            return serde_json::json!({
                "servers": [],
                "error": "Local AI settings unavailable",
                "computer": computer(Path::new("/sys"), Path::new("/proc"))
            });
        }
    };
    let handles: Vec<_> = servers
        .into_iter()
        .map(|server| std::thread::spawn(move || inspect(server)))
        .collect();
    let rows = handles
        .into_iter()
        .filter_map(|handle| handle.join().ok())
        .collect::<Vec<_>>();
    serde_json::json!({"servers": rows, "computer": computer(Path::new("/sys"), Path::new("/proc"))})
}

fn configured_servers(bytes: &[u8]) -> Result<Vec<Server>, String> {
    let profile = crate::core::config::parse_profile(bytes).map_err(|error| error.to_string())?;
    crate::core::config::validate_local_ai(&profile).map_err(|error| error.to_string())?;
    let Some(crate::core::yaml::Value::Sequence(rows)) = profile.get("local_ai") else {
        return Ok(Vec::new());
    };
    rows.iter()
        .map(|row| {
            let crate::core::yaml::Value::Mapping(map) = row else {
                return Err("Invalid local_ai setting".to_owned());
            };
            let get = |key| match map.get(key) {
                Some(crate::core::yaml::Value::String(text)) => Ok(text.clone()),
                _ => Err("Invalid local_ai setting".to_owned()),
            };
            let model = match map.get("model") {
                Some(crate::core::yaml::Value::String(text)) => Some(text.clone()),
                None => None,
                _ => return Err("Invalid local_ai setting".to_owned()),
            };
            Ok(Server {
                name: get("name")?,
                url: get("url")?,
                runs_on: get("runs_on")?,
                model,
            })
        })
        .collect()
}

fn inspect(server: Server) -> serde_json::Value {
    let deadline = Instant::now() + BUDGET;
    let mut state = "not running";
    let mut model = server.model.clone();
    let mut context = None;
    let mut metrics = Metrics::default();
    let mut writing = None;
    if let Some(model_id) = server.model.as_deref() {
        if let Some((status, body)) = get(&server.url, "/v1/models", deadline) {
            if (200..300).contains(&status) {
                if let Some(route) = router_model(&body, model_id) {
                    context = route.context;
                    state = match route.value.as_str() {
                        "loaded" => "running",
                        "loading" => "loading",
                        "sleeping" => "sleeping",
                        "unloaded" => "not loaded",
                        "failed" => "failed",
                        _ => "not running",
                    };
                    writing = match route.value.as_str() {
                        "sleeping" | "unloaded" => Some(Vec::new()),
                        _ => None,
                    };
                    if route.value == "loaded" {
                        let query =
                            format!("?model={}&autoload=false", encode_query_value(model_id));
                        if let Some((status, body)) =
                            get(&server.url, &format!("/props{query}"), deadline)
                        {
                            if (200..300).contains(&status) {
                                if apply_props(&body, &mut model, &mut context) {
                                    state = "sleeping";
                                    writing = Some(Vec::new());
                                } else {
                                    (metrics, writing) =
                                        metrics_and_slots(&server.url, deadline, &query);
                                }
                            }
                        }
                    }
                }
            }
        }
    } else {
        let health = get(&server.url, "/health", deadline);
        state = match health {
            Some((503, _)) => "loading",
            // Basalt and Caldera answer 200 while loading, and asking them for more can start the load again.
            Some((_, body)) if is_loading(&body) => "loading",
            Some(_) => "running",
            None => "not running",
        };
        if state == "running" {
            if let Some((status, body)) = get(&server.url, "/props", deadline) {
                if (200..300).contains(&status) && apply_props(&body, &mut model, &mut context) {
                    state = "sleeping";
                    writing = Some(Vec::new());
                }
            }
            if state == "running" {
                (metrics, writing) = metrics_and_slots(&server.url, deadline, "");
            }
        }
    }
    serde_json::json!({"name": server.name, "url": server.url, "runs_on": server.runs_on, "state": state,
        "model": model, "context": context, "writing_average": metrics.writing_average,
        "reading_speed": metrics.reading_speed, "tokens_written": metrics.tokens_written, "writing": writing})
}

fn is_loading(health: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(health)
        .is_ok_and(|health| health["loading"] == true)
}

struct RouterModel {
    value: String,
    context: Option<u64>,
}

fn router_model(bytes: &[u8], model_id: &str) -> Option<RouterModel> {
    let response = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let entries = response
        .as_array()
        .or_else(|| response.get("data")?.as_array())?;
    let entry = entries
        .iter()
        .find(|entry| entry.get("id").and_then(serde_json::Value::as_str) == Some(model_id))?;
    let status = entry.get("status")?;
    Some(RouterModel {
        value: status.get("value")?.as_str()?.to_owned(),
        context: args_context(status.get("args")),
    })
}

fn args_context(args: Option<&serde_json::Value>) -> Option<u64> {
    let number =
        |value: &serde_json::Value| value.as_u64().or_else(|| value.as_str()?.parse().ok());
    match args? {
        serde_json::Value::Array(values) => values.iter().enumerate().find_map(|(index, value)| {
            let argument = value.as_str()?;
            argument
                .strip_prefix("--ctx-size=")
                .and_then(|value| value.parse().ok())
                .or_else(|| {
                    (argument == "--ctx-size")
                        .then(|| values.get(index + 1).and_then(number))
                        .flatten()
                })
        }),
        serde_json::Value::Object(values) => values
            .get("--ctx-size")
            .or_else(|| values.get("ctx_size"))
            .and_then(number),
        _ => None,
    }
}

fn encode_query_value(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn apply_props(body: &[u8], model: &mut Option<String>, context: &mut Option<u64>) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    if let Some(name) = value
        .get("model_alias")
        .and_then(serde_json::Value::as_str)
        .or_else(|| value.get("model_path").and_then(serde_json::Value::as_str))
    {
        *model = Some(
            name.rsplit(['/', '\\'])
                .next()
                .unwrap_or(name)
                .chars()
                .take(120)
                .collect(),
        );
    }
    *context = value
        .pointer("/default_generation_settings/n_ctx")
        .and_then(serde_json::Value::as_u64);

    value
        .get("is_sleeping")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

fn metrics_and_slots(
    url: &str,
    deadline: Instant,
    query: &str,
) -> (Metrics, Option<Vec<serde_json::Value>>) {
    let metrics = get(url, &format!("/metrics{query}"), deadline)
        .and_then(|(status, body)| (200..300).contains(&status).then(|| parse_metrics(&body)))
        .unwrap_or_default();
    let writing = match metrics.requests_processing {
        Some(0) => Some(Vec::new()),
        Some(_) => get(url, &format!("/slots{query}"), deadline).and_then(|(status, body)| {
            (200..300)
                .contains(&status)
                .then(|| active_slots(&body))
                .flatten()
        }),
        None => None,
    };
    (metrics, writing)
}

#[derive(Default)]
struct Metrics {
    writing_average: Option<f64>,
    reading_speed: Option<f64>,
    tokens_written: Option<u64>,
    requests_processing: Option<u64>,
}
fn parse_metrics(bytes: &[u8]) -> Metrics {
    let text = String::from_utf8_lossy(bytes);
    let mut values = std::collections::HashMap::new();
    let mut result = Metrics::default();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(key) = fields.next() else { continue };
        let Some(value) = fields
            .next()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
        else {
            continue;
        };
        // llama.cpp, then Basalt and Caldera. The latter count tokens from their cache as read.
        let name = match key.split('{').next().unwrap_or(key) {
            "llamacpp:tokens_predicted_total" | "basalt_generation_tokens_total" => "written",
            "llamacpp:tokens_predicted_seconds_total" | "basalt_decode_seconds_total" => {
                "write_seconds"
            }
            "llamacpp:prompt_tokens_total" | "basalt_prompt_tokens_total" => "read",
            "basalt_prefix_cache_hit_tokens_total" => "cached",
            "llamacpp:prompt_seconds_total" | "basalt_prompt_seconds_total" => "read_seconds",
            "llamacpp:requests_processing" | "basalt_requests_running" => "requests",
            _ => continue,
        };
        values.insert(name, value);
    }
    result.tokens_written = values.get("written").map(|value| *value as u64);
    result.requests_processing = values.get("requests").map(|value| *value as u64);
    result.writing_average = ratio(values.get("written"), values.get("write_seconds"));
    let read = values
        .get("read")
        .map(|read| (read - values.get("cached").copied().unwrap_or(0.0)).max(0.0));
    result.reading_speed = ratio(read.as_ref(), values.get("read_seconds"));
    result
}
fn ratio(numerator: Option<&f64>, denominator: Option<&f64>) -> Option<f64> {
    let denominator = *denominator?;
    let numerator = *numerator?;
    (denominator > 0.0).then_some(numerator / denominator)
}
fn active_slots(bytes: &[u8]) -> Option<Vec<serde_json::Value>> {
    parse_slots(bytes).filter(|slots| !slots.is_empty())
}

fn parse_slots(bytes: &[u8]) -> Option<Vec<serde_json::Value>> {
    let slots = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let slots = slots.as_array()?;
    Some(
        slots
            .iter()
            .filter_map(|slot| {
                if !slot.get("is_processing")?.as_bool()? {
                    return None;
                }
                // Basalt and Caldera name no task; the start time tells one answer from the next.
                if let Some(tokens) = slot.get("generated").and_then(serde_json::Value::as_u64) {
                    let started = slot.get("started")?.as_f64()?;
                    return Some(
                        serde_json::json!({"task": (started * 1000.0) as u64, "tokens": tokens}),
                    );
                }
                let task = slot.get("id_task")?.as_u64()?;
                let next = slot.get("next_token")?;
                let token = next
                    .as_array()
                    .and_then(|values| values.first())
                    .unwrap_or(next);
                let tokens = token.get("n_decoded")?.as_u64()?;
                Some(serde_json::json!({"task": task, "tokens": tokens}))
            })
            .collect(),
    )
}

fn get(url: &str, path: &str, deadline: Instant) -> Option<(u16, Vec<u8>)> {
    get_with_connector(url, path, deadline, TcpStream::connect_timeout)
}

fn get_with_connector(
    url: &str,
    path: &str,
    deadline: Instant,
    mut connect: impl FnMut(&SocketAddr, Duration) -> io::Result<TcpStream>,
) -> Option<(u16, Vec<u8>)> {
    let authority = url.strip_prefix("http://")?.trim_end_matches('/');
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, port) = rest.split_once("]:")?;
        (host, port.parse::<u16>().ok()?)
    } else {
        let (host, port) = authority.rsplit_once(':')?;
        (host, port.parse::<u16>().ok()?)
    };
    let addresses: Vec<SocketAddr> = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if !ip.is_loopback() {
            return None;
        }
        vec![SocketAddr::new(ip, port)]
    } else if host.eq_ignore_ascii_case("localhost") {
        ("localhost", port)
            .to_socket_addrs()
            .ok()?
            .filter(|address| address.ip().is_loopback())
            .collect()
    } else {
        return None;
    };
    for address in addresses {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let Ok(mut stream) = connect(&address, remaining) else {
            continue;
        };
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(remaining)).ok()?;
        stream.set_write_timeout(Some(remaining)).ok()?;
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept: application/json, text/plain\r\n\r\n").ok()?;
        let mut bytes = Vec::new();
        let mut chunk = [0; 8192];
        loop {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            stream.set_read_timeout(Some(remaining)).ok()?;
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => {
                    if bytes.len() + count > MAX_RESPONSE {
                        return None;
                    }
                    bytes.extend_from_slice(&chunk[..count]);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
        let split = bytes.windows(4).position(|window| window == b"\r\n\r\n")?;
        let header = std::str::from_utf8(&bytes[..split]).ok()?;
        let status = header
            .lines()
            .next()?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        let chunked = header.lines().any(|line| {
            line.split_once(':').is_some_and(|(key, value)| {
                key.eq_ignore_ascii_case("transfer-encoding")
                    && value.trim().eq_ignore_ascii_case("chunked")
            })
        });
        let body = &bytes[split + 4..];
        let body = if chunked {
            decode_chunked(body)?
        } else {
            body.to_vec()
        };
        return Some((status, body));
    }
    None
}

fn decode_chunked(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut decoded = Vec::new();
    loop {
        let line_end = body.windows(2).position(|window| window == b"\r\n")?;
        let size_line = &body[..line_end];
        let size_text = size_line.split(|byte| *byte == b';').next()?;
        if size_text.is_empty() || !size_text.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let size = usize::from_str_radix(std::str::from_utf8(size_text).ok()?, 16).ok()?;
        body = &body[line_end + 2..];
        if size == 0 {
            loop {
                let trailer_end = body.windows(2).position(|window| window == b"\r\n")?;
                let trailer = &body[..trailer_end];
                body = &body[trailer_end + 2..];
                if trailer.is_empty() {
                    return body.is_empty().then_some(decoded);
                }
                if !trailer.contains(&b':') {
                    return None;
                }
            }
        }
        if size > MAX_RESPONSE || decoded.len().checked_add(size)? > MAX_RESPONSE {
            return None;
        }
        let end = size.checked_add(2)?;
        if body.len() < end || &body[size..end] != b"\r\n" {
            return None;
        }
        decoded.extend_from_slice(&body[..size]);
        body = &body[end..];
    }
}

fn computer(sys: &Path, proc_root: &Path) -> serde_json::Value {
    let mut gpu: Option<(u64, u64, Option<u64>)> = None;
    if let Ok(cards) = fs::read_dir(sys.join("class/drm")) {
        for card in cards.flatten() {
            let device = card.path().join("device");
            let Some(used) = read_number(&device.join("mem_info_vram_used")) else {
                continue;
            };
            let Some(total) = read_number(&device.join("mem_info_vram_total")) else {
                continue;
            };
            if gpu.as_ref().is_none_or(|old| total > old.1) {
                gpu = Some((used, total, read_number(&device.join("gpu_busy_percent"))));
            }
        }
    }
    let memory = fs::read_to_string(proc_root.join("meminfo")).ok().map(|text| {
        let entries: std::collections::HashMap<_, _> = text.lines().filter_map(|line| {
            let (key, rest) = line.split_once(':')?; let kb = rest.split_whitespace().next()?.parse::<u64>().ok()?; Some((key, kb * 1024))
        }).collect();
        serde_json::json!({"available": entries.get("MemAvailable"), "total": entries.get("MemTotal"),
            "swap_used": entries.get("SwapTotal").zip(entries.get("SwapFree")).map(|(total, free)| total.saturating_sub(*free)), "swap_total": entries.get("SwapTotal")})
    }).unwrap_or(serde_json::json!({"available":null,"total":null,"swap_used":null,"swap_total":null}));
    let cpu = fs::read_to_string(proc_root.join("stat"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("cpu "))
                .map(|line| {
                    let values: Vec<u64> = line
                        .split_whitespace()
                        .skip(1)
                        .filter_map(|part| part.parse().ok())
                        .collect();
                    let total = values.iter().sum::<u64>();
                    let idle =
                        values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
                    serde_json::json!({"busy": total.saturating_sub(idle), "total": total})
                })
        });
    serde_json::json!({"graphics_memory_used":gpu.map(|g| g.0), "graphics_memory_total":gpu.map(|g| g.1),
        "graphics_busy_percent":gpu.and_then(|g| g.2), "memory":memory, "cpu":cpu})
}
fn read_number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_oversized_http_responses() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = accept_with_timeout(&listener);
            let mut request = [0; 512];
            let _ = stream.read(&mut request);
            let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_RESPONSE + 1
            );
            let _ = stream.write_all(header.as_bytes());
            let body = vec![b'x'; MAX_RESPONSE + 1];
            let _ = stream.write_all(&body);
        });
        let result = get(
            &format!("http://{address}"),
            "/health",
            Instant::now() + BUDGET,
        );
        server.join().unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn dead_and_silent_servers_are_bounded_by_one_budget() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = listener.local_addr().unwrap();
        drop(listener);
        let started = Instant::now();
        assert_eq!(
            inspect(Server {
                name: "dead".into(),
                url: format!("http://{dead}"),
                runs_on: "cpu".into(),
                model: None
            })["state"],
            "not running"
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = accept_with_timeout(&listener);
            let mut request = [0; 512];
            let _ = stream.read(&mut request);
            std::thread::sleep(Duration::from_millis(500));
        });
        let started = Instant::now();
        assert_eq!(
            inspect(Server {
                name: "silent".into(),
                url: format!("http://{address}"),
                runs_on: "cpu".into(),
                model: None
            })["state"],
            "not running"
        );
        assert!(started.elapsed() < Duration::from_millis(900));
        thread.join().unwrap();
    }

    #[test]
    fn sleeping_non_router_does_not_read_metrics_or_slots() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let thread = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = accept_with_timeout(&listener);
                let mut request = Vec::new();
                let mut byte = [0; 1];
                while stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&request);
                let body = if request.starts_with("GET /health ") {
                    "{}"
                } else {
                    r#"{"is_sleeping":true,"model_path":"/synthetic/private.gguf","default_generation_settings":{"n_ctx":8192}}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let result = inspect(Server {
            name: "sleep".into(),
            url: format!("http://{address}"),
            runs_on: "cpu".into(),
            model: None,
        });
        thread.join().unwrap();
        assert_eq!(result["state"], "sleeping");
        assert_eq!(result["model"], "private.gguf");
        assert_eq!(result["writing"], serde_json::json!([]));
    }
    #[test]
    fn a_loading_basalt_server_gets_no_further_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = accept_with_timeout(&listener);
            let _ = stream.read(&mut [0; 512]);
            let body = r#"{"status":"ok","loaded":false,"loading":true,"percent":42}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            drop(stream);
            std::thread::sleep(Duration::from_millis(100));
            assert!(listener.accept().is_err(), "a second request was sent");
        });
        let result = inspect(Server {
            name: "loading".into(),
            url: format!("http://{address}"),
            runs_on: "gpu".into(),
            model: None,
        });
        assert_eq!(result["state"], "loading");
        thread.join().unwrap();
    }

    #[test]
    fn empty_slots_during_active_requests_are_unknown() {
        assert!(active_slots(b"[]").is_none());
        assert_eq!(
            active_slots(br#"[{"is_processing":true,"id_task":91,"next_token":{"n_decoded":12}}]"#),
            Some(vec![serde_json::json!({"task":91,"tokens":12})])
        );
    }

    fn accept_with_timeout(listener: &std::net::TcpListener) -> (TcpStream, SocketAddr) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match listener.accept() {
                Ok(pair) => return pair,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("timed out accepting test request: {error}"),
            }
        }
    }

    fn chunked_response(body: &[u8]) -> Vec<u8> {
        let mut response =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        for chunk in body.chunks(7) {
            response.extend_from_slice(format!("{:X};fixture=yes\r\n", chunk.len()).as_bytes());
            response.extend_from_slice(chunk);
            response.extend_from_slice(b"\r\n");
        }
        response.extend_from_slice(b"0;finished=yes\r\nX-Synthetic: ok\r\n\r\n");
        response
    }
    #[test]
    fn rejects_non_loopback_hosts_before_attempting_a_connection() {
        let mut attempts = 0;
        for url in ["http://192.168.1.5:8080", "http://example.com:8080"] {
            assert!(
                get_with_connector(url, "/health", Instant::now() + BUDGET, |_, _| {
                    attempts += 1;
                    Err(io::Error::other("test connector refuses all connections"))
                },)
                .is_none()
            );
        }
        assert_eq!(attempts, 0);
    }

    #[test]
    fn profile_validation_refuses_remote_hosts_and_nine_rows() {
        for host in ["192.168.1.5", "example.com"] {
            let profile =
                format!("local_ai: [{{name: Main, url: 'http://{host}:8080', runs_on: cpu}}]");
            assert!(configured_servers(profile.as_bytes()).is_err());
        }
        let rows = (0..9)
            .map(|index| {
                format!(
                    "{{name: S{index}, url: 'http://127.0.0.1:{}', runs_on: cpu}}",
                    8080 + index
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let profile = format!("local_ai: [{rows}]");
        assert!(configured_servers(profile.as_bytes()).is_err());
    }

    #[test]
    fn decodes_chunk_extensions_trailers_and_rejects_malformed_chunks() {
        let encoded = chunked_response(b"Wikipedia");
        let body_start = encoded
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
            .unwrap()
            + 4;
        assert_eq!(
            decode_chunked(&encoded[body_start..]),
            Some(b"Wikipedia".to_vec())
        );
        for malformed in [
            &[b'Z', 13, 10][..],
            &[b'1', 13, 10, b'a'][..],
            &[b'0', 13, 10, b'x', 13, 10, 13, 10][..],
            &[b'0', 13, 10, 13, 10, b'x'][..],
            &[b'0', 13, 10, b'X', b':', b' ', b'y', 13, 10][..],
        ] {
            assert!(decode_chunked(malformed).is_none());
        }
    }

    #[test]
    fn idle_or_unknown_router_metrics_never_request_slots() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&requests);
        let thread = std::thread::spawn(move || {
            for _ in 0..9 {
                let (mut stream, _) = accept_with_timeout(&listener);
                let mut request = Vec::new();
                let mut byte = [0; 1];
                while stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                    if request.ends_with(&[13, 10, 13, 10]) {
                        break;
                    }
                }
                let line = String::from_utf8_lossy(&request)
                    .lines()
                    .next()
                    .unwrap()
                    .to_owned();
                seen.lock().unwrap().push(line.clone());
                let (status, body) = if line.starts_with("GET /v1/models ") {
                    (
                        200,
                        r#"{"data":[{"id":"idle","status":{"value":"loaded","args":["--ctx-size","4096"]}}]}"#,
                    )
                } else if line.starts_with("GET /props?model=idle&autoload=false ") {
                    (
                        200,
                        r#"{"model_alias":"idle.gguf","default_generation_settings":{"n_ctx":4096}}"#,
                    )
                } else if line.starts_with("GET /metrics?model=idle&autoload=false ") {
                    let poll = seen
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|row| row.starts_with("GET /metrics"))
                        .count();
                    match poll {
                        1 => (200, "llamacpp:requests_processing 0"),
                        2 => (503, ""),
                        _ => (200, "llamacpp:tokens_predicted_total 10"),
                    }
                } else {
                    panic!("unexpected idle router request: {line}");
                };
                let crlf = String::from_utf8(vec![13, 10]).unwrap();
                let response = format!(
                    "HTTP/1.1 {status} Result{crlf}Content-Length: {}{crlf}Connection: close{crlf}{crlf}{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let server = || Server {
            name: "idle".into(),
            url: format!("http://{address}"),
            runs_on: "cpu".into(),
            model: Some("idle".into()),
        };
        assert_eq!(inspect(server())["writing"], serde_json::json!([]));
        assert!(inspect(server())["writing"].is_null());
        assert!(inspect(server())["writing"].is_null());
        thread.join().unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|line| line.starts_with("GET /slots"))
                .count(),
            0
        );
        assert_eq!(
            requests
                .iter()
                .filter(|line| line.starts_with("GET /metrics"))
                .count(),
            3
        );
    }

    #[test]
    fn router_only_probes_loaded_models_across_repeated_snapshots() {
        use std::sync::{Arc, Mutex};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let thread = std::thread::spawn(move || {
            for _ in 0..12 {
                let (mut stream, _) = accept_with_timeout(&listener);
                let mut request = Vec::new();
                let mut byte = [0; 1];
                while stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let line = String::from_utf8_lossy(&request)
                    .lines()
                    .next()
                    .unwrap()
                    .to_owned();
                seen.lock().unwrap().push(line.clone());
                let body = if line.starts_with("GET /v1/models ") {
                    r#"{"data":[{"id":"fast/router:one","status":{"value":"loaded","args":["--ctx-size","32768"],"preset":"/synthetic/private/preset.yaml"}},{"id":"sleeping","status":{"value":"sleeping","args":["--ctx-size","16384","--model","/synthetic/private/model.gguf"],"preset":"/synthetic/private/preset.yaml"}},{"id":"unloaded","status":{"value":"unloaded","args":["--ctx-size=8192"],"preset":"/synthetic/private/preset.yaml"}}]}"#
                } else if line.starts_with("GET /props?model=fast%2Frouter%3Aone&autoload=false ") {
                    r#"{"model_alias":"fast.gguf","default_generation_settings":{"n_ctx":32768}}"#
                } else if line.starts_with("GET /metrics?model=fast%2Frouter%3Aone&autoload=false ")
                {
                    "llamacpp:tokens_predicted_total 600\nllamacpp:tokens_predicted_seconds_total 20\nllamacpp:prompt_tokens_total 400\nllamacpp:prompt_seconds_total 40\nllamacpp:requests_processing 1\n"
                } else if line.starts_with("GET /slots?model=fast%2Frouter%3Aone&autoload=false ") {
                    r#"[{"is_processing":true,"id_task":5,"next_token":{"n_decoded":12,"content":"private fixture"}}]"#
                } else {
                    panic!("unexpected router request: {line}");
                };
                if line.contains("/metrics?") || line.contains("/slots?") {
                    stream
                        .write_all(&chunked_response(body.as_bytes()))
                        .unwrap();
                } else {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).unwrap();
                }
            }
        });
        let server = |name: &str, model: &str| Server {
            name: name.into(),
            url: format!("http://{address}"),
            runs_on: "gpu".into(),
            model: Some(model.into()),
        };
        for _ in 0..2 {
            let loaded = inspect(server("fast", "fast/router:one"));
            let sleeping = inspect(server("sleeping", "sleeping"));
            let unloaded = inspect(server("unloaded", "unloaded"));
            assert_eq!(loaded["state"], "running");
            assert_eq!(loaded["model"], "fast.gguf");
            assert_eq!(loaded["context"], 32768);
            assert_eq!(
                loaded["writing"],
                serde_json::json!([{"task":5,"tokens":12}])
            );
            assert_eq!(loaded["writing_average"], 30.0);
            assert_eq!(sleeping["state"], "sleeping");
            assert_eq!(sleeping["context"], 16384);
            assert_eq!(sleeping["writing"], serde_json::json!([]));
            assert_eq!(unloaded["state"], "not loaded");
            assert_eq!(unloaded["context"], 8192);
            assert_eq!(unloaded["writing"], serde_json::json!([]));
            for row in [&loaded, &sleeping, &unloaded] {
                assert!(!row.to_string().contains("--ctx-size"));
                assert!(!row.to_string().contains("preset"));
                assert!(!row.to_string().contains("/synthetic/private"));
            }
        }
        thread.join().unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|line| line.starts_with("GET /v1/models "))
                .count(),
            6
        );
        assert_eq!(
            requests
                .iter()
                .filter(
                    |line| line.starts_with("GET /props?model=fast%2Frouter%3Aone&autoload=false ")
                )
                .count(),
            2
        );
        assert_eq!(
            requests
                .iter()
                .filter(|line| line
                    .starts_with("GET /metrics?model=fast%2Frouter%3Aone&autoload=false "))
                .count(),
            2
        );
        assert_eq!(
            requests
                .iter()
                .filter(
                    |line| line.starts_with("GET /slots?model=fast%2Frouter%3Aone&autoload=false ")
                )
                .count(),
            2
        );
        assert!(requests
            .iter()
            .all(|line| !line.contains("model=sleeping") && !line.contains("model=unloaded")));
    }

    #[test]
    fn metrics_endpoints_missing_are_unknown() {
        let metrics = parse_metrics(b"other_metric 1\\n");
        assert_eq!(metrics.writing_average, None);
        assert_eq!(metrics.reading_speed, None);
        assert_eq!(metrics.tokens_written, None);
    }

    #[test]
    fn zero_or_missing_total_seconds_make_average_unknown() {
        assert_eq!(
            parse_metrics(
                b"llamacpp:tokens_predicted_total 90\nllamacpp:tokens_predicted_seconds_total 0\n"
            )
            .writing_average,
            None
        );
        assert_eq!(
            parse_metrics(b"llamacpp:tokens_predicted_total 90\n").writing_average,
            None
        );
    }

    #[test]
    fn slots_keep_only_active_task_counts_for_array_and_object_tokens() {
        let slots = parse_slots(
            br#"[{"is_processing":true,"id_task":7,"next_token":[{"n_decoded":12,"content":"private prompt"}]},{"is_processing":true,"id_task":8,"next_token":{"n_decoded":4,"content":"private answer"}},{"is_processing":false,"id_task":9,"next_token":[{"n_decoded":99}]}]"#,
        )
        .unwrap();
        assert_eq!(
            slots,
            vec![
                serde_json::json!({"task":7,"tokens":12}),
                serde_json::json!({"task":8,"tokens":4})
            ]
        );
    }
    #[test]
    fn reads_basalt_metrics_and_slots() {
        let metrics = parse_metrics(
            br#"basalt_requests_running{model_name="main"} 1
basalt_prompt_tokens_total{model_name="main"} 900
basalt_prefix_cache_hit_tokens_total{model_name="main"} 400
basalt_generation_tokens_total{model_name="main"} 600
basalt_prompt_seconds_total{model_name="main"} 0.5
basalt_decode_seconds_total{model_name="main"} 3
"#,
        );
        assert_eq!(metrics.requests_processing, Some(1));
        assert_eq!(metrics.reading_speed, Some(1000.0));
        assert_eq!(metrics.writing_average, Some(200.0));
        assert_eq!(metrics.tokens_written, Some(600));
        assert_eq!(
            parse_slots(
                br#"[{"is_processing":true,"generated":592,"started":1798642094.5,"tok_s":191.3},{"is_processing":false,"generated":0,"started":null}]"#
            ),
            Some(vec![
                serde_json::json!({"task":1798642094500u64,"tokens":592})
            ])
        );
    }

    #[test]
    fn parses_llama_metrics_and_missing_system_files_are_unknown() {
        let metrics = parse_metrics(
            b"llamacpp:tokens_predicted_total 90
llamacpp:tokens_predicted_seconds_total 4
llamacpp:prompt_tokens_total 50
llamacpp:prompt_seconds_total 10
llamacpp:requests_processing 1
",
        );
        assert_eq!(metrics.writing_average, Some(22.5));
        assert_eq!(metrics.reading_speed, Some(5.0));
        assert_eq!(metrics.tokens_written, Some(90));
        let root = std::env::temp_dir().join(format!("storm-local-ai-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sys/class/drm")).unwrap();
        fs::create_dir_all(root.join("proc")).unwrap();
        let value = computer(&root.join("sys"), &root.join("proc"));
        assert!(value["graphics_memory_used"].is_null());
        assert!(value["graphics_memory_total"].is_null());
        assert!(value["graphics_busy_percent"].is_null());
        assert!(value["memory"]["total"].is_null());
        assert!(value["cpu"].is_null());
        let _ = fs::remove_dir_all(root);
    }
}
