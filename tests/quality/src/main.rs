//! Exercise the real service on a disposable, isolated database.
mod adoption;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::blocking::Client;
use rmcp::{ServiceExt, model::CallToolRequestParams, transport::TokioChildProcess};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        // Drain requests and allow instrumented processes to flush their profiles.
        if self.0.try_wait().is_ok_and(|status| status.is_none())
            && Command::new("/bin/kill")
                .arg("-TERM")
                .arg(self.0.id().to_string())
                .status()
                .is_ok_and(|r| r.success())
        {
            for _ in 0..250 {
                if self.0.try_wait().is_ok_and(|status| status.is_some()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn binary(name: &str) -> std::path::PathBuf {
    env::var_os("MAANA_BIN_DIR")
        .map(Into::into)
        .unwrap_or_else(|| Path::new("target/debug").to_owned())
        .join(name)
}

fn invite(handle: &str) -> Result<Vec<u8>> {
    let output = Command::new(binary("maana-server"))
        .env("DATABASE_URL", env::var("MAANA_QUALITY_DATABASE_URL")?)
        .args(["user", "invite", "--handle", handle])
        .output()?;
    ensure!(output.status.success(), "invitation failed");
    Ok(output.stdout)
}

struct Service {
    http: Client,
    url: String,
    token: String,
}

impl Service {
    fn append(&self, native: &str, start: usize, text: &[u8]) -> Result<String> {
        let header = serde_json::to_vec(
            &json!({"provider":"codex","native_id":native,"repo":"org/quality","version":1,"offset":start.to_string()}),
        )?;
        let mut bytes = u32::try_from(header.len())?.to_be_bytes().to_vec();
        bytes.extend(header);
        bytes.extend(text);
        let reply: Value = self
            .http
            .post(format!("{}/v1/sync/append", self.url))
            .bearer_auth(&self.token)
            .header("Content-Type", "application/octet-stream")
            .body(bytes)
            .send()?
            .error_for_status()?
            .json()?;
        Ok(reply["id"]
            .as_str()
            .context("missing session id")?
            .to_owned())
    }
    fn matches(&self, op: &str, query: &str, author: &str) -> Result<Vec<String>> {
        let reply: Value = self
            .http
            .post(format!("{}/v1/{op}", self.url))
            .bearer_auth(&self.token)
            .json(&json!({"query":query,"author":author,"limit":10}))
            .send()?
            .error_for_status()?
            .json()?;
        ensure!(
            reply["complete"] == true,
            "unexpected partial response for {query}"
        );
        let mut ids = Vec::new();
        for row in reply["items"].as_array().context("missing items")? {
            if op == "search" {
                ensure!(row["role"] == "assistant", "incorrect role");
            }
            ensure!(
                row["author"] == author && row["repo"] == "org/quality",
                "wrong attribution"
            );
            let id = row["id"].as_str().context("missing id")?.to_owned();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn sdk(home: &Path, session: &str, expected: &[u8]) -> Result<()> {
    let mut cmd = tokio::process::Command::new(binary("maana"));
    cmd.arg("mcp")
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
        .env("HOME", home)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut client = ().serve(TokioChildProcess::new(cmd)?).await?;
        let tools = client.list_all_tools().await?;
        ensure!(tools.len() == 4, "wrong number of tools");
        for name in [
            "maana_list_sessions",
            "maana_search",
            "maana_grep",
            "maana_read",
        ] {
            ensure!(tools.iter().any(|tool| tool.name == name), "missing {name}");
        }
        let mut bytes = Vec::new();
        let mut args = json!({"id":session,"length":23});
        loop {
            let call = CallToolRequestParams::new("maana_read")
                .with_arguments(args.as_object().context("arguments")?.clone());
            let reply = client.call_tool(call).await?;
            ensure!(reply.is_error == Some(false), "read failed");
            let raw = &reply
                .content
                .first()
                .and_then(|item| item.as_text())
                .context("non-text payload")?
                .text;
            let page: Value = serde_json::from_str(raw)?;
            bytes.extend(STANDARD.decode(page["content"].as_str().context("empty page")?)?);
            if page["complete"] == true {
                break;
            }
            ensure!(bytes.len() <= expected.len(), "excess bytes");
            args = json!({"id":session,"cursor":page["next_cursor"]});
        }
        ensure!(bytes == expected, "lost bytes");
        ensure!(
            client
                .call_tool(CallToolRequestParams::new("maana_delete"))
                .await
                .is_err(),
            "write tool available"
        );
        client.close().await?;
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    Ok(())
}

fn main() -> Result<()> {
    ensure!(
        env::var("MAANA_QUALITY_DATABASE_URL").is_ok(),
        "set MAANA_QUALITY_DATABASE_URL for a disposable database"
    );
    let db = env::var("MAANA_QUALITY_DATABASE_URL")?;
    let mut server = Server(
        Command::new(binary("maana-server"))
            .env("DATABASE_URL", &db)
            .env("MAANA_BIND", "127.0.0.1:0")
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let mut stderr = BufReader::new(server.0.stderr.take().context("server pipe")?);
    let mut line = String::new();
    stderr.read_line(&mut line)?;
    let address = line
        .trim()
        .strip_prefix("Maana listening on ")
        .context("server initialization failed")?;
    let url = format!("http://{address}");
    let author = format!(
        "quality{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    );
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;
    let key = String::from_utf8(invite(&author)?)?;
    let device: Value = http
        .post(format!("{url}/v1/devices"))
        .json(&json!({"invitation":key.trim()}))
        .send()?
        .error_for_status()?
        .json()?;
    let svc = Service {
        http,
        url,
        token: device["token"].as_str().context("token missing")?.into(),
    };
    if env::args().nth(1).as_deref() == Some("soak") {
        return soak(&svc, &author);
    }
    if env::args().nth(1).as_deref() == Some("adoption") {
        return adoption::run(&svc, &author);
    }
    let mut cases = Vec::new();
    for row in include_str!("../cases.tsv")
        .lines()
        .filter(|s| !s.starts_with('#'))
    {
        let fields: Vec<_> = row.split('|').collect();
        let [partition, marker, record, a, b, c] = fields[..] else {
            anyhow::bail!("bad fixture")
        };
        let text = format!(
            "{}\n",
            json!({"role":"assistant","content":format!("{marker} {record}")})
        );
        let split = text.find(marker).context("marker missing")? + 2;
        let id = svc.append(marker, 0, &text.as_bytes()[..split])?;
        ensure!(svc.append(marker, split, &text.as_bytes()[split..])? == id);
        cases.push((partition, id, marker, [a, b, c], text));
    }
    let dead = svc.append("withdrawn", 0, b"withdrawnmarker\n")?;
    svc.http
        .delete(format!("{}/v1/sessions/{dead}", svc.url))
        .bearer_auth(&svc.token)
        .send()?
        .error_for_status()?;
    for op in ["search", "grep"] {
        for absent in [
            "withdrawnmarker",
            "privatemarker",
            "missinganswer",
            "unseenquery",
        ] {
            ensure!(
                svc.matches(op, absent, &author)?.is_empty(),
                "unexpected hit"
            );
        }
    }
    for split in ["tune", "test"] {
        let (mut n, mut recall, mut rr, mut literals) = (0u32, 0f64, 0f64, 0u32);
        for (_, id, marker, queries, _) in cases.iter().filter(|row| row.0 == split) {
            ensure!(
                svc.matches("grep", marker, &author)? == [id.clone()],
                "literal lost: {marker}"
            );
            literals += 1;
            for query in queries {
                let ids = svc.matches("search", query, &author)?;
                ensure!(
                    ids.iter().all(|hit| cases.iter().any(|row| row.1 == *hit)),
                    "unexpected session"
                );
                n += 1;
                if let Some(rank) = ids.iter().take(10).position(|hit| hit == id) {
                    recall += 1.;
                    rr += 1. / (rank + 1) as f64;
                }
            }
        }
        recall /= f64::from(n);
        rr /= f64::from(n);
        println!(
            "{split}: {n} questions, Recall@10 {recall:.3}, MRR@10 {rr:.3}, {literals} literals"
        );
        ensure!(
            recall >= 0.90 && rr >= 0.70 && (split != "test" || n >= 50),
            "ranking regression"
        );
    }
    let mut payload: Vec<u8> = (0..=255).cycle().take(100 * 1024).collect();
    payload[0] = 255;
    let large = svc.append("binary", 0, &payload)?;
    let home = tempfile::tempdir()?;
    let physical = home.path().canonicalize()?;
    let mut child = Command::new(binary("maana"))
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
        .env("HOME", &physical)
        .args([
            "init",
            "--server",
            &svc.url,
            "--mode",
            "read",
            "--non-interactive",
            "--token-stdin",
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .context("stdin missing")?
        .write_all(&invite(&author)?)?;
    ensure!(child.wait()?.success(), "read-only enrollment failed");
    let (_, id, _, _, text) = cases.first().context("empty fixture")?;
    sdk(&physical, id, text.as_bytes())?;
    cli(&physical, &large, &author, &payload)?;
    ensure!(
        Command::new("tests/quality/mcp")
            .env("HOME", &physical)
            .env("MAANA_BIN", binary("maana"))
            .env_remove("MAANA_HOME")
            .status()?
            .success()
    );
    println!("SDK verified four tools, byte-exact pagination and write rejection");
    measure(&svc, &author, &large, &payload)?;
    Ok(())
}

fn measure(svc: &Service, author: &str, session: &str, expected: &[u8]) -> Result<()> {
    for threads in [1, 20] {
        for operation in ["sessions/read", "search"] {
            let body = if operation == "search" {
                json!({"query":"edge gateway","author":author})
            } else {
                json!({"id":session,"length":expected.len()})
            };
            let sample = || -> Result<Duration> {
                let start = std::time::Instant::now();
                let result: Value = svc
                    .http
                    .post(format!("{}/v1/{operation}", svc.url))
                    .bearer_auth(&svc.token)
                    .json(&body)
                    .send()?
                    .error_for_status()?
                    .json()?;
                if operation == "search" {
                    ensure!(
                        result["items"]
                            .as_array()
                            .is_some_and(|items| items.len() == 1)
                    );
                } else {
                    ensure!(
                        STANDARD.decode(result["content"].as_str().context("missing content")?)?
                            == expected
                    );
                }
                Ok(start.elapsed())
            };
            sample()?;
            let mut timings = std::thread::scope(|scope| -> Result<Vec<Duration>> {
                let workers: Vec<_> = (0..threads)
                    .map(|_| {
                        scope.spawn(|| {
                            (0..40 / threads)
                                .map(|_| sample())
                                .collect::<Result<Vec<_>>>()
                        })
                    })
                    .collect();
                let mut timings = Vec::new();
                for worker in workers {
                    timings.extend(
                        worker
                            .join()
                            .map_err(|_| anyhow::anyhow!("benchmark worker panicked"))??,
                    );
                }
                Ok(timings)
            })?;
            timings.sort_unstable();
            println!(
                "{operation} local HTTP warm samples=40 concurrency={threads} p95={:?}",
                timings[37]
            );
        }
    }
    Ok(())
}

fn cli(home: &Path, id: &str, author: &str, expected: &[u8]) -> Result<()> {
    let run = |args: &[&str]| {
        Command::new(binary("maana"))
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
            .env("HOME", home)
            .args(args)
            .output()
    };
    let raw = run(&["read", id])?;
    ensure!(
        raw.status.success() && raw.stdout == expected,
        "raw stream mismatch"
    );
    let range = run(&["read", id, "--start", "39", "--length", "17"])?;
    ensure!(
        range.status.success() && range.stdout == expected[39..56],
        "range mismatch"
    );
    for args in [
        vec!["search", "edge gateway", "--author", author, "--json"],
        vec!["grep", "INC-661", "--author", author, "--json"],
        vec!["sessions", "--limit", "1", "--json"],
        vec!["read", id, "--json"],
    ] {
        let out = run(&args)?;
        let result: Value = serde_json::from_slice(&out.stdout)?;
        ensure!(
            out.status.success() && result["ok"] == true && result["data"].is_object(),
            "invalid CLI output for {}",
            args[0]
        );
    }
    for args in [
        vec!["search", " ", "--json"],
        vec!["grep", "abc", "--limit", "51", "--json"],
        vec!["sessions", "--from", "yesterday", "--json"],
        vec!["read", id, "--length", "131073", "--json"],
        vec!["read", id, "--revision", "x", "--json"],
    ] {
        let out = run(&args)?;
        let result: Value = serde_json::from_slice(&out.stdout)?;
        ensure!(
            out.status.code() == Some(2) && result["ok"] == false,
            "invalid argument accepted for {}",
            args[0]
        );
    }
    Ok(())
}

fn soak(service: &Service, author: &str) -> Result<()> {
    let seconds = env::args()
        .nth(2)
        .unwrap_or_else(|| "7200".into())
        .parse::<u64>()?;
    ensure!((1..=86400).contains(&seconds), "invalid duration");
    let start = std::time::Instant::now();
    let mut round = 0u64;
    let mut offset = 0usize;
    let mut session = None;
    while start.elapsed() < Duration::from_secs(seconds) {
        let marker = format!("trial{round:010}");
        let record = format!("{{\"role\":\"assistant\",\"text\":\"{marker}\"}}\n");
        let id = service.append("continuous", offset, record.as_bytes())?;
        ensure!(
            session.get_or_insert_with(|| id.clone()) == &id,
            "session fork"
        );
        ensure!(
            service.append("continuous", offset, record.as_bytes())? == id,
            "retry changed identity"
        );
        offset += record.len();
        for operation in ["search", "grep"] {
            ensure!(
                service.matches(operation, &marker, author)? == [id.clone()],
                "missing or duplicated record"
            );
        }
        round += 1;
        std::thread::sleep(Duration::from_secs(1));
    }
    let id = session.context("empty soak")?;
    service
        .http
        .delete(format!("{}/v1/sessions/{id}", service.url))
        .bearer_auth(&service.token)
        .send()?
        .error_for_status()?;
    ensure!(
        service
            .matches("search", "trial0000000000", author)?
            .is_empty(),
        "withdrawal failed"
    );
    println!(
        "{round} append, retry, search and grep cycles in {:?}",
        start.elapsed()
    );
    Ok(())
}
