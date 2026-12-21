use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::Value;

use lark_alert::feed::{
    FeedError, FeedInput, build_line, build_record, emit, fingerprint, normalize_for_fingerprint,
    now_ts, redact,
};

const GOLDEN_JSON: &str = include_str!("fixtures/alerts_feed_golden.json");
const T2026_12_19: u64 = 1_797_656_400;
const T2026_12_20: u64 = 1_797_742_800;
const RECORD_KEYS: [&str; 10] = [
    "schema",
    "ts",
    "level",
    "service",
    "node",
    "source",
    "idempotency_key",
    "title",
    "summary",
    "fingerprint",
];

#[derive(Debug, Deserialize)]
struct GoldenFixture {
    spec: String,
    fixture_version: u32,
    cases: Vec<GoldenCase>,
}

#[derive(Debug, Deserialize)]
struct GoldenCase {
    name: String,
    input: GoldenInput,
    expect: Value,
}

#[derive(Debug, Deserialize)]
struct GoldenInput {
    ts: String,
    source: String,
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    node: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    summary: Option<String>,
}

impl GoldenInput {
    fn to_feed_input(&self) -> FeedInput {
        FeedInput {
            ts: self.ts.clone(),
            source: self.source.clone(),
            service: self.service.clone(),
            node: self.node.clone(),
            level: self.level.clone(),
            idempotency_key: self.idempotency_key.clone(),
            title: self.title.clone().unwrap_or_default(),
            summary: self.summary.clone().unwrap_or_default(),
        }
    }
}

fn fixture() -> GoldenFixture {
    serde_json::from_str(GOLDEN_JSON).expect("golden fixture must be valid JSON")
}

fn case<'a>(fixture: &'a GoldenFixture, name: &str) -> &'a GoldenCase {
    fixture
        .cases
        .iter()
        .find(|case| case.name == name)
        .unwrap_or_else(|| panic!("missing golden case {name}"))
}

fn expect_str<'a>(case: &'a GoldenCase, key: &str) -> &'a str {
    case.expect
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{}: expect.{key} must be a string", case.name))
}

fn fingerprint_of<'a>(fixture: &'a GoldenFixture, name: &str) -> &'a str {
    expect_str(case(fixture, name), "fingerprint")
}

fn is_iso_ts(value: &str) -> bool {
    let bytes = value.as_bytes();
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

fn sample_input(ts: &str, summary: &str) -> FeedInput {
    FeedInput {
        ts: ts.to_string(),
        source: "lark-alertd".to_string(),
        service: Some("trade-system".to_string()),
        node: Some("leaf".to_string()),
        level: Some("info".to_string()),
        idempotency_key: None,
        title: "sample title".to_string(),
        summary: summary.to_string(),
    }
}

fn set_mtime(path: &Path, unix_secs: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(unix_secs))
        .unwrap();
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let suffix = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "lark-alert-feed-test-{label}-{}-{suffix}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn golden_fixture_has_v1_shape_and_all_fifteen_categories() {
    let fixture = fixture();
    assert_eq!(fixture.spec, "alerts-feed-v1");
    assert_eq!(fixture.fixture_version, 1);
    assert!(fixture.cases.len() >= 15, "expected at least 15 cases");

    let mut names = HashSet::new();
    let mut prefixes = HashSet::new();
    for case in &fixture.cases {
        assert!(
            names.insert(case.name.clone()),
            "duplicate case {}",
            case.name
        );
        assert!(case.name.len() >= 2, "case name too short: {}", case.name);
        prefixes.insert(case.name[..2].to_string());
        assert_eq!(case.expect["schema"], 1, "{}", case.name);
        let mut keys: Vec<&str> = case
            .expect
            .as_object()
            .unwrap_or_else(|| panic!("{}: expect must be an object", case.name))
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let mut expected = RECORD_KEYS.to_vec();
        expected.sort_unstable();
        assert_eq!(
            keys, expected,
            "{}: expect must have exactly the 10 fields",
            case.name
        );
    }
    for category in 1..=15 {
        let prefix = format!("{category:02}");
        assert!(
            prefixes.contains(&prefix),
            "golden fixture is missing category {prefix}"
        );
    }
}

