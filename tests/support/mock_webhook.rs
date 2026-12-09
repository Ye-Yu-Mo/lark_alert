//! Minimal HTTP mock used by integration tests. No extra dependencies.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

pub struct MockServer {
    pub url: String,
    pub requests: Arc<Mutex<Vec<HttpRequest>>>,
}

impl MockServer {
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn hits(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

pub type ReplyFn = dyn Fn(&HttpRequest) -> (u16, String) + Send + Sync;

pub fn spawn(reply: impl Fn(&HttpRequest) -> (u16, String) + Send + Sync + 'static) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let reply: Arc<ReplyFn> = Arc::new(reply);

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

pub fn api_ok(template: Option<&str>) -> (u16, String) {
    let body = match template {
        Some(template) => format!(r#"{{"ok":true,"request_id":"srv-1","template":"{template}"}}"#),
        None => r#"{"ok":true,"request_id":"srv-1"}"#.to_string(),
    };
    (200, body)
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
            let headers = lines
                .filter_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    Some((key.trim().to_string(), value.trim().to_string()))
                })
                .collect();
            let body = String::from_utf8_lossy(&data[end + 4..total]).into_owned();

            return Some(HttpRequest {
                method,
                path,
                headers,
                body,
            });
        }
    }
}

fn find_header_end(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|window| window == b"\r\n\r\n")
}

fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        429 => "Too Many Requests",
        _ => "Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A temp directory (mode 700) holding a config file (mode 600 by default).
pub struct TempConfig {
    dir: PathBuf,
    pub path: PathBuf,
}

impl TempConfig {
    pub fn new(contents: &str) -> Self {
        Self::with_mode(contents, 0o600, 0o700)
    }

    pub fn with_mode(contents: &str, file_mode: u32, dir_mode: u32) -> Self {
        use std::os::unix::fs::PermissionsExt;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let suffix = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("lark-alert-test-{}-{suffix}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(dir_mode)).unwrap();

        let path = dir.join("config.toml");
        std::fs::write(&path, contents).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(file_mode)).unwrap();

        Self { dir, path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Reserve a loopback port, then release it so connecting fails fast.
pub fn closed_endpoint() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{address}")
}

pub fn webhook_config(webhook_url: &str, secret: &str) -> String {
    format!("webhook_url = \"{webhook_url}\"\nsecret = \"{secret}\"\n")
}
