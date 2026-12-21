//! HTTP server for `lark-alertd`.

use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::api::{
    ApiError, ApiResponse, CardRequest, ErrorCode, HealthConfig, HealthCounters, HealthQueue,
    HealthResponse, Level, RawCardRequest, TextRequest, new_request_id, parse_json,
};
use crate::config::{Config, LoadedConfig};
use crate::error::LarkAlertError;
use crate::feed::{self, FeedInput};
use crate::templates::{render_card, render_text};

use super::audit::AuditEntry;
use super::auth::{Identity, authenticate};
use super::dedup::{Claim, content_key, idempotency_key};
use super::state::AppState;
use super::worker::{EnqueueError, Job, SendSettings};

#[derive(Debug)]
pub enum ServiceError {
    Bind(String),
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServiceError::Bind(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ServiceError {}

pub struct RunningServer {
    addr: SocketAddr,
    handle: tokio::task::JoinHandle<()>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl RunningServer {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub async fn shutdown(mut self) {
        if let Some(sender) = self.shutdown.take() {
            let _ = sender.send(());
        }
        let _ = self.handle.await;
    }
}

/// Bind, start serving, and return the actual address (useful with port 0).
pub async fn start(loaded: LoadedConfig) -> Result<RunningServer, ServiceError> {
    let addr = SocketAddr::from_str(&loaded.config.bind)
        .map_err(|_| ServiceError::Bind("config: bind must be an IP:PORT address".to_string()))?;

    let state = Arc::new(AppState::new(loaded));
    spawn_sighup(Arc::clone(&state));

    let app = Router::new()
        .route("/healthz", get(health).fallback(method_not_allowed))
        .route("/v1/card", post(card).fallback(method_not_allowed))
        .route("/v1/text", post(text).fallback(method_not_allowed))
        .route("/v1/raw-card", post(raw_card).fallback(method_not_allowed))
        .fallback(not_found)
        .layer(DefaultBodyLimit::disable())
        .with_state(state);

    let listener = TcpListener::bind(addr)
        .await
        .map_err(|error| ServiceError::Bind(format!("cannot bind {addr}: {error}")))?;
    let actual = listener
        .local_addr()
        .map_err(|error| ServiceError::Bind(error.to_string()))?;

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        })
        .await;
    });

    Ok(RunningServer {
        addr: actual,
        handle,
        shutdown: Some(shutdown_tx),
    })
}

#[cfg(unix)]
fn spawn_sighup(state: Arc<AppState>) {
    tokio::spawn(async move {
        let Ok(mut signal) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        else {
            return;
        };
        while signal.recv().await.is_some() {
            state.force_reload();
        }
    });
}

#[cfg(not(unix))]
fn spawn_sighup(_state: Arc<AppState>) {}

async fn health(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let request_id = request_id(&headers);
    let config = state.config();
    if let Err(error) = authenticate(&config, peer.ip(), &headers) {
        return error_response(&request_id, error);
    }

    let (sent, failed, rate_limited, deduplicated, feed_written, feed_errors) =
        state.counters.snapshot();
    let body = HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION").to_string(),
        uptime_s: state.uptime_secs(),
        stopped: config.is_stopped(),
        config: HealthConfig {
            loaded_at: state.store.loaded_at(),
            reload_ok: state.store.reload_ok(),
        },
        queue: HealthQueue {
            in_flight: state.worker.in_flight(),
            depth: state.worker.depth(),
        },
        counters: HealthCounters {
            sent,
            failed,
            rate_limited,
            deduplicated,
            feed_written,
            feed_errors,
        },
    };
    respond(
        StatusCode::OK,
        &request_id,
        serde_json::to_value(body).unwrap_or(Value::Null),
    )
}

async fn card(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_send(state, peer, headers, body, Endpoint::Card).await
}

async fn text(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_send(state, peer, headers, body, Endpoint::Text).await
}

async fn raw_card(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_send(state, peer, headers, body, Endpoint::RawCard).await
}

#[derive(Debug, Clone, Copy)]
enum Endpoint {
    Card,
    Text,
    RawCard,
}

impl Endpoint {
    fn path(self) -> &'static str {
        match self {
            Endpoint::Card => "/v1/card",
            Endpoint::Text => "/v1/text",
            Endpoint::RawCard => "/v1/raw-card",
        }
    }
}

