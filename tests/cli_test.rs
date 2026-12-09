#[path = "support/mock_webhook.rs"]
mod support;

use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn fake_home() -> &'static Path {
    static HOME: OnceLock<std::path::PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("lark-alert-home-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
}

fn invoke<S: AsRef<str>>(args: &[S]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_lark-alert"))
        .args(args.iter().map(AsRef::as_ref))
        .env_remove("LARK_ALERT_CONFIG")
        .env("HOME", fake_home())
        .output()
        .expect("run lark-alert");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn output_json(run: &Run) -> Value {
    serde_json::from_str(run.stdout.trim())
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", run.stdout))
}

#[test]
fn text_posts_contract_body_and_reports_http_mode() {
    let server = support::spawn(|_| support::api_ok(None));
    let run = invoke(&[
        "--endpoint",
        &server.url,
        "--json",
        "text",
        "m1 smoke",
        "--service",
        "lark_alert",
        "--node",
        "dev",
        "--level",
        "info",
    ]);

    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["ok"], true);
    assert_eq!(json["mode"], "http");
    assert_eq!(json["template"], "text");
    assert_eq!(json["request_id"], "srv-1");

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/text");
    let request_id = requests[0]
        .header("x-request-id")
        .expect("request id header");
    assert_eq!(request_id.len(), 32);

    let body = requests[0].json();
    assert_eq!(body["text"], "m1 smoke");
    assert_eq!(body["service"], "lark_alert");
    assert_eq!(body["node"], "dev");
    assert_eq!(body["level"], "info");
}

#[test]
fn card_posts_request_for_every_template() {
    for (template, title) in [
        ("alert", "Alert"),
        ("simple", "Simple"),
        ("report", "Report"),
    ] {
        let server = support::spawn(|_| support::api_ok(None));
        let run = invoke(&[
            "--endpoint",
            &server.url,
            "--json",
            "card",
            "--template",
            template,
            "--service",
            "market_data",
            "--node",
            "leaf",
            "--level",
            "error",
            "--title",
            title,
            "--markdown",
            "**hello**",
            "--field",
            "host=10.0.0.1",
            "--mention",
            "ou_abc123",
        ]);

        assert_eq!(run.code, 0, "template={template} stderr={}", run.stderr);
        let json = output_json(&run);
        assert_eq!(json["mode"], "http");
        assert_eq!(json["template"], template);

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, "/v1/card");
        let body = requests[0].json();
        assert_eq!(body["template"], template);
        assert_eq!(body["fields"]["title"], title);
        assert_eq!(body["fields"]["level"], "error");
        assert_eq!(body["fields"]["fields"][0]["label"], "host");
        assert_eq!(body["fields"]["fields"][0]["wide"], false);
        assert_eq!(body["fields"]["mention"][0], "ou_abc123");
    }
}

#[test]
fn direct_send_uses_webhook_and_never_echoes_secrets() {
    let hook = support::spawn(|_| support::feishu_ok());
    let config = support::TempConfig::new(&support::webhook_config(
        &hook.url,
        "TEST_SECRET_DO_NOT_LOG",
    ));

    let run = invoke(&[
        "--config",
        config.path().to_str().unwrap(),
        "--direct",
        "--json",
        "card",
        "--template",
        "alert",
        "--service",
        "market_data",
        "--node",
        "leaf",
        "--level",
        "error",
        "--title",
        "M1 smoke",
        "--markdown",
        "**hello**",
        "--field",
        "host=localhost",
    ]);

    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["ok"], true);
    assert_eq!(json["mode"], "direct");
    assert_eq!(json["template"], "alert");

    let requests = hook.requests();
    assert_eq!(requests.len(), 1);
    let body = requests[0].json();
    assert_eq!(body["msg_type"], "interactive");
    assert_eq!(body["card"]["header"]["template"], "red");
    assert!(body["sign"].is_string(), "secret must produce a signature");
    assert!(body["timestamp"].is_string());

    for output in [&run.stdout, &run.stderr] {
        assert!(!output.contains("TEST_SECRET_DO_NOT_LOG"));
        assert!(!output.contains(&hook.url));
    }
}

