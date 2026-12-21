use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

/// `lark-alert` command line arguments.
#[derive(Debug, Parser)]
#[command(
    name = "lark-alert",
    version,
    about = "Send Feishu notifications through the local lark-alertd or directly"
)]
pub struct Cli {
    /// Local `lark-alertd` endpoint (default: http://127.0.0.1:18888).
    #[arg(long, global = true)]
    pub endpoint: Option<String>,

    /// Config file (default: $LARK_ALERT_CONFIG, then ~/.config/lark-alert/config.toml).
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Skip HTTP and send straight to the configured webhook.
    #[arg(long, global = true)]
    pub direct: bool,

    /// Fail instead of falling back to a direct send.
    #[arg(long, global = true)]
    pub no_fallback: bool,

    /// Print a machine-readable result on stdout.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Send a plain text message.
    Text(TextArgs),
    /// Send an interactive card from a built-in template.
    Card(CardArgs),
    /// Probe the local service health endpoint.
    Health,
    /// Write one alert record to the local JSONL feed (no HTTP).
    FeedEmit(FeedEmitArgs),
}

#[derive(Debug, clap::Args)]
pub struct FeedEmitArgs {
    /// Writer identity recorded as `source` (required, non-empty).
    #[arg(long)]
    pub source: String,

    #[arg(long)]
    pub service: Option<String>,

    #[arg(long)]
    pub node: Option<String>,

    #[arg(long, value_enum)]
    pub level: Option<LevelArg>,

    #[arg(long)]
    pub title: Option<String>,

    #[arg(long)]
    pub summary: Option<String>,

    #[arg(long = "idempotency-key", value_name = "KEY")]
    pub idempotency_key: Option<String>,

    /// Feed file path (overrides `[feed].path`).
    #[arg(long, value_name = "PATH")]
    pub path: Option<String>,

    /// Days of daily archives to keep (overrides `[feed].retain_days`).
    #[arg(long = "retain-days", value_name = "N")]
    pub retain_days: Option<u32>,
}

#[derive(Debug, clap::Args)]
pub struct TextArgs {
    /// Text to send (1-4000 characters).
    pub text: String,

    /// Optional audit metadata (does not change the text message).
    #[arg(long)]
    pub service: Option<String>,

    /// Optional audit metadata (does not change the text message).
    #[arg(long)]
    pub node: Option<String>,

    /// Optional audit metadata (does not change the text message).
    #[arg(long, value_enum)]
    pub level: Option<LevelArg>,

    #[arg(long = "idempotency-key", value_name = "KEY")]
    pub idempotency_key: Option<String>,

    #[arg(long)]
    pub channel: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct CardArgs {
    /// Built-in template to render.
    #[arg(long, value_enum, default_value_t = TemplateArg::Alert)]
    pub template: TemplateArg,

    #[arg(long)]
    pub service: Option<String>,

    #[arg(long)]
    pub node: Option<String>,

    #[arg(long, value_enum)]
    pub level: Option<LevelArg>,

    #[arg(long)]
    pub title: Option<String>,

    #[arg(long)]
    pub markdown: Option<String>,

    #[arg(long)]
    pub timestamp: Option<String>,

    #[arg(long)]
    pub summary: Option<String>,

    /// A half-width field, `LABEL=VALUE` (repeatable).
    #[arg(long = "field", value_name = "LABEL=VALUE", value_parser = parse_field)]
    pub fields: Vec<FieldSpec>,

    /// A full-width field, `LABEL=VALUE` (repeatable).
    #[arg(long = "wide-field", value_name = "LABEL=VALUE", value_parser = parse_field)]
    pub wide_fields: Vec<FieldSpec>,

    /// Mention a user id / open_id (`[A-Za-z0-9_-]` only, repeatable).
    #[arg(long)]
    pub mention: Vec<String>,

    #[arg(long)]
    pub details: Option<String>,

    #[arg(long)]
    pub note: Option<String>,

    #[arg(long = "idempotency-key", value_name = "KEY")]
    pub idempotency_key: Option<String>,

    #[arg(long)]
    pub channel: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldSpec {
    pub label: String,
    pub value: String,
}

fn parse_field(raw: &str) -> Result<FieldSpec, String> {
    let (label, value) = raw
        .split_once('=')
        .ok_or_else(|| "expected LABEL=VALUE".to_string())?;
    if label.trim().is_empty() {
        return Err("field label must not be empty".to_string());
    }
    Ok(FieldSpec {
        label: label.to_string(),
        value: value.to_string(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TemplateArg {
    Alert,
    Simple,
    Report,
}

impl From<TemplateArg> for crate::api::TemplateName {
    fn from(value: TemplateArg) -> Self {
        match value {
            TemplateArg::Alert => crate::api::TemplateName::Alert,
            TemplateArg::Simple => crate::api::TemplateName::Simple,
            TemplateArg::Report => crate::api::TemplateName::Report,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LevelArg {
    Info,
    Success,
    Warning,
    Error,
    Critical,
}

impl From<LevelArg> for crate::api::Level {
    fn from(value: LevelArg) -> Self {
        match value {
            LevelArg::Info => crate::api::Level::Info,
            LevelArg::Success => crate::api::Level::Success,
            LevelArg::Warning => crate::api::Level::Warning,
            LevelArg::Error => crate::api::Level::Error,
            LevelArg::Critical => crate::api::Level::Critical,
        }
    }
}
