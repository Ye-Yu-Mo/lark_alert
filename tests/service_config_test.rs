#![cfg(feature = "service")]

#[path = "support/mock_feishu.rs"]
mod support;

use std::path::Path;

use lark_alert::config::{Config, DEFAULT_BIND, DEFAULT_STOP_FILE, expand_home_with};

fn minimal(dir: &Path) -> String {
    support::config_toml("http://127.0.0.1:1/hook", dir, "")
}

#[test]
fn minimal_config_uses_safe_defaults() {
    let temp = support::TempConfig::new(&minimal(Path::new("/tmp/audit")));
    let loaded = Config::load(temp.path()).unwrap();
    assert_eq!(loaded.config.bind, "127.0.0.1:0");
    assert_eq!(loaded.config.stop_file, DEFAULT_STOP_FILE);
    assert!(!loaded.config.allow_lan);
    assert!(!loaded.config.allow_raw_card);
    assert_eq!(loaded.config.dur.max_in_flight, 8);
    assert_eq!(loaded.config.dur.queue_depth, 32);
    assert_eq!(loaded.config.rate_limit.per_minute, 20);
    assert_eq!(loaded.config.dedup.idempotency_ttl_secs, 600);
    assert_eq!(loaded.config.audit.retain_days, 14);
    assert!(!loaded.config.feed.enabled);
    assert_eq!(loaded.config.feed.path, "~/data/alerts/feed.jsonl");
    assert_eq!(loaded.config.feed.retain_days, 14);
    assert!(loaded.mtime.is_some());
}

#[test]
fn missing_file_fails_for_the_daemon() {
    assert!(Config::load(Path::new("/nonexistent/lark-alert.toml")).is_err());
    assert!(
        Config::load_optional(Path::new("/nonexistent/lark-alert.toml"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn config_permissions_are_enforced() {
    let loose_file =
        support::TempConfig::with_mode(&minimal(Path::new("/tmp/audit")), 0o644, 0o700);
    let error = Config::load(loose_file.path()).unwrap_err().to_string();
    assert!(error.contains("mode 600"), "{error}");

    let loose_dir = support::TempConfig::with_mode(&minimal(Path::new("/tmp/audit")), 0o600, 0o755);
    let error = Config::load(loose_dir.path()).unwrap_err().to_string();
    assert!(error.contains("mode 700"), "{error}");
}

#[test]
fn unknown_keys_and_bad_values_are_rejected() {
    let temp = support::TempConfig::new(
        "webhook_url = \"http://127.0.0.1:1/hook\"\nwebhook_urll = \"typo\"\n",
    );
    assert!(Config::load(temp.path()).is_err());

    let temp = support::TempConfig::new(&format!(
        "bind = \"{DEFAULT_BIND}\"\nwebhook_url = \"http://127.0.0.1:1/hook\"\n[dur]\nmax_in_flight = 0\n"
    ));
    assert!(Config::load(temp.path()).is_err());
}

#[test]
fn allow_lan_requires_tokens() {
    let temp = support::TempConfig::new(&format!(
        "allow_lan = true\n{}",
        minimal(Path::new("/tmp/audit"))
    ));
    let error = Config::load(temp.path()).unwrap_err().to_string();
    assert!(error.contains("allow_lan"), "{error}");
}

#[test]
fn require_token_without_tokens_is_rejected() {
    let temp = support::TempConfig::new(&format!(
        "require_token = true\n{}",
        minimal(Path::new("/tmp/audit"))
    ));
    let error = Config::load(temp.path()).unwrap_err().to_string();
    assert!(error.contains("require_token"), "{error}");
}

#[test]
fn duplicate_token_names_are_rejected() {
    let temp = support::TempConfig::new(&format!(
        "allow_lan = true\ntokens = [{{ name = \"leaf\", value = \"a\" }}, {{ name = \"leaf\", value = \"b\" }}]\n{}",
        minimal(Path::new("/tmp/audit"))
    ));
    let error = Config::load(temp.path()).unwrap_err().to_string();
    assert!(error.contains("duplicate"), "{error}");
}

#[test]
fn non_private_bind_is_rejected() {
    let public = "bind = \"0.0.0.0:18888\"\nwebhook_url = \"http://127.0.0.1:1/hook\"\n";
    let temp = support::TempConfig::new(public);
    let error = Config::load(temp.path()).unwrap_err().to_string();
    assert!(error.contains("bind"), "{error}");

    let private = "bind = \"192.168.0.10:18888\"\nwebhook_url = \"http://127.0.0.1:1/hook\"\n";
    let temp = support::TempConfig::new(private);
    assert!(Config::load(temp.path()).is_ok());
}

#[test]
fn home_expansion_is_limited_to_the_current_user() {
    let home = Path::new("/home/test");
    assert_eq!(
        expand_home_with("~/state", home).unwrap(),
        home.join("state")
    );
    assert!(expand_home_with("~other/state", home).is_err());
}

#[test]
fn feed_config_defaults_and_parses() {
    let defaults = Config::default();
    assert!(!defaults.feed.enabled);
    assert_eq!(defaults.feed.path, "~/data/alerts/feed.jsonl");
    assert_eq!(defaults.feed.retain_days, 14);

    let parsed =
        Config::parse_toml("[feed]\nenabled = true\npath = \"/tmp/feed.jsonl\"\nretain_days = 7\n")
            .unwrap();
    assert!(parsed.feed.enabled);
    assert_eq!(parsed.feed.path, "/tmp/feed.jsonl");
    assert_eq!(parsed.feed.retain_days, 7);

    let partial = Config::parse_toml("[feed]\nenabled = true\n").unwrap();
    assert!(partial.feed.enabled);
    assert_eq!(partial.feed.path, "~/data/alerts/feed.jsonl");
    assert_eq!(partial.feed.retain_days, 14);

    let tilde = Config::parse_toml("[feed]\npath = \"~/alerts/feed.jsonl\"\n").unwrap();
    assert_eq!(tilde.feed.path, "~/alerts/feed.jsonl");
    assert!(!tilde.feed.enabled);
    assert_eq!(tilde.feed.retain_days, 14);

    let temp = support::TempConfig::new(
        "webhook_url = \"http://127.0.0.1:1/hook\"\n[feed]\nenabled = true\npath = \"/tmp/feed.jsonl\"\nretain_days = 3\n",
    );
    let loaded = Config::load(temp.path()).unwrap();
    assert!(loaded.config.feed.enabled);
    assert_eq!(loaded.config.feed.path, "/tmp/feed.jsonl");
    assert_eq!(loaded.config.feed.retain_days, 3);
}

#[test]
fn invalid_feed_config_is_rejected() {
    for bad in [
        "[feed]\nenabled = true\nunknown = 1\n",
        "[feed]\nenabled = true\nretain_days = 0\n",
        "[feed]\nretain_days = -1\n",
        "[feed]\npath = \"\"\n",
        "[feed]\npath = \"~other/feed.jsonl\"\n",
        "[feed]\nenabled = \"yes\"\n",
    ] {
        assert!(Config::parse_toml(bad).is_err(), "must reject: {bad:?}");
    }
}
