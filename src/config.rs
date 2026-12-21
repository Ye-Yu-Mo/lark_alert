//! Shared configuration for the CLI and the `lark-alertd` service.
//!
//! The TOML schema is documented in `docs/config.md`. Parsing is strict
//! (`deny_unknown_fields` at every level) so a typo cannot silently drop
//! `webhook_url` or a token. Error messages never include the file content.

use std::fmt;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::SystemTime;

use serde::Deserialize;

use crate::api::{MAX_BODY_BYTES, now_rfc3339};

pub const DEFAULT_BIND: &str = "127.0.0.1:18888";
pub const DEFAULT_STOP_FILE: &str = "~/.config/lark-alert/STOP";
pub const DEFAULT_AUDIT_DIR: &str = "~/.local/state/lark-alert";
pub const DEFAULT_FEED_PATH: &str = "~/data/alerts/feed.jsonl";

#[derive(Debug)]
pub enum ConfigError {
    Io(String),
    Toml(String),
    Permissions(String),
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(message)
            | ConfigError::Toml(message)
            | ConfigError::Permissions(message)
            | ConfigError::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ConfigError {}

/// One cross-machine Bearer token. `name` is logged; `value` never is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Token {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DurConfig {
    pub request_timeout_secs: u64,
    pub max_retries: u32,
    pub max_in_flight: usize,
    pub queue_depth: usize,
    pub total_deadline_secs: u64,
}

