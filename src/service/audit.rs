//! Append-only JSONL audit log.
//!
//! One line per event, written with `O_APPEND`. The file is rotated by UTC day
//! (`audit-YYYY-MM-DD.jsonl`), mode 600 in a mode-700 directory, and old files
//! are removed when the day changes. Audit failures never block a send.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::api::now_rfc3339;
use crate::config::{Config, ConfigError};

/// One audit line. Fields that do not apply to an event are serialized as
/// `null` (except `content`, which is only present when explicitly enabled).
#[derive(Debug, Clone, Default, Serialize)]
pub struct AuditEntry {
    pub ts: String,
    pub request_id: Option<String>,
    pub source_ip: Option<String>,
    /// Token *name*, never the token value.
    pub token: Option<String>,
    pub endpoint: Option<String>,
    pub template: Option<String>,
    pub service: Option<String>,
    pub node: Option<String>,
    pub level: Option<String>,
    pub idempotency_key: Option<String>,
    pub deduplicated: Option<bool>,
    pub outcome: Option<String>,
    pub http_status: Option<u16>,
    pub feishu_code: Option<i64>,
    pub attempts: Option<u32>,
    pub latency_ms: Option<u64>,
    pub content_sha256: Option<String>,
    pub content_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl AuditEntry {
    pub fn new(
        request_id: impl Into<String>,
        source_ip: impl Into<String>,
        endpoint: impl Into<String>,
    ) -> Self {
        Self {
            ts: now_rfc3339(),
            request_id: Some(request_id.into()),
            source_ip: Some(source_ip.into()),
            endpoint: Some(endpoint.into()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Default)]
pub struct Audit {
    last_cleanup_day: Mutex<Option<String>>,
    errors: AtomicU64,
}

impl Audit {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of audit writes that failed since start (surfaced by callers'
    /// diagnostics; never blocks sending).
    pub fn error_count(&self) -> u64 {
        self.errors.load(Ordering::Relaxed)
    }

    pub fn record(&self, config: &Config, entry: &AuditEntry) {
        if let Err(error) = self.try_record(config, entry) {
            self.errors.fetch_add(1, Ordering::Relaxed);
            eprintln!("lark-alertd: audit write failed: {error}");
        }
    }

    fn try_record(&self, config: &Config, entry: &AuditEntry) -> Result<(), String> {
        let dir = config.audit_dir().map_err(|error| error.to_string())?;
        ensure_dir(&dir)?;

        let day = entry
            .ts
            .get(..10)
            .filter(|day| day.len() == 10)
            .unwrap_or("unknown")
            .to_string();
        let path = dir.join(format!("audit-{day}.jsonl"));

        let mut line = serde_json::to_string(entry).map_err(|error| error.to_string())?;
        if line.len() > 4_000 {
            // Keep every line bounded even when content logging is enabled.
            let mut trimmed = entry.clone();
            trimmed.content = None;
            line = serde_json::to_string(&trimmed).map_err(|error| error.to_string())?;
        }

        let mut file = open_audit_file(&path)?;
        file.write_all(line.as_bytes())
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.flush())
            .map_err(|error| error.to_string())?;

        self.maybe_cleanup(&dir, &day, config.audit.retain_days);
        Ok(())
    }

    fn maybe_cleanup(&self, dir: &Path, today: &str, retain_days: u64) {
        let mut last = match self.last_cleanup_day.lock() {
            Ok(last) => last,
            Err(_) => return,
        };
        if last.as_deref() == Some(today) {
            return;
        }
        cleanup_old_files(dir, today, retain_days);
        *last = Some(today.to_string());
    }
}

fn ensure_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn open_audit_file(path: &Path) -> Result<fs::File, String> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

fn cleanup_old_files(dir: &Path, today: &str, retain_days: u64) {
    let Some(today_days) = parse_day(today) else {
        return;
    };
    let cutoff = today_days - i64::try_from(retain_days).unwrap_or(i64::MAX);
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(day) = name
            .strip_prefix("audit-")
            .and_then(|rest| rest.strip_suffix(".jsonl"))
        else {
            continue;
        };
        let Some(days) = parse_day(day) else { continue };
        if days < cutoff {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn parse_day(day: &str) -> Option<i64> {
    let mut parts = day.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day_of_month: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day_of_month) {
        return None;
    }
    Some(days_from_civil(year, month, day_of_month))
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u64;
    let month = u64::from(month);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Resolve the audit directory and return a readable path for operations docs.
pub fn audit_dir(config: &Config) -> Result<PathBuf, ConfigError> {
    config.audit_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_parsing_round_trips_known_dates() {
        assert_eq!(parse_day("1970-01-01"), Some(0));
        assert_eq!(parse_day("2026-12-09"), Some(20_796));
        assert_eq!(parse_day("2026-13-09"), None);
        assert_eq!(parse_day("2026-12"), None);
    }

    #[test]
    fn cleanup_removes_files_older_than_retention() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("lark-audit-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let old = dir.join("audit-2020-01-01.jsonl");
        let keep = dir.join("audit-2026-12-09.jsonl");
        fs::write(&old, b"{}\n").unwrap();
        fs::write(&keep, b"{}\n").unwrap();

        cleanup_old_files(&dir, "2026-12-09", 14);
        assert!(!old.exists());
        assert!(keep.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
