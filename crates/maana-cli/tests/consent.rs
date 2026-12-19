use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const RECORD: &[u8] = b"{\"sessionId\":\"allowed\",\"repo\":\"team/demo\"}\n";

fn record_requests(listener: TcpListener) -> Result<()> {
    listener.set_nonblocking(true)?;
    let limit = Duration::from_secs(5);
    for route in [
        "devices",
        "health",
        "me",
        "sessions/list",
        "sync/inspect",
        "sync/append",
        "sessions/sid",
    ] {
        let start = Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && start.elapsed() < limit => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => return Err(e.into()),
            }
        };
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(limit))?;
        let mut input = BufReader::new(&socket);
        let mut request = String::new();
        input.read_line(&mut request)?;
        let verb = match route {
            "health" | "me" => "GET",
            "sessions/sid" => "DELETE",
            _ => "POST",
        };
        ensure!(
            request.trim() == format!("{verb} /v1/{route} HTTP/1.1"),
            "unexpected request {request}"
        );
        let mut size = 0;
        let mut bearer = false;
        loop {
            let mut field = String::new();
            ensure!(input.read_line(&mut field)? > 0, "incomplete request");
            let field = field.trim().to_ascii_lowercase();
            if field.is_empty() {
                break;
            }
            if let Some(len) = field.strip_prefix("content-length: ") {
                size = len.parse::<usize>()?;
            }
            if field.starts_with("authorization:") {
                ensure!(field == "authorization: bearer dummy", "wrong device");
                bearer = true;
            }
        }
        ensure!(
            bearer == (route != "devices"),
            "wrong credentials for {route}"
        );
        ensure!(size < 16384, "unexpected body size");
        let mut body = vec![0; size];
        input.read_exact(&mut body)?;
        let reply = match route {
            "devices" => {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body)?,
                    json!({"invitation":"invite"})
                );
                json!({"device":"first","token":"dummy","handle":"sam"})
            }
            "health" => json!({"version":1}),
            "me" => json!({"device":"first","handle":"sam"}),
            "sessions/list" => json!({"items":[],"complete":true}),
            "sync/inspect" => {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body)?["native_id"],
                    "allowed"
                );
                json!({"status":"ABSENT","end":"0"})
            }
            "sync/append" => {
                let n = u32::from_be_bytes(body[..4].try_into()?) as usize;
                assert_eq!(&body[4 + n..], RECORD);
                json!({"status":"COMMITTED","end":RECORD.len().to_string(),"id":"sid"})
            }
            _ => json!({"removed":true}),
        }
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
            reply.len()
        );
        socket.write_all(response.as_bytes())?;
    }
    Ok(())
}

#[test]
fn only_selected_sessions_reach_the_server_and_deletion_requires_apply() -> Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let source = root.join("sessions");
    std::fs::create_dir(&source)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = std::thread::spawn(|| record_requests(listener));
    let run = |args: &[&str]| -> Result<Value> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_maana"))
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
            .env("HOME", &root)
            .env("MAANA_CURSOR_ROOT", &source)
            .arg("--json")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .context("missing input")?
            .write_all(if args[0] == "init" {
                b"invite\n"
            } else {
                b"yes\n"
            })?;
        let start = Instant::now();
        while child.try_wait()?.is_none() {
            if start.elapsed() > Duration::from_secs(5) {
                child.kill()?;
                child.wait()?;
                anyhow::bail!("command timed out: {args:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let result = child.wait_with_output()?;
        let reply: Value = serde_json::from_slice(&result.stdout)?;
        ensure!(
            result.status.success() && reply["ok"] == true,
            "{args:?} failed {reply}"
        );
        Ok(reply["data"].clone())
    };
    let init = run(&[
        "init",
        "--server",
        &url,
        "--token-stdin",
        "--mode",
        "share",
        "--source",
        "cursor",
        "--repo",
        "team/demo",
        "--agent",
        "codex",
        "--agent",
        "codex",
        "--apply",
    ])?;
    assert_eq!(
        init["integrations"]
            .as_array()
            .context("missing edits")?
            .len(),
        1
    );
    assert_eq!(init["mcp"]["tested"], true);
    assert_eq!(init["next"], "Run maana sync or maana daemon --foreground");
    assert_eq!(run(&["status"])?["agents"], json!(["codex"]));
    assert_eq!(run(&["off"])?["paused"], true);
    std::fs::write(
        source.join("private.jsonl"),
        br#"{"sessionId":"private","repo":"team/demo"}"#,
    )?;
    assert_eq!(run(&["sync"])?["uploaded"], 0);
    assert!(run(&["status"])?["last_sync"].is_null());
    assert_eq!(run(&["on"])?["enabled"], true);
    std::fs::write(
        source.join("excluded.jsonl"),
        br#"{"sessionId":"excluded","repo":"team/demo"}"#,
    )?;
    assert_eq!(
        run(&["exclude", "cursor:excluded"])?["excluded"],
        "cursor:excluded"
    );
    std::fs::write(source.join("allowed.jsonl"), RECORD)?;
    let preview = run(&["sync", "--dry-run"])?;
    assert_eq!(preview["eligible"], 1);
    assert_eq!(preview["excluded"], 2);
    assert_eq!(preview["uploaded"], 0);
    assert!(run(&["status"])?["last_sync"].is_null());
    let sent = run(&["sync"])?;
    assert_eq!(sent["uploaded"], RECORD.len());
    assert_eq!(sent["sessions"][0]["id"], "sid");
    assert!(run(&["status"])?["last_sync"].is_number());
    for flag in ["--dry-run", "--non-interactive"] {
        assert_eq!(run(&["delete", "sid", flag])?["deleted"], false);
    }
    assert_eq!(run(&["delete", "sid", "--apply"])?["removed"], true);
    server
        .join()
        .map_err(|_| anyhow::anyhow!("recorder panicked"))??;
    assert_eq!(run(&["sync", "--dry-run"])?["eligible"], 0);
    Ok(())
}
