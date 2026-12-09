//! Bounded send queue with a blocking worker pool.
//!
//! `tokio::sync::mpsc` bounds the queue (`queue_depth`); a semaphore bounds how
//! many Feishu sends may run at once (`max_in_flight`). The actual HTTP call is
//! blocking, so it runs on `spawn_blocking` and never stalls the runtime.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::client::{LarkAlert, SendStats};
use crate::config::Config;
use crate::error::LarkAlertError;

#[derive(Debug, Clone)]
pub struct SendSettings {
    pub webhook_url: String,
    pub secret: String,
    pub timeout_secs: u64,
    pub max_retries: u32,
}

impl SendSettings {
    pub fn from_config(config: &Config) -> Self {
        Self {
            webhook_url: config.webhook_url.clone(),
            secret: config.secret.clone(),
            timeout_secs: config.dur.request_timeout_secs,
            max_retries: config.dur.max_retries,
        }
    }
}

pub struct Job {
    pub payload: Value,
    pub settings: SendSettings,
    pub reply: oneshot::Sender<Result<SendStats, LarkAlertError>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueError {
    /// The bounded queue is full.
    Full,
    /// The dispatcher is gone (shutdown).
    Closed,
}

pub struct Worker {
    tx: mpsc::Sender<Job>,
    in_flight: Arc<AtomicU64>,
    queued: Arc<AtomicU64>,
}

impl Worker {
    pub fn new(config: &Config) -> Self {
        let (tx, mut rx) = mpsc::channel::<Job>(config.dur.queue_depth.max(1));
        let in_flight = Arc::new(AtomicU64::new(0));
        let queued = Arc::new(AtomicU64::new(0));
        let permits = Arc::new(Semaphore::new(config.dur.max_in_flight.max(1)));

        let dispatcher_in_flight = Arc::clone(&in_flight);
        let dispatcher_queued = Arc::clone(&queued);

        tokio::spawn(async move {
            loop {
                // Acquire the permit *before* taking a job: while all workers
                // are busy the dispatcher stops draining the channel, so
                // `queue_depth` stays meaningful and `try_enqueue` can report
                // `busy`.
                let Ok(permit) = Arc::clone(&permits).acquire_owned().await else {
                    break;
                };
                let Some(job) = rx.recv().await else {
                    break;
                };
                saturating_decrement(&dispatcher_queued);
                dispatcher_in_flight.fetch_add(1, Ordering::Relaxed);

                let in_flight = Arc::clone(&dispatcher_in_flight);
                tokio::task::spawn_blocking(move || {
                    let result = send_job(&job.payload, &job.settings);
                    // The handler may have timed out; dropping the receiver is fine.
                    let _ = job.reply.send(result);
                    saturating_decrement(&in_flight);
                    drop(permit);
                });
            }
        });

        Self {
            tx,
            in_flight,
            queued,
        }
    }

    pub fn try_enqueue(&self, job: Job) -> Result<(), EnqueueError> {
        // Increment before sending: the dispatcher may consume the job (and
        // decrement) before `try_send` returns.
        self.queued.fetch_add(1, Ordering::Relaxed);
        match self.tx.try_send(job) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                saturating_decrement(&self.queued);
                Err(EnqueueError::Full)
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                saturating_decrement(&self.queued);
                Err(EnqueueError::Closed)
            }
        }
    }

    pub fn in_flight(&self) -> u64 {
        self.in_flight.load(Ordering::Relaxed)
    }

    /// Jobs accepted but not yet being sent.
    pub fn depth(&self) -> u64 {
        self.queued.load(Ordering::Relaxed)
    }
}

fn saturating_decrement(counter: &AtomicU64) {
    let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_sub(1))
    });
}

fn send_job(payload: &Value, settings: &SendSettings) -> Result<SendStats, LarkAlertError> {
    let mut alert = LarkAlert::new(&settings.webhook_url)?
        .with_timeout(Duration::from_secs(settings.timeout_secs))
        .with_max_retries(settings.max_retries);
    if !settings.secret.is_empty() {
        alert = alert.with_secret(&settings.secret);
    }
    alert.send_with_stats(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_never_underflow() {
        let counter = AtomicU64::new(0);
        saturating_decrement(&counter);
        assert_eq!(counter.load(Ordering::Relaxed), 0);

        counter.store(2, Ordering::Relaxed);
        saturating_decrement(&counter);
        assert_eq!(counter.load(Ordering::Relaxed), 1);
    }
}
