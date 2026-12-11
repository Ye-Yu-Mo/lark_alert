#![cfg(feature = "service")]

#[path = "support/mock_feishu.rs"]
mod support;

use serde_json::{Value, json};

use lark_alert::api::now_rfc3339;
use lark_alert::config::Config;
use lark_alert::service::{self, RunningServer};

async fn start(
    extra: &str,
    reply: impl Fn(&support::HttpRequest) -> (u16, String) + Send + Sync + 'static,
) -> (
    support::MockServer,
    support::TempConfig,
    RunningServer,
    String,
) {
    let mock = support::spawn(reply);
    let webhook = mock.url.clone();
    let extra = extra.to_string();
    let temp = support::TempConfig::build(|dir| {
        support::config_toml(&webhook, &dir.join("audit"), &extra)
    });
    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());
    (mock, temp, server, base)
}

fn audit_lines(temp: &support::TempConfig) -> Vec<Value> {
    let dir = temp.dir().join("audit");
    let mut files: Vec<_> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.starts_with("audit-") && name.ends_with(".jsonl"))
                    .unwrap_or(false)
            })
            .collect(),
        Err(_) => return Vec::new(),
    };
    files.sort();
    let mut lines = Vec::new();
    for file in files {
        if let Ok(text) = std::fs::read_to_string(file) {
            for line in text.lines() {
                if let Ok(value) = serde_json::from_str(line) {
                    lines.push(value);
                }
            }
        }
    }
    lines
}

