//! Local alert feed (`alerts-feed-v1`).
//!
//! One JSON object per line, written after an alert has actually been sent.
//! The frozen contract lives in `docs/feed.md`; this module is shared by the
//! daemon, the `feed-emit` CLI helper and direct senders.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const FEED_SCHEMA: u8 = 1;
pub const MAX_LINE_BYTES: usize = 2048;
const MAX_SERVICE_CHARS: usize = 100;
const MAX_NODE_CHARS: usize = 100;
const MAX_SOURCE_CHARS: usize = 100;
const MAX_IDEMPOTENCY_KEY_CHARS: usize = 200;
const MAX_TITLE_CHARS: usize = 200;
const MAX_SUMMARY_CHARS: usize = 500;

const SECRET_WORDS: [&str; 11] = [
    "token",
    "secret",
    "password",
    "passwd",
    "dsn",
    "key",
    "webhook",
    "signature",
    "sig",
    "authorization",
    "cookie",
];

/// Units recognized by [`normalize_for_fingerprint`], longest match first.
const UNITS: [&str; 23] = [
    "bytes", "byte", "分钟", "小时", "secs", "mins", "hrs", "ms", "sec", "min", "hr", "kb", "mb",
    "gb", "秒", "s", "h", "b", "%", "次", "条", "笔", "个",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    InvalidInput(String),
    InvalidLevel(String),
    Io(String),
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeedError::InvalidInput(message)
            | FeedError::InvalidLevel(message)
            | FeedError::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for FeedError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedInput {
    pub ts: String,
    pub source: String,
    pub service: Option<String>,
    pub node: Option<String>,
    pub level: Option<String>,
    pub idempotency_key: Option<String>,
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedRecord {
    pub schema: u8,
    pub ts: String,
    pub level: String,
    pub service: String,
    pub node: String,
    pub source: String,
    pub idempotency_key: Option<String>,
    pub title: String,
    pub summary: String,
    pub fingerprint: String,
}

/// Current UTC time formatted as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_ts() -> String {
    crate::api::now_rfc3339()
}

// ---------------------------------------------------------------------------
// Redaction (docs/feed.md §3)
// ---------------------------------------------------------------------------

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')
}

fn is_url_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '.' | '_'
                | '~'
                | ':'
                | '/'
                | '?'
                | '#'
                | '['
                | ']'
                | '@'
                | '!'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | ';'
                | '='
                | '%'
                | '-'
        )
}

fn is_auth_value_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '/' | '=' | '-')
}

fn is_jwt_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

