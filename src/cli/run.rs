//! `lark-alert` command implementation.
//!
//! Two transport modes share one renderer:
//!
//! * `mode=http`   — POST the contract request to the local `lark-alertd`;
//! * `mode=direct` — build the Feishu payload and send it with [`LarkAlert`].
//!
//! Fallback is the whole point of the CLI: if the local service cannot be
//! reached (connection error, 429 or 5xx) and the config has a webhook and the
//! caller did not pass `--no-fallback`, the message is sent directly instead of
//! being dropped. `--no-fallback` turns that into exit code 6.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::args::{CardArgs, Cli, Command, TextArgs};
use crate::api::{
    ApiError, ApiResponse, CardFields, CardRequest, ErrorCode, FieldInput, MAX_BODY_BYTES,
    TextRequest, new_request_id,
};
use crate::client::LarkAlert;
use crate::error::LarkAlertError;
use crate::templates::{render_card, render_text};

const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:18888";
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_INVALID_REQUEST: i32 = 3;
pub const EXIT_AUTH: i32 = 4;
pub const EXIT_RATE_LIMITED: i32 = 5;
pub const EXIT_SEND_FAILED: i32 = 6;
pub const EXIT_STOPPED: i32 = 7;

/// Run the CLI. Returns the process exit code (the caller exits with it).
pub fn run() -> i32 {
    let cli = Cli::parse();

    let config = match load_config(cli.config.as_deref()) {
        Ok(config) => config,
        Err(message) => {
            return fail(
                &cli,
                Failure {
                    exit: EXIT_USAGE,
                    code: "config_error".to_string(),
                    message,
                    field: None,
                },
            );
        }
    };

    let endpoint = match resolve_endpoint(cli.endpoint.as_deref(), config.as_ref()) {
        Ok(endpoint) => endpoint,
        Err(message) => {
            return fail(
                &cli,
                Failure {
                    exit: EXIT_USAGE,
                    code: "config_error".to_string(),
                    message,
                    field: None,
                },
            );
        }
    };

    match &cli.command {
        Command::Health => run_health(&cli, &endpoint),
        Command::Text(args) => run_text(&cli, config.as_ref(), &endpoint, args),
        Command::Card(args) => run_card(&cli, config.as_ref(), &endpoint, args),
    }
}

fn run_text(cli: &Cli, config: Option<&FileConfig>, endpoint: &str, args: &TextArgs) -> i32 {
    let request = TextRequest {
        text: args.text.clone(),
        service: args.service.clone(),
        node: args.node.clone(),
        level: args.level.map(Into::into),
        idempotency_key: args.idempotency_key.clone(),
        channel: args.channel.clone(),
    };

    if let Err(error) = request.validate() {
        return fail(cli, failure_from_api_error(error));
    }

    let http_body = match serde_json::to_value(&request) {
        Ok(value) => value,
        Err(error) => return fail(cli, internal_failure(error)),
    };
    let direct_body = match render_text(&request) {
        Ok(value) => value,
        Err(error) => return fail(cli, failure_from_api_error(error)),
    };

    finish(
        cli,
        send(
            cli,
            config,
            endpoint,
            "/v1/text",
            &http_body,
            &direct_body,
            "text",
        ),
    )
}

fn run_card(cli: &Cli, config: Option<&FileConfig>, endpoint: &str, args: &CardArgs) -> i32 {
    let mut fields: Vec<FieldInput> = args
        .fields
        .iter()
        .map(|field| FieldInput {
            label: field.label.clone(),
            value: field.value.clone(),
            wide: false,
        })
        .collect();
    fields.extend(args.wide_fields.iter().map(|field| FieldInput {
        label: field.label.clone(),
        value: field.value.clone(),
        wide: true,
    }));

    let request = CardRequest {
        template: args.template.into(),
        fields: CardFields {
            service: args.service.clone(),
            node: args.node.clone(),
            title: args.title.clone(),
            markdown: args.markdown.clone(),
            level: args.level.map(Into::into),
            timestamp: args.timestamp.clone(),
            summary: args.summary.clone(),
            fields,
            mention: args.mention.clone(),
            details: args.details.clone(),
            note: args.note.clone(),
        },
        idempotency_key: args.idempotency_key.clone(),
        channel: args.channel.clone(),
    };

    if let Err(error) = request.validate() {
        return fail(cli, failure_from_api_error(error));
    }

    let http_body = match serde_json::to_value(&request) {
        Ok(value) => value,
        Err(error) => return fail(cli, internal_failure(error)),
    };
    let direct_body = match render_card(&request) {
        Ok(value) => value,
        Err(error) => return fail(cli, failure_from_api_error(error)),
    };

    let template = request.template.as_str();
    finish(
        cli,
        send(
            cli,
            config,
            endpoint,
            "/v1/card",
            &http_body,
            &direct_body,
            template,
        ),
    )
}