struct Prepared {
    template: &'static str,
    payload: Value,
    service: Option<String>,
    node: Option<String>,
    level: Option<String>,
    idempotency_key: Option<String>,
    feed_title: String,
    feed_summary: String,
}

async fn handle_send(
    state: Arc<AppState>,
    peer: SocketAddr,
    headers: HeaderMap,
    body: Body,
    endpoint: Endpoint,
) -> Response {
    let request_id = request_id(&headers);
    let config = state.config();
    let source_ip = peer.ip().to_string();

    let identity = match authenticate(&config, peer.ip(), &headers) {
        Ok(identity) => identity,
        Err(error) => return error_response(&request_id, error),
    };

    if config.is_stopped() {
        let mut entry = base_entry(&request_id, &source_ip, endpoint);
        entry.token = Some(identity.name.clone());
        entry.outcome = Some("stopped".to_string());
        entry.http_status = Some(503);
        state.audit.record(&config, &entry);
        return error_response(
            &request_id,
            ApiError::new(ErrorCode::Stopped, "service is stopped (STOP file present)"),
        );
    }

    if matches!(endpoint, Endpoint::RawCard) && !config.allow_raw_card {
        return error_response(
            &request_id,
            ApiError::new(ErrorCode::Forbidden, "raw card is disabled"),
        );
    }

    let limit = config.max_body_bytes.saturating_add(1);
    let bytes = match to_bytes(body, limit).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                &request_id,
                ApiError::new(
                    ErrorCode::PayloadTooLarge,
                    format!("request body exceeds {} bytes", config.max_body_bytes),
                ),
            );
        }
    };

    let prepared = match prepare(&bytes, endpoint) {
        Ok(prepared) => prepared,
        Err(error) => {
            let status = error.code.http_status();
            let mut entry = base_entry(&request_id, &source_ip, endpoint);
            entry.token = Some(identity.name.clone());
            entry.outcome = Some("invalid_request".to_string());
            entry.http_status = Some(status);
            entry.error = Some(error.message.clone());
            state.audit.record(&config, &entry);
            return error_response(&request_id, error);
        }
    };

    let payload_bytes = serde_json::to_vec(&prepared.payload).unwrap_or_default();
    let content_sha256 = hex_sha256(&payload_bytes);
    let content_bytes = payload_bytes.len();
    let now = Instant::now();

    let idempotency_scope = prepared
        .idempotency_key
        .as_deref()
        .map(|key| idempotency_key(&identity.name, key));
    let content_scope =
        (config.dedup.content_window_secs > 0).then(|| content_key(&identity.name, &payload_bytes));

    let pending_ttl = Duration::from_secs(
        config
            .dedup
            .idempotency_ttl_secs
            .max(config.dur.total_deadline_secs.saturating_add(5)),
    );
    let mut claimed_idem: Option<String> = None;
    let mut claimed_content: Option<String> = None;

    if let Some(scope) = &idempotency_scope {
        match claim_dedup(&state, scope, now, pending_ttl) {
            Claim::Replay(replayed) => {
                return respond_deduplicated(
                    &state,
                    &config,
                    &replayed,
                    &source_ip,
                    &identity,
                    &prepared,
                    endpoint,
                    &content_sha256,
                    content_bytes,
                );
            }
            Claim::Busy => {
                return respond_in_flight(
                    &state,
                    &config,
                    &request_id,
                    &source_ip,
                    &identity,
                    &prepared,
                    endpoint,
                );
            }
            Claim::Winner => claimed_idem = Some(scope.clone()),
        }
    }
    if let Some(scope) = &content_scope {
        match claim_dedup(&state, scope, now, pending_ttl) {
            Claim::Replay(replayed) => {
                release_claims(&state, claimed_idem.as_deref(), None);
                return respond_deduplicated(
                    &state,
                    &config,
                    &replayed,
                    &source_ip,
                    &identity,
                    &prepared,
                    endpoint,
                    &content_sha256,
                    content_bytes,
                );
            }
            Claim::Busy => {
                release_claims(&state, claimed_idem.as_deref(), None);
                return respond_in_flight(
                    &state,
                    &config,
                    &request_id,
                    &source_ip,
                    &identity,
                    &prepared,
                    endpoint,
                );
            }
            Claim::Winner => claimed_content = Some(scope.clone()),
        }
    }

    if let Err(wait) = state.rate.lock().expect("rate lock").acquire(
        &identity.name,
        &config.rate_limit,
        Instant::now(),
    ) {
        release_claims(&state, claimed_idem.as_deref(), claimed_content.as_deref());
        state
            .counters
            .rate_limited
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut entry = base_entry(&request_id, &source_ip, endpoint);
        entry.token = Some(identity.name.clone());
        entry.template = Some(prepared.template.to_string());
        entry.service = prepared.service.clone();
        entry.node = prepared.node.clone();
        entry.level = prepared.level.clone();
        entry.idempotency_key = prepared.idempotency_key.clone();
        entry.outcome = Some("rate_limited".to_string());
        entry.http_status = Some(429);
        entry.content_sha256 = Some(content_sha256);
        entry.content_bytes = Some(content_bytes);
        state.audit.record(&config, &entry);

        let response = error_response(
            &request_id,
            ApiError::new(ErrorCode::RateLimited, "rate limit exceeded"),
        );
        return retry_after(response, wait);
    }

    let (reply_tx, reply_rx) = oneshot::channel();
    let job = Job {
        payload: prepared.payload.clone(),
        settings: SendSettings::from_config(&config),
        reply: reply_tx,
    };
    if let Err(error) = state.worker.try_enqueue(job) {
        release_claims(&state, claimed_idem.as_deref(), claimed_content.as_deref());
        state
            .counters
            .failed
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut entry = base_entry(&request_id, &source_ip, endpoint);
        entry.token = Some(identity.name.clone());
        entry.template = Some(prepared.template.to_string());
        entry.outcome = Some(match error {
            EnqueueError::Full => "busy".to_string(),
            EnqueueError::Closed => "closed".to_string(),
        });
        entry.http_status = Some(503);
        state.audit.record(&config, &entry);

        let error = match error {
            EnqueueError::Full => ApiError::new(ErrorCode::Busy, "send queue is full"),
            EnqueueError::Closed => ApiError::new(ErrorCode::Internal, "send queue is closed"),
        };
        let response = error_response(&request_id, error);
        return retry_after(response, Duration::from_secs(1));
    }

    let deadline = Duration::from_secs(config.dur.total_deadline_secs);
    let result = match tokio::time::timeout(deadline, reply_rx).await {
        Err(_) => {
            release_claims(&state, claimed_idem.as_deref(), claimed_content.as_deref());
            state
                .counters
                .failed
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut entry = base_entry(&request_id, &source_ip, endpoint);
            entry.token = Some(identity.name.clone());
            entry.template = Some(prepared.template.to_string());
            entry.outcome = Some("upstream_timeout".to_string());
            entry.http_status = Some(504);
            entry.latency_ms = Some(now.elapsed().as_millis() as u64);
            state.audit.record(&config, &entry);
            return error_response(
                &request_id,
                ApiError::new(ErrorCode::UpstreamTimeout, "send deadline exceeded"),
            );
        }
        Ok(Err(_)) => {
            release_claims(&state, claimed_idem.as_deref(), claimed_content.as_deref());
            state
                .counters
                .failed
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return error_response(
                &request_id,
                ApiError::new(ErrorCode::Internal, "send worker disappeared"),
            );
        }
        Ok(Ok(result)) => result,
    };

    match result {
        Ok(stats) => {
            state
                .counters
                .sent
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let finished_at = Instant::now();
            {
                let mut dedup = state.dedup.lock().expect("dedup lock");
                if let Some(scope) = &claimed_idem {
                    dedup.finish(
                        scope,
                        &request_id,
                        Duration::from_secs(config.dedup.idempotency_ttl_secs),
                        finished_at,
                    );
                }
                if let Some(scope) = &claimed_content {
                    dedup.finish(
                        scope,
                        &request_id,
                        Duration::from_secs(config.dedup.content_window_secs),
                        finished_at,
                    );
                }
            }

            let mut entry = success_entry(
                &request_id,
                &source_ip,
                &identity,
                &prepared,
                endpoint,
                &content_sha256,
                content_bytes,
                &config,
            );
            entry.outcome = Some("sent".to_string());
            entry.deduplicated = Some(false);
            entry.http_status = Some(200);
            entry.attempts = Some(stats.attempts);
            entry.latency_ms = Some(stats.elapsed_ms);
            state.audit.record(&config, &entry);

            if config.feed.enabled {
                let outcome = config
                    .feed_path()
                    .map_err(|error| error.to_string())
                    .and_then(|path| {
                        let input = FeedInput {
                            ts: feed::now_ts(),
                            source: "lark-alertd".to_string(),
                            service: prepared.service.clone(),
                            node: prepared.node.clone(),
                            level: prepared.level.clone(),
                            idempotency_key: prepared.idempotency_key.clone(),
                            title: prepared.feed_title.clone(),
                            summary: prepared.feed_summary.clone(),
                        };
                        feed::emit(&path, config.feed.retain_days, &input)
                            .map(|_| ())
                            .map_err(|error| error.to_string())
                    });
                match outcome {
                    Ok(()) => {
                        state
                            .counters
                            .feed_written
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    Err(error) => {
                        state
                            .counters
                            .feed_errors
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        eprintln!("lark-alertd: feed write failed: {error}");
                    }
                }
            }

            let mut body = ApiResponse::success(request_id.clone(), prepared.template);
            body.deduplicated = Some(false);
            respond(
                StatusCode::OK,
                &request_id,
                serde_json::to_value(body).unwrap_or(Value::Null),
            )
        }
        Err(error) => {
            release_claims(&state, claimed_idem.as_deref(), claimed_content.as_deref());
            state
                .counters
                .failed
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let attempts = attempts_from_error(&error);
            let feishu_code = feishu_code_from_error(&error);
            let api_error = api_error_for_send(error);

            let mut entry = base_entry(&request_id, &source_ip, endpoint);
            entry.token = Some(identity.name.clone());
            entry.template = Some(prepared.template.to_string());
            entry.service = prepared.service.clone();
            entry.node = prepared.node.clone();
            entry.level = prepared.level.clone();
            entry.idempotency_key = prepared.idempotency_key.clone();
            entry.outcome = Some("failed".to_string());
            entry.http_status = Some(api_error.code.http_status());
            entry.feishu_code = feishu_code;
            entry.attempts = Some(attempts);
            entry.latency_ms = Some(now.elapsed().as_millis() as u64);
            entry.content_sha256 = Some(content_sha256);
            entry.content_bytes = Some(content_bytes);
            state.audit.record(&config, &entry);

            error_response(&request_id, api_error)
        }
    }
}

