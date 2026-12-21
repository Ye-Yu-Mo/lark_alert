//! Shared service state: configuration hot reload, counters, dedup, rate limits
//! and the send queue.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use crate::api::now_rfc3339;
use crate::config::{Config, LoadedConfig};

use super::audit::{Audit, AuditEntry};
use super::dedup::Dedup;
use super::rate_limit::RateLimiter;
use super::worker::Worker;

#[derive(Debug, Default)]
pub struct Counters {
    pub sent: AtomicU64,
    pub failed: AtomicU64,
    pub rate_limited: AtomicU64,
    pub deduplicated: AtomicU64,
    pub feed_written: AtomicU64,
    pub feed_errors: AtomicU64,
}

impl Counters {
    pub fn snapshot(&self) -> (u64, u64, u64, u64, u64, u64) {
        (
            self.sent.load(Ordering::Relaxed),
            self.failed.load(Ordering::Relaxed),
            self.rate_limited.load(Ordering::Relaxed),
            self.deduplicated.load(Ordering::Relaxed),
            self.feed_written.load(Ordering::Relaxed),
            self.feed_errors.load(Ordering::Relaxed),
        )
    }
}

struct Inner {
    config: Arc<Config>,
    mtime: Option<SystemTime>,
    loaded_at: String,
}

pub enum ReloadOutcome {
    Unchanged,
    Reloaded(Arc<Config>),
    Failed(String),
}

pub struct ConfigStore {
    path: PathBuf,
    inner: Mutex<Inner>,
    reload_ok: AtomicBool,
}

impl ConfigStore {
    fn new(loaded: LoadedConfig) -> Self {
        Self {
            path: loaded.path,
            inner: Mutex::new(Inner {
                config: Arc::new(loaded.config),
                mtime: loaded.mtime,
                loaded_at: loaded.loaded_at,
            }),
            reload_ok: AtomicBool::new(true),
        }
    }

    pub fn current(&self) -> Arc<Config> {
        Arc::clone(&self.inner.lock().expect("config lock").config)
    }

    pub fn loaded_at(&self) -> String {
        self.inner.lock().expect("config lock").loaded_at.clone()
    }

    pub fn reload_ok(&self) -> bool {
        self.reload_ok.load(Ordering::Relaxed)
    }

    /// Cheap stat on every call; parse only when the mtime changed.
    pub fn reload_if_changed(&self) -> ReloadOutcome {
        let mtime = fs::metadata(&self.path)
            .and_then(|metadata| metadata.modified())
            .ok();

        {
            let inner = self.inner.lock().expect("config lock");
            if mtime == inner.mtime {
                return ReloadOutcome::Unchanged;
            }
        }

        self.reload(mtime, false)
    }

    /// SIGHUP: reload even if the mtime is unchanged.
    pub fn force_reload(&self) -> ReloadOutcome {
        let mtime = fs::metadata(&self.path)
            .and_then(|metadata| metadata.modified())
            .ok();
        self.reload(mtime, true)
    }

    fn reload(&self, mtime: Option<SystemTime>, force: bool) -> ReloadOutcome {
        let mut inner = self.inner.lock().expect("config lock");
        if !force && mtime == inner.mtime {
            return ReloadOutcome::Unchanged;
        }

        match Config::load(&self.path) {
            Ok(loaded) => {
                let config = Arc::new(loaded.config);
                inner.config = Arc::clone(&config);
                inner.mtime = loaded.mtime;
                inner.loaded_at = loaded.loaded_at;
                self.reload_ok.store(true, Ordering::Relaxed);
                ReloadOutcome::Reloaded(config)
            }
            Err(error) => {
                self.reload_ok.store(false, Ordering::Relaxed);
                ReloadOutcome::Failed(error.to_string())
            }
        }
    }
}

pub struct AppState {
    pub store: ConfigStore,
    pub audit: Audit,
    pub dedup: Mutex<Dedup>,
    pub rate: Mutex<RateLimiter>,
    pub worker: Worker,
    pub started: Instant,
    pub counters: Counters,
}

impl AppState {
    pub fn new(loaded: LoadedConfig) -> Self {
        let config = loaded.config.clone();
        Self {
            store: ConfigStore::new(loaded),
            audit: Audit::new(),
            dedup: Mutex::new(Dedup::new()),
            rate: Mutex::new(RateLimiter::new()),
            worker: Worker::new(&config),
            started: Instant::now(),
            counters: Counters::default(),
        }
    }

    /// Current config after applying a hot reload when the file changed.
    pub fn config(&self) -> Arc<Config> {
        match self.store.reload_if_changed() {
            ReloadOutcome::Unchanged => self.store.current(),
            ReloadOutcome::Reloaded(config) => {
                self.audit_reload(&config, true, None);
                config
            }
            ReloadOutcome::Failed(reason) => {
                let current = self.store.current();
                self.audit_reload(&current, false, Some(reason));
                current
            }
        }
    }

    pub fn force_reload(&self) {
        match self.store.force_reload() {
            ReloadOutcome::Unchanged => {}
            ReloadOutcome::Reloaded(config) => self.audit_reload(&config, true, None),
            ReloadOutcome::Failed(reason) => {
                let current = self.store.current();
                self.audit_reload(&current, false, Some(reason));
            }
        }
    }

    fn audit_reload(&self, config: &Config, ok: bool, reason: Option<String>) {
        let mut entry = AuditEntry {
            ts: now_rfc3339(),
            outcome: Some(if ok {
                "config_reload".to_string()
            } else {
                "config_reload_failed".to_string()
            }),
            ..AuditEntry::default()
        };
        entry.error = reason;
        self.audit.record(config, &entry);
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}
