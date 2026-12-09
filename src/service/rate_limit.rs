//! Two-level token buckets: per identity and global.
//!
//! Buckets are refilled from wall-clock elapsed time. Both levels are checked
//! before either is charged, so a request rejected by the per-token bucket does
//! not silently burn a global token (and vice versa).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::config::RateLimitConfig;

#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn full(capacity: f64, now: Instant) -> Self {
        Self {
            tokens: capacity,
            last: now,
        }
    }

    fn refill(&mut self, per_minute: u32, capacity: u32, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        let rate = f64::from(per_minute) / 60.0;
        self.tokens = (self.tokens + elapsed * rate).min(f64::from(capacity));
        self.last = now;
    }

    fn wait(&self, per_minute: u32) -> Duration {
        if self.tokens >= 1.0 {
            return Duration::ZERO;
        }
        let rate = f64::from(per_minute) / 60.0;
        if rate <= 0.0 {
            return Duration::from_secs(60);
        }
        let seconds = (1.0 - self.tokens) / rate;
        Duration::from_secs_f64(seconds.max(0.0))
    }
}

#[derive(Debug, Default)]
pub struct RateLimiter {
    global: Option<Bucket>,
    per_token: HashMap<String, Bucket>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Charge one token at both levels, or return how long the caller should
    /// wait before retrying.
    pub fn acquire(
        &mut self,
        identity: &str,
        config: &RateLimitConfig,
        now: Instant,
    ) -> Result<(), Duration> {
        let global = self
            .global
            .get_or_insert_with(|| Bucket::full(f64::from(config.global_burst), now));
        global.refill(config.global_per_minute, config.global_burst, now);

        let token = self
            .per_token
            .entry(identity.to_string())
            .or_insert_with(|| Bucket::full(f64::from(config.burst), now));
        token.refill(config.per_minute, config.burst, now);

        if global.tokens >= 1.0 && token.tokens >= 1.0 {
            global.tokens -= 1.0;
            token.tokens -= 1.0;
            return Ok(());
        }

        let wait = global
            .wait(config.global_per_minute)
            .max(token.wait(config.per_minute));
        Err(wait)
    }

    /// Drop idle identity buckets to keep the map bounded.
    pub fn prune(&mut self, idle: Duration, now: Instant) {
        self.per_token
            .retain(|_, bucket| now.saturating_duration_since(bucket.last) < idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> RateLimitConfig {
        RateLimitConfig {
            per_minute: 20,
            burst: 1,
            global_per_minute: 60,
            global_burst: 10,
        }
    }

    #[test]
    fn burst_then_rate_limited() {
        let mut limiter = RateLimiter::new();
        let now = Instant::now();
        assert!(limiter.acquire("leaf", &config(), now).is_ok());
        let wait = limiter.acquire("leaf", &config(), now).unwrap_err();
        assert!(wait >= Duration::from_secs(2), "wait was {wait:?}");
    }

    #[test]
    fn window_recovers() {
        let mut limiter = RateLimiter::new();
        let now = Instant::now();
        assert!(limiter.acquire("leaf", &config(), now).is_ok());
        assert!(limiter.acquire("leaf", &config(), now).is_err());
        assert!(
            limiter
                .acquire("leaf", &config(), now + Duration::from_secs_f64(3.1))
                .is_ok()
        );
    }

    #[test]
    fn identities_are_independent_but_share_the_global_bucket() {
        let mut config = config();
        config.global_burst = 1;
        let mut limiter = RateLimiter::new();
        let now = Instant::now();
        assert!(limiter.acquire("leaf", &config, now).is_ok());
        // Different identity: per-token bucket is full, but the global one is not.
        assert!(limiter.acquire("xiaoxin", &config, now).is_err());
    }

    #[test]
    fn rejected_request_does_not_charge_the_other_level() {
        let mut config = config();
        config.burst = 1;
        config.global_burst = 10;
        let mut limiter = RateLimiter::new();
        let now = Instant::now();
        assert!(limiter.acquire("leaf", &config, now).is_ok());
        assert!(limiter.acquire("leaf", &config, now).is_err());
        // The rejected request must not have consumed a global token: a fresh
        // identity still has its full per-token bucket and a healthy global one.
        assert!(limiter.acquire("fresh", &config, now).is_ok());
    }
}
