#![cfg(feature = "cli")]

#[path = "support/mock_webhook.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use lark_alert::api::now_rfc3339;

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_with_home<S: AsRef<str>>(args: &[S], home: &Path) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_lark-alert"))
        .args(args.iter().map(AsRef::as_ref))
        .env_remove("LARK_ALERT_CONFIG")
        .env("HOME", home)
        .output()
        .expect("run lark-alert");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn fake_home() -> &'static Path {
    static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("lark-alert-feed-home-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
}

fn invoke<S: AsRef<str>>(args: &[S]) -> Run {
    run_with_home(args, fake_home())
}

fn output_json(run: &Run) -> Value {
    serde_json::from_str(run.stdout.trim())
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", run.stdout))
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

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let suffix = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "lark-alert-feed-cli-{label}-{}-{suffix}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn feed_emit_writes_line_reports_json_and_sends_no_http() {
    let endpoint = support::spawn(|_| support::feishu_ok());
    let temp = TempDir::new("basic");
    let feed_path = temp.path().join("feed.jsonl");
    let path_arg = feed_path.to_str().unwrap().to_string();

    let run = invoke(&[
        "--endpoint",
        &endpoint.url,
        "--json",
        "feed-emit",
        "--source",
        "test-src",
        "--service",
        "svc",
        "--node",
        "leaf",
        "--level",
        "error",
        "--title",
        "t",
        "--summary",
        "s",
        "--path",
        &path_arg,
    ]);

    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["ok"], true);
    assert_eq!(json["path"], path_arg.as_str());
    let ts = json["ts"].as_str().expect("ts string");
    assert!(is_iso_ts(ts), "ts={ts:?}");
    let expected = "035bb795e3a49fbb";
    assert_eq!(json["fingerprint"], expected);
    assert_eq!(endpoint.hits(), 0, "feed-emit must not call any endpoint");

    let raw = fs::read_to_string(&feed_path).unwrap();
    assert!(raw.ends_with('\n'));
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].len() <= 2048);
    let line: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(line["schema"], 1);
    assert_eq!(line["ts"], ts);
    assert_eq!(line["level"], "error");
    assert_eq!(line["service"], "svc");
    assert_eq!(line["node"], "leaf");
    assert_eq!(line["source"], "test-src");
    assert_eq!(line["idempotency_key"], Value::Null);
    assert_eq!(line["title"], "t");
    assert_eq!(line["summary"], "s");
    assert_eq!(line["fingerprint"], expected);
}