fn last_line(temp: &support::TempConfig) -> Value {
    audit_lines(temp).pop().expect("an audit line")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn success_is_audited_without_secrets_or_body() {
    let mock = support::spawn(|_| support::feishu_ok());
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        support::config_toml_secret(&webhook, &dir.join("audit"), "", "AUDIT_SECRET_VALUE")
    });
    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());

    let response = support::post(
        &base,
        "/v1/text",
        &json!({"text": "AUDIT_SECRET_BODY", "idempotency_key": "audit-1"}),
        &[],
    );
    assert_eq!(response.status, 200);

    let line = last_line(&temp);
    assert_eq!(line["outcome"], "sent");
    assert_eq!(line["http_status"], 200);
    assert_eq!(line["token"], "loopback");
    assert_eq!(line["endpoint"], "/v1/text");
    assert_eq!(line["template"], "text");
    assert_eq!(line["deduplicated"], false);
    assert_eq!(line["attempts"], 1);
    assert!(line["latency_ms"].as_u64().is_some());
    assert_eq!(line["content_sha256"].as_str().unwrap().len(), 64);
    assert!(line["content_bytes"].as_u64().unwrap() > 0);
    assert!(line["content"].is_null(), "content must be off by default");

    let raw = line.to_string();
    assert!(!raw.contains(&webhook));
    assert!(!raw.contains("AUDIT_SECRET_VALUE"));
    assert!(!raw.contains("AUDIT_SECRET_BODY"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn include_content_adds_the_rendered_payload() {
    let mock = support::spawn(|_| support::feishu_ok());
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        format!(
            "bind = \"127.0.0.1:0\"\nwebhook_url = \"{webhook}\"\nsecret = \"\"\n[audit]\ndir = \"{}\"\ninclude_content = true\n",
            dir.join("audit").display()
        )
    });
    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());
    let response = support::post(&base, "/v1/text", &json!({"text": "VISIBLE_BODY"}), &[]);
    assert_eq!(response.status, 200);
    assert_eq!(mock.hits(), 1);

    let line = last_line(&temp);
    let content = line["content"].as_str().expect("content logged");
    assert!(content.contains("VISIBLE_BODY"), "content={content}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dedup_and_rate_limit_events_are_audited() {
    let extra =
        "[rate_limit]\nper_minute = 60\nburst = 2\nglobal_per_minute = 600\nglobal_burst = 100\n";
    let (_mock, temp, _server, base) = start(extra, |_| support::feishu_ok()).await;

    support::post(
        &base,
        "/v1/text",
        &json!({"text": "one", "idempotency_key": "k"}),
        &[],
    );
    support::post(
        &base,
        "/v1/text",
        &json!({"text": "one", "idempotency_key": "k"}),
        &[],
    );
    let dedup = last_line(&temp);
    assert_eq!(dedup["outcome"], "deduplicated");
    assert_eq!(dedup["deduplicated"], true);
    assert_eq!(dedup["http_status"], 200);

    // Exhaust the remaining burst token and then hit the limit.
    support::post(&base, "/v1/text", &json!({"text": "two"}), &[]);
    let limited = support::post(&base, "/v1/text", &json!({"text": "three"}), &[]);
    assert_eq!(limited.status, 429);
    let line = last_line(&temp);
    assert_eq!(line["outcome"], "rate_limited");
    assert_eq!(line["http_status"], 429);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_sends_record_attempts_and_feishu_code() {
    let (_mock, temp, _server, base) = start("[dur]\nmax_retries = 0\n", |_| {
        support::feishu_business(11232, "limited")
    })
    .await;
    let response = support::post(&base, "/v1/text", &json!({"text": "x"}), &[]);
    assert_eq!(response.status, 502);

    let line = last_line(&temp);
    assert_eq!(line["outcome"], "failed");
    assert_eq!(line["http_status"], 502);
    assert_eq!(line["feishu_code"], 11232);
    assert_eq!(line["attempts"], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn feishu_11246_failure_is_audited_and_redacted() {
    let mock = support::spawn(|_| support::feishu_business(11246, "create message content fail"));
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        support::config_toml_secret(
            &webhook,
            &dir.join("audit"),
            "[dur]\nmax_retries = 3\n",
            "AUDIT_SECRET_11246",
        )
    });
    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());

    let response = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "simple",
            "fields": {
                "markdown": "AUDIT_BODY_11246",
                "title": "11246",
                "level": "error"
            }
        }),
        &[],
    );
    assert_eq!(response.status, 502, "body={}", response.body);
    assert_eq!(mock.hits(), 1, "11246 must not be retried");

    let line = last_line(&temp);
    assert_eq!(line["outcome"], "failed");
    assert_eq!(line["http_status"], 502);
    assert_eq!(line["feishu_code"], 11246);
    assert_eq!(line["attempts"], 1);

    let raw = line.to_string();
    assert!(!raw.contains(&webhook), "webhook must not be audited");
    assert!(
        !raw.contains("AUDIT_SECRET_11246"),
        "secret must not be audited"
    );
    assert!(
        !raw.contains("AUDIT_BODY_11246"),
        "body must not be audited"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_config_reload_keeps_old_values_and_is_audited() {
    let (mock, temp, _server, base) = start("", |_| support::feishu_ok()).await;
    let valid = support::config_toml(&mock.url, &temp.dir().join("audit"), "");

    let response = support::post(&base, "/v1/text", &json!({"text": "before"}), &[]);
    assert_eq!(response.status, 200);

    temp.rewrite("not = valid = toml");
    support::touch(temp.path());
    let response = support::post(&base, "/v1/text", &json!({"text": "during"}), &[]);
    assert_eq!(response.status, 200, "old config must keep working");

    let failed = audit_lines(&temp)
        .into_iter()
        .find(|line| line["outcome"] == "config_reload_failed")
        .expect("config_reload_failed audit line");
    assert!(failed["error"].as_str().unwrap().contains("invalid config"));

    let health = support::get(&base, "/healthz", &[]);
    assert_eq!(health.body["config"]["reload_ok"], false);

    temp.rewrite(&valid);
    support::touch(temp.path());
    let response = support::post(&base, "/v1/text", &json!({"text": "after"}), &[]);
    assert_eq!(response.status, 200);
    let health = support::get(&base, "/healthz", &[]);
    assert_eq!(health.body["config"]["reload_ok"], true);
    assert!(
        audit_lines(&temp)
            .iter()
            .any(|line| line["outcome"] == "config_reload")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audit_cleanup_removes_files_older_than_retention() {
    let mock = support::spawn(|_| support::feishu_ok());
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        let audit = dir.join("audit");
        std::fs::create_dir_all(&audit).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&audit, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(audit.join("audit-2000-01-01.jsonl"), b"{}\n").unwrap();
        support::config_toml(&webhook, &audit, "")
    });
    let old = temp.dir().join("audit").join("audit-2000-01-01.jsonl");
    assert!(old.exists());

    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());
    support::post(&base, "/v1/text", &json!({"text": "cleanup"}), &[]);

    assert!(!old.exists(), "old audit file should be removed");
    let today = &now_rfc3339()[..10];
    assert!(
        temp.dir()
            .join("audit")
            .join(format!("audit-{today}.jsonl"))
            .exists()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audit_write_failure_does_not_block_sending() {
    let mock = support::spawn(|_| support::feishu_ok());
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        support::config_toml(&webhook, &blocker.join("audit"), "")
    });
    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());

    let response = support::post(&base, "/v1/text", &json!({"text": "still sends"}), &[]);
    assert_eq!(response.status, 200);
    assert_eq!(mock.hits(), 1);
}