#[test]
fn unreachable_service_falls_back_to_direct() {
    let hook = support::spawn(|_| support::feishu_ok());
    let config = support::TempConfig::new(&support::webhook_config(
        &hook.url,
        "TEST_SECRET_DO_NOT_LOG",
    ));
    let endpoint = support::closed_endpoint();

    let run = invoke(&[
        "--endpoint",
        &endpoint,
        "--config",
        config.path().to_str().unwrap(),
        "--json",
        "text",
        "fallback smoke",
    ]);

    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    assert!(
        run.stderr.lines().any(|line| line == "fallback=direct"),
        "stderr={}",
        run.stderr
    );
    let json = output_json(&run);
    assert_eq!(json["mode"], "direct");
    assert_eq!(json["template"], "text");

    let requests = hook.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].json()["msg_type"], "text");
    assert_eq!(requests[0].json()["content"]["text"], "fallback smoke");
}

#[test]
fn no_fallback_turns_an_unreachable_service_into_exit_6() {
    let hook = support::spawn(|_| support::feishu_ok());
    let config = support::TempConfig::new(&support::webhook_config(&hook.url, ""));
    let endpoint = support::closed_endpoint();

    let run = invoke(&[
        "--endpoint",
        &endpoint,
        "--config",
        config.path().to_str().unwrap(),
        "--no-fallback",
        "--json",
        "text",
        "no fallback",
    ]);

    assert_eq!(run.code, 6, "stderr={}", run.stderr);
    assert_eq!(hook.hits(), 0);
    assert!(!run.stderr.contains("fallback=direct"));
    let json = output_json(&run);
    assert_eq!(json["ok"], false);
    assert_eq!(json["code"], "unavailable");
}

#[test]
fn direct_flag_skips_http_even_with_a_closed_endpoint() {
    let hook = support::spawn(|_| support::feishu_ok());
    let config = support::TempConfig::new(&support::webhook_config(&hook.url, ""));
    let endpoint = support::closed_endpoint();

    let run = invoke(&[
        "--endpoint",
        &endpoint,
        "--config",
        config.path().to_str().unwrap(),
        "--direct",
        "--json",
        "text",
        "direct smoke",
    ]);

    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    assert_eq!(output_json(&run)["mode"], "direct");
    assert_eq!(hook.hits(), 1);
}

#[test]
fn rate_limit_without_fallback_exits_5() {
    let server = support::spawn(|_| {
        (
            429,
            r#"{"ok":false,"request_id":"srv-1","error":{"code":"rate_limited","message":"slow down"}}"#
                .to_string(),
        )
    });

    let run = invoke(&["--endpoint", &server.url, "--json", "text", "too fast"]);

    assert_eq!(run.code, 5, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["ok"], false);
    assert_eq!(json["code"], "rate_limited");
}

#[test]
fn service_5xx_falls_back_to_direct() {
    let hook = support::spawn(|_| support::feishu_ok());
    let config = support::TempConfig::new(&support::webhook_config(&hook.url, ""));
    let server = support::spawn(|_| {
        (
            502,
            r#"{"ok":false,"request_id":"srv-1","error":{"code":"upstream_error","message":"feishu 500"}}"#
                .to_string(),
        )
    });

    let run = invoke(&[
        "--endpoint",
        &server.url,
        "--config",
        config.path().to_str().unwrap(),
        "--json",
        "text",
        "fallback on 5xx",
    ]);

    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    assert!(run.stderr.lines().any(|line| line == "fallback=direct"));
    assert_eq!(output_json(&run)["mode"], "direct");
    assert_eq!(hook.hits(), 1);
}

#[test]
fn stopped_service_exits_7_and_does_not_fall_back() {
    let hook = support::spawn(|_| support::feishu_ok());
    let config = support::TempConfig::new(&support::webhook_config(&hook.url, ""));
    let server = support::spawn(|_| {
        (
            503,
            r#"{"ok":false,"request_id":"srv-1","error":{"code":"stopped","message":"stopped by operator"}}"#
                .to_string(),
        )
    });

    let run = invoke(&[
        "--endpoint",
        &server.url,
        "--config",
        config.path().to_str().unwrap(),
        "--json",
        "text",
        "stopped",
    ]);

    assert_eq!(run.code, 7, "stderr={}", run.stderr);
    assert_eq!(hook.hits(), 0);
    assert!(!run.stderr.contains("fallback=direct"));
}