#[test]
fn golden_cases_match_build_line_and_build_record() {
    let fixture = fixture();
    for case in &fixture.cases {
        let input = case.input.to_feed_input();
        let line = build_line(&input)
            .unwrap_or_else(|error| panic!("{}: build_line failed: {error}", case.name));

        assert!(
            !line.contains('\n'),
            "{}: line must not contain newlines",
            case.name
        );
        assert!(
            line.len() <= 2048,
            "{}: line is {} bytes (> 2048)",
            case.name,
            line.len()
        );
        assert!(
            line.contains("\"schema\":1"),
            "{}: line must be compact JSON: {line}",
            case.name
        );

        let parsed: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("{}: line is not JSON: {error}", case.name));
        assert_eq!(parsed, case.expect, "{}: parsed line mismatch", case.name);

        let mut last = 0;
        for key in RECORD_KEYS {
            let needle = format!("\"{key}\":");
            let position = line
                .find(&needle)
                .unwrap_or_else(|| panic!("{}: missing {needle}", case.name));
            assert!(
                position >= last,
                "{}: key {key} out of contract order",
                case.name
            );
            last = position;
        }

        let record = build_record(&input)
            .unwrap_or_else(|error| panic!("{}: build_record failed: {error}", case.name));
        assert_eq!(
            serde_json::to_value(&record).unwrap(),
            case.expect,
            "{}: record mismatch",
            case.name
        );
        assert_eq!(record.schema, 1);
        assert_eq!(record.fingerprint, expect_str(case, "fingerprint"));
        assert!(record.title.chars().count() <= 200, "{}", case.name);
        assert!(record.summary.chars().count() <= 500, "{}", case.name);
        assert!(record.service.chars().count() <= 100, "{}", case.name);
        assert!(record.node.chars().count() <= 100, "{}", case.name);
        assert!(record.source.chars().count() <= 100, "{}", case.name);
        if let Some(key) = &record.idempotency_key {
            assert!(key.chars().count() <= 200, "{}", case.name);
        }
    }
}

#[test]
fn golden_fingerprint_relationships_hold() {
    let fixture = fixture();

    // Category 3: idempotency_key path ignores title/summary differences.
    assert_eq!(
        fingerprint_of(&fixture, "03a_idempotency_key_path_a"),
        fingerprint_of(&fixture, "03b_idempotency_key_path_b")
    );
    assert_ne!(
        case(&fixture, "03a_idempotency_key_path_a").input.title,
        case(&fixture, "03b_idempotency_key_path_b").input.title
    );

    // Category 4: timestamp and volatile number+unit differences normalize away.
    assert_eq!(
        fingerprint_of(&fixture, "04a_fp_stable_ts_a"),
        fingerprint_of(&fixture, "04b_fp_stable_ts_b")
    );
    assert_eq!(
        fingerprint_of(&fixture, "04c_fp_stable_duration_a"),
        fingerprint_of(&fixture, "04d_fp_stable_duration_b")
    );

    // Category 5: different service or title diverges.
    assert_ne!(
        fingerprint_of(&fixture, "05a_fp_distinct_service_a"),
        fingerprint_of(&fixture, "05b_fp_distinct_service_b")
    );
    assert_ne!(
        fingerprint_of(&fixture, "05c_fp_distinct_title_a"),
        fingerprint_of(&fixture, "05d_fp_distinct_title_b")
    );

    // Category 6: bare numbers and tickers are preserved, not unit-normalized.
    let numeric_a = case(&fixture, "06a_numeric_symbol_a");
    let numeric_b = case(&fixture, "06b_numeric_symbol_b");
    assert!(expect_str(numeric_a, "title").contains("518850"));
    assert!(expect_str(numeric_b, "title").contains("518851"));
    assert!(expect_str(numeric_a, "summary").contains("518850.XSHG"));
    assert!(expect_str(numeric_b, "summary").contains("518850.XSHG"));
    assert_ne!(
        expect_str(numeric_a, "fingerprint"),
        expect_str(numeric_b, "fingerprint")
    );
}

