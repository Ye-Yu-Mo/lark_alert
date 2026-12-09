//! In-memory idempotency / content-fingerprint deduplication.
//!
//! A key is claimed *before* the send starts, so two concurrent requests with
//! the same key cannot both reach Feishu. The first request owns the claim;
//! the second gets `Busy` (503) and can retry, which then replays the finished
//! request. Failures/timeouts release the claim so a retry is allowed.
//!
//! Only successful sends become replayable entries. The table is intentionally
//! not persisted: a daemon restart allows the same key to send again
//! (documented in `docs/operations.md`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug)]
enum State {
    Pending {
        expires_at: Instant,
    },
    Done {
        request_id: String,
        expires_at: Instant,
    },
}

#[derive(Debug)]
struct Entry {
    state: State,
}

/// Result of claiming a dedup key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The caller owns the key until it calls `finish` or `release`.
    Winner,
    /// A previous request with this key already succeeded.
    Replay(String),
    /// Another request with this key is currently in flight.
    Busy,
}

#[derive(Debug, Default)]
pub struct Dedup {
    entries: HashMap<String, Entry>,
}

impl Dedup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Claim a key before sending. `pending_ttl` bounds a leaked claim if the
    /// process is interrupted between claim and release.
    pub fn claim(&mut self, key: &str, now: Instant, pending_ttl: Duration) -> Claim {
        self.purge(now);

        let existing = match self.entries.get(key) {
            Some(entry) => match &entry.state {
                State::Done {
                    request_id,
                    expires_at,
                } if *expires_at > now => Some(Claim::Replay(request_id.clone())),
                State::Pending { expires_at } if *expires_at > now => Some(Claim::Busy),
                _ => None,
            },
            None => None,
        };
        if let Some(claim) = existing {
            return claim;
        }

        self.entries.insert(
            key.to_string(),
            Entry {
                state: State::Pending {
                    expires_at: now + pending_ttl,
                },
            },
        );
        Claim::Winner
    }

    /// Turn a winning claim into a replayable entry.
    pub fn finish(&mut self, key: &str, request_id: &str, ttl: Duration, now: Instant) {
        if ttl.is_zero() {
            self.entries.remove(key);
            return;
        }
        self.entries.insert(
            key.to_string(),
            Entry {
                state: State::Done {
                    request_id: request_id.to_string(),
                    expires_at: now + ttl,
                },
            },
        );
    }

    /// Release a claim that did not result in a successful send. A finished
    /// (`Done`) entry is left untouched.
    pub fn release(&mut self, key: &str) {
        if matches!(
            self.entries.get(key),
            Some(Entry {
                state: State::Pending { .. }
            })
        ) {
            self.entries.remove(key);
        }
    }

    pub fn purge(&mut self, now: Instant) {
        self.entries.retain(|_, entry| match &entry.state {
            State::Pending { expires_at } | State::Done { expires_at, .. } => *expires_at > now,
        });
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Scope keys by identity so one machine's key cannot deduplicate another's.
pub fn idempotency_key(identity: &str, key: &str) -> String {
    format!("idem:{identity}:{key}")
}

pub fn content_key(identity: &str, payload: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(identity.as_bytes());
    hasher.update(b"\0");
    hasher.update(payload);
    format!("content:{identity}:{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_prevents_concurrent_double_send() {
        let mut dedup = Dedup::new();
        let now = Instant::now();
        let ttl = Duration::from_secs(60);

        assert_eq!(dedup.claim("k", now, ttl), Claim::Winner);
        assert_eq!(dedup.claim("k", now, ttl), Claim::Busy);

        dedup.finish("k", "abc", ttl, now);
        assert_eq!(dedup.claim("k", now, ttl), Claim::Replay("abc".into()));
    }

    #[test]
    fn failure_releases_the_claim() {
        let mut dedup = Dedup::new();
        let now = Instant::now();
        let ttl = Duration::from_secs(60);

        assert_eq!(dedup.claim("k", now, ttl), Claim::Winner);
        dedup.release("k");
        assert_eq!(dedup.claim("k", now, ttl), Claim::Winner);
    }

    #[test]
    fn release_does_not_drop_a_finished_entry() {
        let mut dedup = Dedup::new();
        let now = Instant::now();
        let ttl = Duration::from_secs(60);
        assert_eq!(dedup.claim("k", now, ttl), Claim::Winner);
        dedup.finish("k", "abc", ttl, now);
        dedup.release("k");
        assert_eq!(dedup.claim("k", now, ttl), Claim::Replay("abc".into()));
    }

    #[test]
    fn entries_expire() {
        let mut dedup = Dedup::new();
        let now = Instant::now();
        assert_eq!(
            dedup.claim("k", now, Duration::from_millis(10)),
            Claim::Winner
        );
        dedup.finish("k", "abc", Duration::from_millis(10), now);
        assert_eq!(
            dedup.claim(
                "k",
                now + Duration::from_millis(20),
                Duration::from_secs(60)
            ),
            Claim::Winner
        );
    }

    #[test]
    fn keys_are_scoped_by_identity() {
        let now = Instant::now();
        let mut dedup = Dedup::new();
        let ttl = Duration::from_secs(60);
        assert_eq!(
            dedup.claim(&idempotency_key("leaf", "k"), now, ttl),
            Claim::Winner
        );
        dedup.finish(&idempotency_key("leaf", "k"), "one", ttl, now);
        assert!(matches!(
            dedup.claim(&idempotency_key("leaf", "k"), now, ttl),
            Claim::Replay(_)
        ));
        assert_eq!(
            dedup.claim(&idempotency_key("xiaoxin", "k"), now, ttl),
            Claim::Winner
        );

        assert_ne!(content_key("leaf", b"{}"), content_key("xiaoxin", b"{}"));
        assert_eq!(content_key("leaf", b"{}"), content_key("leaf", b"{}"));
    }
}