fn prepare(bytes: &[u8], endpoint: Endpoint) -> Result<Prepared, ApiError> {
    match endpoint {
        Endpoint::Card => {
            let request = parse_json::<CardRequest>(bytes)?;
            let payload = render_card(&request)?;
            let template = request.template.as_str();
            let fields = request.fields;
            let markdown = fields.markdown.clone().unwrap_or_default();
            let feed_title = fields
                .title
                .as_deref()
                .filter(|title| !title.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| template.to_string());
            let feed_summary = fields
                .summary
                .as_deref()
                .filter(|summary| !summary.trim().is_empty())
                .map(str::to_string)
                .unwrap_or(markdown);
            Ok(Prepared {
                template,
                payload,
                service: fields.service,
                node: fields.node,
                level: Some(fields.level.unwrap_or_default().as_str().to_string()),
                idempotency_key: request.idempotency_key,
                feed_title,
                feed_summary,
            })
        }
        Endpoint::Text => {
            let request = parse_json::<TextRequest>(bytes)?;
            let payload = render_text(&request)?;
            let feed_title = request
                .text
                .lines()
                .next()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .unwrap_or("text")
                .to_string();
            let feed_summary = request.text.clone();
            Ok(Prepared {
                template: "text",
                payload,
                service: request.service,
                node: request.node,
                level: Some(request.level.unwrap_or(Level::Info).as_str().to_string()),
                idempotency_key: request.idempotency_key,
                feed_title,
                feed_summary,
            })
        }
        Endpoint::RawCard => {
            let request = parse_json::<RawCardRequest>(bytes)?;
            request.validate()?;
            validate_raw_card(&request.card)?;
            let feed_title = request
                .card
                .pointer("/header/title/content")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("raw-card")
                .to_string();
            let feed_summary = request
                .card
                .pointer("/header/subtitle/content")
                .and_then(Value::as_str)
                .filter(|summary| !summary.trim().is_empty())
                .unwrap_or("")
                .to_string();
            Ok(Prepared {
                template: "raw",
                payload: json!({"msg_type": "interactive", "card": request.card}),
                service: None,
                node: None,
                level: None,
                idempotency_key: request.idempotency_key,
                feed_title,
                feed_summary,
            })
        }
    }
}

