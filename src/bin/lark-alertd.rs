use std::path::PathBuf;

use lark_alert::config::Config;
use lark_alert::service;

fn config_path() -> Result<PathBuf, String> {
    let mut args = std::env::args().skip(1);
    let mut explicit = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                explicit = Some(
                    args.next()
                        .ok_or_else(|| "--config requires a path".to_string())?,
                );
            }
            "--help" | "-h" => {
                println!("usage: lark-alertd [--config PATH]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }

    if let Some(path) = explicit {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = std::env::var_os("LARK_ALERT_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    let home =
        std::env::var_os("HOME").ok_or_else(|| "HOME is not set; pass --config".to_string())?;
    Ok(PathBuf::from(home).join(".config/lark-alert/config.toml"))
}

#[tokio::main]
async fn main() {
    if let Err(message) = run().await {
        eprintln!("lark-alertd: {message}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let path = config_path()?;
    let loaded = Config::load(&path).map_err(|error| error.to_string())?;
    if loaded.config.webhook_url.trim().is_empty() {
        return Err("config: webhook_url is required for the daemon".to_string());
    }

    let server = service::start(loaded)
        .await
        .map_err(|error| error.to_string())?;
    println!("lark-alertd listening on http://{}", server.addr());

    wait_for_shutdown().await;
    server.shutdown().await;
    println!("lark-alertd stopped");
    Ok(())
}

#[cfg(unix)]
async fn wait_for_shutdown() {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = match signal(SignalKind::terminate()) {
        Ok(signal) => signal,
        Err(_) => {
            let _ = tokio::signal::ctrl_c().await;
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

#[cfg(not(unix))]
async fn wait_for_shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}
