//! Feishu card JSON 2.0 legality regression tests.
//!
//! Feishu rejects a `schema: "2.0"` card that carries v1-only structures with
//! `11246 create message content fail` (the `note` tag additionally reports
//! `200861 unsupported tag`). These assertions are intentionally strict: they
//! stay red until the renderer stops emitting `config.wide_screen_mode` and
//! `tag=note`, so a future edit cannot silently reintroduce the bug.

use lark_alert::api::{CardFields, CardRequest, FieldInput, Level, TemplateName};
use lark_alert::templates::render_card;
use serde_json::Value;

/// v2 component tags the three templates are allowed to emit. Anything else
/// (including the removed `note` tag) fails, so a new element must be reviewed
/// against Feishu JSON 2.0 before it can ship.
const ALLOWED_TAGS: &[&str] = &["div", "markdown", "hr", "plain_text", "lark_md"];

/// Assert that a rendered `POST /v1/card` payload is legal Feishu JSON 2.0.
fn assert_v2_card(payload: &Value) {
    assert_eq!(payload["msg_type"], "interactive");
    let card = &payload["card"];
    assert_eq!(card["schema"], "2.0", "card.schema must be \"2.0\"");
    assert!(
        card.get("config")
            .and_then(|config| config.get("wide_screen_mode"))
            .is_none(),
        "JSON 2.0 cards must not carry the v1-only `config.wide_screen_mode`: {payload}"
    );
    walk(card, "card");
}

fn walk(value: &Value, path: &str) {
    match value {
        Value::Object(map) => {
            assert!(
                !map.contains_key("wide_screen_mode"),
                "`{path}` must not contain the v1-only `wide_screen_mode`: {value}"
            );
            if let Some(tag) = map.get("tag").and_then(Value::as_str) {
                assert_ne!(
                    tag, "note",
                    "`{path}` uses the `note` tag that JSON 2.0 removed"
                );
                assert!(
                    ALLOWED_TAGS.contains(&tag),
                    "`{path}` has tag `{tag}` outside the v2 whitelist {ALLOWED_TAGS:?}"
                );
            }
            for (key, child) in map {
                walk(child, &format!("{path}.{key}"));
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                walk(item, &format!("{path}[{index}]"));
            }
        }
        _ => {}
    }
}

fn note_markdown(payload: &Value) -> &Value {
    payload["card"]["body"]["elements"]
        .as_array()
        .expect("card.body.elements must be an array")
        .iter()
        .find(|element| element["tag"] == "markdown" && element["text_size"] == "notation")
        .unwrap_or_else(|| {
            panic!("footnote/mention must render as a v2 `markdown` notation element: {payload}")
        })
}

fn assert_note_and_mention_notation(payload: &Value, note_text: &str, mention: &str) {
    let element = note_markdown(payload);
    let content = element["content"]
        .as_str()
        .unwrap_or_else(|| panic!("notation element must carry `content`: {element}"));
    assert!(
        content.contains(&format!("<font color='grey'>{note_text}</font>")),
        "notation content must wrap the footnote in a grey font: {content}"
    );
    assert!(
        content.contains(&format!("<at id=\"{mention}\"></at>")),
        "notation content must carry the mention's <at>: {content}"
    );
}

fn alert_request() -> CardRequest {
    CardRequest {
        template: TemplateName::Alert,
        fields: CardFields {
            service: Some("market_data".to_string()),
            node: Some("leaf".to_string()),
            title: Some("A股日更失败".to_string()),
            markdown: Some("**授权失败**：沪市未更新".to_string()),
            level: Some(Level::Error),
            timestamp: Some("2026-12-09T09:00:00Z".to_string()),
            summary: Some("沪市日线停在 12-08".to_string()),
            fields: vec![
                FieldInput {
                    label: "host".to_string(),
                    value: "10.0.0.1".to_string(),
                    wide: false,
                },
                FieldInput {
                    label: "detail".to_string(),
                    value: "整行字段".to_string(),
                    wide: true,
                },
            ],
            mention: vec!["ou_abc123".to_string()],
            details: Some("补跑 daily.sh 可自愈".to_string()),
            note: Some("lark_alert 自动生成".to_string()),
        },
        idempotency_key: Some("market-data-daily-2026-12-09".to_string()),
        channel: None,
    }
}

fn simple_request() -> CardRequest {
    CardRequest {
        template: TemplateName::Simple,
        fields: CardFields {
            markdown: Some("deploy finished: v1.2.3".to_string()),
            title: Some("Deploy".to_string()),
            level: Some(Level::Success),
            note: Some("node=leaf".to_string()),
            mention: vec!["ou_simple".to_string()],
            ..CardFields::default()
        },
        idempotency_key: None,
        channel: None,
    }
}

fn report_request() -> CardRequest {
    CardRequest {
        template: TemplateName::Report,
        fields: CardFields {
            title: Some("日报 2026-12-09".to_string()),
            markdown: Some("**总览**：一切正常".to_string()),
            level: Some(Level::Info),
            fields: vec![
                FieldInput {
                    label: "A股".to_string(),
                    value: "122 行".to_string(),
                    wide: true,
                },
                FieldInput {
                    label: "LOB".to_string(),
                    value: "正常".to_string(),
                    wide: true,
                },
            ],
            note: Some("自动生成".to_string()),
            mention: vec!["ou_report".to_string()],
            ..CardFields::default()
        },
        idempotency_key: None,
        channel: None,
    }
}

#[test]
fn alert_template_is_legal_json_2_0() {
    let payload = render_card(&alert_request()).unwrap();
    assert_v2_card(&payload);
    assert_note_and_mention_notation(&payload, "lark_alert 自动生成", "ou_abc123");
}

#[test]
fn simple_template_is_legal_json_2_0() {
    let payload = render_card(&simple_request()).unwrap();
    assert_v2_card(&payload);
    assert_note_and_mention_notation(&payload, "node=leaf", "ou_simple");
}

#[test]
fn report_template_is_legal_json_2_0() {
    let payload = render_card(&report_request()).unwrap();
    assert_v2_card(&payload);
    assert_note_and_mention_notation(&payload, "自动生成", "ou_report");
}

#[test]
fn mention_without_a_note_is_still_markdown_notation() {
    let mut request = simple_request();
    request.fields.note = None;

    let payload = render_card(&request).unwrap();
    assert_v2_card(&payload);

    let element = note_markdown(&payload);
    let content = element["content"].as_str().unwrap();
    assert_eq!(content, "<at id=\"ou_simple\"></at>");
    assert!(
        !content.contains("<font"),
        "a mention-only footnote must not invent grey text: {content}"
    );
}

#[test]
fn no_template_ever_serializes_the_v1_markers() {
    for request in [alert_request(), simple_request(), report_request()] {
        let payload = render_card(&request).unwrap();
        let serialized = payload.to_string();
        assert!(
            !serialized.contains("wide_screen_mode"),
            "serialized card still contains wide_screen_mode: {serialized}"
        );
        assert!(
            !serialized.contains("\"note\""),
            "serialized card still contains the note tag: {serialized}"
        );
    }
}