fn claim_dedup(state: &AppState, scope: &str, now: Instant, pending_ttl: Duration) -> Claim {
    state
        .dedup
        .lock()
        .expect("dedup lock")
        .claim(scope, now, pending_ttl)
}

fn release_claims(state: &AppState, idempotency: Option<&str>, content: Option<&str>) {
    let mut dedup = state.dedup.lock().expect("dedup lock");
    if let Some(scope) = idempotency {
        dedup.release(scope);
    }
    if let Some(scope) = content {
        dedup.release(scope);
    }
}

#[allow(clippy::too_many_arguments)]
fn respond_deduplicated(
    state: &AppState,
    config: &Config,
    replayed: &str,
    source_ip: &str,
    identity: &Identity,
    prepared: &Prepared,
    endpoint: Endpoint,
    content_sha256: &str,
    content_bytes: usize,
) -> Response {
    state
        .counters
        .deduplicated
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut entry = success_entry(
        replayed,
        source_ip,
        identity,
        prepared,
        endpoint,
        content_sha256,
        content_bytes,
        config,
    );
    entry.outcome = Some("deduplicated".to_string());
    entry.deduplicated = Some(true);
    entry.http_status = Some(200);
    state.audit.record(config, &entry);

    let mut body = ApiResponse::success(replayed.to_string(), prepared.template);
    body.deduplicated = Some(true);
    respond(
        StatusCode::OK,
        replayed,
        serde_json::to_value(body).unwrap_or(Value::Null),
    )
}