impl Default for DurConfig {
    fn default() -> Self {
        Self {
            request_timeout_secs: 10,
            max_retries: 3,
            max_in_flight: 8,
            queue_depth: 32,
            total_deadline_secs: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RateLimitConfig {
    pub per_minute: u32,
    pub burst: u32,
    pub global_per_minute: u32,
    pub global_burst: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            per_minute: 20,
            burst: 5,
            global_per_minute: 60,
            global_burst: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DedupConfig {
    pub idempotency_ttl_secs: u64,
    pub content_window_secs: u64,
}

impl Default for DedupConfig {
    fn default() -> Self {
        Self {
            idempotency_ttl_secs: 600,
            content_window_secs: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuditConfig {
    pub dir: String,
    pub include_content: bool,
    pub retain_days: u64,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            dir: DEFAULT_AUDIT_DIR.to_string(),
            include_content: false,
            retain_days: 14,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FeedConfig {
    pub enabled: bool,
    pub path: String,
    pub retain_days: u32,
}

impl Default for FeedConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            path: DEFAULT_FEED_PATH.to_string(),
            retain_days: 14,
        }
    }
}

/// Full `config.toml` model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub bind: String,
    pub webhook_url: String,
    pub secret: String,
    pub allow_lan: bool,
    pub require_token: bool,
    pub tokens: Vec<Token>,
    pub stop_file: String,
    pub max_body_bytes: usize,
    pub allow_raw_card: bool,
    pub dur: DurConfig,
    pub rate_limit: RateLimitConfig,
    pub dedup: DedupConfig,
    pub audit: AuditConfig,
    pub feed: FeedConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: DEFAULT_BIND.to_string(),
            webhook_url: String::new(),
            secret: String::new(),
            allow_lan: false,
            require_token: false,
            tokens: Vec::new(),
            stop_file: DEFAULT_STOP_FILE.to_string(),
            max_body_bytes: MAX_BODY_BYTES,
            allow_raw_card: false,
            dur: DurConfig::default(),
            rate_limit: RateLimitConfig::default(),
            dedup: DedupConfig::default(),
            audit: AuditConfig::default(),
            feed: FeedConfig::default(),
        }
    }
}

/// A parsed file plus the bookkeeping needed for hot reload.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    pub path: PathBuf,
    pub mtime: Option<SystemTime>,
    pub loaded_at: String,
}

impl LoadedConfig {
    pub fn into_parts(self) -> (Config, PathBuf, Option<SystemTime>, String) {
        (self.config, self.path, self.mtime, self.loaded_at)
    }
}

impl Config {
    /// Parse and validate a TOML string (used by tests and hot reload).
    pub fn parse_toml(text: &str) -> Result<Config, ConfigError> {
        let config: Config = toml::from_str(text).map_err(|error| {
            // `Display` embeds the offending line; `message()` does not.
            let message: &str = error.message();
            ConfigError::Toml(format!("invalid config: {message}"))
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Load an existing file, enforcing 600/700 permissions.
    pub fn load(path: &Path) -> Result<LoadedConfig, ConfigError> {
        let metadata = fs::metadata(path)
            .map_err(|error| ConfigError::Io(format!("cannot stat config: {error}")))?;
        check_permissions(path, &metadata)?;

        let text = fs::read_to_string(path)
            .map_err(|error| ConfigError::Io(format!("cannot read config: {error}")))?;
        let config = Config::parse_toml(&text)?;
        Ok(LoadedConfig {
            config,
            path: path.to_path_buf(),
            mtime: metadata.modified().ok(),
            loaded_at: now_rfc3339(),
        })
    }

    /// Load a file if it exists; `Ok(None)` when the default path is absent.
    pub fn load_optional(path: &Path) -> Result<Option<LoadedConfig>, ConfigError> {
        if !path.exists() {
            return Ok(None);
        }
        Config::load(path).map(Some)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let bind = SocketAddr::from_str(&self.bind).map_err(|_| {
            ConfigError::Invalid("config: bind must be an IP:PORT socket address".to_string())
        })?;
        if !bind_allowed(bind.ip()) {
            return Err(ConfigError::Invalid(
                "config: bind must be a loopback or private (RFC1918/ULA) address".to_string(),
            ));
        }

        if self.allow_lan && self.tokens.is_empty() {
            return Err(ConfigError::Invalid(
                "config: allow_lan = true requires at least one token".to_string(),
            ));
        }
        if self.require_token && self.tokens.is_empty() {
            return Err(ConfigError::Invalid(
                "config: require_token = true requires at least one token".to_string(),
            ));
        }
        for token in &self.tokens {
            if token.name.trim().is_empty() || token.value.is_empty() {
                return Err(ConfigError::Invalid(
                    "config: token name and value must not be empty".to_string(),
                ));
            }
        }
        let mut names = std::collections::HashSet::new();
        for token in &self.tokens {
            if !names.insert(token.name.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "config: duplicate token name `{}`",
                    token.name
                )));
            }
        }

        if !self.webhook_url.trim().is_empty() {
            let url = url::Url::parse(&self.webhook_url).map_err(|_| {
                ConfigError::Invalid("config: webhook_url is not a URL".to_string())
            })?;
            match url.scheme() {
                "http" | "https" => {}
                _ => {
                    return Err(ConfigError::Invalid(
                        "config: webhook_url must use http or https".to_string(),
                    ));
                }
            }
        }

        if self.stop_file.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "config: stop_file must not be empty".to_string(),
            ));
        }
        if self.audit.dir.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "config: audit.dir must not be empty".to_string(),
            ));
        }
        if self.max_body_bytes == 0 || self.max_body_bytes > MAX_BODY_BYTES {
            return Err(ConfigError::Invalid(format!(
                "config: max_body_bytes must be 1..={MAX_BODY_BYTES}"
            )));
        }
        if self.audit.retain_days == 0 {
            return Err(ConfigError::Invalid(
                "config: audit.retain_days must be > 0".to_string(),
            ));
        }
        if self.feed.path.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "config: feed.path must not be empty".to_string(),
            ));
        }
        expand_home(&self.feed.path)
            .map_err(|_| ConfigError::Invalid("config: feed.path is not valid".to_string()))?;
        if self.feed.retain_days == 0 {
            return Err(ConfigError::Invalid(
                "config: feed.retain_days must be > 0".to_string(),
            ));
        }
        if self.dur.request_timeout_secs == 0
            || self.dur.max_in_flight == 0
            || self.dur.queue_depth == 0
            || self.dur.total_deadline_secs == 0
        {
            return Err(ConfigError::Invalid(
                "config: [dur] values must be > 0".to_string(),
            ));
        }
        if self.rate_limit.per_minute == 0
            || self.rate_limit.burst == 0
            || self.rate_limit.global_per_minute == 0
            || self.rate_limit.global_burst == 0
        {
            return Err(ConfigError::Invalid(
                "config: [rate_limit] values must be > 0".to_string(),
            ));
        }
        if self.dedup.idempotency_ttl_secs == 0 {
            return Err(ConfigError::Invalid(
                "config: dedup.idempotency_ttl_secs must be > 0".to_string(),
            ));
        }
        Ok(())
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}", self.bind)
    }

    pub fn audit_dir(&self) -> Result<PathBuf, ConfigError> {
        expand_home(&self.audit.dir)
    }

    pub fn stop_file(&self) -> Result<PathBuf, ConfigError> {
        expand_home(&self.stop_file)
    }

    pub fn feed_path(&self) -> Result<PathBuf, ConfigError> {
        expand_home(&self.feed.path)
    }

    pub fn is_stopped(&self) -> bool {
        self.stop_file().map(|path| path.exists()).unwrap_or(false)
    }
}