fn run_health(cli: &Cli, endpoint: &str) -> i32 {
    match get_health(endpoint) {
        Ok((status, body)) => {
            if status != 200 {
                return fail(
                    cli,
                    Failure {
                        exit: EXIT_SEND_FAILED,
                        code: "service_error".to_string(),
                        message: format!(
                            "service health returned HTTP {status} at {}",
                            endpoint_host(endpoint)
                        ),
                        field: None,
                    },
                );
            }

            let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            if cli.json {
                println!("{value}");
            } else {
                println!(
                    "ok={} version={} uptime_s={} stopped={}",
                    value["ok"].as_bool().unwrap_or(false),
                    value["version"].as_str().unwrap_or("?"),
                    value["uptime_s"].as_u64().unwrap_or(0),
                    value["stopped"].as_bool().unwrap_or(false)
                );
            }
            EXIT_OK
        }
        Err(()) => fail(
            cli,
            Failure {
                exit: EXIT_SEND_FAILED,
                code: "unavailable".to_string(),
                message: format!("service unavailable at {}", endpoint_host(endpoint)),
                field: None,
            },
        ),
    }
}

/// Transport mode of a successful send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Http,
    Direct,
}

impl Mode {
    const fn as_str(self) -> &'static str {
        match self {
            Mode::Http => "http",
            Mode::Direct => "direct",
        }
    }
}

#[derive(Debug)]
struct Sent {
    mode: Mode,
    request_id: String,
    template: &'static str,
    deduplicated: Option<bool>,
}

#[derive(Debug)]
struct Failure {
    exit: i32,
    code: String,
    message: String,
    field: Option<String>,
}

fn send(
    cli: &Cli,
    config: Option<&FileConfig>,
    endpoint: &str,
    path: &str,
    http_body: &Value,
    direct_body: &Value,
    template: &'static str,
) -> Result<Sent, Failure> {
    let request_id = new_request_id();

    if cli.direct {
        return direct_send(config, direct_body, template, request_id);
    }

    match post_json(endpoint, path, http_body, &request_id) {
        Ok((status, body)) => match status {
            200..=299 => match parse_api_response(&body) {
                Some(response) if response.ok => Ok(Sent {
                    mode: Mode::Http,
                    request_id: if response.request_id.is_empty() {
                        request_id
                    } else {
                        response.request_id
                    },
                    template,
                    deduplicated: response.deduplicated,
                }),
                Some(response) => Err(response
                    .error
                    .map(failure_from_api_error)
                    .unwrap_or_else(|| protocol_failure("service returned ok=false"))),
                None => Err(protocol_failure("service returned an invalid response")),
            },
            400 | 413 => Err(status_failure(status, &body)),
            401 | 403 => Err(status_failure(status, &body)),
            404 | 405 => Err(Failure {
                exit: EXIT_USAGE,
                code: "endpoint_error".to_string(),
                message: format!("service endpoint returned HTTP {status}"),
                field: None,
            }),
            429 => match maybe_fallback(cli, config, direct_body, template, &request_id) {
                Some(result) => result,
                None => Err(status_failure(status, &body)),
            },
            503 if response_code(&body) == Some(ErrorCode::Stopped) => {
                Err(status_failure(status, &body))
            }
            500..=599 => match maybe_fallback(cli, config, direct_body, template, &request_id) {
                Some(result) => result,
                None => Err(Failure {
                    exit: EXIT_SEND_FAILED,
                    code: "service_error".to_string(),
                    message: format!(
                        "service returned HTTP {status} at {}",
                        endpoint_host(endpoint)
                    ),
                    field: None,
                }),
            },
            _ => Err(Failure {
                exit: EXIT_SEND_FAILED,
                code: "unexpected_status".to_string(),
                message: format!("service returned HTTP {status}"),
                field: None,
            }),
        },
        Err(()) => match maybe_fallback(cli, config, direct_body, template, &request_id) {
            Some(result) => result,
            None => Err(Failure {
                exit: EXIT_SEND_FAILED,
                code: "unavailable".to_string(),
                message: format!("service unavailable at {}", endpoint_host(endpoint)),
                field: None,
            }),
        },
    }
}

