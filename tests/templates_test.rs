use lark_alert::api::{
    CardFields, CardRequest, FieldInput, Level, TemplateName, TextRequest, parse_json,
};
use lark_alert::models::{Card, Severity};
use lark_alert::templates::{render_card, render_text};
use serde_json::Value;

/// The docs are the source of truth: every sample is parsed out of
/// `docs/templates.md` and compared with the renderer output, so the two cannot
/// drift apart.
fn doc_sample(name: &str) -> Value {
    let doc = include_str!("../docs/templates.md");
    let marker = format!("<!-- sample:{name} -->");
    let start = doc
        .find(&marker)
        .unwrap_or_else(|| panic!("missing sample marker {marker}"));
    let rest = &doc[start + marker.len()..];
    let fence = "```json\n";
    let open = rest
        .find(fence)
        .unwrap_or_else(|| panic!("missing json fence after {marker}"));
    let after = &rest[open + fence.len()..];
    let close = after
        .find("\n```")
        .unwrap_or_else(|| panic!("unterminated json fence after {marker}"));
    serde_json::from_str(&after[..close]).unwrap_or_else(|error| {
        panic!("sample {name} is not valid JSON: {error}");
    })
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
            fields: vec![FieldInput {
                label: "host".to_string(),
                value: "10.0.0.1".to_string(),
                wide: false,
            }],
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
            ..CardFields::default()
        },
        idempotency_key: None,
        channel: None,
    }
}

#[test]
fn alert_sample_matches_docs() {
    assert_eq!(render_card(&alert_request()).unwrap(), doc_sample("alert"));
}

#[test]
fn simple_sample_matches_docs() {
    assert_eq!(
        render_card(&simple_request()).unwrap(),
        doc_sample("simple")
    );
}

#[test]
fn report_sample_matches_docs() {
    assert_eq!(
        render_card(&report_request()).unwrap(),
        doc_sample("report")
    );
}

#[test]
fn alert_renders_through_the_library_card_builder() {
    let expected_card = Card::new(
        "market_data",
        "leaf",
        "2026-12-09T09:00:00Z",
        "**授权失败**：沪市未更新",
    )
    .severity(Severity::Error)
    .title("A股日更失败")
    .summary("沪市日线停在 12-08")
    .field("host", "10.0.0.1")
    .details("补跑 daily.sh 可自愈")
    .note("lark_alert 自动生成")
    .to_message();

    // The mention is added after the builder: `Card::note()` is plain_text,
    // and Feishu only parses `<at>` in `lark_md`.
    let mut expected = serde_json::to_value(expected_card).unwrap();
    let elements = expected["card"]["body"]["elements"].as_array_mut().unwrap();
    let note = elements
        .iter_mut()
        .find(|element| element["tag"] == "note")
        .expect("note element");
    note["elements"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"tag": "lark_md", "content": "<at id=\"ou_abc123\"></at>"}));

    assert_eq!(render_card(&alert_request()).unwrap(), expected);
}

#[test]
fn alert_defaults_title_and_timestamp() {
    let request = CardRequest {
        template: TemplateName::Alert,
        fields: CardFields {
            service: Some("svc".to_string()),
            node: Some("node".to_string()),
            markdown: Some("boom".to_string()),
            ..CardFields::default()
        },
        idempotency_key: None,
        channel: None,
    };

    let value = render_card(&request).unwrap();
    assert_eq!(value["card"]["header"]["title"]["content"], "Alert");
    assert_eq!(value["card"]["header"]["template"], "blue");

    let elements = value["card"]["body"]["elements"].as_array().unwrap();
    let fields = elements
        .iter()
        .find(|element| element["fields"].is_array())
        .expect("field list");
    let timestamp = fields["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| {
            field["text"]["content"]
                .as_str()
                .unwrap()
                .starts_with("**时间**\n")
        })
        .expect("timestamp field")["text"]["content"]
        .as_str()
        .unwrap();
    assert!(timestamp.starts_with("**时间**\n20"));
    assert!(timestamp.ends_with('Z'));
}

#[test]
fn simple_does_not_render_service_node_or_time() {
    let mut request = simple_request();
    request.fields.service = Some("market_data".to_string());
    request.fields.node = Some("leaf".to_string());
    request.fields.timestamp = Some("2026-12-09T09:00:00Z".to_string());
    request.fields.note = Some("scheduled".to_string());

    let value = render_card(&request).unwrap();
    let serialized = value.to_string();
    assert!(!serialized.contains("market_data"));
    assert!(!serialized.contains("leaf"));
    assert!(!serialized.contains("2026-12-09T09:00:00Z"));
}