#[allow(clippy::too_many_arguments)]
fn respond_in_flight(
    state: &AppState,
    config: &Config,
    request_id: &str,
    source_ip: &str,
    identity: &Identity,
    prepared: &Prepared,
    endpoint: Endpoint,
) -> Response {
    let mut entry = base_entry(request_id, source_ip, endpoint);
    entry.token = Some(identity.name.clone());
    entry.template = Some(prepared.template.to_string());
    entry.service = prepared.service.clone();
    entry.node = prepared.node.clone();
    entry.level = prepared.level.clone();
    entry.idempotency_key = prepared.idempotency_key.clone();
    entry.outcome = Some("busy".to_string());
    entry.http_status = Some(503);
    state.audit.record(config, &entry);

    let response = error_response(
        request_id,
        ApiError::new(
            ErrorCode::Busy,
            "a request with the same idempotency key or content is in flight",
        ),
    );
    retry_after(response, Duration::from_secs(1))
}

fn base_entry(request_id: &str, source_ip: &str, endpoint: Endpoint) -> AuditEntry {
    AuditEntry::new(request_id, source_ip, endpoint.path())
}

#[allow(clippy::too_many_arguments)]
fn success_entry(
    request_id: &str,
    source_ip: &str,
    identity: &Identity,
    prepared: &Prepared,
    endpoint: Endpoint,
    content_sha256: &str,
    content_bytes: usize,
    config: &Config,
) -> AuditEntry {
    let mut entry = base_entry(request_id, source_ip, endpoint);
    entry.token = Some(identity.name.clone());
    entry.template = Some(prepared.template.to_string());
    entry.service = prepared.service.clone();
    entry.node = prepared.node.clone();
    entry.level = prepared.level.clone();
    entry.idempotency_key = prepared.idempotency_key.clone();
    entry.content_sha256 = Some(content_sha256.to_string());
    entry.content_bytes = Some(content_bytes);
    if config.audit.include_content {
        let content = serde_json::to_string(&prepared.payload).unwrap_or_default();
        entry.content = Some(content.chars().take(2_000).collect());
    }
    entry
}