/// Bind is restricted to loopback or private address space.
pub fn bind_allowed(ip: IpAddr) -> bool {
    if ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(address) => address.is_private(),
        IpAddr::V6(address) => {
            // fc00::/7 unique local addresses.
            (address.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

/// Expand a leading `~` using `$HOME`.
pub fn expand_home(path: &str) -> Result<PathBuf, ConfigError> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| ConfigError::Invalid("HOME is not set; cannot expand ~".to_string()))?;
    expand_home_with(path, &home)
}

pub fn expand_home_with(path: &str, home: &Path) -> Result<PathBuf, ConfigError> {
    if path == "~" {
        return Ok(home.to_path_buf());
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return Ok(home.join(rest));
    }
    if path.starts_with('~') {
        return Err(ConfigError::Invalid(
            "config: ~user paths are not supported; use ~/path".to_string(),
        ));
    }
    Ok(PathBuf::from(path))
}

#[cfg(unix)]
fn check_permissions(path: &Path, metadata: &fs::Metadata) -> Result<(), ConfigError> {
    use std::os::unix::fs::PermissionsExt;

    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(ConfigError::Permissions(format!(
            "config file must be mode 600 (found {mode:o})"
        )));
    }

    if let Some(parent) = path.parent() {
        if let Ok(parent_metadata) = fs::metadata(parent) {
            let mode = parent_metadata.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(ConfigError::Permissions(format!(
                    "config directory must be mode 700 (found {mode:o})"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_permissions(_path: &Path, _metadata: &fs::Metadata) -> Result<(), ConfigError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn defaults_are_loopback_and_safe() {
        let config = Config::parse_toml("").unwrap();
        assert_eq!(config.bind, DEFAULT_BIND);
        assert!(!config.allow_lan);
        assert!(!config.allow_raw_card);
        assert_eq!(config.dur.max_in_flight, 8);
        assert_eq!(config.rate_limit.per_minute, 20);
        assert_eq!(config.audit.retain_days, 14);
    }

    #[test]
    fn bind_accepts_only_loopback_or_private() {
        for allowed in [
            "127.0.0.1:18888",
            "192.168.0.10:18888",
            "10.1.2.3:1",
            "172.16.0.1:1",
            "[::1]:18888",
            "[fd00::1]:18888",
        ] {
            let config = Config {
                bind: allowed.to_string(),
                ..Config::default()
            };
            assert!(config.validate().is_ok(), "{allowed} should be allowed");
        }

        for rejected in ["0.0.0.0:18888", "[::]:18888", "8.8.8.8:18888"] {
            let config = Config {
                bind: rejected.to_string(),
                ..Config::default()
            };
            assert!(config.validate().is_err(), "{rejected} should be rejected");
        }
        assert!(bind_allowed(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
        assert!(!bind_allowed(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
    }

    #[test]
    fn allow_lan_requires_unique_non_empty_tokens() {
        let config = Config {
            allow_lan: true,
            ..Config::default()
        };
        assert!(config.validate().is_err());

        let config = Config {
            allow_lan: true,
            tokens: vec![Token {
                name: "leaf".into(),
                value: "x".into(),
            }],
            ..Config::default()
        };
        assert!(config.validate().is_ok());

        let config = Config {
            allow_lan: true,
            tokens: vec![
                Token {
                    name: "leaf".into(),
                    value: "x".into(),
                },
                Token {
                    name: "leaf".into(),
                    value: "y".into(),
                },
            ],
            ..Config::default()
        };
        assert!(config.validate().is_err());

        let config = Config {
            allow_lan: true,
            tokens: vec![Token {
                name: "leaf".into(),
                value: String::new(),
            }],
            ..Config::default()
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn require_token_requires_tokens() {
        let config = Config {
            require_token: true,
            ..Config::default()
        };
        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains("require_token"), "{error}");

        let config = Config {
            require_token: true,
            tokens: vec![Token {
                name: "leaf".into(),
                value: "tok".into(),
            }],
            ..Config::default()
        };
        assert!(config.validate().is_ok());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(Config::parse_toml("webhook_urll = \"x\"").is_err());
        assert!(Config::parse_toml("[dur]\nunknown = 1").is_err());
    }

    #[test]
    fn home_expansion_only_supports_the_current_user() {
        let home = Path::new("/home/test");
        assert_eq!(
            expand_home_with("~/x", home).unwrap(),
            PathBuf::from("/home/test/x")
        );
        assert_eq!(expand_home_with("~", home).unwrap(), home);
        assert!(expand_home_with("~other/x", home).is_err());
        assert_eq!(
            expand_home_with("/abs/x", home).unwrap(),
            PathBuf::from("/abs/x")
        );
    }
}
