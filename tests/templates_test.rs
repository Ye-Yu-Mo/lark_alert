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

/// The footnote and any mention share one v2 `markdown` element with
/// `text_size: "notation"`. `tag=note` is removed in JSON 2.0.
fn notation_element(value: &Value) -> &Value {
    value["card"]["body"]["elements"]
        .as_array()
        .expect("card.body.elements")
        .iter()
        .find(|element| element["tag"] == "markdown" && element["text_size"] == "notation")
        .unwrap_or_else(|| {
            panic!("expected a v2 markdown notation element for the footnote/mention: {value}")
        })
}

#[test]
fn alert_renders_through_the_library_card_builder() {
    // Compare without a mention so the assertion does not depend on how
    // `attach_mentions` merges the `<at>` into the notation element.
    let mut request = alert_request();
    request.fields.mention.clear();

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

    assert_eq!(
        render_card(&request).unwrap(),
        serde_json::to_value(expected_card).unwrap()
    );
}

#[test]
fn alert_merges_the_mention_into_the_note_notation() {
    let value = render_card(&alert_request()).unwrap();
    let content = notation_element(&value)["content"].as_str().unwrap();
    assert!(
        content.contains("<font color='grey'>lark_alert 自动生成</font>"),
        "footnote must be grey text inside the markdown notation element: {content}"
    );
    assert!(
        content.contains("<at id=\"ou_abc123\"></at>"),
        "mention must be inside the same markdown notation element: {content}"
    );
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
fn note_and_mention_share_a_v2_markdown_notation_element() {
    let value = render_card(&alert_request()).unwrap();
    let element = notation_element(&value);
    assert_eq!(element["text_size"], "notation");

    let content = element["content"].as_str().unwrap();
    assert!(content.contains("<font color='grey'>lark_alert 自动生成</font>"));
    assert!(content.contains("<at id=\"ou_abc123\"></at>"));

    let serialized = value.to_string();
    assert!(!serialized.contains("\"note\""));
    assert!(!serialized.contains("wide_screen_mode"));
}

#[test]
fn simple_and_report_notes_use_markdown_notation() {
    let mut simple = simple_request();
    simple.fields.mention = vec!["ou_simple".to_string()];
    let value = render_card(&simple).unwrap();
    let content = notation_element(&value)["content"].as_str().unwrap();
    assert!(content.contains("<font color='grey'>node=leaf</font>"));
    assert!(content.contains("<at id=\"ou_simple\"></at>"));

    let mut report = report_request();
    report.fields.mention = vec!["ou_report".to_string()];
    let value = render_card(&report).unwrap();
    let content = notation_element(&value)["content"].as_str().unwrap();
    assert!(content.contains("<font color='grey'>自动生成</font>"));
    assert!(content.contains("<at id=\"ou_report\"></at>"));
}

#[test]
fn mention_without_a_note_creates_a_mention_only_notation_element() {
    let mut request = simple_request();
    request.fields.note = None;
    request.fields.mention = vec!["ou_only".to_string()];

    let value = render_card(&request).unwrap();
    let element = notation_element(&value);
    assert_eq!(element["content"], "<at id=\"ou_only\"></at>");
    assert!(!element["content"].as_str().unwrap().contains("<font"));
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