#[test]
fn golden_byte_guard_case_is_at_the_2048_byte_boundary() {
    let fixture = fixture();
    let guard = case(&fixture, "15_byte_guard_2048");
    let input = guard.input.to_feed_input();
    let line = build_line(&input).expect("byte-guard case builds");
    assert!(line.len() <= 2048, "line is {} bytes", line.len());
    assert!(
        line.len() + 3 > 2048,
        "summary must be trimmed to the longest fitting value (line={})",
        line.len()
    );
    let record = build_record(&input)
        .unwrap_or_else(|error| panic!("byte-guard build_record failed: {error}"));
    assert_eq!(record.title.chars().count(), 200);
    assert_eq!(record.summary.chars().count(), 416);
    let expected = fingerprint(
        &record.service,
        record.idempotency_key.as_deref(),
        &record.title,
        &record.summary,
    );
    assert_eq!(record.fingerprint, expected);
    assert_eq!(record.fingerprint, expect_str(guard, "fingerprint"));
}

#[test]
fn redact_is_idempotent_and_fixture_expectations_are_stable() {
    let fixture = fixture();
    for case in &fixture.cases {
        let input = case.input.to_feed_input();
        let raws = [
            Some(input.source.as_str()),
            input.service.as_deref(),
            input.node.as_deref(),
            input.idempotency_key.as_deref(),
            Some(input.title.as_str()),
            Some(input.summary.as_str()),
        ];
        for raw in raws.into_iter().flatten() {
            let once = redact(raw);
            assert_eq!(
                redact(&once),
                once,
                "{}: redact is not idempotent on {raw:?}",
                case.name
            );
        }
        for key in ["service", "node", "source", "title", "summary"] {
            let expected = expect_str(case, key);
            assert_eq!(
                redact(expected),
                expected,
                "{}: expect.{key} is not redaction-stable",
                case.name
            );
        }
        if let Some(key) = case.expect["idempotency_key"].as_str() {
            assert_eq!(
                redact(key),
                key,
                "{}: expect.idempotency_key is not redaction-stable",
                case.name
            );
        }
    }
}

