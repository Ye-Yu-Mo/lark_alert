//! Built-in card templates for `lark-alert-http-v1`.
//!
//! Rendering is pure: the same request always produces the same JSON value.
//! The CLI and the (future) `lark-alertd` service share this module so there is
//! only one renderer. `alert` reuses the library [`Card`] builder, which keeps
//! the output byte-for-byte identical to `Card::to_message()`.

use serde_json::{Value, json};

use crate::api::{ApiError, CardRequest, TemplateName, TextRequest, now_rfc3339};
use crate::models::{Card, Severity, TextMessage};

/// Render `POST /v1/card` for the requested template.
///
/// Returns the final Feishu custom-bot payload (`msg_type` + `card`).
pub fn render_card(request: &CardRequest) -> Result<Value, ApiError> {
    request.validate()?;

    match request.template {
        TemplateName::Alert => render_alert(request),
        TemplateName::Simple => Ok(render_simple(request)),
        TemplateName::Report => Ok(render_report(request)),
    }
}

/// Render `POST /v1/text` into a Feishu text message payload.
pub fn render_text(request: &TextRequest) -> Result<Value, ApiError> {
    request.validate()?;
    serde_json::to_value(TextMessage::new(request.text.clone()))
        .map_err(|err| ApiError::internal(err.to_string()))
}

fn render_alert(request: &CardRequest) -> Result<Value, ApiError> {
    let fields = &request.fields;
    let severity: Severity = fields.level.unwrap_or_default().into();

    let mut card = Card::new(
        fields.service.clone().unwrap_or_default(),
        fields.node.clone().unwrap_or_default(),
        fields.timestamp.clone().unwrap_or_else(now_rfc3339),
        fields.markdown.clone().unwrap_or_default(),
    )
    .severity(severity)
    .title(fields.title.clone().unwrap_or_else(|| "Alert".to_string()));

    if let Some(summary) = &fields.summary {
        card = card.summary(summary.clone());
    }
    for field in &fields.fields {
        card = if field.wide {
            card.wide_field(field.label.clone(), field.value.clone())
        } else {
            card.field(field.label.clone(), field.value.clone())
        };
    }
    if let Some(details) = &fields.details {
        card = card.details(details.clone());
    }
    if let Some(note) = fields.note.as_deref() {
        if !note.is_empty() {
            card = card.note(note.to_string());
        }
    }

    let mut value = serde_json::to_value(card.to_message())
        .map_err(|err| ApiError::internal(err.to_string()))?;
    attach_mentions(&mut value, &fields.mention);
    Ok(value)
}

fn render_simple(request: &CardRequest) -> Value {
    let fields = &request.fields;
    let level = fields.level.unwrap_or_default();
    let color = Severity::from(level).color();
    let title = fields.title.clone().unwrap_or_default();

    let mut elements = vec![div_markdown(fields.markdown.clone().unwrap_or_default())];
    if let Some(note) = note_payload(fields.note.as_deref(), &fields.mention) {
        elements.push(note);
    }

    card_payload(color, &title, elements)
}

fn render_report(request: &CardRequest) -> Value {
    let fields = &request.fields;
    let level = fields.level.unwrap_or_default();
    let color = Severity::from(level).color();
    let title = fields.title.clone().unwrap_or_default();

    let mut elements = vec![div_markdown(fields.markdown.clone().unwrap_or_default())];

    if !fields.fields.is_empty() {
        let wide: Vec<Value> = fields
            .fields
            .iter()
            .map(|field| {
                json!({
                    "is_short": false,
                    "text": {
                        "tag": "lark_md",
                        "content": format!("**{}**\n{}", field.label, field.value)
                    }
                })
            })
            .collect();
        elements.push(json!({"tag": "div", "fields": wide}));
    }

    if let Some(note) = note_payload(fields.note.as_deref(), &fields.mention) {
        elements.push(note);
    }

    card_payload(color, &title, elements)
}

fn card_payload(color: &str, title: &str, elements: Vec<Value>) -> Value {
    json!({
        "msg_type": "interactive",
        "card": {
            "schema": "2.0",
            "config": {"wide_screen_mode": true},
            "header": {
                "template": color,
                "title": {"tag": "plain_text", "content": title}
            },
            "body": {"elements": elements}
        }
    })
}

fn div_markdown(content: String) -> Value {
    json!({"tag": "div", "text": {"tag": "lark_md", "content": content}})
}

/// Build the note element.
///
/// The footnote text stays `plain_text`; mentions go into a separate `lark_md`
/// element because Feishu only parses `<at id="…"></at>` inside markdown.
fn note_payload(note: Option<&str>, mentions: &[String]) -> Option<Value> {
    let mut elements = Vec::new();
    if let Some(note) = note {
        if !note.is_empty() {
            elements.push(json!({"tag": "plain_text", "content": note}));
        }
    }
    if !mentions.is_empty() {
        elements.push(json!({"tag": "lark_md", "content": at_tags(mentions)}));
    }

    if elements.is_empty() {
        None
    } else {
        Some(json!({"tag": "note", "elements": elements}))
    }
}

fn at_tags(mentions: &[String]) -> String {
    mentions
        .iter()
        .map(|mention| format!("<at id=\"{mention}\"></at>"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `Card::note()` can only emit `plain_text`, so for the `alert` template the
/// mentions are appended to the rendered card JSON after the builder runs.
/// The `Card` serializer itself is untouched.
fn attach_mentions(value: &mut Value, mentions: &[String]) {
    if mentions.is_empty() {
        return;
    }
    let element = json!({"tag": "lark_md", "content": at_tags(mentions)});

    if let Some(elements) = value["card"]["body"]["elements"].as_array_mut() {
        if let Some(note) = elements.iter_mut().find(|element| element["tag"] == "note") {
            if let Some(note_elements) = note["elements"].as_array_mut() {
                note_elements.push(element);
                return;
            }
        }
        elements.push(json!({"tag": "note", "elements": [element]}));
    }
}