fn validate_raw_card(card: &Value) -> Result<(), ApiError> {
    let Some(object) = card.as_object() else {
        return Err(raw_error("card must be a JSON object"));
    };
    if object.get("schema").and_then(Value::as_str) != Some("2.0") {
        return Err(raw_error("card.schema must be \"2.0\""));
    }
    let template = object
        .get("header")
        .and_then(|header| header.get("template"))
        .and_then(Value::as_str);
    if !matches!(
        template,
        Some("blue" | "green" | "orange" | "red" | "carmine")
    ) {
        return Err(raw_error(
            "card.header.template must be blue|green|orange|red|carmine",
        ));
    }
    if serde_json::to_vec(card)
        .map(|bytes| bytes.len())
        .unwrap_or(0)
        > crate::api::MAX_BODY_BYTES
    {
        return Err(raw_error("card exceeds 64 KiB"));
    }
    walk_raw(card)?;
    Ok(())
}

fn walk_raw(value: &Value) -> Result<(), ApiError> {
    match value {
        Value::Object(map) => {
            for key in [
                "button", "action", "image", "img", "open_url", "url", "href",
            ] {
                if map.contains_key(key) {
                    return Err(raw_error(format!("element `{key}` is not allowed")));
                }
            }
            if let Some(tag) = map.get("tag").and_then(Value::as_str) {
                const ALLOWED: &[&str] = &["div", "hr", "markdown", "plain_text", "lark_md"];
                if !ALLOWED.contains(&tag) {
                    return Err(raw_error(format!("element tag `{tag}` is not allowed")));
                }
            }
            for child in map.values() {
                walk_raw(child)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                walk_raw(item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn raw_error(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::RawCardInvalid, message)
}

fn api_error_for_send(error: LarkAlertError) -> ApiError {
    match error {
        LarkAlertError::Validation(message) => ApiError::new(ErrorCode::InvalidRequest, message),
        LarkAlertError::Business { code, msg } => ApiError::new(
            ErrorCode::UpstreamBusinessError,
            format!("feishu business error {code}: {msg}"),
        )
        .with_feishu_code(code),
        LarkAlertError::HttpStatus { status, .. } => {
            ApiError::new(ErrorCode::UpstreamError, format!("feishu HTTP {status}"))
        }
        LarkAlertError::Http(_) => {
            ApiError::new(ErrorCode::UpstreamError, "feishu transport error")
        }
        LarkAlertError::InvalidResponse(_) | LarkAlertError::Json(_) => {
            ApiError::new(ErrorCode::UpstreamError, "invalid feishu response")
        }
        LarkAlertError::Io(_) => ApiError::new(ErrorCode::UpstreamError, "network error"),
        LarkAlertError::InvalidUrl(_) => {
            ApiError::new(ErrorCode::UpstreamError, "invalid webhook URL")
        }
        LarkAlertError::RetryExhausted { source, .. } => api_error_for_send(*source),
    }
}

fn attempts_from_error(error: &LarkAlertError) -> u32 {
    match error {
        LarkAlertError::RetryExhausted { retries, .. } => retries.saturating_add(1),
        _ => 1,
    }
}

fn feishu_code_from_error(error: &LarkAlertError) -> Option<i64> {
    match error {
        LarkAlertError::Business { code, .. } => Some(*code),
        LarkAlertError::RetryExhausted { source, .. } => feishu_code_from_error(source),
        _ => None,
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn request_id(headers: &HeaderMap) -> String {
    headers
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && value.len() <= 128)
        .map(str::to_string)
        .unwrap_or_else(new_request_id)
}

fn respond(status: StatusCode, request_id: &str, body: Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    if let Ok(value) = HeaderValue::from_str(request_id) {
        response.headers_mut().insert("x-request-id", value);
    }
    response
}

fn error_response(request_id: &str, error: ApiError) -> Response {
    let status =
        StatusCode::from_u16(error.code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = ApiResponse::failure(request_id.to_string(), error);
    respond(
        status,
        request_id,
        serde_json::to_value(body).unwrap_or(Value::Null),
    )
}

fn retry_after(mut response: Response, wait: Duration) -> Response {
    let seconds = wait.as_secs_f64().ceil().max(1.0) as u64;
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

async fn not_found(headers: HeaderMap) -> Response {
    let request_id = request_id(&headers);
    error_response(
        &request_id,
        ApiError::new(ErrorCode::NotFound, "path not found"),
    )
}

async fn method_not_allowed(headers: HeaderMap) -> Response {
    let request_id = request_id(&headers);
    error_response(
        &request_id,
        ApiError::new(ErrorCode::MethodNotAllowed, "method not allowed"),
    )
}
