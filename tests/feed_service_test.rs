#![cfg(feature = "service")]

#[path = "support/mock_feishu.rs"]
mod support;

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use lark_alert::api::now_rfc3339;
use lark_alert::config::Config;
use lark_alert::service::{self, RunningServer};

async fn start_configured<F>(
    build_extra: F,
    reply: impl Fn(&support::HttpRequest) -> (u16, String) + Send + Sync + 'static,
) -> (
    support::MockServer,
    support::TempConfig,
    RunningServer,
    String,
)
where
    F: FnOnce(&Path) -> String,
{
    let mock = support::spawn(reply);
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        let extra = build_extra(dir);
        support::config_toml(&webhook, &dir.join("audit"), &extra)
    });
    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());
    (mock, temp, server, base)
}

fn high_rate_limit() -> &'static str {
    "[rate_limit]\nper_minute = 600\nburst = 100\nglobal_per_minute = 6000\nglobal_burst = 1000\n"
}

fn feed_block(dir: &Path, enabled: bool, name: &str, retain_days: u32) -> String {
    format!(
        "{}[feed]\nenabled = {enabled}\npath = \"{}\"\nretain_days = {retain_days}\n",
        high_rate_limit(),
        dir.join(name).join("feed.jsonl").display()
    )
}

fn is_iso_ts(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[19] == b'Z'
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|&index| bytes[index].is_ascii_digit())
}

fn raw_lines(path: &Path) -> Vec<String> {
    match fs::read_to_string(path) {
        Ok(text) => text.lines().map(str::to_string).collect(),
        Err(_) => Vec::new(),
    }
}

fn feed_values(path: &Path) -> Vec<Value> {
    raw_lines(path)
        .iter()
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("bad feed line {line:?}: {error}"))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn assert_feed_line(
    raw: &str,
    level: &str,
    service: &str,
    node: &str,
    idempotency_key: Option<&str>,
    title: &str,
    summary: &str,
    expected_fingerprint: &str,
) -> Value {
    assert!(raw.len() <= 2048, "feed line is {} bytes", raw.len());
    assert!(!raw.contains('\n'), "feed line must be a single line");
    let value: Value = serde_json::from_str(raw).expect("feed line is JSON");
    assert_eq!(value["schema"], 1);
    assert_eq!(value["level"], level);
    assert_eq!(value["service"], service);
    assert_eq!(value["node"], node);
    assert_eq!(value["source"], "lark-alertd");
    assert_eq!(value["idempotency_key"], json!(idempotency_key));
    assert_eq!(value["title"], title);
    assert_eq!(value["summary"], summary);
    let ts = value["ts"].as_str().expect("ts is a string");
    assert!(
        is_iso_ts(ts),
        "ts must be UTC YYYY-MM-DDTHH:MM:SSZ, got {ts:?}"
    );
    assert_eq!(value["fingerprint"], expected_fingerprint);
    value
}

