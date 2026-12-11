#![cfg(feature = "service")]

#[path = "support/mock_feishu.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use lark_alert::config::Config;
use lark_alert::service::{self, RunningServer};

async fn start_with(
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
    let loaded = Config::load(temp.path()).unwrap();
    let server = service::start(loaded).await.unwrap();
    let base = format!("http://{}", server.addr());
    (mock, temp, server, base)
}

async fn start(
    extra: &str,
    reply: impl Fn(&support::HttpRequest) -> (u16, String) + Send + Sync + 'static,
) -> (
    support::MockServer,
    support::TempConfig,
    RunningServer,
    String,
) {
    start_with(extra, reply).await
}

fn text_body(text: &str) -> Value {
    json!({"text": text})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn healthz_reports_runtime_state_and_request_id() {
    let (_mock, _temp, _server, base) = start("", |_| support::feishu_ok()).await;

    let response = support::get(&base, "/healthz", &[]);
    assert_eq!(response.status, 200);
    assert_eq!(response.body["ok"], true);
    assert_eq!(response.body["version"], "0.3.0");
    assert_eq!(response.body["stopped"], false);
    assert_eq!(response.body["config"]["reload_ok"], true);
    assert!(response.body["counters"]["sent"].is_number());
    let request_id = response.request_id.expect("x-request-id");
    assert_eq!(request_id.len(), 32);
    assert!(request_id.chars().all(|c| c.is_ascii_hexdigit()));

    let response = support::get(&base, "/healthz", &[("x-request-id", "fixed-id")]);
    assert_eq!(response.request_id.as_deref(), Some("fixed-id"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn text_and_card_are_rendered_and_sent() {
    let (mock, _temp, _server, base) = start("", |_| support::feishu_ok()).await;

    let response = support::post(
        &base,
        "/v1/text",
        &json!({"text": "m2 smoke", "service": "lark_alert", "node": "dev", "level": "info"}),
        &[],
    );
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(response.body["ok"], true);
    assert_eq!(response.body["template"], "text");

    let response = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "alert",
            "fields": {
                "service": "market_data",
                "node": "leaf",
                "markdown": "**boom**",
                "level": "error"
            }
        }),
        &[],
    );
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(response.body["template"], "alert");

    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].json()["msg_type"], "text");
    assert_eq!(requests[1].json()["card"]["header"]["template"], "red");

    let health = support::get(&base, "/healthz", &[]);
    assert_eq!(health.body["queue"]["depth"], 0, "depth must not underflow");
    assert_eq!(health.body["queue"]["in_flight"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unknown_paths_and_methods_return_json_errors() {
    let (_mock, _temp, _server, base) = start("", |_| support::feishu_ok()).await;

    let response = support::get(&base, "/nope", &[]);
    assert_eq!(response.status, 404);
    assert_eq!(response.body["error"]["code"], "not_found");
    assert!(response.request_id.is_some());

    let response = support::get(&base, "/v1/card", &[]);
    assert_eq!(response.status, 405);
    assert_eq!(response.body["error"]["code"], "method_not_allowed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_body_and_unknown_fields_are_rejected() {
    let (_mock, _temp, _server, base) = start("", |_| support::feishu_ok()).await;

    let response = support::post(&base, "/v1/text", &json!({"text": "x".repeat(70_000)}), &[]);
    assert_eq!(response.status, 413);
    assert_eq!(response.body["error"]["code"], "payload_too_large");

    let response = support::post(&base, "/v1/text", &json!({"text": "hi", "typo": 1}), &[]);
    assert_eq!(response.status, 400);
    assert_eq!(response.body["error"]["code"], "invalid_request");
    assert_eq!(response.body["error"]["field"], "typo");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn require_token_applies_to_loopback() {
    let extra = "require_token = true\ntokens = [{ name = \"leaf\", value = \"tok\" }]\n";
    let (_mock, _temp, _server, base) = start(extra, |_| support::feishu_ok()).await;

    let response = support::post(&base, "/v1/text", &text_body("x"), &[]);
    assert_eq!(response.status, 401);
    assert_eq!(response.body["error"]["code"], "unauthorized");

    let response = support::post(
        &base,
        "/v1/text",
        &text_body("x"),
        &[("authorization", "Bearer wrong")],
    );
    assert_eq!(response.status, 401);

    let response = support::post(
        &base,
        "/v1/text",
        &text_body("x"),
        &[("authorization", "Bearer tok")],
    );
    assert_eq!(response.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_file_blocks_sends_but_not_healthz() {
    let mock = support::spawn(|_| support::feishu_ok());
    let webhook = mock.url.clone();
    let temp = support::TempConfig::build(|dir| {
        let stop = dir.join("STOP");
        let extra = format!("stop_file = \"{}\"\n", stop.display());
        support::config_toml(&webhook, &dir.join("audit"), &extra)
    });
    let stop_path = temp.dir().join("STOP");
    std::fs::write(&stop_path, b"stop\n").unwrap();

    let server = service::start(Config::load(temp.path()).unwrap())
        .await
        .unwrap();
    let base = format!("http://{}", server.addr());

    let response = support::post(&base, "/v1/text", &text_body("stopped"), &[]);
    assert_eq!(response.status, 503);
    assert_eq!(response.body["error"]["code"], "stopped");
    assert_eq!(mock.hits(), 0);

    let response = support::get(&base, "/healthz", &[]);
    assert_eq!(response.status, 200);
    assert_eq!(response.body["stopped"], true);

    std::fs::remove_file(&stop_path).unwrap();
    let response = support::post(&base, "/v1/text", &text_body("resumed"), &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idempotency_key_deduplicates_successes_only() {
    let (mock, _temp, _server, base) = start("", |_| support::feishu_ok()).await;

    let first = support::post(
        &base,
        "/v1/text",
        &json!({"text": "once", "idempotency_key": "k1"}),
        &[],
    );
    assert_eq!(first.status, 200);
    assert_eq!(first.body["deduplicated"], false);
    let original_id = first.body["request_id"].as_str().unwrap().to_string();

    let second = support::post(
        &base,
        "/v1/text",
        &json!({"text": "once", "idempotency_key": "k1"}),
        &[],
    );
    assert_eq!(second.status, 200);
    assert_eq!(second.body["deduplicated"], true);
    assert_eq!(second.body["request_id"], original_id);
    assert_eq!(mock.hits(), 1, "deduplicated request must not reach Feishu");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_sends_are_not_cached() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let (mock, _temp, _server, base) = start("[dur]\nmax_retries = 0\n", move |_| {
        let hit = counter.fetch_add(1, Ordering::SeqCst);
        if hit == 0 {
            support::feishu_http(500)
        } else {
            support::feishu_ok()
        }
    })
    .await;

    let first = support::post(
        &base,
        "/v1/text",
        &json!({"text": "retry me", "idempotency_key": "same"}),
        &[],
    );
    assert_eq!(first.status, 502);
    assert_eq!(first.body["error"]["code"], "upstream_error");

    let second = support::post(
        &base,
        "/v1/text",
        &json!({"text": "retry me", "idempotency_key": "same"}),
        &[],
    );
    assert_eq!(second.status, 200, "body={}", second.body);
    assert_eq!(mock.hits(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_limit_returns_retry_after_and_replays_are_free() {
    let extra =
        "[rate_limit]\nper_minute = 60\nburst = 2\nglobal_per_minute = 600\nglobal_burst = 100\n";
    let (_mock, _temp, _server, base) = start(extra, |_| support::feishu_ok()).await;

    let first = support::post(
        &base,
        "/v1/text",
        &json!({"text": "one", "idempotency_key": "rate"}),
        &[],
    );
    assert_eq!(first.status, 200);

    let replay = support::post(
        &base,
        "/v1/text",
        &json!({"text": "one", "idempotency_key": "rate"}),
        &[],
    );
    assert_eq!(replay.status, 200);
    assert_eq!(replay.body["deduplicated"], true);

    // The replay must not have consumed the second burst token.
    let third = support::post(&base, "/v1/text", &text_body("two"), &[]);
    assert_eq!(third.status, 200, "body={}", third.body);

    let fourth = support::post(&base, "/v1/text", &text_body("three"), &[]);
    assert_eq!(fourth.status, 429);
    assert_eq!(fourth.body["error"]["code"], "rate_limited");
    let retry_after: u64 = fourth.retry_after.expect("retry-after").parse().unwrap();
    assert!(retry_after >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upstream_failures_map_to_contract_errors() {
    let (mock, _temp, _server, base) =
        start("[dur]\nmax_retries = 0\n", |_| support::feishu_http(500)).await;
    let response = support::post(&base, "/v1/text", &text_body("boom"), &[]);
    assert_eq!(response.status, 502);
    assert_eq!(response.body["error"]["code"], "upstream_error");
    assert_eq!(mock.hits(), 1);

    let (_mock2, _temp2, _server2, base2) = start("[dur]\nmax_retries = 0\n", |_| {
        support::feishu_business(11232, "frequency limited")
    })
    .await;
    let response = support::post(&base2, "/v1/text", &text_body("limited"), &[]);
    assert_eq!(response.status, 502);
    assert_eq!(response.body["error"]["code"], "upstream_business_error");
    assert_eq!(response.body["error"]["feishu_code"], 11232);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_upstream_hits_the_total_deadline() {
    let extra = "[dur]\ntotal_deadline_secs = 1\nrequest_timeout_secs = 5\nmax_retries = 0\n";
    let (_mock, _temp, _server, base) = start(extra, |_| support::slow(1500)).await;

    let response = support::post(&base, "/v1/text", &text_body("slow"), &[]);
    assert_eq!(response.status, 504);
    assert_eq!(response.body["error"]["code"], "upstream_timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_queue_returns_busy() {
    let extra =
        "[dur]\nmax_in_flight = 1\nqueue_depth = 1\ntotal_deadline_secs = 10\nmax_retries = 0\n";
    let (_mock, _temp, _server, base) = start(extra, |_| support::slow(800)).await;

    let first_base = base.clone();
    let first = tokio::task::spawn_blocking(move || {
        support::post(&first_base, "/v1/text", &text_body("first"), &[])
    });
    // Wait until the first job is actually in flight; sleeping a fixed amount
    // is flaky on a loaded CI machine.
    for _ in 0..40 {
        let health = support::get(&base, "/healthz", &[]);
        if health.body["queue"]["in_flight"] == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let base_a = base.clone();
    let base_b = base.clone();
    let second = tokio::task::spawn_blocking(move || {
        support::post(&base_a, "/v1/text", &text_body("second"), &[])
    });
    let third = tokio::task::spawn_blocking(move || {
        support::post(&base_b, "/v1/text", &text_body("third"), &[])
    });

    let first = first.await.unwrap();
    let second = second.await.unwrap();
    let third = third.await.unwrap();
    assert_eq!(first.status, 200, "first body={}", first.body);
    let statuses = [second.status, third.status];
    assert!(
        statuses.contains(&503),
        "one request should be busy, got {statuses:?}"
    );
    assert_eq!(statuses.iter().filter(|status| **status == 200).count(), 1);
    let busy = if second.status == 503 {
        &second
    } else {
        &third
    };
    assert_eq!(busy.body["error"]["code"], "busy");
    assert!(busy.retry_after.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn raw_card_is_disabled_by_default_and_whitelisted_when_enabled() {
    let valid = json!({
        "card": {
            "schema": "2.0",
            "header": {"template": "blue"},
            "body": {"elements": [{"tag": "div", "text": {"tag": "lark_md", "content": "hi"}}]}
        }
    });

    let (_mock, _temp, _server, base) = start("", |_| support::feishu_ok()).await;
    let response = support::post(&base, "/v1/raw-card", &valid, &[]);
    assert_eq!(response.status, 403);
    assert_eq!(response.body["error"]["code"], "forbidden");

    let (mock, _temp, _server, base) =
        start("allow_raw_card = true\n", |_| support::feishu_ok()).await;
    let response = support::post(&base, "/v1/raw-card", &valid, &[]);
    assert_eq!(response.status, 200, "body={}", response.body);
    assert_eq!(mock.hits(), 1);
    assert_eq!(mock.requests()[0].json()["msg_type"], "interactive");

    let button = json!({
        "card": {
            "schema": "2.0",
            "header": {"template": "blue"},
            "body": {"elements": [{"tag": "button"}]}
        }
    });
    let response = support::post(&base, "/v1/raw-card", &button, &[]);
    assert_eq!(response.status, 400);
    assert_eq!(response.body["error"]["code"], "raw_card_invalid");

    let link = json!({
        "card": {
            "schema": "2.0",
            "header": {"template": "blue"},
            "body": {"elements": [{"tag": "div", "text": {"tag": "lark_md", "content": "x", "href": "https://x"}}]}
        }
    });
    let response = support::post(&base, "/v1/raw-card", &link, &[]);
    assert_eq!(response.status, 400);
    assert_eq!(response.body["error"]["code"], "raw_card_invalid");

    // `note` was removed from JSON 2.0; allowing it only defers the failure to
    // Feishu's 11246 validation, so the whitelist must reject it up front.
    let note = json!({
        "card": {
            "schema": "2.0",
            "header": {"template": "blue"},
            "body": {"elements": [{"tag": "note", "elements": [{"tag": "plain_text", "content": "x"}]}]}
        }
    });
    let response = support::post(&base, "/v1/raw-card", &note, &[]);
    assert_eq!(response.status, 400, "body={}", response.body);
    assert_eq!(response.body["error"]["code"], "raw_card_invalid");
    assert!(
        response.body["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("note"),
        "error should name the rejected tag: {}",
        response.body
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn feishu_11246_is_a_business_error_and_is_not_retried() {
    // Default `[dur].max_retries` is 3. A content-validation code such as
    // 11246 can never succeed on retry, so it must reach Feishu exactly once.
    let (mock, _temp, _server, base) = start("", |_| {
        support::feishu_business(11246, "create message content fail")
    })
    .await;

    let response = support::post(
        &base,
        "/v1/card",
        &json!({
            "template": "alert",
            "fields": {
                "service": "market_data",
                "node": "leaf",
                "markdown": "**boom**",
                "level": "error"
            }
        }),
        &[],
    );
    assert_eq!(response.status, 502, "body={}", response.body);
    assert_eq!(response.body["error"]["code"], "upstream_business_error");
    assert_eq!(response.body["error"]["feishu_code"], 11246);
    assert_eq!(mock.hits(), 1, "11246 must not be retried");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_stops_accepting_connections() {
    let (_mock, _temp, server, base) = start("", |_| support::feishu_ok()).await;
    server.shutdown().await;
    let response = support::get(&base, "/healthz", &[]);
    assert_eq!(
        response.status, 0,
        "connection should be refused after shutdown"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_same_key_sends_only_once() {
    let (mock, _temp, _server, base) =
        start("[dur]\nmax_retries = 0\n", |_| support::slow(800)).await;
    let body = json!({"text": "only once", "idempotency_key": "concurrent"});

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
    assert!(busy.retry_after.is_some());
    assert_eq!(mock.hits(), 1, "the loser must not reach Feishu");

    let winner = if first.status == 200 { &first } else { &second };
    let winner_id = winner.body["request_id"].as_str().unwrap().to_string();

    // After the winner finishes, the same key replays instead of resending.
    let replay = support::post(&base, "/v1/text", &body, &[]);
    assert_eq!(replay.status, 200);
    assert_eq!(replay.body["deduplicated"], true);
    assert_eq!(replay.body["request_id"], winner_id);
    assert_eq!(mock.hits(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_identical_content_is_deduplicated() {
    let extra =
        "[dedup]\nidempotency_ttl_secs = 600\ncontent_window_secs = 2\n[dur]\nmax_retries = 0\n";
    let (mock, _temp, _server, base) = start(extra, |_| support::slow(800)).await;
    let body = json!({"text": "identical payload"});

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
    assert_eq!(
        statuses,
        [200, 503],
        "content claim must block the duplicate"
    );
    assert_eq!(mock.hits(), 1);

    let replay = support::post(&base, "/v1/text", &body, &[]);
    assert_eq!(replay.status, 200);
    assert_eq!(replay.body["deduplicated"], true);
    assert_eq!(mock.hits(), 1);
}