/// Pass 1: URLs and DSNs (`scheme://...`).
fn redact_urls(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if let Some(end) = match_url(&chars, i) {
            out.push_str("<redacted>");
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn match_url(chars: &[char], start: usize) -> Option<usize> {
    let len = chars.len();
    if !chars[start].is_ascii_alphabetic() {
        return None;
    }
    if start > 0 && is_scheme_char(chars[start - 1]) {
        return None;
    }
    let mut j = start + 1;
    while j < len && is_scheme_char(chars[j]) {
        j += 1;
    }
    if j + 3 > len || chars[j] != ':' || chars[j + 1] != '/' || chars[j + 2] != '/' {
        return None;
    }
    let body_start = j + 3;
    let mut k = body_start;
    while k < len && is_url_char(chars[k]) {
        k += 1;
    }
    let mut end = k;
    while end > body_start
        && matches!(
            chars[end - 1],
            '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}'
        )
    {
        end -= 1;
    }
    Some(end)
}

/// Pass 2: `Bearer` / `Basic` credentials.
fn redact_auth(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if let Some(end) = match_auth(&chars, i) {
            out.push_str("<redacted>");
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn match_auth(chars: &[char], start: usize) -> Option<usize> {
    let len = chars.len();
    if start > 0 && chars[start - 1].is_ascii_alphanumeric() {
        return None;
    }
    let word_len = if starts_with_ascii_ci(chars, start, "bearer") {
        6
    } else if starts_with_ascii_ci(chars, start, "basic") {
        5
    } else {
        return None;
    };
    let mut j = start + word_len;
    let ws_start = j;
    while j < len && matches!(chars[j], ' ' | '\t') {
        j += 1;
    }
    if j == ws_start {
        return None;
    }
    let value_start = j;
    while j < len && is_auth_value_char(chars[j]) {
        j += 1;
    }
    if j == value_start {
        return None;
    }
    Some(j)
}

fn starts_with_ascii_ci(chars: &[char], start: usize, word: &str) -> bool {
    let mut index = start;
    for expected in word.chars() {
        let Some(&actual) = chars.get(index) else {
            return false;
        };
        if !actual.is_ascii() || !actual.eq_ignore_ascii_case(&expected) {
            return false;
        }
        index += 1;
    }
    true
}

/// Pass 3: standalone JWT-shaped tokens.
fn redact_jwt(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if let Some(end) = match_jwt(&chars, i) {
            out.push_str("<redacted>");
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn match_jwt(chars: &[char], start: usize) -> Option<usize> {
    let len = chars.len();
    if start > 0 && is_jwt_char(chars[start - 1]) {
        return None;
    }
    if start + 3 > len || chars[start] != 'e' || chars[start + 1] != 'y' || chars[start + 2] != 'J'
    {
        return None;
    }
    let mut j = start + 3;
    while j < len && is_jwt_char(chars[j]) {
        j += 1;
    }
    if j >= len || chars[j] != '.' {
        return None;
    }
    j += 1;
    let second_start = j;
    while j < len && is_jwt_char(chars[j]) {
        j += 1;
    }
    if j == second_start || j >= len || chars[j] != '.' {
        return None;
    }
    j += 1;
    while j < len && is_jwt_char(chars[j]) {
        j += 1;
    }
    Some(j)
}

/// Pass 4: `key=value` / `key: value` secrets.
fn redact_key_values(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if is_key_char(chars[i]) && (i == 0 || !is_key_char(chars[i - 1])) {
            let start = i;
            let mut end = i;
            while end < len && is_key_char(chars[end]) {
                end += 1;
            }
            let key: String = chars[start..end].iter().collect();
            let secret = key
                .split(['_', '-'])
                .any(|part| SECRET_WORDS.contains(&part.to_ascii_lowercase().as_str()));
            if secret {
                let mut p = end;
                while p < len && matches!(chars[p], ' ' | '\t') {
                    p += 1;
                }
                if p < len && matches!(chars[p], '=' | ':') {
                    p += 1;
                    while p < len && matches!(chars[p], ' ' | '\t') {
                        p += 1;
                    }
                    if p < len && matches!(chars[p], '"' | '\'') {
                        let quote = chars[p];
                        p += 1;
                        while p < len {
                            let c = chars[p];
                            p += 1;
                            if c == quote {
                                break;
                            }
                        }
                    } else {
                        while p < len {
                            let c = chars[p];
                            if c.is_whitespace()
                                || matches!(c, ',' | ';' | '&' | ')' | ']' | '}' | '"' | '\'')
                            {
                                break;
                            }
                            p += 1;
                        }
                    }
                    out.push_str(&key);
                    out.push_str("=<redacted>");
                    i = p;
                    continue;
                }
            }
            for c in &chars[start..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Pass 5: long hex runs (40-char git SHAs, 64-char digests, ...).
fn redact_long_hex(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if chars[i].is_ascii_hexdigit() {
            let start = i;
            let mut end = i;
            while end < len && chars[end].is_ascii_hexdigit() {
                end += 1;
            }
            if end - start >= 32 {
                out.push_str("<redacted>");
            } else {
                for c in &chars[start..end] {
                    out.push(*c);
                }
            }
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Deterministic, idempotent 5-pass redaction (docs/feed.md §3).
pub fn redact(input: &str) -> String {
    let step1 = redact_urls(input);
    let step2 = redact_auth(&step1);
    let step3 = redact_jwt(&step2);
    let step4 = redact_key_values(&step3);
    redact_long_hex(&step4)
}

// ---------------------------------------------------------------------------
// Field normalization (docs/feed.md §4)
// ---------------------------------------------------------------------------

fn fold_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, part) in input.split_whitespace().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

fn truncate_chars(input: String, limit: usize) -> String {
    if input.chars().count() <= limit {
        return input;
    }
    input.chars().take(limit).collect()
}

fn normalize_field(raw: &str, limit: usize) -> String {
    let redacted = redact(raw);
    let folded = fold_whitespace(&redacted);
    truncate_chars(folded, limit)
}

fn valid_ts(ts: &str) -> bool {
    let bytes = ts.as_bytes();
    bytes.len() == 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[19] == b'Z'
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|&index| bytes[index].is_ascii_digit())
}

fn normalize_level(input: Option<&str>) -> Result<String, FeedError> {
    match input {
        None => Ok("info".to_string()),
        Some("") => Ok("info".to_string()),
        Some(level) if matches!(level, "info" | "success" | "warning" | "error" | "critical") => {
            Ok(level.to_string())
        }
        Some(_) => Err(FeedError::InvalidLevel(
            "invalid level (expected info|success|warning|error|critical)".to_string(),
        )),
    }
}

// ---------------------------------------------------------------------------
// Fingerprint (docs/feed.md §5)
// ---------------------------------------------------------------------------

fn match_timestamp(chars: &[char], start: usize) -> Option<usize> {
    let len = chars.len();
    if start > 0 && chars[start - 1].is_ascii_digit() {
        return None;
    }
    // YYYY-MM-DD
    if start + 10 > len {
        return None;
    }
    for offset in [0usize, 1, 2, 3, 5, 6, 8, 9] {
        if !chars[start + offset].is_ascii_digit() {
            return None;
        }
    }
    if chars[start + 4] != '-' || chars[start + 7] != '-' {
        return None;
    }
    // t or space, then HH:MM
    if start + 16 > len {
        return None;
    }
    if !matches!(chars[start + 10], 't' | ' ') {
        return None;
    }
    if !chars[start + 11].is_ascii_digit()
        || !chars[start + 12].is_ascii_digit()
        || chars[start + 13] != ':'
        || !chars[start + 14].is_ascii_digit()
        || !chars[start + 15].is_ascii_digit()
    {
        return None;
    }
    let mut j = start + 16;
    // optional :SS
    if j + 2 < len
        && chars[j] == ':'
        && chars[j + 1].is_ascii_digit()
        && chars[j + 2].is_ascii_digit()
    {
        j += 3;
    }
    // optional .fraction (1-9 digits)
    if j + 1 < len && chars[j] == '.' && chars[j + 1].is_ascii_digit() {
        j += 1;
        let mut digits = 0;
        while j < len && chars[j].is_ascii_digit() && digits < 9 {
            j += 1;
            digits += 1;
        }
    }
    // optional z / ±HH:MM / ±HHMM
    if j < len && chars[j] == 'z' {
        j += 1;
    } else if j < len && matches!(chars[j], '+' | '-') {
        let colon_form = j + 6 <= len
            && chars[j + 1].is_ascii_digit()
            && chars[j + 2].is_ascii_digit()
            && chars[j + 3] == ':'
            && chars[j + 4].is_ascii_digit()
            && chars[j + 5].is_ascii_digit();
        let compact_form = j + 5 <= len
            && chars[j + 1].is_ascii_digit()
            && chars[j + 2].is_ascii_digit()
            && chars[j + 3].is_ascii_digit()
            && chars[j + 4].is_ascii_digit();
        if colon_form {
            j += 6;
        } else if compact_form {
            j += 5;
        }
    }
    Some(j)
}

fn replace_timestamps(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if let Some(end) = match_timestamp(&chars, i) {
            out.push_str("<ts>");
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn is_number_prev(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.')
}

fn match_unit(chars: &[char], start: usize) -> Option<usize> {
    for unit in UNITS {
        let unit_chars: Vec<char> = unit.chars().collect();
        if start + unit_chars.len() <= chars.len()
            && chars[start..start + unit_chars.len()] == unit_chars[..]
        {
            return Some(unit_chars.len());
        }
    }
    None
}

fn replace_volatile_numbers(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if chars[i].is_ascii_digit() && (i == 0 || !is_number_prev(chars[i - 1])) {
            let mut j = i;
            while j < len && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j + 1 < len && chars[j] == '.' && chars[j + 1].is_ascii_digit() {
                j += 1;
                while j < len && chars[j].is_ascii_digit() {
                    j += 1;
                }
            }
            let number_end = j;
            let unit_start = if j < len && chars[j] == ' ' { j + 1 } else { j };
            if let Some(unit_len) = match_unit(&chars, unit_start) {
                let unit_end = unit_start + unit_len;
                if unit_end >= len || !chars[unit_end].is_ascii_alphanumeric() {
                    out.push_str("<n>");
                    for c in &chars[number_end..unit_end] {
                        out.push(*c);
                    }
                    i = unit_end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Normalize a final field value for fingerprinting (docs/feed.md §5.1).
pub fn normalize_for_fingerprint(input: &str) -> String {
    let folded = fold_whitespace(input);
    let lowered = folded.to_ascii_lowercase();
    let timestamps = replace_timestamps(&lowered);
    let numbers = replace_volatile_numbers(&timestamps);
    numbers.trim().to_string()
}

/// Compute the 16-hex-character fingerprint (docs/feed.md §5.2).
pub fn fingerprint(
    service: &str,
    idempotency_key: Option<&str>,
    title: &str,
    summary: &str,
) -> String {
    let key_part = match idempotency_key {
        Some(key) => normalize_for_fingerprint(key),
        None => format!(
            "{}\u{001f}{}",
            normalize_for_fingerprint(title),
            normalize_for_fingerprint(summary)
        ),
    };
    let input = format!("{}\u{001f}{}", normalize_for_fingerprint(service), key_part);
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex.truncate(16);
    hex
}

// ---------------------------------------------------------------------------
// Record building (docs/feed.md §2, §6)
// ---------------------------------------------------------------------------

/// Build a validated, normalized feed record (docs/feed.md §6).
pub fn build_record(input: &FeedInput) -> Result<FeedRecord, FeedError> {
    if !valid_ts(&input.ts) {
        return Err(FeedError::InvalidInput(
            "ts must match YYYY-MM-DDTHH:MM:SSZ".to_string(),
        ));
    }
    let level = normalize_level(input.level.as_deref())?;

    let service_raw = normalize_field(input.service.as_deref().unwrap_or(""), MAX_SERVICE_CHARS);
    let service = if service_raw.is_empty() {
        "unknown".to_string()
    } else {
        service_raw
    };

    let node_raw = normalize_field(input.node.as_deref().unwrap_or(""), MAX_NODE_CHARS);
    let node = if node_raw.is_empty() {
        "unknown".to_string()
    } else {
        node_raw
    };

    let source = normalize_field(&input.source, MAX_SOURCE_CHARS);
    if source.is_empty() {
        return Err(FeedError::InvalidInput(
            "source must not be empty".to_string(),
        ));
    }

    let idempotency_key = match input.idempotency_key.as_deref() {
        None => None,
        Some(raw) => {
            let normalized = normalize_field(raw, MAX_IDEMPOTENCY_KEY_CHARS);
            if normalized.is_empty() {
                None
            } else {
                Some(normalized)
            }
        }
    };

    let title = normalize_field(&input.title, MAX_TITLE_CHARS);
    let summary = normalize_field(&input.summary, MAX_SUMMARY_CHARS);

    let mut record = FeedRecord {
        schema: FEED_SCHEMA,
        ts: input.ts.clone(),
        level,
        service,
        node,
        source,
        idempotency_key,
        title,
        summary,
        fingerprint: "0".repeat(16),
    };

    loop {
        let encoded = serde_json::to_string(&record)
            .map_err(|error| FeedError::InvalidInput(format!("cannot encode record: {error}")))?;
        if encoded.len() <= MAX_LINE_BYTES {
            break;
        }
        if !record.summary.is_empty() {
            record.summary.pop();
        } else if !record.title.is_empty() {
            record.title.pop();
        } else if let Some(key) = record.idempotency_key.as_mut() {
            key.pop();
            if key.is_empty() {
                record.idempotency_key = None;
            }
        } else if !record.node.is_empty() {
            record.node.pop();
        } else if !record.service.is_empty() {
            record.service.pop();
        } else if record.source.chars().count() > 1 {
            record.source.pop();
        } else {
            return Err(FeedError::InvalidInput(
                "feed line exceeds 2048 bytes".to_string(),
            ));
        }
    }

    record.fingerprint = fingerprint(
        &record.service,
        record.idempotency_key.as_deref(),
        &record.title,
        &record.summary,
    );
    Ok(record)
}

/// Compact JSON line for a feed record (no trailing newline, ≤ 2048 bytes).
pub fn build_line(input: &FeedInput) -> Result<String, FeedError> {
    let record = build_record(input)?;
    serde_json::to_string(&record)
        .map_err(|error| FeedError::InvalidInput(format!("cannot encode record: {error}")))
}

// ---------------------------------------------------------------------------
// Writing, locking and rotation (docs/feed.md §7)
// ---------------------------------------------------------------------------

fn expand_tilde(path: &Path) -> Result<PathBuf, FeedError> {
    let Some(text) = path.to_str() else {
        return Ok(path.to_path_buf());
    };
    if text == "~" {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| FeedError::InvalidInput("HOME is not set; cannot expand ~".into()))?;
        return Ok(PathBuf::from(home));
    }
    if let Some(rest) = text.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| FeedError::InvalidInput("HOME is not set; cannot expand ~".into()))?;
        return Ok(PathBuf::from(home).join(rest));
    }
    if text.starts_with('~') {
        return Err(FeedError::InvalidInput(
            "~user paths are not supported; use ~/path".into(),
        ));
    }
    Ok(path.to_path_buf())
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - if month <= 2 { 1 } else { 0 };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 {
        (mp + 3) as u32
    } else {
        (mp - 9) as u32
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn format_date(days: i64) -> String {
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Parse a strict `YYYY-MM-DD` calendar date into days since the Unix epoch.
fn parse_ymd(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    for index in [0usize, 1, 2, 3, 5, 6, 8, 9] {
        if !bytes[index].is_ascii_digit() {
            return None;
        }
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: u32 = text[5..7].parse().ok()?;
    let day: u32 = text[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || day == 0 || day > 31 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if civil_from_days(days) != (year, month, day) {
        return None;
    }
    Some(days)
}

fn date_from_system_time(time: SystemTime) -> Option<String> {
    let secs = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(format_date((secs / 86_400) as i64))
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(unix)]
fn set_mode_best_effort(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode_best_effort(_path: &Path, _mode: u32) {}

#[cfg(unix)]
struct FileLock {
    file: File,
}

#[cfg(unix)]
impl FileLock {
    fn acquire(file: File) -> Result<Self, FeedError> {
        use std::os::unix::io::AsRawFd;
        const LOCK_EX: i32 = 2;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        loop {
            let result = unsafe { flock(file.as_raw_fd(), LOCK_EX) };
            if result == 0 {
                return Ok(Self { file });
            }
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(4) {
                continue; // EINTR
            }
            return Err(FeedError::Io(format!("cannot lock feed: {error}")));
        }
    }
}

#[cfg(unix)]
impl Drop for FileLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        const LOCK_UN: i32 = 8;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        unsafe {
            let _ = flock(self.file.as_raw_fd(), LOCK_UN);
        }
    }
}

#[cfg(not(unix))]
struct FileLock;

#[cfg(not(unix))]
impl FileLock {
    fn acquire(_file: File) -> Result<Self, FeedError> {
        Ok(Self)
    }
}

fn open_secret_file(path: &Path, append: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).write(true);
    if append {
        options.append(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn read_metadata_or_skip(path: &Path) -> Option<fs::Metadata> {
    fs::metadata(path).ok()
}

fn rotate_if_needed(path: &Path, today: &str) -> Result<(), FeedError> {
    let Some(metadata) = read_metadata_or_skip(path) else {
        return Ok(());
    };
    if metadata.len() == 0 {
        return Ok(());
    }
    let Some(modified) = metadata.modified().ok() else {
        return Ok(());
    };
    let Some(file_day) = date_from_system_time(modified) else {
        return Ok(());
    };
    if file_day == today {
        return Ok(());
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    let archive_name = match file_name.strip_suffix(".jsonl") {
        Some(stem) => format!("{stem}-{file_day}.jsonl"),
        None => format!("{file_name}-{file_day}.jsonl"),
    };
    let archive = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(&archive_name),
        _ => PathBuf::from(&archive_name),
    };

    if archive.exists() {
        let data = fs::read(path)
            .map_err(|error| FeedError::Io(format!("cannot read {}: {error}", path.display())))?;
        let mut target = open_secret_file(&archive, true).map_err(|error| {
            FeedError::Io(format!("cannot open {}: {error}", archive.display()))
        })?;
        target.write_all(&data).map_err(|error| {
            FeedError::Io(format!("cannot write {}: {error}", archive.display()))
        })?;
        target.flush().map_err(|error| {
            FeedError::Io(format!("cannot flush {}: {error}", archive.display()))
        })?;
        set_mode_best_effort(&archive, 0o600);
        drop(target);
        fs::remove_file(path)
            .map_err(|error| FeedError::Io(format!("cannot remove {}: {error}", path.display())))?;
    } else {
        fs::rename(path, &archive)
            .map_err(|error| FeedError::Io(format!("cannot rotate {}: {error}", path.display())))?;
    }
    Ok(())
}

fn cleanup_archives(path: &Path, today: &str, retain_days: u32) -> Result<(), FeedError> {
    let Some(today_days) = parse_ymd(today) else {
        return Ok(());
    };
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    let stem = file_name.strip_suffix(".jsonl").unwrap_or(file_name);
    let prefix = format!("{stem}-");
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let cutoff = today_days - i64::from(retain_days);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(date) = rest.strip_suffix(".jsonl") else {
            continue;
        };
        let Some(days) = parse_ymd(date) else {
            continue;
        };
        if days < cutoff {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_file() {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
    Ok(())
}

fn append_line(path: &Path, line: &str) -> Result<(), FeedError> {
    let mut file = open_secret_file(path, true)
        .map_err(|error| FeedError::Io(format!("cannot open {}: {error}", path.display())))?;
    set_mode_best_effort(path, 0o600);
    let mut payload = String::with_capacity(line.len() + 1);
    payload.push_str(line);
    payload.push('\n');
    file.write_all(payload.as_bytes())
        .map_err(|error| FeedError::Io(format!("cannot write {}: {error}", path.display())))?;
    file.flush()
        .map_err(|error| FeedError::Io(format!("cannot flush {}: {error}", path.display())))?;
    Ok(())
}

/// Append one record to the feed file, rotating and pruning under an exclusive lock.
pub fn emit(path: &Path, retain_days: u32, input: &FeedInput) -> Result<FeedRecord, FeedError> {
    if retain_days == 0 {
        return Err(FeedError::InvalidInput(
            "retain_days must be >= 1".to_string(),
        ));
    }
    let record = build_record(input)?;
    let line = serde_json::to_string(&record)
        .map_err(|error| FeedError::InvalidInput(format!("cannot encode record: {error}")))?;
    let path = expand_tilde(path)?;

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)
                    .map_err(|error| {
                        FeedError::Io(format!("cannot create {}: {error}", parent.display()))
                    })?;
            }
            #[cfg(not(unix))]
            {
                fs::create_dir_all(parent).map_err(|error| {
                    FeedError::Io(format!("cannot create {}: {error}", parent.display()))
                })?;
            }
            set_mode_best_effort(parent, 0o700);
        }
    }

    let lock_path = append_suffix(&path, ".lock");
    let lock_file = open_secret_file(&lock_path, false)
        .map_err(|error| FeedError::Io(format!("cannot open {}: {error}", lock_path.display())))?;
    set_mode_best_effort(&lock_path, 0o600);
    let _lock = FileLock::acquire(lock_file)?;

    let today = &input.ts[..10];
    rotate_if_needed(&path, today)?;
    cleanup_archives(&path, today, retain_days)?;
    append_line(&path, &line)?;

    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_helpers_round_trip() {
        for date in ["1970-01-01", "2026-12-21", "2024-02-29"] {
            let days = parse_ymd(date).unwrap();
            assert_eq!(format_date(days), date);
        }
        assert!(parse_ymd("2026-13-40").is_none());
        assert!(parse_ymd("2026-02-30").is_none());
        assert!(parse_ymd("bad").is_none());
    }
}