#[test]
fn redact_matches_documented_examples() {
    assert_eq!(
        redact("see https://open.feishu.cn/open-apis/bot/v2/hook/abc."),
        "see <redacted>."
    );
    assert_eq!(
        redact("postgres://user:pass@leaf:5432/stockdb"),
        "<redacted>"
    );
    assert_eq!(
        redact("Authorization: Bearer abc.def-1"),
        "Authorization=<redacted>"
    );
    assert_eq!(
        redact("Authorization: Basic dXNlcjpwYXNz"),
        "Authorization=<redacted>"
    );
    assert_eq!(redact("Bearer tok_123"), "<redacted>");
    assert_eq!(redact("token=abc123"), "token=<redacted>");
    assert_eq!(redact("api_key=KX9"), "api_key=<redacted>");
    assert_eq!(redact("password=\"p w\""), "password=<redacted>");
    assert_eq!(redact("secret=s3cr3t"), "secret=<redacted>");
    assert_eq!(redact("signature=sig1"), "signature=<redacted>");
    assert_eq!(redact("webhook_url=https://x/y"), "webhook_url=<redacted>");
    assert_eq!(redact("cookie: sid=1; x=2"), "cookie=<redacted>; x=2");
    assert_eq!(
        redact(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
        ),
        "<redacted>"
    );
    assert_eq!(
        redact("0123456789abcdef0123456789abcdef01234567"),
        "<redacted>"
    );
    assert_eq!(
        redact("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
        "<redacted>"
    );
    assert_eq!(
        redact("0123456789abcdef0123456789abcde"),
        "0123456789abcdef0123456789abcde"
    );
    assert_eq!(redact("monkey=1"), "monkey=1");
    assert_eq!(redact("123abc://not-a-url"), "123abc://not-a-url");
    assert_eq!(redact("bearer tok_1"), "<redacted>");
    assert_eq!(redact("BEARER\ttok_1"), "<redacted>");
    assert_eq!(redact("xBearer tok_1"), "xBearer tok_1");

    let samples = [
        "see https://x/y token=abc Bearer tok_123 password=\"p w\" cookie: sid=1; x=2",
        "Authorization: Basic dXNlcjpwYXNz",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
        "a 0123456789abcdef0123456789abcdef01234567 b",
        "no secrets here: monkey key value",
    ];
    for sample in samples {
        let once = redact(sample);
        assert_eq!(
            redact(&once),
            once,
            "not idempotent: {sample:?} => {once:?}"
        );
    }
}

#[test]
fn normalize_for_fingerprint_matches_contract() {
    assert_eq!(
        normalize_for_fingerprint("  Hello   WORLD  "),
        "hello world"
    );
    assert_eq!(
        normalize_for_fingerprint("Job ran at 2026-12-21T05:00:00Z"),
        "job ran at <ts>"
    );
    assert_eq!(normalize_for_fingerprint("at 2026-12-21 05:00"), "at <ts>");
    assert_eq!(
        normalize_for_fingerprint("at 2026-12-21t05:00:01.123+08:00"),
        "at <ts>"
    );
    assert_eq!(
        normalize_for_fingerprint("2026-12-21T05:00:00.123456789Z"),
        "<ts>"
    );
    assert_eq!(normalize_for_fingerprint("120ms"), "<n>ms");
    assert_eq!(normalize_for_fingerprint("987 ms"), "<n> ms");
    assert_eq!(normalize_for_fingerprint("3 次"), "<n> 次");
    assert_eq!(normalize_for_fingerprint("10 分钟"), "<n> 分钟");
    assert_eq!(normalize_for_fingerprint("45.2%"), "<n>%");
    assert_eq!(normalize_for_fingerprint("512 MB"), "<n> mb");
    assert_eq!(normalize_for_fingerprint("took 5mins"), "took <n>mins");
    assert_eq!(normalize_for_fingerprint("took 5secs"), "took <n>secs");
    assert_eq!(normalize_for_fingerprint("took 5bytes"), "took <n>bytes");
    assert_eq!(normalize_for_fingerprint("took 5msgs"), "took 5msgs");
    assert_eq!(normalize_for_fingerprint("518850"), "518850");
    assert_eq!(normalize_for_fingerprint("518850.XSHG"), "518850.xshg");
    assert_eq!(
        normalize_for_fingerprint("order 518850.XSHG"),
        "order 518850.xshg"
    );
    assert_eq!(normalize_for_fingerprint("a120ms"), "a120ms");
    assert_eq!(normalize_for_fingerprint("foo_12ms"), "foo_12ms");
}

#[test]
fn fingerprint_uses_key_path_service_and_normalization() {
    assert_eq!(
        fingerprint("svc", Some("key-1"), "title a", "summary a"),
        fingerprint("svc", Some("key-1"), "title b", "summary b"),
        "idempotency key path must ignore title/summary"
    );
    assert_ne!(
        fingerprint("svc", Some("k"), "k", ""),
        fingerprint("svc", None, "k", ""),
        "key path and title/summary path must differ"
    );
    assert_eq!(
        fingerprint("Svc", None, "Title", "Summary"),
        fingerprint("svc", None, "title", "summary"),
        "fingerprint normalizes ASCII case"
    );
    assert_ne!(
        fingerprint("svc-a", None, "title", "summary"),
        fingerprint("svc-b", None, "title", "summary"),
        "different services must not collide"
    );
    let fp = fingerprint("trade-system", None, "Order 518850", "symbol 518850.XSHG");
    assert_eq!(fp.len(), 16);
    assert!(
        fp.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
}

#[test]
fn build_line_rejects_invalid_ts_level_and_source() {
    for bad_ts in [
        "",
        "2026-12-21 05:00:00Z",
        "2026-12-21T05:00:00",
        "2026-12-21T05:00:00+00:00",
        "not-a-timestamp",
    ] {
        let mut input = sample_input("2026-12-21T05:00:00Z", "summary");
        input.ts = bad_ts.to_string();
        assert!(
            matches!(build_line(&input), Err(FeedError::InvalidInput(_))),
            "ts {bad_ts:?} must be InvalidInput"
        );
    }

    for bad_level in ["fatal", "ERROR", "warn", "debug"] {
        let mut input = sample_input("2026-12-21T05:00:00Z", "summary");
        input.level = Some(bad_level.to_string());
        assert!(
            matches!(build_line(&input), Err(FeedError::InvalidLevel(_))),
            "level {bad_level:?} must be InvalidLevel"
        );
    }

    for bad_source in ["", "   ", "\t\n"] {
        let mut input = sample_input("2026-12-21T05:00:00Z", "summary");
        input.source = bad_source.to_string();
        assert!(
            matches!(build_line(&input), Err(FeedError::InvalidInput(_))),
            "source {bad_source:?} must be InvalidInput"
        );
    }
}

#[test]
fn build_record_applies_defaults_and_character_truncation() {
    let mut input = sample_input("2026-12-21T05:00:00Z", "summary");
    input.service = None;
    input.node = None;
    input.level = Some(String::new());
    input.idempotency_key = Some("   ".to_string());
    let record =
        build_record(&input).unwrap_or_else(|error| panic!("build_record failed: {error}"));
    assert_eq!(record.level, "info");
    assert_eq!(record.service, "unknown");
    assert_eq!(record.node, "unknown");
    assert_eq!(record.idempotency_key, None);

    let mut input = sample_input("2026-12-21T05:00:00Z", "summary");
    input.title = "\u{6c49}".repeat(250);
    let record =
        build_record(&input).unwrap_or_else(|error| panic!("build_record failed: {error}"));
    assert_eq!(record.title.chars().count(), 200);

    let mut input = sample_input("2026-12-21T05:00:00Z", "summary");
    input.title = "x".repeat(250);
    input.summary = "y".repeat(600);
    input.service = Some("S".repeat(150));
    input.node = Some("N".repeat(150));
    input.source = "R".repeat(150);
    input.idempotency_key = Some("K".repeat(250));
    let record =
        build_record(&input).unwrap_or_else(|error| panic!("build_record failed: {error}"));
    assert_eq!(record.title.chars().count(), 200);
    assert_eq!(record.summary.chars().count(), 500);
    assert_eq!(record.service.chars().count(), 100);
    assert_eq!(record.node.chars().count(), 100);
    assert_eq!(record.source.chars().count(), 100);
    assert_eq!(
        record.idempotency_key.as_deref().map(|k| k.chars().count()),
        Some(200)
    );
}

#[test]
fn now_ts_is_utc_seconds() {
    let ts = now_ts();
    assert!(is_iso_ts(&ts), "now_ts returned {ts:?}");
}

#[test]
fn emit_rejects_zero_retain_days_without_creating_or_deleting() {
    let dir = TempDir::new("retain0");
    let feed_dir = dir.path().join("feed");
    let path = feed_dir.join("feed.jsonl");
    let input = sample_input("2026-12-21T05:00:00Z", "summary");
    assert!(
        matches!(emit(&path, 0, &input), Err(FeedError::InvalidInput(_))),
        "retain_days=0 must be InvalidInput"
    );
    assert!(
        !feed_dir.exists(),
        "retain_days=0 must not create directories"
    );

    let existing = TempDir::new("retain0-existing");
    let feed_dir = existing.path().join("feed");
    fs::create_dir_all(&feed_dir).unwrap();
    let path = feed_dir.join("feed.jsonl");
    fs::write(&path, "old line\n").unwrap();
    let archive = feed_dir.join("feed-2020-01-01.jsonl");
    fs::write(&archive, "archive\n").unwrap();
    assert!(matches!(
        emit(&path, 0, &input),
        Err(FeedError::InvalidInput(_))
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "old line\n");
    assert_eq!(fs::read_to_string(&archive).unwrap(), "archive\n");
}

#[test]
fn emit_appends_jsonl_with_permissions_and_contract_shape() {
    let dir = TempDir::new("append");
    let path = dir.path().join("feed").join("feed.jsonl");
    let ts = now_ts();
    let first = FeedInput {
        ts: ts.clone(),
        source: "lark-alertd".to_string(),
        service: Some("trade-system".to_string()),
        node: Some("leaf".to_string()),
        level: Some("error".to_string()),
        idempotency_key: None,
        title: "first alert".to_string(),
        summary: "first summary".to_string(),
    };
    let record1 =
        emit(&path, 14, &first).unwrap_or_else(|error| panic!("first emit failed: {error}"));
    let second = FeedInput {
        ts,
        source: "lark-alertd".to_string(),
        service: Some("trade-system".to_string()),
        node: Some("leaf".to_string()),
        level: Some("error".to_string()),
        idempotency_key: None,
        title: "second alert".to_string(),
        summary: "second summary".to_string(),
    };
    let record2 =
        emit(&path, 14, &second).unwrap_or_else(|error| panic!("second emit failed: {error}"));
    assert_ne!(record1.fingerprint, record2.fingerprint);

    let content = fs::read_to_string(&path).unwrap();
    assert!(content.ends_with('\n'), "feed file must end with a newline");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 2);
    for (line, record) in lines.iter().zip([&record1, &record2]) {
        assert!(line.len() <= 2048);
        let parsed: Value = serde_json::from_str(line).unwrap();
        assert_eq!(parsed, serde_json::to_value(record).unwrap());
        assert_eq!(parsed["schema"], 1);
        assert_eq!(parsed["source"], "lark-alertd");
    }

    let lock = dir.path().join("feed").join("feed.jsonl.lock");
    assert!(lock.exists(), "lock file feed.jsonl.lock must be created");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let lock_mode = fs::metadata(&lock).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "feed directory must be 700");
        assert_eq!(file_mode, 0o600, "feed file must be 600");
        assert_eq!(lock_mode, 0o600, "lock file must be 600");
    }
}

