//! Frozen HTTP contract types for `lark-alert-http-v1`.
//!
//! These types are shared by the `lark-alert` CLI (M1) and the future
//! `lark-alertd` service (M2). They are deliberately dependency-free: no
//! web-framework types leak into the library default build.
//!
//! The field-by-field contract is documented in `docs/http-api.md`.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};

use crate::models::Severity;

/// Maximum accepted HTTP request body (64 KiB).
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// Maximum length of a plain text message, in characters.
pub const MAX_TEXT_CHARS: usize = 4000;

/// Maximum length of `idempotency_key`, in characters.
pub const MAX_IDEMPOTENCY_KEY_CHARS: usize = 200;

/// Stable template names understood by `/v1/card`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemplateName {
    #[default]
    Alert,
    Simple,
    Report,
}

impl TemplateName {
    pub const fn as_str(self) -> &'static str {
        match self {
            TemplateName::Alert => "alert",
            TemplateName::Simple => "simple",
            TemplateName::Report => "report",
        }
    }
}

impl fmt::Display for TemplateName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Severity level as accepted on the wire.
///
/// Only the five lowercase names are valid; `ERROR` or `Info` are rejected on
/// purpose so a typo cannot silently change the card colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Info,
    Success,
    Warning,
    Error,
    Critical,
}

impl Level {
    pub const fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Success => "success",
            Level::Warning => "warning",
            Level::Error => "error",
            Level::Critical => "critical",
        }
    }
}

impl From<Level> for Severity {
    fn from(level: Level) -> Self {
        match level {
            Level::Info => Severity::Info,
            Level::Success => Severity::Success,
            Level::Warning => Severity::Warning,
            Level::Error => Severity::Error,
            Level::Critical => Severity::Critical,
        }
    }
}

impl From<Severity> for Level {
    fn from(severity: Severity) -> Self {
        match severity {
            Severity::Info => Level::Info,
            Severity::Success => Level::Success,
            Severity::Warning => Level::Warning,
            Severity::Error => Level::Error,
            Severity::Critical => Level::Critical,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

fn level_from_str(raw: &str) -> Option<Level> {
    match raw {
        "info" => Some(Level::Info),
        "success" => Some(Level::Success),
        "warning" => Some(Level::Warning),
        "error" => Some(Level::Error),
        "critical" => Some(Level::Critical),
        _ => None,
    }
}

fn template_from_str(raw: &str) -> Option<TemplateName> {
    match raw {
        "alert" => Some(TemplateName::Alert),
        "simple" => Some(TemplateName::Simple),
        "report" => Some(TemplateName::Report),
        _ => None,
    }
}

fn deserialize_template<'de, D>(deserializer: D) -> Result<TemplateName, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    template_from_str(&raw).ok_or_else(|| {
        D::Error::custom(format!(
            "invalid value for field `template`: `{raw}` (expected alert|simple|report)"
        ))
    })
}

fn deserialize_card_level<'de, D>(deserializer: D) -> Result<Option<Level>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    match raw {
        None => Ok(None),
        Some(raw) => level_from_str(&raw).map(Some).ok_or_else(|| {
            D::Error::custom(format!(
                "invalid value for field `fields.level`: `{raw}` (expected info|success|warning|error|critical)"
            ))
        }),
    }
}

fn deserialize_text_level<'de, D>(deserializer: D) -> Result<Option<Level>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    match raw {
        None => Ok(None),
        Some(raw) => level_from_str(&raw).map(Some).ok_or_else(|| {
            D::Error::custom(format!(
                "invalid value for field `level`: `{raw}` (expected info|success|warning|error|critical)"
            ))
        }),
    }
}

/// One `label`/`value` pair shown in a card field list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldInput {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub wide: bool,
}

