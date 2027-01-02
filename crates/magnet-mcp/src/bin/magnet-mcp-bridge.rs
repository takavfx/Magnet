//! Stdio to local Streamable HTTP bridge. Magnet must be running with MCP enabled.
use magnet_core::paths::CorePaths;
use magnet_mcp::{PORT, PORT_FILE, TOKEN_FILE, endpoint};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::time::Duration;

fn main() {
    if let Err(error) = run() {
        eprintln!("Magnet MCP bridge: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let token_file = match std::env::var_os("MAGNET_MCP_TOKEN_FILE") {
        Some(path) => std::path::PathBuf::from(path),
        None => CorePaths::resolve_default()?.data_dir.join(TOKEN_FILE),
    };
    let token_override = std::env::var("MAGNET_MCP_TOKEN").ok();
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    let mut version: Option<String> = None;
    let mut session: Option<String> = None;
    let mut connection: Option<(u16, String)> = None;
    for line in stdin.lock().lines() {
        let line = line?;
        let request: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = request.get("id").cloned();
        let result = (|| -> Result<Option<String>, Box<dyn std::error::Error>> {
            let token = match &token_override {
                Some(token) => token.clone(),
                None => std::fs::read_to_string(&token_file)
                    .map_err(|_| "Start Magnet and enable MCP first")?,
            };
            let port_text = match std::env::var("MAGNET_MCP_PORT") {
                Ok(value) => Some(value),
                Err(std::env::VarError::NotPresent) => {
                    match std::fs::read_to_string(token_file.with_file_name(PORT_FILE)) {
                        Ok(value) => Some(value),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) => return Err(e.into()),
            };
            let port = match port_text {
                Some(value) => value.trim().parse::<u16>().ok().filter(|p| *p != 0)
                    .ok_or("MCP port must be between 1 and 65535")?,
                None => PORT,
            };
            if connection.as_ref().is_none_or(|(p, t)| *p != port || t != token.trim()) {
                version = None;
                session = None;
                connection = Some((port, token.trim().to_string()));
            }
            let mut post = client
                .post(endpoint(port))
                .bearer_auth(token.trim())
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream")
                .body(line);
            if let Some(v) = &version {
                post = post.header("MCP-Protocol-Version", v);
            }
            if let Some(s) = &session {
                post = post.header("Mcp-Session-Id", s);
            }
            let response = post.send()?.error_for_status()?;
            if let Some(s) = response
                .headers()
                .get("Mcp-Session-Id")
                .and_then(|v| v.to_str().ok())
            {
                session = Some(s.to_owned());
            }
            if id.is_none() || response.status() == reqwest::StatusCode::ACCEPTED {
                return Ok(None);
            }
            let is_sse = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("text/event-stream"));
            let body = if is_sse {
                let mut reader = io::BufReader::new(response);
                let mut line = String::new();
                let mut data = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line)? == 0 {
                        return Err("Incomplete SSE response".into());
                    }
                    if let Some(part) = line.strip_prefix("data:") {
                        if !data.is_empty() {
                            data.push('\n');
                        }
                        data.push_str(part.trim_start().trim_end());
                    } else if line.trim().is_empty() && !data.is_empty() {
                        let message: Value = serde_json::from_str(&data)?;
                        if message.get("id") == id.as_ref() {
                            break data;
                        }
                        data.clear();
                    }
                }
            } else {
                response.text()?
            };
            if request.get("method").and_then(Value::as_str) == Some("initialize") {
                let message: Value = serde_json::from_str(&body)?;
                version = message
                    .pointer("/result/protocolVersion")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            Ok(Some(body))
        })();
        match result {
            Ok(Some(body)) => {
                writeln!(stdout, "{body}")?;
                stdout.flush()?;
            }
            Ok(None) => (),
            Err(error) => {
                if let Some(id) = id {
                    let message = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":format!("Magnet connection failed: {error}")}});
                    writeln!(stdout, "{message}")?;
                    stdout.flush()?;
                }
            }
        }
    }
    Ok(())
}