#[test]
fn validation_errors_exit_3_with_the_field_name() {
    let run = invoke(&[
        "card",
        "--template",
        "report",
        "--markdown",
        "body only",
        "--service",
        "svc",
        "--node",
        "leaf",
    ]);
    assert_eq!(run.code, 3, "stderr={}", run.stderr);
    assert!(run.stderr.contains("fields.title"), "stderr={}", run.stderr);

    let run = invoke(&["text", ""]);
    assert_eq!(run.code, 3, "stderr={}", run.stderr);
    assert!(run.stderr.contains("text"), "stderr={}", run.stderr);
}

#[test]
fn usage_errors_exit_2() {
    let run = invoke::<&str>(&[]);
    assert_eq!(run.code, 2, "stderr={}", run.stderr);

    let run = invoke(&["card", "--template", "nope", "--markdown", "x"]);
    assert_eq!(run.code, 2, "stderr={}", run.stderr);
}

#[test]
fn health_reports_ok_and_unreachable() {
    let server = support::spawn(|request| {
        assert_eq!(request.path, "/healthz");
        (
            200,
            r#"{"ok":true,"version":"0.3.0","uptime_s":1,"stopped":false,"config":{"loaded_at":"2026-12-09T09:00:00Z","reload_ok":true},"queue":{"in_flight":0,"depth":0},"counters":{"sent":0,"failed":0,"rate_limited":0,"deduplicated":0}}"#
                .to_string(),
        )
    });

    let run = invoke(&["--endpoint", &server.url, "--json", "health"]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    assert_eq!(output_json(&run)["ok"], true);

    let endpoint = support::closed_endpoint();
    let run = invoke(&["--endpoint", &endpoint, "--json", "health"]);
    assert_eq!(run.code, 6, "stderr={}", run.stderr);
}

#[test]
fn config_permissions_must_be_600_and_directory_700() {
    let hook = support::spawn(|_| support::feishu_ok());

    let loose_file =
        support::TempConfig::with_mode(&support::webhook_config(&hook.url, ""), 0o644, 0o700);
    let run = invoke(&[
        "--config",
        loose_file.path().to_str().unwrap(),
        "--direct",
        "text",
        "permission smoke",
    ]);
    assert_eq!(run.code, 2, "stderr={}", run.stderr);
    assert!(run.stderr.contains("mode 600"), "stderr={}", run.stderr);

    let loose_dir =
        support::TempConfig::with_mode(&support::webhook_config(&hook.url, ""), 0o600, 0o755);
    let run = invoke(&[
        "--config",
        loose_dir.path().to_str().unwrap(),
        "--direct",
        "text",
        "permission smoke",
    ]);
    assert_eq!(run.code, 2, "stderr={}", run.stderr);
    assert!(run.stderr.contains("mode 700"), "stderr={}", run.stderr);
}

#[test]
fn config_typos_and_insecure_lan_settings_are_rejected() {
    let typo = support::TempConfig::new(
        "webhook_url = \"http://127.0.0.1:1/hook\"\nwebhook_urll = \"oops\"\n",
    );
    let run = invoke(&[
        "--config",
        typo.path().to_str().unwrap(),
        "--direct",
        "text",
        "typo",
    ]);
    assert_eq!(run.code, 2, "stderr={}", run.stderr);
    assert!(
        run.stderr.contains("invalid config"),
        "stderr={}",
        run.stderr
    );

    let lan =
        support::TempConfig::new("webhook_url = \"http://127.0.0.1:1/hook\"\nallow_lan = true\n");
    let run = invoke(&[
        "--config",
        lan.path().to_str().unwrap(),
        "--direct",
        "text",
        "lan",
    ]);
    assert_eq!(run.code, 2, "stderr={}", run.stderr);
    assert!(run.stderr.contains("allow_lan"), "stderr={}", run.stderr);
}

#[test]
fn direct_without_a_configured_webhook_exits_6() {
    let run = invoke(&["--direct", "--json", "text", "no config"]);
    assert_eq!(run.code, 6, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["code"], "no_webhook");
}

#[test]
fn human_output_has_no_secret_or_webhook() {
    let hook = support::spawn(|_| support::feishu_ok());
    let config = support::TempConfig::new(&support::webhook_config(
        &hook.url,
        "TEST_SECRET_DO_NOT_LOG",
    ));

    let run = invoke(&[
        "--config",
        config.path().to_str().unwrap(),
        "--direct",
        "text",
        "human output",
    ]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    assert!(run.stdout.starts_with("direct "), "stdout={}", run.stdout);
    assert!(!run.stdout.contains("TEST_SECRET_DO_NOT_LOG"));
    assert!(!run.stdout.contains(&hook.url));
}