/// The `fields` object shared by every `POST /v1/card` template.
///
/// Every member is optional at the serde layer so the server can return a
/// precise `invalid_request` error naming the missing field instead of a
/// generic parse failure. `CardRequest::validate` enforces per-template
/// requirements.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default, deserialize_with = "deserialize_card_level")]
    pub level: Option<Level>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mention: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `POST /v1/card`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardRequest {
    #[serde(default, deserialize_with = "deserialize_template")]
    pub template: TemplateName,
    pub fields: CardFields,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

/// `POST /v1/text`.
///
/// `service`, `node` and `level` are optional metadata: they never change the
/// text message itself, but M2 writes them to the audit log and they join the
/// idempotency scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextRequest {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default, deserialize_with = "deserialize_text_level")]
    pub level: Option<Level>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

/// `POST /v1/raw-card` (only enabled with `allow_raw_card = true`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawCardRequest {
    pub card: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

/// Stable error codes (`error.code`). Renaming one is a breaking change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidJson,
    InvalidRequest,
    RawCardInvalid,
    Unauthorized,
    Forbidden,
    NotFound,
    MethodNotAllowed,
    PayloadTooLarge,
    RateLimited,
    UpstreamError,
    UpstreamBusinessError,
    Stopped,
    Busy,
    UpstreamTimeout,
    Internal,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorCode::InvalidJson => "invalid_json",
            ErrorCode::InvalidRequest => "invalid_request",
            ErrorCode::RawCardInvalid => "raw_card_invalid",
            ErrorCode::Unauthorized => "unauthorized",
            ErrorCode::Forbidden => "forbidden",
            ErrorCode::NotFound => "not_found",
            ErrorCode::MethodNotAllowed => "method_not_allowed",
            ErrorCode::PayloadTooLarge => "payload_too_large",
            ErrorCode::RateLimited => "rate_limited",
            ErrorCode::UpstreamError => "upstream_error",
            ErrorCode::UpstreamBusinessError => "upstream_business_error",
            ErrorCode::Stopped => "stopped",
            ErrorCode::Busy => "busy",
            ErrorCode::UpstreamTimeout => "upstream_timeout",
            ErrorCode::Internal => "internal",
        }
    }

    /// HTTP status the service must use for this code.
    pub const fn http_status(self) -> u16 {
        match self {
            ErrorCode::InvalidJson | ErrorCode::InvalidRequest | ErrorCode::RawCardInvalid => 400,
            ErrorCode::Unauthorized => 401,
            ErrorCode::Forbidden => 403,
            ErrorCode::NotFound => 404,
            ErrorCode::MethodNotAllowed => 405,
            ErrorCode::PayloadTooLarge => 413,
            ErrorCode::RateLimited => 429,
            ErrorCode::UpstreamError | ErrorCode::UpstreamBusinessError => 502,
            ErrorCode::Stopped | ErrorCode::Busy => 503,
            ErrorCode::UpstreamTimeout => 504,
            ErrorCode::Internal => 500,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `error` object of a failed response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Feishu business code, present for `upstream_business_error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feishu_code: Option<i64>,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: None,
            feishu_code: None,
        }
    }

    pub fn with_field(
        code: ErrorCode,
        message: impl Into<String>,
        field: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            field: Some(field.into()),
            feishu_code: None,
        }
    }

    pub fn with_feishu_code(mut self, feishu_code: i64) -> Self {
        self.feishu_code = Some(feishu_code);
        self
    }

    pub fn invalid_request(message: impl Into<String>, field: impl Into<String>) -> Self {
        Self::with_field(ErrorCode::InvalidRequest, message, field)
    }

    pub fn invalid_json(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidJson, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    /// Whether this error describes an invalid client request.
    pub const fn is_client_error(&self) -> bool {
        matches!(
            self.code,
            ErrorCode::InvalidJson
                | ErrorCode::InvalidRequest
                | ErrorCode::RawCardInvalid
                | ErrorCode::PayloadTooLarge
        )
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{}: {} ({field})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}

impl std::error::Error for ApiError {}

/// Successful response body. `error` is `None` on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiResponse {
    pub ok: bool,
    pub request_id: String,
    /// `alert` / `simple` / `report` / `text` / `raw`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deduplicated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

impl ApiResponse {
    pub fn success(request_id: impl Into<String>, template: impl Into<String>) -> Self {
        Self {
            ok: true,
            request_id: request_id.into(),
            template: Some(template.into()),
            deduplicated: None,
            error: None,
        }
    }

    pub fn failure(request_id: impl Into<String>, error: ApiError) -> Self {
        Self {
            ok: false,
            request_id: request_id.into(),
            template: None,
            deduplicated: None,
            error: Some(error),
        }
    }
}

/// `GET /healthz` response body (M2 fills the dynamic fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub version: String,
    pub uptime_s: u64,
    pub stopped: bool,
    pub config: HealthConfig,
    pub queue: HealthQueue,
    pub counters: HealthCounters,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthConfig {
    pub loaded_at: String,
    pub reload_ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthQueue {
    pub in_flight: u64,
    pub depth: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthCounters {
    pub sent: u64,
    pub failed: u64,
    pub rate_limited: u64,
    pub deduplicated: u64,
    pub feed_written: u64,
    pub feed_errors: u64,
}

impl CardRequest {
    /// Enforce the frozen contract rules for the selected template.
    pub fn validate(&self) -> Result<(), ApiError> {
        validate_idempotency(self.idempotency_key.as_deref())?;
        let fields = &self.fields;

        match self.template {
            TemplateName::Alert => {
                require(&fields.service, "fields.service")?;
                require(&fields.node, "fields.node")?;
                require(&fields.markdown, "fields.markdown")?;
            }
            TemplateName::Simple => {
                require(&fields.markdown, "fields.markdown")?;
            }
            TemplateName::Report => {
                require(&fields.title, "fields.title")?;
                require(&fields.markdown, "fields.markdown")?;
            }
        }

        if let Some(markdown) = &fields.markdown {
            if markdown.trim().is_empty() {
                return Err(ApiError::invalid_request(
                    "fields.markdown must not be empty",
                    "fields.markdown",
                ));
            }
        }

        for (index, field) in fields.fields.iter().enumerate() {
            if field.label.trim().is_empty() {
                return Err(ApiError::invalid_request(
                    "field label must not be empty",
                    format!("fields.fields[{index}].label"),
                ));
            }
            if field.value.trim().is_empty() {
                return Err(ApiError::invalid_request(
                    "field value must not be empty",
                    format!("fields.fields[{index}].value"),
                ));
            }
        }

        for (index, mention) in fields.mention.iter().enumerate() {
            if mention.is_empty()
                || !mention
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(ApiError::invalid_request(
                    "mention must match [A-Za-z0-9_-]",
                    format!("fields.mention[{index}]"),
                ));
            }
        }

        Ok(())
    }
}

impl TextRequest {
    pub fn validate(&self) -> Result<(), ApiError> {
        validate_idempotency(self.idempotency_key.as_deref())?;

        if self.text.trim().is_empty() {
            return Err(ApiError::invalid_request("text must not be empty", "text"));
        }
        if self.text.chars().count() > MAX_TEXT_CHARS {
            return Err(ApiError::invalid_request(
                format!("text exceeds {MAX_TEXT_CHARS} characters"),
                "text",
            ));
        }
        Ok(())
    }
}

impl RawCardRequest {
    pub fn validate(&self) -> Result<(), ApiError> {
        validate_idempotency(self.idempotency_key.as_deref())?;
        if !self.card.is_object() {
            return Err(ApiError::invalid_request(
                "card must be a JSON object",
                "card",
            ));
        }
        Ok(())
    }
}

fn require(value: &Option<String>, field: &str) -> Result<(), ApiError> {
    match value {
        Some(value) if !value.trim().is_empty() => Ok(()),
        Some(_) => Err(ApiError::invalid_request(
            format!("{field} must not be empty"),
            field,
        )),
        None => Err(ApiError::invalid_request(
            format!("{field} is required"),
            field,
        )),
    }
}

fn validate_idempotency(key: Option<&str>) -> Result<(), ApiError> {
    let Some(key) = key else { return Ok(()) };
    let len = key.chars().count();
    if len == 0 || len > MAX_IDEMPOTENCY_KEY_CHARS {
        return Err(ApiError::invalid_request(
            format!("idempotency_key must be 1-{MAX_IDEMPOTENCY_KEY_CHARS} characters"),
            "idempotency_key",
        ));
    }
    Ok(())
}

/// Parse a request body into a contract type.
///
/// Size, syntax and schema failures map to the stable `ApiError` codes:
/// JSON syntax errors are `invalid_json`, schema errors (missing field, wrong
/// type, unknown key) are `invalid_request`.
pub fn parse_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(ApiError::new(
            ErrorCode::PayloadTooLarge,
            format!("request body exceeds {MAX_BODY_BYTES} bytes"),
        ));
    }

    serde_json::from_slice(body).map_err(|err| {
        let message = err.to_string();
        let field = extract_field(&message);
        let code = match err.classify() {
            serde_json::error::Category::Data => ErrorCode::InvalidRequest,
            _ => ErrorCode::InvalidJson,
        };
        ApiError {
            code,
            message,
            field,
            feishu_code: None,
        }
    })
}

/// Parse a body, then run the type's own validation.
pub fn parse_and_validate<T>(body: &[u8]) -> Result<T, ApiError>
where
    T: DeserializeOwned + Validate,
{
    let request: T = parse_json(body)?;
    request.validate()?;
    Ok(request)
}

/// Validation hook used by [`parse_and_validate`].
pub trait Validate {
    fn validate(&self) -> Result<(), ApiError>;
}

impl Validate for CardRequest {
    fn validate(&self) -> Result<(), ApiError> {
        CardRequest::validate(self)
    }
}

impl Validate for TextRequest {
    fn validate(&self) -> Result<(), ApiError> {
        TextRequest::validate(self)
    }
}

impl Validate for RawCardRequest {
    fn validate(&self) -> Result<(), ApiError> {
        RawCardRequest::validate(self)
    }
}

/// Build an error from a serde error, preserving the offending field when the
/// message names one (`unknown field \`foo\``, `missing field \`bar\``).
pub fn error_from_serde(err: &serde_json::Error, root: Option<&str>) -> ApiError {
    let message = err.to_string();
    let mut field = extract_field(&message);
    if let (Some(root), Some(name)) = (root, field.take()) {
        field = Some(format!("{root}.{name}"));
    }
    let code = match err.classify() {
        serde_json::error::Category::Data => ErrorCode::InvalidRequest,
        _ => ErrorCode::InvalidJson,
    };
    ApiError {
        code,
        message,
        field,
        feishu_code: None,
    }
}

fn extract_field(message: &str) -> Option<String> {
    for marker in [
        "unknown field `",
        "missing field `",
        "invalid value for field `",
    ] {
        if let Some(rest) = message.split(marker).nth(1) {
            if let Some(name) = rest.split('`').next() {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// Generate a 32-hex-character request id.
pub fn new_request_id() -> String {
    let mut bytes = [0u8; 16];

    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
            if file.read_exact(&mut bytes).is_ok() {
                return hex(&bytes);
            }
        }
    }

    // Fallback: mix the clock and pid; good enough for a local dev fallback.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or_default();
    let mut state = nanos ^ (u64::from(std::process::id()) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    for byte in &mut bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = (state & 0xFF) as u8;
    }
    hex(&bytes)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0F) as usize] as char);
    }
    out
}