#[test]
fn concurrent_emits_do_not_produce_partial_lines() {
    let dir = TempDir::new("concurrent");
    let path = dir.path().join("feed.jsonl");
    let ts = now_ts();
    std::thread::scope(|scope| {
        for worker in 0..4 {
            let path = path.clone();
            let ts = ts.clone();
            scope.spawn(move || {
                for index in 0..10 {
                    let input = FeedInput {
                        ts: ts.clone(),
                        source: "lark-alertd".to_string(),
                        service: Some("trade-system".to_string()),
                        node: Some("leaf".to_string()),
                        level: Some("info".to_string()),
                        idempotency_key: None,
                        title: format!("worker {worker} line {index}"),
                        summary: "concurrent append".to_string(),
                    };
                    emit(&path, 14, &input)
                        .unwrap_or_else(|error| panic!("emit under lock failed: {error}"));
                }
            });
        }
    });
    let content = fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 40);
    for line in lines {
        assert!(line.len() <= 2048);
        let value: Value = serde_json::from_str(line)
            .unwrap_or_else(|error| panic!("partial line {line:?}: {error}"));
        assert_eq!(value["schema"], 1);
        assert_eq!(value["source"], "lark-alertd");
    }
}

#[test]
fn emit_rotates_by_mtime_and_cleans_only_matching_old_archives() {
    let dir = TempDir::new("rotate");
    let path = dir.path().join("feed.jsonl");
    let day = dir.path().join("feed-2026-12-20.jsonl");
    fs::write(&path, "old line\n").unwrap();
    set_mtime(&path, T2026_12_20);
    fs::write(&day, "earlier archive\n").unwrap();

    let old = dir.path().join("feed-2026-12-06.jsonl");
    let boundary = dir.path().join("feed-2026-12-07.jsonl");
    let invalid = dir.path().join("feed-2026-13-40.jsonl");
    let other = dir.path().join("other-2026-12-01.jsonl");
    let bad = dir.path().join("feed-badname.jsonl");
    let bak = dir.path().join("feed-2026-12-04.jsonl.bak");
    fs::write(&old, "too old\n").unwrap();
    fs::write(&boundary, "keep boundary\n").unwrap();
    for kept in [&invalid, &other, &bad, &bak] {
        fs::write(kept, "keep\n").unwrap();
    }
    let lock = dir.path().join("feed.jsonl.lock");
    fs::write(&lock, "").unwrap();

    let input = sample_input("2026-12-21T05:00:00Z", "after rotation");
    emit(&path, 14, &input).unwrap_or_else(|error| panic!("emit rotates failed: {error}"));

    assert_eq!(
        fs::read_to_string(&day).unwrap(),
        "earlier archive\nold line\n",
        "existing archive target must receive the active file content"
    );
    assert!(!old.exists(), "archive older than today-14 must be deleted");
    assert!(
        boundary.exists(),
        "archive at exactly today-14 must be kept"
    );
    for kept in [&invalid, &other, &bad, &bak, &lock, &path] {
        assert!(kept.exists(), "{} must be kept", kept.display());
    }
    let active = fs::read_to_string(&path).unwrap();
    assert_eq!(active.lines().count(), 1);
    assert!(!active.contains("old line"));
    let parsed: Value = serde_json::from_str(active.trim()).unwrap();
    assert_eq!(parsed["summary"], "after rotation");

    // Different mtime day with no existing archive target -> rename branch.
    set_mtime(&path, T2026_12_19);
    let input2 = sample_input("2026-12-21T05:00:00Z", "second day");
    emit(&path, 14, &input2).unwrap_or_else(|error| panic!("emit rename failed: {error}"));
    let renamed = dir.path().join("feed-2026-12-19.jsonl");
    assert!(
        renamed.exists(),
        "active file must rotate to feed-YYYY-MM-DD.jsonl"
    );
    assert!(
        fs::read_to_string(&renamed)
            .unwrap()
            .contains("after rotation")
    );
    let active2 = fs::read_to_string(&path).unwrap();
    assert_eq!(active2.lines().count(), 1);
    assert!(active2.contains("second day"));
    assert!(!active2.contains("after rotation"));
}

#[test]
fn emit_retain_days_controls_archive_cutoff() {
    let dir = TempDir::new("retain1");
    let path = dir.path().join("feed.jsonl");
    let keep = dir.path().join("feed-2026-12-20.jsonl");
    let drop = dir.path().join("feed-2026-12-19.jsonl");
    let today_archive = dir.path().join("feed-2026-12-21.jsonl");
    for archive in [&keep, &drop, &today_archive] {
        fs::write(archive, "archive\n").unwrap();
    }
    let input = sample_input("2026-12-21T05:00:00Z", "retain one day");
    emit(&path, 1, &input).unwrap_or_else(|error| panic!("emit retain failed: {error}"));
    assert!(!drop.exists(), "today-2 must be deleted with retain_days=1");
    assert!(keep.exists(), "today-1 must be kept with retain_days=1");
    assert!(today_archive.exists(), "today's archive must be kept");
    assert!(path.exists());
}
