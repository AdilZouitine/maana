//! Synthetic subprocess peer. Never installed or linked into product binaries.
use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

fn serve() -> Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?).context("invalid request")?;
        let Some(id) = request.get("id") else {
            continue;
        };
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": params["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "probe", "version": "0"}
            }),
            Some("tools/list") => json!({
                "tools": [{"name": "ping", "inputSchema": {"type": "object"}}]
            }),
            Some("tools/call") => {
                let valid = params["name"] == "ping";
                json!({
                    "isError": !valid,
                    "content": [{"type": "text", "text": if valid {"pong"} else {"unknown"}}]
                })
            }
            _ => bail!("unexpected request"),
        };
        let reply = json!({"jsonrpc":"2.0", "id":id, "result":result});
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}

fn count(actions: &str) -> Result<()> {
    let mut value = 0usize;
    let mut out = io::stdout().lock();
    for command in actions.bytes() {
        match command {
            b'+' => value += 1,
            b'-' => value = value.saturating_sub(1),
            b'0' => value = 0,
            _ => bail!("unknown counter command"),
        }
        writeln!(out, "{value}")?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("tty") => {
            let mode = if io::stdin().is_terminal() {
                "interactive"
            } else {
                "batch"
            };
            writeln!(io::stdout(), "{mode}")?;
            Ok(())
        }
        Some("counter") => count(&args.next().context("missing commands")?),
        Some("mcp") => serve(),
        _ => bail!("unknown probe"),
    }
}