#[test]
fn feed_emit_human_output_is_single_line() {
    let temp = TempDir::new("human");
    let feed_path = temp.path().join("feed.jsonl");
    let run = invoke(&[
        "feed-emit",
        "--source",
        "test-src",
        "--title",
        "t",
        "--summary",
        "s",
        "--path",
        feed_path.to_str().unwrap(),
    ]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let expected_fp = "e28f5b2d04202ed7";
    assert_eq!(
        run.stdout.trim(),
        format!("feed ok {expected_fp} {}", feed_path.display())
    );
}

#[test]
fn feed_emit_uses_config_path_and_cli_path_override() {
    let temp = TempDir::new("config-path");
    let config_feed = temp.path().join("config-feed.jsonl");
    let override_feed = temp.path().join("override-feed.jsonl");
    let config = support::TempConfig::new(&format!(
        "[feed]\nenabled = false\npath = \"{}\"\nretain_days = 14\n",
        config_feed.display()
    ));
    let config_path = config.path().to_str().unwrap().to_string();
    let config_feed_arg = config_feed.to_str().unwrap().to_string();
    let override_arg = override_feed.to_str().unwrap().to_string();

    let run = invoke(&[
        "--config",
        &config_path,
        "--json",
        "feed-emit",
        "--source",
        "test-src",
        "--service",
        "svc",
        "--title",
        "from config",
        "--summary",
        "enabled=false must not gate feed-emit",
    ]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["ok"], true);
    assert_eq!(json["path"], config_feed_arg.as_str());
    assert_eq!(fs::read_to_string(&config_feed).unwrap().lines().count(), 1);

    let run = invoke(&[
        "--config",
        &config_path,
        "--json",
        "feed-emit",
        "--source",
        "test-src",
        "--service",
        "svc",
        "--title",
        "from override",
        "--summary",
        "cli path wins",
        "--path",
        &override_arg,
    ]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["ok"], true);
    assert_eq!(json["path"], override_arg.as_str());
    assert_eq!(
        fs::read_to_string(&config_feed).unwrap().lines().count(),
        1,
        "config feed file must be untouched by --path override"
    );
    assert_eq!(
        fs::read_to_string(&override_feed).unwrap().lines().count(),
        1
    );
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

#[test]
fn feed_emit_cli_retain_days_overrides_config() {
    let temp = TempDir::new("retain");
    let config_feed = temp.path().join("config-feed.jsonl");
    let override_dir = temp.path().join("override");
    fs::create_dir_all(&override_dir).unwrap();
    let override_feed = override_dir.join("feed.jsonl");
    let config = support::TempConfig::new(&format!(
        "[feed]\nenabled = false\npath = \"{}\"\nretain_days = 14\n",
        config_feed.display()
    ));
    let config_path = config.path().to_str().unwrap().to_string();

    // Config retain_days=14 keeps a 10-day-old archive.
    let kept = override_dir.join(format!("feed-{}.jsonl", today_ymd_offset(-10)));
    fs::write(&kept, "archive\n").unwrap();
    let run = invoke(&[
        "--config",
        &config_path,
        "--json",
        "feed-emit",
        "--source",
        "test-src",
        "--title",
        "config retain",
        "--summary",
        "14 days keeps ten day old archive",
        "--path",
        override_feed.to_str().unwrap(),
    ]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    assert!(kept.exists(), "config retain_days=14 must keep today-10");

    // CLI --retain-days 2 overrides config 14 and deletes today-10.
    let run = invoke(&[
        "--config",
        &config_path,
        "--json",
        "feed-emit",
        "--source",
        "test-src",
        "--title",
        "cli retain",
        "--summary",
        "2 days deletes ten day old archive",
        "--path",
        override_feed.to_str().unwrap(),
        "--retain-days",
        "2",
    ]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    assert!(
        !kept.exists(),
        "--retain-days 2 must delete today-10 archive"
    );
    assert_eq!(
        fs::read_to_string(&override_feed).unwrap().lines().count(),
        2
    );
}

#[test]
fn feed_emit_default_path_expands_home() {
    let home = TempDir::new("home");
    let run = run_with_home(
        &[
            "--json",
            "feed-emit",
            "--source",
            "test-src",
            "--service",
            "svc",
            "--title",
            "t",
            "--summary",
            "s",
        ],
        home.path(),
    );
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let json = output_json(&run);
    let default_path = home.path().join("data").join("alerts").join("feed.jsonl");
    assert_eq!(json["ok"], true);
    assert_eq!(json["path"], default_path.to_str().unwrap());
    assert_eq!(
        fs::read_to_string(&default_path).unwrap().lines().count(),
        1
    );

    // `~/` in config [feed].path is expanded with HOME too.
    let config = support::TempConfig::new(
        "[feed]\nenabled = false\npath = \"~/config-feed.jsonl\"\nretain_days = 14\n",
    );
    let run = run_with_home(
        &[
            "--config",
            config.path().to_str().unwrap(),
            "--json",
            "feed-emit",
            "--source",
            "test-src",
            "--title",
            "tilde",
            "--summary",
            "expanded home path",
        ],
        home.path(),
    );
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let expanded = home.path().join("config-feed.jsonl");
    assert!(expanded.exists(), "~/ path in config must expand with HOME");
    let json = output_json(&run);
    assert_eq!(json["path"], expanded.to_str().unwrap());
}

#[test]
fn feed_emit_usage_errors_exit_2() {
    let temp = TempDir::new("usage");
    let path = temp.path().join("feed.jsonl");
    let path_arg = path.to_str().unwrap().to_string();
    let missing_config = temp.path().join("missing.toml");
    let missing_arg = missing_config.to_str().unwrap().to_string();

    let bad_retain = invoke(&[
        "feed-emit",
        "--source",
        "test-src",
        "--path",
        &path_arg,
        "--retain-days",
        "0",
    ]);
    assert_eq!(bad_retain.code, 2, "stderr={}", bad_retain.stderr);

    let blank_source = invoke(&["feed-emit", "--source", "   ", "--path", &path_arg]);
    assert_eq!(blank_source.code, 2, "stderr={}", blank_source.stderr);

    let empty_source = invoke(&["feed-emit", "--source", "", "--path", &path_arg]);
    assert_eq!(empty_source.code, 2, "stderr={}", empty_source.stderr);

    let missing_source = invoke(&["feed-emit", "--path", &path_arg, "--title", "t"]);
    assert_eq!(missing_source.code, 2, "stderr={}", missing_source.stderr);

    let bad_level = invoke(&[
        "feed-emit",
        "--source",
        "test-src",
        "--level",
        "fatal",
        "--path",
        &path_arg,
    ]);
    assert_eq!(bad_level.code, 2, "stderr={}", bad_level.stderr);

    let missing_config_run = invoke(&[
        "--config",
        &missing_arg,
        "feed-emit",
        "--source",
        "test-src",
        "--path",
        &path_arg,
    ]);
    assert_eq!(
        missing_config_run.code, 2,
        "stderr={}",
        missing_config_run.stderr
    );

    let invalid_config = support::TempConfig::new("[feed]\nretain_days = 0\n");
    let invalid_run = invoke(&[
        "--config",
        invalid_config.path().to_str().unwrap(),
        "feed-emit",
        "--source",
        "test-src",
        "--path",
        &path_arg,
    ]);
    assert_eq!(invalid_run.code, 2, "stderr={}", invalid_run.stderr);

    assert!(!path.exists(), "usage errors must not write a feed file");
}

#[test]
fn feed_emit_write_failure_exits_8_without_leaking_content() {
    let endpoint = support::spawn(|_| support::feishu_ok());
    let temp = TempDir::new("write-fail");
    let target_dir = temp.path().join("feed_dir_target");
    fs::create_dir_all(&target_dir).unwrap();
    let target_arg = target_dir.to_str().unwrap().to_string();
    let title = "CANARY-TITLE-SECRET";
    let summary = "CANARY-SUMMARY-SECRET https://open.feishu.cn/open-apis/bot/v2/hook/CANARY-HOOK token=CANARY-TOKEN";

    let run = invoke(&[
        "--endpoint",
        &endpoint.url,
        "--json",
        "feed-emit",
        "--source",
        "test-src",
        "--service",
        "svc",
        "--level",
        "error",
        "--title",
        title,
        "--summary",
        summary,
        "--path",
        &target_arg,
    ]);
    assert_eq!(run.code, 8, "stdout={} stderr={}", run.stdout, run.stderr);
    let json = output_json(&run);
    assert_eq!(json["ok"], false);
    assert_eq!(json["error"]["code"], "feed_write_failed");
    assert!(json["error"]["message"].is_string());
    assert!(
        !run.stderr.trim().is_empty(),
        "stderr must explain the failure"
    );
    for leaked in [
        "CANARY-TITLE-SECRET",
        "CANARY-SUMMARY-SECRET",
        "CANARY-HOOK",
        "CANARY-TOKEN",
        "open.feishu.cn",
    ] {
        assert!(!run.stdout.contains(leaked), "stdout leaked {leaked}");
        assert!(!run.stderr.contains(leaked), "stderr leaked {leaked}");
    }
    assert_eq!(endpoint.hits(), 0, "feed-emit must not call any endpoint");

    let plain = invoke(&[
        "feed-emit",
        "--source",
        "test-src",
        "--title",
        title,
        "--summary",
        summary,
        "--path",
        &target_arg,
    ]);
    assert_eq!(
        plain.code, 8,
        "stdout={} stderr={}",
        plain.stdout, plain.stderr
    );
    for leaked in [
        "CANARY-TITLE-SECRET",
        "CANARY-SUMMARY-SECRET",
        "CANARY-HOOK",
    ] {
        assert!(!plain.stdout.contains(leaked), "stdout leaked {leaked}");
        assert!(!plain.stderr.contains(leaked), "stderr leaked {leaked}");
    }
}

#[test]
fn direct_send_does_not_write_feed() {
    let hook = support::spawn(|_| support::feishu_ok());
    let temp = TempDir::new("direct");
    let feed_path = temp.path().join("feed").join("feed.jsonl");
    let config = support::TempConfig::new(&format!(
        "webhook_url = \"{}\"\n[feed]\nenabled = true\npath = \"{}\"\nretain_days = 14\n",
        hook.url,
        feed_path.display()
    ));
    let run = invoke(&[
        "--config",
        config.path().to_str().unwrap(),
        "--direct",
        "--json",
        "text",
        "direct send",
    ]);
    assert_eq!(run.code, 0, "stderr={}", run.stderr);
    let json = output_json(&run);
    assert_eq!(json["mode"], "direct");
    assert_eq!(hook.hits(), 1);
    assert!(
        !feed_path.exists(),
        "--direct path must not write feed evidence"
    );
    assert!(!feed_path.parent().unwrap().exists());
}
