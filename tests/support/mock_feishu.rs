//! Test helpers: a mock Feishu webhook, temp configs and a tiny blocking HTTP
//! client. No extra dependencies.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub body: String,
}

impl HttpRequest {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

pub struct MockServer {
    pub url: String,
    requests: Arc<Mutex<Vec<HttpRequest>>>,
}

impl MockServer {
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn hits(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

pub fn spawn(reply: impl Fn(&HttpRequest) -> (u16, String) + Send + Sync + 'static) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let reply = Arc::new(reply);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            if let Some(request) = read_request(&mut stream) {
                let (status, body) = reply(&request);
                seen.lock().unwrap().push(request);
                let _ = write_response(&mut stream, status, &body);
            }
        }
    });
    MockServer {
        url: format!("http://{address}"),
        requests,
    }
}

pub fn feishu_ok() -> (u16, String) {
    (200, r#"{"code":0,"msg":"success"}"#.to_string())
}

pub fn feishu_business(code: i64, msg: &str) -> (u16, String) {
    (200, format!(r#"{{"code":{code},"msg":"{msg}"}}"#))
}

pub fn feishu_http(status: u16) -> (u16, String) {
    (status, r#"{"code":1,"msg":"boom"}"#.to_string())
}

pub fn slow(ms: u64) -> (u16, String) {
    thread::sleep(Duration::from_millis(ms));
    feishu_ok()
}

fn read_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let read = stream.read(&mut buf).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..read]);
        if let Some(end) = find_header_end(&data) {
            let header = String::from_utf8_lossy(&data[..end]).into_owned();
            let content_length = header
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let total = end + 4 + content_length;
            while data.len() < total {
                let read = stream.read(&mut buf).ok()?;
                if read == 0 {
                    return None;
                }
                data.extend_from_slice(&buf[..read]);
            }
            let mut lines = header.lines();
            let request_line = lines.next().unwrap_or_default();
            let mut parts = request_line.split_whitespace();
            let method = parts.next()?.to_string();
            let path = parts.next()?.to_string();
            let body = String::from_utf8_lossy(&data[end + 4..total]).into_owned();
            return Some(HttpRequest { method, path, body });
        }
    }
}

fn find_header_end(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|window| window == b"\r\n\r\n")
}

fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A temp directory (mode 700) holding a config file (mode 600).
pub struct TempConfig {
    dir: PathBuf,
    path: PathBuf,
}

impl TempConfig {
    pub fn new(contents: &str) -> Self {
        Self::with_mode(contents, 0o600, 0o700)
    }

    pub fn build(build: impl FnOnce(&Path) -> String) -> Self {
        Self::with_mode_build(0o600, 0o700, build)
    }

    pub fn with_mode(contents: &str, file_mode: u32, dir_mode: u32) -> Self {
        Self::with_mode_build(file_mode, dir_mode, |_| contents.to_string())
    }

    fn with_mode_build(file_mode: u32, dir_mode: u32, build: impl FnOnce(&Path) -> String) -> Self {
        use std::os::unix::fs::PermissionsExt;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let suffix = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("lark-alertd-test-{}-{suffix}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(dir_mode)).unwrap();

        let contents = build(&dir);
        let path = dir.join("config.toml");
        std::fs::write(&path, contents).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(file_mode)).unwrap();

        Self { dir, path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn rewrite(&self, contents: &str) {
        std::fs::write(&self.path, contents).unwrap();
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn config_toml(webhook: &str, audit_dir: &Path, extra: &str) -> String {
    config_toml_secret(webhook, audit_dir, extra, "")
}

pub fn config_toml_secret(webhook: &str, audit_dir: &Path, extra: &str, secret: &str) -> String {
    format!(
        "bind = \"127.0.0.1:0\"\nwebhook_url = \"{webhook}\"\nsecret = \"{secret}\"\n{extra}\n[audit]\ndir = \"{}\"\n",
        audit_dir.display()
    )
}

/// Force an mtime change so the next request sees a hot-reload candidate.
pub fn touch(path: &Path) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    let when = std::time::SystemTime::now() + Duration::from_secs(1);
    let _ = file.set_modified(when);
}

pub struct HttpResponse {
    pub status: u16,
    pub body: Value,
    pub request_id: Option<String>,
    pub retry_after: Option<String>,
}

pub fn get(base: &str, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
    let agent = agent();
    let mut request = agent.get(&format!("{base}{path}"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    finish(request.call())
}

pub fn post(base: &str, path: &str, body: &Value, headers: &[(&str, &str)]) -> HttpResponse {
    let agent = agent();
    let mut request = agent
        .post(&format!("{base}{path}"))
        .header("Content-Type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    finish(request.send_json(body))
}

fn agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build();
    ureq::Agent::new_with_config(config)
}

fn finish(result: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> HttpResponse {
    match result {
        Ok(response) => {
            let status = response.status().as_u16();
            let request_id = response
                .headers()
                .get("x-request-id")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response
                .into_body()
                .read_to_string()
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(Value::Null);
            HttpResponse {
                status,
                body,
                request_id,
                retry_after,
            }
        }
        Err(_) => HttpResponse {
            status: 0,
            body: Value::Null,
            request_id: None,
            retry_after: None,
        },
    }
}