/// Fall back to a direct send, or return `None` when fallback is not allowed.
fn maybe_fallback(
    cli: &Cli,
    config: Option<&FileConfig>,
    direct_body: &Value,
    template: &'static str,
    request_id: &str,
) -> Option<Result<Sent, Failure>> {
    if cli.no_fallback || !has_webhook(config) {
        return None;
    }
    eprintln!("fallback=direct");
    Some(direct_send(
        config,
        direct_body,
        template,
        request_id.to_string(),
    ))
}

fn direct_send(
    config: Option<&FileConfig>,
    body: &Value,
    template: &'static str,
    request_id: String,
) -> Result<Sent, Failure> {
    let Some(webhook_url) = config.and_then(|config| config.webhook_url.as_deref()) else {
        return Err(Failure {
            exit: EXIT_SEND_FAILED,
            code: "no_webhook".to_string(),
            message: "webhook_url is not configured; cannot send directly".to_string(),
            field: None,
        });
    };
    if webhook_url.trim().is_empty() {
        return Err(Failure {
            exit: EXIT_SEND_FAILED,
            code: "no_webhook".to_string(),
            message: "webhook_url is empty; cannot send directly".to_string(),
            field: None,
        });
    }

    let alert = match LarkAlert::new(webhook_url) {
        Ok(alert) => alert,
        Err(_) => {
            return Err(Failure {
                exit: EXIT_SEND_FAILED,
                code: "invalid_webhook".to_string(),
                message: "configured webhook_url is not a valid http(s) URL".to_string(),
                field: None,
            });
        }
    };
    let alert = match config.and_then(|config| config.secret.as_deref()) {
        Some(secret) if !secret.is_empty() => alert.with_secret(secret),
        _ => alert,
    };

    match alert.send(body) {
        Ok(()) => Ok(Sent {
            mode: Mode::Direct,
            request_id,
            template,
            deduplicated: None,
        }),
        Err(error) => Err(Failure {
            exit: EXIT_SEND_FAILED,
            code: "direct_failed".to_string(),
            message: direct_error_message(&error),
            field: None,
        }),
    }
}

/// Never interpolate the underlying error: `ureq` messages contain the webhook
/// URL, which must not reach any log or terminal.
fn direct_error_message(error: &LarkAlertError) -> String {
    match error {
        LarkAlertError::Validation(message) => format!("direct send rejected: {message}"),
        LarkAlertError::HttpStatus { status, .. } => {
            format!("direct send failed: Feishu HTTP {status}")
        }
        LarkAlertError::Business { code, msg } => {
            format!("direct send failed: Feishu code {code}: {msg}")
        }
        LarkAlertError::RetryExhausted { retries, source } => format!(
            "direct send failed after {retries} retries: {}",
            direct_error_message(source)
        ),
        LarkAlertError::InvalidUrl(_) => "direct send failed: invalid webhook URL".to_string(),
        _ => "direct send failed: transport error".to_string(),
    }
}

fn post_json(
    endpoint: &str,
    path: &str,
    body: &Value,
    request_id: &str,
) -> Result<(u16, String), ()> {
    let url = format!("{}{path}", endpoint.trim_end_matches('/'));
    let agent = build_agent();
    let response = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .header("X-Request-Id", request_id)
        .send_json(body)
        .map_err(|_| ())?;
    let status = response.status().as_u16();
    let body = response.into_body().read_to_string().map_err(|_| ())?;
    Ok((status, body))
}