#[test]
fn mentions_live_in_a_lark_md_note_element() {
    let value = render_card(&alert_request()).unwrap();
    let elements = value["card"]["body"]["elements"].as_array().unwrap();
    let note = elements.last().unwrap();
    assert_eq!(note["tag"], "note");
    assert_eq!(note["elements"][0]["tag"], "plain_text");
    assert_eq!(note["elements"][0]["content"], "lark_alert 自动生成");
    assert_eq!(note["elements"][1]["tag"], "lark_md");
    assert_eq!(note["elements"][1]["content"], "<at id=\"ou_abc123\"></at>");
}

#[test]
fn simple_and_report_mentions_use_lark_md() {
    let mut simple = simple_request();
    simple.fields.mention = vec!["ou_simple".to_string()];
    let value = render_card(&simple).unwrap();
    let note = value["card"]["body"]["elements"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(note["tag"], "note");
    assert_eq!(note["elements"][0]["tag"], "plain_text");
    assert_eq!(note["elements"][0]["content"], "node=leaf");
    assert_eq!(note["elements"][1]["tag"], "lark_md");
    assert_eq!(note["elements"][1]["content"], "<at id=\"ou_simple\"></at>");

    let mut report = report_request();
    report.fields.mention = vec!["ou_report".to_string()];
    let value = render_card(&report).unwrap();
    let note = value["card"]["body"]["elements"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(note["tag"], "note");
    assert_eq!(note["elements"][0]["tag"], "plain_text");
    assert_eq!(note["elements"][1]["tag"], "lark_md");
    assert_eq!(note["elements"][1]["content"], "<at id=\"ou_report\"></at>");
}

#[test]
fn mentions_without_a_note_create_a_lark_md_only_note() {
    let mut request = simple_request();
    request.fields.note = None;
    request.fields.mention = vec!["ou_only".to_string()];

    let value = render_card(&request).unwrap();
    let note = value["card"]["body"]["elements"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(note["tag"], "note");
    assert_eq!(note["elements"].as_array().unwrap().len(), 1);
    assert_eq!(note["elements"][0]["tag"], "lark_md");
    assert_eq!(note["elements"][0]["content"], "<at id=\"ou_only\"></at>");
}

#[test]
fn invalid_requests_return_structured_errors() {
    let request = CardRequest {
        template: TemplateName::Simple,
        fields: CardFields::default(),
        idempotency_key: None,
        channel: None,
    };
    let error = render_card(&request).unwrap_err();
    assert_eq!(error.field.as_deref(), Some("fields.markdown"));

    let request = CardRequest {
        template: TemplateName::Alert,
        fields: CardFields::default(),
        idempotency_key: None,
        channel: None,
    };
    let error = render_card(&request).unwrap_err();
    assert_eq!(error.field.as_deref(), Some("fields.service"));
}

#[test]
fn text_metadata_does_not_change_the_rendered_message() {
    let plain = TextRequest {
        text: "deploy finished".to_string(),
        service: None,
        node: None,
        level: None,
        idempotency_key: None,
        channel: None,
    };
    let with_metadata = TextRequest {
        service: Some("deploy".to_string()),
        node: Some("leaf".to_string()),
        level: Some(Level::Warning),
        ..plain.clone()
    };

    let expected = serde_json::json!({
        "msg_type": "text",
        "content": {"text": "deploy finished"}
    });
    assert_eq!(render_text(&plain).unwrap(), expected);
    assert_eq!(render_text(&with_metadata).unwrap(), expected);
}

#[test]
fn text_rejects_unknown_keys_and_empty_text() {
    let error = parse_json::<TextRequest>(br#"{"text":"hi","typo":1}"#).unwrap_err();
    assert_eq!(error.field.as_deref(), Some("typo"));

    let request = TextRequest {
        text: "  ".to_string(),
        service: None,
        node: None,
        level: None,
        idempotency_key: None,
        channel: None,
    };
    assert!(render_text(&request).is_err());
}

#[test]
fn templates_never_emit_emoji() {
    for request in [alert_request(), simple_request(), report_request()] {
        let serialized = render_card(&request).unwrap().to_string();
        assert!(!serialized.contains("🔴"));
        assert!(!serialized.contains("emoji"));
    }
}