fn assert_counters(base: &str, feed_written: u64, feed_errors: u64, reload_ok: bool) {
    let health = support::get(base, "/healthz", &[]);
    assert_eq!(health.status, 200, "body={}", health.body);
    assert_eq!(
        health.body["counters"]["feed_written"],
        json!(feed_written),
        "healthz={}",
        health.body
    );
    assert_eq!(
        health.body["counters"]["feed_errors"],
        json!(feed_errors),
        "healthz={}",
        health.body
    );
    assert_eq!(health.body["config"]["reload_ok"], reload_ok);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn daemon_writes_feed_line_for_card_text_and_raw_card() {
    let (_mock, temp, _server, base) = start_configured(
        |dir| {
            format!(
                "allow_raw_card = true\n{}",
                feed_block(dir, true, "feed", 14)
            )
        },
        |_| support::feishu_ok(),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");

    let alert = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "alert",
            "idempotency_key": "card-1",
            "fields": {
                "service": "market-data",
                "node": "leaf",
                "markdown": "**boom**",
                "level": "error",
                "title": "Disk near full",
                "summary": "Use 91% on /data"
            }
        }),
        &[],
    );
    assert_eq!(alert.status, 200, "body={}", alert.body);
    assert_eq!(alert.body["ok"], true);

    let simple = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "simple",
            "fields": {"markdown": "plain body"}
        }),
        &[],
    );
    assert_eq!(simple.status, 200, "body={}", simple.body);

    let text = support::post(
        &base,
        "/v1/text",
        &json!({
            "text": "Deploy finished\nsecond line",
            "service": "deploy",
            "node": "leaf",
            "level": "warning",
            "idempotency_key": "text-1"
        }),
        &[],
    );
    assert_eq!(text.status, 200, "body={}", text.body);

    let raw = support::post(
        &base,
        "/v1/raw-card",
        &json!({
            "idempotency_key": "raw-1",
            "card": {
                "schema": "2.0",
                "header": {
                    "template": "blue",
                    "title": {"tag": "plain_text", "content": "Raw heading"},
                    "subtitle": {"tag": "plain_text", "content": "Raw subtitle"}
                },
                "body": {"elements": [{"tag": "div", "text": {"tag": "lark_md", "content": "hello"}}]}
            }
        }),
        &[],
    );
    assert_eq!(raw.status, 200, "body={}", raw.body);

    let raw_plain = support::post(
        &base,
        "/v1/raw-card",
        &json!({
            "card": {
                "schema": "2.0",
                "header": {"template": "green"},
                "body": {"elements": [{"tag": "div", "text": {"tag": "lark_md", "content": "hello"}}]}
            }
        }),
        &[],
    );
    assert_eq!(raw_plain.status, 200, "body={}", raw_plain.body);

    let lines = raw_lines(&feed_path);
    assert_eq!(
        lines.len(),
        5,
        "five successful sends must write five lines"
    );
    assert_feed_line(
        &lines[0],
        "error",
        "market-data",
        "leaf",
        Some("card-1"),
        "Disk near full",
        "Use 91% on /data",
        "14e9ac28fa7bd562",
    );
    assert_feed_line(
        &lines[1],
        "info",
        "unknown",
        "unknown",
        None,
        "simple",
        "plain body",
        "43eb26e961ce76a7",
    );
    assert_feed_line(
        &lines[2],
        "warning",
        "deploy",
        "leaf",
        Some("text-1"),
        "Deploy finished",
        "Deploy finished second line",
        "10b3da2203f206ef",
    );
    assert_feed_line(
        &lines[3],
        "info",
        "unknown",
        "unknown",
        Some("raw-1"),
        "Raw heading",
        "Raw subtitle",
        "6a20b1d213e60b22",
    );
    assert_feed_line(
        &lines[4],
        "info",
        "unknown",
        "unknown",
        None,
        "raw-card",
        "",
        "50095dc279a94a7e",
    );

    assert_counters(&base, 5, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upstream_failures_do_not_write_feed() {
    // Feishu business error 11246.
    let (mock, temp, _server, base) = start_configured(
        |dir| {
            format!(
                "[dur]\nmax_retries = 0\n{}",
                feed_block(dir, true, "feed", 14)
            )
        },
        |_| support::feishu_business(11246, "create message content fail"),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let response = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "alert",
            "fields": {
                "service": "market-data",
                "node": "leaf",
                "markdown": "**boom**",
                "level": "error"
            }
        }),
        &[],
    );
    assert_eq!(response.status, 502, "body={}", response.body);
    assert_eq!(mock.hits(), 1);
    assert!(
        !feed_path.exists(),
        "11246 failure must not create feed file"
    );
    assert_counters(&base, 0, 0, true);

    // Feishu HTTP 500.
    let (_mock, temp, _server, base) = start_configured(
        |dir| {
            format!(
                "[dur]\nmax_retries = 0\n{}",
                feed_block(dir, true, "feed", 14)
            )
        },
        |_| support::feishu_http(500),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let response = support::post(
        &base,
        "/v1/text",
        &json!({"text": "boom", "service": "svc", "node": "leaf", "level": "error"}),
        &[],
    );
    assert_eq!(response.status, 502, "body={}", response.body);
    assert!(
        !feed_path.exists(),
        "upstream 500 must not create feed file"
    );
    assert_counters(&base, 0, 0, true);

    // Upstream timeout.
    let (_mock, temp, _server, base) = start_configured(
        |dir| {
            format!(
                "[dur]\ntotal_deadline_secs = 1\nrequest_timeout_secs = 5\nmax_retries = 0\n{}",
                feed_block(dir, true, "feed", 14)
            )
        },
        |_| support::slow(1500),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let response = support::post(&base, "/v1/text", &json!({"text": "slow"}), &[]);
    assert_eq!(response.status, 504, "body={}", response.body);
    assert_eq!(response.body["error"]["code"], "upstream_timeout");
    assert!(
        !feed_path.exists(),
        "upstream_timeout must not create feed file"
    );
    assert_counters(&base, 0, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopped_service_does_not_write_feed() {
    let (_mock, temp, _server, base) = start_configured(
        |dir| {
            let stop = dir.join("STOP");
            fs::write(&stop, b"stop\n").unwrap();
            format!(
                "stop_file = \"{}\"\n{}",
                stop.display(),
                feed_block(dir, true, "feed", 14)
            )
        },
        |_| support::feishu_ok(),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let response = support::post(&base, "/v1/text", &json!({"text": "stopped"}), &[]);
    assert_eq!(response.status, 503, "body={}", response.body);
    assert_eq!(response.body["error"]["code"], "stopped");
    assert!(!feed_path.exists(), "stopped request must not write feed");
    assert_counters(&base, 0, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_limited_request_does_not_add_feed_line() {
    let (_mock, temp, _server, base) = start_configured(
        |dir| {
            format!(
                "[rate_limit]\nper_minute = 60\nburst = 1\nglobal_per_minute = 600\nglobal_burst = 100\n[feed]\nenabled = true\npath = \"{}\"\nretain_days = 14\n",
                dir.join("feed").join("feed.jsonl").display()
            )
        },
        |_| support::feishu_ok(),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");

    let first = support::post(&base, "/v1/text", &json!({"text": "one"}), &[]);
    assert_eq!(first.status, 200, "body={}", first.body);
    let second = support::post(&base, "/v1/text", &json!({"text": "two"}), &[]);
    assert_eq!(second.status, 429, "body={}", second.body);
    assert_eq!(second.body["error"]["code"], "rate_limited");
    assert_eq!(raw_lines(&feed_path).len(), 1);
    assert_counters(&base, 1, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_request_does_not_write_feed() {
    let (_mock, temp, _server, base) = start_configured(
        |dir| feed_block(dir, true, "feed", 14),
        |_| support::feishu_ok(),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let response = support::post(&base, "/v1/text", &json!({"text": "hi", "typo": 1}), &[]);
    assert_eq!(response.status, 400, "body={}", response.body);
    assert_eq!(response.body["error"]["code"], "invalid_request");
    assert!(!feed_path.exists(), "invalid request must not write feed");
    assert_counters(&base, 0, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idempotency_replay_does_not_add_feed_line() {
    let (mock, temp, _server, base) = start_configured(
        |dir| feed_block(dir, true, "feed", 14),
        |_| support::feishu_ok(),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let body = json!({"text": "once", "idempotency_key": "k1"});

    let first = support::post(&base, "/v1/text", &body, &[]);
    assert_eq!(first.status, 200, "body={}", first.body);
    assert_eq!(first.body["deduplicated"], false);
    let second = support::post(&base, "/v1/text", &body, &[]);
    assert_eq!(second.status, 200, "body={}", second.body);
    assert_eq!(second.body["deduplicated"], true);
    assert_eq!(mock.hits(), 1);
    assert_eq!(raw_lines(&feed_path).len(), 1);
    assert_counters(&base, 1, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_request_does_not_write_feed() {
    let (mock, temp, _server, base) = start_configured(
        |dir| {
            format!(
                "[dur]\nmax_retries = 0\n{}",
                feed_block(dir, true, "feed", 14)
            )
        },
        |_| support::slow(800),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let body = json!({"text": "only once", "idempotency_key": "busy-key"});

    let first_base = base.clone();
    let first_body = body.clone();
    let first = tokio::task::spawn_blocking(move || {
        support::post(&first_base, "/v1/text", &first_body, &[])
    });
    let second_base = base.clone();
    let second_body = body.clone();
    let second = tokio::task::spawn_blocking(move || {
        support::post(&second_base, "/v1/text", &second_body, &[])
    });

    let first = first.await.unwrap();
    let second = second.await.unwrap();
    let mut statuses = [first.status, second.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 503], "exactly one send may win");
    let busy = if first.status == 503 { &first } else { &second };
    assert_eq!(busy.body["error"]["code"], "busy");
    assert_eq!(mock.hits(), 1);
    assert_eq!(raw_lines(&feed_path).len(), 1);
    assert_counters(&base, 1, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn feed_disabled_by_default_does_not_touch_filesystem() {
    let (_mock, temp, _server, base) =
        start_configured(|_| String::new(), |_| support::feishu_ok()).await;
    let response = support::post(&base, "/v1/text", &json!({"text": "no feed"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert!(!temp.dir().join("feed").exists());
    assert!(!temp.dir().join("feed.jsonl").exists());
    assert_counters(&base, 0, 0, true);

    let (_mock, temp, _server, base) = start_configured(
        |dir| {
            format!(
                "[feed]\nenabled = false\npath = \"{}\"\n",
                dir.join("feed").join("feed.jsonl").display()
            )
        },
        |_| support::feishu_ok(),
    )
    .await;
    let response = support::post(&base, "/v1/text", &json!({"text": "disabled"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert!(!temp.dir().join("feed").exists());
    assert!(!temp.dir().join("feed").join("feed.jsonl").exists());
    assert_counters(&base, 0, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn feed_line_redacts_secrets_and_stays_within_limit() {
    let (_mock, temp, _server, base) = start_configured(
        |dir| feed_block(dir, true, "feed", 14),
        |_| support::feishu_ok(),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");
    let jwt =
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
    let hex40 = "0123456789abcdef0123456789abcdef01234567";

    let response = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "alert",
            "fields": {
                "service": "trade-system",
                "node": "leaf",
                "level": "error",
                "markdown": "**boom**",
                "title": "Deploy failed https://open.feishu.cn/open-apis/bot/v2/hook/CANARY-HOOK-999 token=CANARY-TOKEN-999",
                "summary": format!(
                    "Authorization: Bearer CANARY-BEARER-999 api_key=CANARY-APIKEY-999 jwt {jwt} sha {hex40}"
                )
            }
        }),
        &[],
    );
    assert_eq!(response.status, 200, "body={}", response.body);

    let lines = raw_lines(&feed_path);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert!(line.len() <= 2048, "feed line is {} bytes", line.len());
    for leaked in ["CANARY", "open.feishu.cn", "eyJ", "SflKx", hex40] {
        assert!(!line.contains(leaked), "feed line leaked {leaked}: {line}");
    }
    assert!(line.contains("<redacted>"), "line={line}");
    let value = assert_feed_line(
        line,
        "error",
        "trade-system",
        "leaf",
        None,
        "Deploy failed <redacted> token=<redacted>",
        "Authorization=<redacted> api_key=<redacted> jwt <redacted> sha <redacted>",
        "e1cacd08729f1b8f",
    );
    assert_eq!(value["schema"], 1);
    assert_counters(&base, 1, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_card_fields_are_truncated_to_contract_limits() {
    let (_mock, temp, _server, base) = start_configured(
        |dir| feed_block(dir, true, "feed", 14),
        |_| support::feishu_ok(),
    )
    .await;
    let feed_path = temp.dir().join("feed").join("feed.jsonl");

    let response = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "alert",
            "fields": {
                "service": "trade-system",
                "node": "leaf",
                "level": "info",
                "markdown": "**boom**",
                "title": "x".repeat(250),
                "summary": "y".repeat(900)
            }
        }),
        &[],
    );
    assert_eq!(response.status, 200, "body={}", response.body);

    let values = feed_values(&feed_path);
    assert_eq!(values.len(), 1);
    let value = &values[0];
    assert_eq!(value["title"].as_str().unwrap().chars().count(), 200);
    assert_eq!(value["summary"].as_str().unwrap().chars().count(), 500);
    assert_eq!(value["fingerprint"], "7951c162d63f5628");
    assert!(raw_lines(&feed_path)[0].len() <= 2048);
    assert_counters(&base, 1, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn feed_write_failure_does_not_block_send() {
    let (_mock, _temp, _server, base) = start_configured(
        |dir| {
            let path = dir.join("feed_target");
            fs::create_dir_all(&path).unwrap();
            format!(
                "{}[feed]\nenabled = true\npath = \"{}\"\n",
                high_rate_limit(),
                path.display()
            )
        },
        |_| support::feishu_ok(),
    )
    .await;

    let first = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "alert",
            "fields": {
                "service": "trade-system",
                "node": "leaf",
                "level": "error",
                "markdown": "**boom**",
                "title": "still sent",
                "summary": "feed fails"
            }
        }),
        &[],
    );
    assert_eq!(first.status, 200, "body={}", first.body);
    assert_eq!(first.body["ok"], true);
    assert_eq!(first.body["template"], "alert");
    assert_counters(&base, 0, 1, true);

    let second = support::post(&base, "/v1/text", &json!({"text": "still works"}), &[]);
    assert_eq!(second.status, 200, "body={}", second.body);
    assert_eq!(second.body["ok"], true);
    assert_counters(&base, 0, 2, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn feed_file_and_directory_permissions_are_restrictive() {
    let (_mock, temp, _server, base) = start_configured(
        |dir| feed_block(dir, true, "feed", 14),
        |_| support::feishu_ok(),
    )
    .await;
    let feed_dir = temp.dir().join("feed");
    let feed_path = feed_dir.join("feed.jsonl");
    let response = support::post(&base, "/v1/text", &json!({"text": "perms"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert!(feed_path.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = fs::metadata(&feed_dir).unwrap().permissions().mode() & 0o777;
        let file_mode = fs::metadata(&feed_path).unwrap().permissions().mode() & 0o777;
        let lock_mode = fs::metadata(feed_dir.join("feed.jsonl.lock"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "feed directory must be 700");
        assert_eq!(file_mode, 0o600, "feed file must be 600");
        assert_eq!(lock_mode, 0o600, "lock file must be 600");
    }
    assert_counters(&base, 1, 0, true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hot_reload_applies_feed_path_and_keeps_old_on_invalid() {
    let mock = support::spawn(|_| support::feishu_ok());
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        let extra = feed_block(dir, false, "feed-a", 14);
        support::config_toml(&webhook, &dir.join("audit"), &extra)
    });
    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());

    let feed_a = temp.dir().join("feed-a").join("feed.jsonl");
    let feed_b = temp.dir().join("feed-b").join("feed.jsonl");
    let feed_c = temp.dir().join("feed-c").join("feed.jsonl");

    let rewrite = |extra: String| {
        let contents = support::config_toml(&webhook, &temp.dir().join("audit"), &extra);
        temp.rewrite(&contents);
        support::touch(temp.path());
    };

    // enabled=false -> no file.
    let response = support::post(&base, "/v1/text", &json!({"text": "one"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert!(!feed_a.exists(), "enabled=false must not write");
    assert_counters(&base, 0, 0, true);

    // enable feed-a.
    rewrite(feed_block(temp.dir(), true, "feed-a", 14));
    let response = support::post(&base, "/v1/text", &json!({"text": "two"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(
        raw_lines(&feed_a).len(),
        1,
        "enabled=true must write feed-a"
    );
    assert_counters(&base, 1, 0, true);

    // switch to feed-b.
    rewrite(feed_block(temp.dir(), true, "feed-b", 14));
    let response = support::post(&base, "/v1/text", &json!({"text": "three"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(raw_lines(&feed_a).len(), 1);
    assert_eq!(raw_lines(&feed_b).len(), 1, "path switch must write feed-b");
    assert_counters(&base, 2, 0, true);

    // invalid retain_days=0 keeps old feed-b.
    rewrite(feed_block(temp.dir(), true, "feed-c", 0));
    let response = support::post(&base, "/v1/text", &json!({"text": "four"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(
        raw_lines(&feed_b).len(),
        2,
        "invalid retain_days keeps old config"
    );
    assert!(!feed_c.exists());
    assert_counters(&base, 3, 0, false);

    // unknown key under [feed] also keeps old feed-b.
    rewrite(format!(
        "{}[feed]\nenabled = true\npath = \"{}\"\nretain_days = 14\nbogus = 1\n",
        high_rate_limit(),
        temp.dir().join("feed-c").join("feed.jsonl").display()
    ));
    let response = support::post(&base, "/v1/text", &json!({"text": "five"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(
        raw_lines(&feed_b).len(),
        3,
        "unknown feed key keeps old config"
    );
    assert!(!feed_c.exists());
    assert_counters(&base, 4, 0, false);

    // valid switch to feed-c recovers.
    rewrite(feed_block(temp.dir(), true, "feed-c", 14));
    let response = support::post(&base, "/v1/text", &json!({"text": "six"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(raw_lines(&feed_b).len(), 3);
    assert_eq!(
        raw_lines(&feed_c).len(),
        1,
        "recovered reload writes feed-c"
    );
    assert_counters(&base, 5, 0, true);
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = year - if month <= 2 { 1 } else { 0 };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe as i64 * 365 + yoe as i64 / 4 - yoe as i64 / 100 + doy;
    era as i64 * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 {
        (mp + 3) as u32
    } else {
        (mp - 9) as u32
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn today_ymd_offset(offset_days: i64) -> String {
    let now = now_rfc3339();
    let year: i32 = now[0..4].parse().unwrap();
    let month: u32 = now[5..7].parse().unwrap();
    let day: u32 = now[8..10].parse().unwrap();
    assert_eq!(now.as_bytes()[10], b'T', "unexpected now_rfc3339: {now}");
    let (y, m, d) = civil_from_days(days_from_civil(year, month, day) + offset_days);
    format!("{y:04}-{m:02}-{d:02}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hot_reload_retain_days_cleans_existing_archives() {
    let mock = support::spawn(|_| support::feishu_ok());
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        let extra = feed_block(dir, true, "feed", 14);
        support::config_toml(&webhook, &dir.join("audit"), &extra)
    });
    let feed_dir = temp.dir().join("feed");
    fs::create_dir_all(&feed_dir).unwrap();
    let old_20 = feed_dir.join(format!("feed-{}.jsonl", today_ymd_offset(-20)));
    let old_10 = feed_dir.join(format!("feed-{}.jsonl", today_ymd_offset(-10)));
    let recent_2 = feed_dir.join(format!("feed-{}.jsonl", today_ymd_offset(-2)));
    let unrelated = feed_dir.join("feed-notadate.jsonl");
    for path in [&old_20, &old_10, &recent_2, &unrelated] {
        fs::write(path, "archive\n").unwrap();
    }

    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());

    let response = support::post(&base, "/v1/text", &json!({"text": "retain 14"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert!(
        !old_20.exists(),
        "today-20 must be deleted at retain_days=14"
    );
    assert!(old_10.exists(), "today-10 must be kept at retain_days=14");
    assert!(recent_2.exists());
    assert!(unrelated.exists(), "unrelated files must never be deleted");
    assert_counters(&base, 1, 0, true);

    let contents = support::config_toml(
        &webhook,
        &temp.dir().join("audit"),
        &feed_block(temp.dir(), true, "feed", 5),
    );
    temp.rewrite(&contents);
    support::touch(temp.path());
    let response = support::post(&base, "/v1/text", &json!({"text": "retain 5"}), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert!(
        !old_10.exists(),
        "retain_days hot change to 5 must delete today-10"
    );
    assert!(recent_2.exists(), "today-2 must be kept at retain_days=5");
    assert!(unrelated.exists());
    assert!(feed_dir.join("feed.jsonl").exists());
    assert_counters(&base, 2, 0, true);
}