/// Current UTC time formatted as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    rfc3339_from_unix(secs)
}

fn rfc3339_from_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's `civil_from_days` (proleptic Gregorian).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card_request(value: serde_json::Value) -> Result<CardRequest, ApiError> {
        parse_json(serde_json::to_vec(&value).unwrap().as_slice())
    }

    #[test]
    fn rejects_unknown_fields() {
        let err = card_request(json!({
            "template": "alert",
            "fields": {"service": "s", "node": "n", "markdown": "m", "typo": 1}
        }))
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert_eq!(err.field.as_deref(), Some("typo"));

        let err = card_request(json!({
            "template": "alert",
            "fields": {"service": "s", "node": "n", "markdown": "m"},
            "unknown": true
        }))
        .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("unknown"));
    }

    #[test]
    fn rejects_missing_required_per_template() {
        let err = card_request(json!({"template": "alert", "fields": {"service": "s"}}))
            .unwrap()
            .validate()
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("fields.node"));

        let err = card_request(json!({"template": "report", "fields": {"markdown": "m"}}))
            .unwrap()
            .validate()
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("fields.title"));

        let err = card_request(json!({"template": "simple", "fields": {}}))
            .unwrap()
            .validate()
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("fields.markdown"));

        let err = card_request(json!({"template": "alert"})).unwrap_err();
        assert_eq!(err.field.as_deref(), Some("fields"));
    }

    #[test]
    fn rejects_bad_mentions() {
        for mention in ["", "ou abc", "ou/abc", "ou_abc!"] {
            let req = card_request(json!({
                "template": "simple",
                "fields": {"markdown": "m", "mention": [mention]}
            }))
            .unwrap();
            let err = req.validate().unwrap_err();
            assert_eq!(err.field.as_deref(), Some("fields.mention[0]"));
        }

        let req = card_request(json!({
            "template": "simple",
            "fields": {"markdown": "m", "mention": ["ou_abc-123"]}
        }))
        .unwrap();
        assert!(req.validate().is_ok());
    }

    #[test]
    fn level_is_case_sensitive_and_lowercase_only() {
        assert!(
            card_request(json!({
                "template": "simple",
                "fields": {"markdown": "m", "level": "error"}
            }))
            .is_ok()
        );

        let err = card_request(json!({
            "template": "simple",
            "fields": {"markdown": "m", "level": "ERROR"}
        }))
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert_eq!(err.field.as_deref(), Some("fields.level"));

        let err = card_request(json!({
            "template": "simple",
            "fields": {"markdown": "m", "level": "fatal"}
        }))
        .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("fields.level"));
    }

    #[test]
    fn text_length_is_capped() {
        let request = TextRequest {
            text: "x".repeat(MAX_TEXT_CHARS),
            service: None,
            node: None,
            level: None,
            idempotency_key: None,
            channel: None,
        };
        assert!(request.validate().is_ok());

        let request = TextRequest {
            text: "x".repeat(MAX_TEXT_CHARS + 1),
            service: None,
            node: None,
            level: None,
            idempotency_key: None,
            channel: None,
        };
        assert_eq!(
            request.validate().unwrap_err().field.as_deref(),
            Some("text")
        );
    }

    #[test]
    fn text_rejects_empty_and_bad_idempotency_key() {
        let request = TextRequest {
            text: "   ".to_string(),
            service: None,
            node: None,
            level: None,
            idempotency_key: None,
            channel: None,
        };
        assert_eq!(
            request.validate().unwrap_err().field.as_deref(),
            Some("text")
        );

        let request = TextRequest {
            text: "ok".to_string(),
            service: None,
            node: None,
            level: None,
            idempotency_key: Some(String::new()),
            channel: None,
        };
        assert_eq!(
            request.validate().unwrap_err().field.as_deref(),
            Some("idempotency_key")
        );

        let request = TextRequest {
            text: "ok".to_string(),
            service: None,
            node: None,
            level: None,
            idempotency_key: Some("k".repeat(MAX_IDEMPOTENCY_KEY_CHARS + 1)),
            channel: None,
        };
        assert_eq!(
            request.validate().unwrap_err().field.as_deref(),
            Some("idempotency_key")
        );
    }

    #[test]
    fn text_metadata_is_optional_and_audited_not_rendered() {
        let request: TextRequest = parse_json(
            br#"{"text":"deploy finished","service":"deploy","node":"leaf","level":"warning"}"#,
        )
        .unwrap();
        request.validate().unwrap();
        assert_eq!(request.service.as_deref(), Some("deploy"));
        assert_eq!(request.node.as_deref(), Some("leaf"));
        assert_eq!(request.level, Some(Level::Warning));

        let plain: TextRequest = parse_json(br#"{"text":"hi"}"#).unwrap();
        plain.validate().unwrap();
        assert_eq!(plain.level, None);

        let err = parse_json::<TextRequest>(br#"{"text":"hi","typo":"x"}"#).unwrap_err();
        assert_eq!(err.field.as_deref(), Some("typo"));

        let err = parse_json::<TextRequest>(br#"{"text":"hi","level":"FATAL"}"#).unwrap_err();
        assert_eq!(err.field.as_deref(), Some("level"));
    }

    #[test]
    fn invalid_json_is_distinguished_from_schema_errors() {
        let err = parse_json::<TextRequest>(b"{not json").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidJson);

        let err = parse_json::<TextRequest>(br#"{"text": 3}"#).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn payload_limit_is_enforced() {
        let body = vec![b' '; MAX_BODY_BYTES + 1];
        let err = parse_json::<TextRequest>(&body).unwrap_err();
        assert_eq!(err.code, ErrorCode::PayloadTooLarge);
    }

    #[test]
    fn error_code_status_mapping_matches_contract() {
        let expected = [
            (ErrorCode::InvalidJson, 400),
            (ErrorCode::InvalidRequest, 400),
            (ErrorCode::RawCardInvalid, 400),
            (ErrorCode::Unauthorized, 401),
            (ErrorCode::Forbidden, 403),
            (ErrorCode::NotFound, 404),
            (ErrorCode::MethodNotAllowed, 405),
            (ErrorCode::PayloadTooLarge, 413),
            (ErrorCode::RateLimited, 429),
            (ErrorCode::UpstreamError, 502),
            (ErrorCode::UpstreamBusinessError, 502),
            (ErrorCode::Stopped, 503),
            (ErrorCode::Busy, 503),
            (ErrorCode::UpstreamTimeout, 504),
            (ErrorCode::Internal, 500),
        ];
        for (code, status) in expected {
            assert_eq!(code.http_status(), status);
            assert_eq!(code.as_str(), serde_json::to_value(code).unwrap());
        }
    }

    #[test]
    fn request_id_is_32_hex_chars() {
        let id = new_request_id();
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(id, new_request_id());
    }

    #[test]
    fn rfc3339_formatting_matches_known_instants() {
        assert_eq!(rfc3339_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_from_unix(1_704_067_200), "2024-01-01T00:00:00Z");
        assert_eq!(rfc3339_from_unix(1_735_689_600), "2025-01-01T00:00:00Z");
        assert!(now_rfc3339().ends_with('Z'));
    }

    #[test]
    fn response_round_trips() {
        let response = ApiResponse::failure(
            "abc",
            ApiError::with_field(ErrorCode::InvalidRequest, "bad", "fields.markdown"),
        );
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(
            value,
            json!({"ok": false, "request_id": "abc", "error": {"code": "invalid_request", "message": "bad", "field": "fields.markdown"}})
        );
    }
}