fn get_health(endpoint: &str) -> Result<(u16, String), ()> {
    let url = format!("{}/healthz", endpoint.trim_end_matches('/'));
    let agent = build_agent();
    let response = agent.get(&url).call().map_err(|_| ())?;
    let status = response.status().as_u16();
    let body = response.into_body().read_to_string().map_err(|_| ())?;
    Ok((status, body))
}

fn build_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .http_status_as_error(false)
        .build();
    ureq::Agent::new_with_config(config)
}

fn parse_api_response(body: &str) -> Option<ApiResponse> {
    serde_json::from_str(body).ok()
}

fn response_code(body: &str) -> Option<ErrorCode> {
    parse_api_response(body)?.error.map(|error| error.code)
}

fn status_failure(status: u16, body: &str) -> Failure {
    match parse_api_response(body).and_then(|response| response.error) {
        Some(error) => failure_from_api_error(error),
        None => Failure {
            exit: status_exit_code(status),
            code: "service_error".to_string(),
            message: format!("service returned HTTP {status}"),
            field: None,
        },
    }
}

fn status_exit_code(status: u16) -> i32 {
    match status {
        400 | 413 => EXIT_INVALID_REQUEST,
        401 | 403 => EXIT_AUTH,
        404 | 405 => EXIT_USAGE,
        429 => EXIT_RATE_LIMITED,
        503 => EXIT_SEND_FAILED,
        _ => EXIT_SEND_FAILED,
    }
}

fn failure_from_api_error(error: ApiError) -> Failure {
    let exit = match error.code {
        ErrorCode::InvalidJson
        | ErrorCode::InvalidRequest
        | ErrorCode::RawCardInvalid
        | ErrorCode::PayloadTooLarge => EXIT_INVALID_REQUEST,
        ErrorCode::Unauthorized | ErrorCode::Forbidden => EXIT_AUTH,
        ErrorCode::NotFound | ErrorCode::MethodNotAllowed => EXIT_USAGE,
        ErrorCode::RateLimited => EXIT_RATE_LIMITED,
        ErrorCode::Stopped => EXIT_STOPPED,
        _ => EXIT_SEND_FAILED,
    };
    Failure {
        exit,
        code: error.code.as_str().to_string(),
        message: error.message,
        field: error.field,
    }
}

fn protocol_failure(message: impl Into<String>) -> Failure {
    Failure {
        exit: EXIT_SEND_FAILED,
        code: "protocol_error".to_string(),
        message: message.into(),
        field: None,
    }
}

fn internal_failure(error: serde_json::Error) -> Failure {
    Failure {
        exit: EXIT_SEND_FAILED,
        code: "internal".to_string(),
        message: format!("cannot encode request: {error}"),
        field: None,
    }
}

fn finish(cli: &Cli, result: Result<Sent, Failure>) -> i32 {
    match result {
        Ok(sent) => {
            if cli.json {
                let mut output = json!({
                    "ok": true,
                    "mode": sent.mode.as_str(),
                    "request_id": sent.request_id,
                    "template": sent.template,
                });
                if let Some(deduplicated) = sent.deduplicated {
                    output["deduplicated"] = Value::Bool(deduplicated);
                }
                println!("{output}");
            } else {
                println!(
                    "{} request_id={} template={}",
                    sent.mode.as_str(),
                    sent.request_id,
                    sent.template
                );
            }
            EXIT_OK
        }
        Err(failure) => fail(cli, failure),
    }
}

fn fail(cli: &Cli, failure: Failure) -> i32 {
    if cli.json {
        let mut output = json!({
            "ok": false,
            "code": failure.code,
            "message": failure.message,
        });
        if let Some(field) = &failure.field {
            output["field"] = Value::String(field.clone());
        }
        println!("{output}");
    }
    match &failure.field {
        Some(field) => eprintln!("lark-alert: {} (field={field})", failure.message),
        None => eprintln!("lark-alert: {}", failure.message),
    }
    failure.exit
}

fn endpoint_host(endpoint: &str) -> String {
    Url::parse(endpoint)
        .ok()
        .and_then(|url| {
            let host = url.host_str()?;
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            })
        })
        .unwrap_or_else(|| "service".to_string())
}

fn resolve_endpoint(
    cli_endpoint: Option<&str>,
    config: Option<&FileConfig>,
) -> Result<String, String> {
    let raw = match cli_endpoint {
        Some(endpoint) => endpoint.to_string(),
        None => match config.and_then(|config| config.bind.as_deref()) {
            Some(bind) => format!("http://{bind}"),
            None => DEFAULT_ENDPOINT.to_string(),
        },
    };
    validate_endpoint(&raw)?;
    Ok(raw.trim_end_matches('/').to_string())
}

fn validate_endpoint(endpoint: &str) -> Result<(), String> {
    let url =
        Url::parse(endpoint).map_err(|_| "endpoint must be a valid http(s) URL".to_string())?;
    match url.scheme() {
        "http" | "https" => Ok(()),
        scheme => Err(format!(
            "endpoint scheme `{scheme}` is not supported, expected http or https"
        )),
    }
}

fn has_webhook(config: Option<&FileConfig>) -> bool {
    config
        .and_then(|config| config.webhook_url.as_deref())
        .map(|url| !url.trim().is_empty())
        .unwrap_or(false)
}

/// The subset of `config.toml` the CLI needs. Unknown keys are rejected so a
/// typo cannot silently lose `webhook_url`; M2 keys are accepted as opaque
/// values.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // M2 keys: parsed so unknown-key rejection stays strict.
struct FileConfig {
    bind: Option<String>,
    webhook_url: Option<String>,
    secret: Option<String>,
    allow_lan: Option<bool>,
    require_token: Option<bool>,
    tokens: Option<Vec<toml::Value>>,
    stop_file: Option<String>,
    max_body_bytes: Option<usize>,
    allow_raw_card: Option<bool>,
    dur: Option<toml::Value>,
    rate_limit: Option<toml::Value>,
    dedup: Option<toml::Value>,
    audit: Option<toml::Value>,
}

fn load_config(explicit: Option<&Path>) -> Result<Option<FileConfig>, String> {
    let (path, required) = if let Some(explicit) = explicit {
        (explicit.to_path_buf(), true)
    } else if let Some(from_env) = env::var_os("LARK_ALERT_CONFIG") {
        (PathBuf::from(from_env), true)
    } else if let Some(home) = env::var_os("HOME") {
        (
            PathBuf::from(home).join(".config/lark-alert/config.toml"),
            false,
        )
    } else {
        return Ok(None);
    };

    if !path.exists() {
        if required {
            return Err(format!("config file not found: {}", path.display()));
        }
        return Ok(None);
    }

    check_config_permissions(&path)?;

    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read config {}: {error}", path.display()))?;
    let config: FileConfig = toml::from_str(&text).map_err(|error| {
        // `Display` for toml errors embeds the offending line, which may hold a
        // secret. Only the message (no snippet) is safe to print.
        let message: &str = error.message();
        format!("invalid config {}: {message}", path.display())
    })?;

    validate_file_config(&config)?;
    Ok(Some(config))
}

fn validate_file_config(config: &FileConfig) -> Result<(), String> {
    if config.allow_lan == Some(true)
        && !config
            .tokens
            .as_ref()
            .map(|tokens| !tokens.is_empty())
            .unwrap_or(false)
    {
        return Err("config: allow_lan = true requires at least one token".to_string());
    }
    if let Some(webhook_url) = &config.webhook_url {
        if !webhook_url.trim().is_empty() {
            validate_endpoint(webhook_url)
                .map_err(|_| "config: webhook_url must be a valid http(s) URL".to_string())?;
        }
    }
    if let Some(max_body_bytes) = config.max_body_bytes {
        if max_body_bytes == 0 || max_body_bytes > MAX_BODY_BYTES {
            return Err(format!(
                "config: max_body_bytes must be 1..={MAX_BODY_BYTES}"
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn check_config_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::metadata(path)
        .map_err(|error| format!("cannot stat config {}: {error}", path.display()))?;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "config file {} must be mode 600 (found {mode:o})",
            path.display()
        ));
    }

    if let Some(parent) = path.parent() {
        if let Ok(metadata) = fs::metadata(parent) {
            let mode = metadata.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(format!(
                    "config directory {} must be mode 700 (found {mode:o})",
                    parent.display()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_config_permissions(_path: &Path) -> Result<(), String> {
    Ok(())
}
