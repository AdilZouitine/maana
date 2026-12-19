use reqwest::Client;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::Duration,
};
use uuid::Uuid;

type Test<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
// A failed mutation may leave malformed data behind. Keep each case independent,
// including tests that reindex all sessions or deliberately corrupt storage.
async fn isolated<F>(case: impl FnOnce(String) -> F) -> Test<()>
where
    F: Future<Output = Test<()>> + Send + 'static,
{
    let base = std::env::var("MAANA_TEST_DATABASE_URL")?;
    let db = sqlx::PgPool::connect(&base).await?;
    let name = format!("case_{}", Uuid::new_v4().simple());
    let mut url = url::Url::parse(&base)?;
    url.set_path(&name);
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&db)
        .await?;
    let task = case(url.into());
    let result = tokio::spawn(task).await;
    sqlx::query(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .execute(&db)
        .await?;
    result??;
    Ok(())
}

const BIN: &str = env!("CARGO_BIN_EXE_maana-server");
struct Server(Child, String);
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

fn cmd(url: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("DATABASE_URL", url)
        .env("MAANA_BIND", "127.0.0.1:0");
    cmd
}
fn admin(url: &str, args: &[&str]) -> Test<String> {
    let output = cmd(url, args).output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}
fn server(url: &str) -> Test<Server> {
    let child = cmd(url, &["serve"]).stderr(Stdio::piped()).spawn()?;
    let mut s = Server(child, String::new());
    let mut line = String::new();
    BufReader::new(s.0.stderr.take().ok_or("missing stderr")?).read_line(&mut line)?;
    s.1 = format!(
        "http://{}/v1",
        line.trim()
            .strip_prefix("Maana listening on ")
            .ok_or(line.clone())?
    );
    Ok(s)
}
fn client() -> Test<Client> {
    Ok(Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(8))
        .build()?)
}
fn block(start: u64, bytes: &[u8]) -> Vec<u8> {
    let header=json!({"version":1,"offset":start.to_string(),"provider":"codex","native_id":"abc","repo":"org/team"}).to_string();
    [
        &(header.len() as u32).to_be_bytes()[..],
        header.as_bytes(),
        bytes,
    ]
    .concat()
}
fn invite(url: &str, user: &str) -> Test<String> {
    admin(url, &["user", "invite", "--handle", user])
}
async fn exchange(s: &Server, key: &str) -> Test<Value> {
    Ok(client()?
        .post(format!("{}/devices", s.1))
        .json(&json!({"invitation":key}))
        .send()
        .await?
        .json()
        .await?)
}
async fn append(s: &Server, token: &str, start: u64, bytes: &[u8]) -> Test<Value> {
    Ok(client()?
        .post(format!("{}/sync/append", s.1))
        .bearer_auth(token)
        .header("content-type", "application/octet-stream")
        .body(block(start, bytes))
        .send()
        .await?
        .json()
        .await?)
}
async fn post(s: &Server, token: &str, path: &str, data: Value) -> Test<Value> {
    Ok(client()?
        .post(format!("{}/{path}", s.1))
        .bearer_auth(token)
        .json(&data)
        .send()
        .await?
        .json()
        .await?)
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn concurrent_mutations_and_retries() -> Test<()> {
    isolated(check_concurrent_mutations_and_retries).await
}

async fn check_concurrent_mutations_and_retries(url: String) -> Test<()> {
    let user = format!("test{}", Uuid::new_v4().simple());
    let s = server(&url)?;
    let key = invite(&url, &user)?;
    let (a, b) = tokio::join!(exchange(&s, &key), exchange(&s, &key));
    let (a, b) = (a?, b?);
    assert_ne!(a["token"].is_string(), b["token"].is_string());
    let token = a["token"]
        .as_str()
        .or_else(|| b["token"].as_str())
        .ok_or("missing device")?;
    let other = exchange(&s, &invite(&url, &user)?).await?;
    let second = other["token"].as_str().ok_or("device 2")?;
    assert_eq!(append(&s, token, 2, b"abc").await?["code"], "GAP");
    let (a, b) = tokio::join!(
        append(&s, token, 0, b"abcd"),
        append(&s, second, 0, b"abcd")
    );
    let (a, b) = (a?, b?);
    assert_ne!(a["status"], b["status"]);
    assert_eq!(a["id"], b["id"]);
    let id = a["id"].as_str().ok_or("no session")?;
    let mut crashed = s;
    crashed.0.kill()?;
    drop(crashed);
    let s = server(&url)?;
    let ready: Value = client()?
        .get(format!("{}/health", s.1))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(ready, json!({"version":1,"ready":true}));
    let me: Value = client()?
        .get(format!("{}/me", s.1))
        .bearer_auth(second)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(me["handle"], user);
    assert_eq!(me["device"], other["device"]);
    let list = post(&s, second, "sessions/list", json!({})).await?;
    assert_eq!(list["items"][0]["id"], id);
    assert_eq!(list["items"][0]["size"], "4");
    assert_eq!(append(&s, second, 2, b"cdef").await?["end"], "6");
    // The upper bound falls inside the second chunk, not on a chunk boundary.
    let partial = post(
        &s,
        token,
        "sessions/read",
        json!({"id":id,"start":"3","length":2}),
    )
    .await?;
    assert_eq!(partial["content"], "ZGU=");
    assert_eq!(partial["end"], "5");
    assert_eq!(
        append(&s, token, 0, b"abcd").await?["status"],
        "ALREADY_COMMITTED"
    );
    assert_eq!(append(&s, token, 3, b"X").await?["code"], "CONFLICT");
    let page = post(&s, token, "sessions/read", json!({"id":id,"length":3})).await?;
    assert_eq!(page["content"], "YWJj");
    let stranger = format!("other{}", Uuid::new_v4().simple());
    let guest = exchange(&s, &invite(&url, &stranger)?).await?;
    let viewer = guest["token"].as_str().ok_or("guest access")?;
    let denied = client()?
        .delete(format!("{}/sessions/{id}", s.1))
        .bearer_auth(viewer)
        .send()
        .await?;
    assert_eq!(denied.status(), 403);
    assert_eq!(
        post(&s, viewer, "sessions/read", json!({"id":id,"length":0})).await?["code"],
        "INVALID_RANGE"
    );
    assert_eq!(
        post(
            &s,
            viewer,
            "sessions/read",
            json!({"id":id,"cursor":"forged"})
        )
        .await?["code"],
        "INVALID_CURSOR"
    );
    assert_eq!(
        post(&s, viewer, "grep", json!({"query":"[","regex":true})).await?["code"],
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        append(&s, token, u64::MAX, b"x").await?["code"],
        "INVALID_ARGUMENT"
    );
    assert_eq!(append(&s, token, 0, b"").await?["code"], "INVALID_ARGUMENT");
    let inspect = json!({"provider":"codex","native_id":"abc","repo":"org/team"});
    assert_eq!(
        post(&s, viewer, "sync/inspect", inspect.clone()).await?["status"],
        "ABSENT"
    );
    assert_eq!(post(&s, token, "sync/inspect", inspect).await?["end"], "6");
    let bad = post(
        &s,
        token,
        "sessions/list",
        json!({"uid":"private-synthetic-field"}),
    )
    .await?;
    assert_eq!(bad["code"], "INVALID_ARGUMENT");
    assert!(!bad.to_string().contains("private-synthetic-field"));
    admin(&url, &["user", "delete", &stranger, "--yes"])?;
    assert_eq!(
        post(&s, token, "grep", json!({"author":user,"query":"de"})).await?["items"][0]["start"],
        "3"
    );
    let next = json!({"id":id,"cursor":page["next_cursor"]});
    append(&s, token, 6, b"\n").await?;
    let last = post(&s, token, "sessions/read", next.clone()).await?;
    assert_eq!(last["content"], "ZGVm");
    assert_eq!(last["complete"], true);
    admin(&url, &["reindex"])?;
    let query = json!({"author":user,"query":"abcdef"});
    assert_eq!(
        post(&s, token, "search", query.clone()).await?["items"][0]["id"],
        id
    );
    let client = client()?;
    let remove = client
        .delete(format!("{}/sessions/{id}", s.1))
        .bearer_auth(token);
    let (removed, race) = tokio::join!(remove.send(), append(&s, second, 7, b"after"));
    assert!(removed?.status().is_success());
    let result = race?;
    assert!(result["code"] == "DELETED" || result["status"] == "COMMITTED");
    assert_eq!(append(&s, second, 0, b"abc").await?["code"], "DELETED");
    assert_eq!(
        post(&s, token, "sessions/read", next).await?["code"],
        "NOT_FOUND"
    );
    assert_eq!(post(&s, token, "search", query).await?["items"], json!([]));
    admin(
        &url,
        &[
            "device",
            "revoke",
            other["device"].as_str().ok_or("device")?,
        ],
    )?;
    assert_eq!(append(&s, second, 0, b"abc").await?["code"], "UNAUTHORIZED");
    let stale = invite(&url, &user)?;
    admin(&url, &["user", "delete", &user, "--dry-run"])?;
    assert_eq!(append(&s, token, 0, b"abc").await?["code"], "DELETED");
    admin(&url, &["user", "delete", &user, "--yes"])?;
    let _new = invite(&url, &user)?;
    assert_eq!(append(&s, token, 0, b"abc").await?["code"], "UNAUTHORIZED");
    assert_eq!(exchange(&s, &stale).await?["code"], "UNAUTHORIZED");
    admin(&url, &["user", "delete", &user, "--yes"])?;
    Ok(())
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL, CREATEDB and pg_dump/pg_restore"]
async fn backup_replays_withdrawals_before_admission() -> Test<()> {
    let base = std::env::var("MAANA_TEST_DATABASE_URL")?;
    let mut source = url::Url::parse(&base)?;
    let mut restored = source.clone();
    let db = sqlx::PgPool::connect(&base).await?;
    let name = format!("restore_{}", Uuid::new_v4().simple());
    let original = format!("{name}_primary");
    for n in [&name, &original] {
        sqlx::query(&format!("CREATE DATABASE {n}"))
            .execute(&db)
            .await?;
    }
    source.set_path(&original);
    restored.set_path(&name);
    let source = source.as_str();
    let restored = restored.as_str();
    let tmp = std::env::temp_dir().join(&name);
    let path = tmp.to_str().ok_or("temporary path")?;
    let journal = tmp.join("withdrawals");
    let file = journal.to_str().ok_or("withdrawal file")?;
    let s = server(source)?;
    let mut devices = Vec::new();
    for user in ["removed", "purged", "retained"] {
        let device = exchange(&s, &invite(source, user)?).await?;
        let token = device["token"].as_str().ok_or("token")?;
        let id = append(&s, token, 0, b"record\n").await?;
        devices.push((
            token.to_owned(),
            id["id"].as_str().ok_or("session")?.to_owned(),
        ));
    }
    // A nonzero pg_dump exit must not publish the staging directory as a snapshot.
    let failed = tmp.with_extension("failed");
    let tools = tmp.with_extension("tools");
    std::fs::create_dir(&tools)?;
    std::os::unix::fs::symlink("/usr/bin/false", tools.join("pg_dump"))?;
    let error = cmd(source, &["backup", failed.to_str().ok_or("failed path")?])
        .env("PATH", &tools)
        .output()?;
    assert_eq!(error.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&error.stderr).contains("UNAVAILABLE"));
    assert!(!failed.join("snapshot").try_exists()?);
    std::fs::remove_dir(&failed)?;
    std::fs::remove_file(tools.join("pg_dump"))?;
    std::fs::remove_dir(&tools)?;
    admin(source, &["backup", path])?;
    let (token, id) = &devices[0];
    client()?
        .delete(format!("{}/sessions/{id}", s.1))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?;
    drop(s);
    admin(source, &["user", "delete", "purged", "--yes"])?;
    admin(source, &["withdrawals", file])?;
    // A snapshot without a valid matching withdrawal export must remain closed.
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&tmp)?.permissions().mode() & 0o077, 0);
    assert_eq!(std::fs::metadata(&journal)?.permissions().mode() & 0o077, 0);
    let saved = std::fs::read(&journal)?;
    reject_admin(source, &["withdrawals", file], "INVALID_ARGUMENT")?;
    assert_eq!(std::fs::read(&journal)?, saved);
    reject_admin(source, &["backup", path], "INVALID_ARGUMENT")?;
    reject_admin(source, &["restore", path, "--yes"], "INVALID_ARGUMENT")?;
    reject_admin(restored, &["restore", path], "INVALID_ARGUMENT")?;
    let damaged = tmp.join("damaged");
    std::fs::create_dir(&damaged)?;
    std::fs::write(damaged.join("snapshot"), b"invalid archive")?;
    reject_admin(
        restored,
        &["restore", damaged.to_str().ok_or("damaged path")?, "--yes"],
        "UNAVAILABLE",
    )?;
    admin(restored, &["restore", path, "--yes"])?;
    reject_admin(restored, &["recover", file], "INVALID_ARGUMENT")?;
    let forged = tmp.join("other");
    let wrong = forged.to_str().ok_or("other path")?;
    std::fs::write(&forged, b"{invalid")?;
    reject_admin(restored, &["recover", wrong, "--yes"], "INVALID_ARGUMENT")?;
    let mut other: Value = serde_json::from_slice(&saved)?;
    other["lineage"] = json!(Uuid::new_v4().to_string());
    std::fs::write(&forged, serde_json::to_vec(&other)?)?;
    reject_admin(restored, &["recover", wrong, "--yes"], "RECOVERY_REQUIRED")?;
    reject_admin(restored, &["reindex"], "RECOVERY_REQUIRED")?;

    let closed = cmd(restored, &["user", "invite", "--handle", "visitor"]).output()?;
    assert!(String::from_utf8_lossy(&closed.stderr).contains("RECOVERY_REQUIRED"));
    assert!(
        !cmd(restored, &["recover", path, "--yes"])
            .output()?
            .status
            .success()
    );
    admin(restored, &["recover", file, "--yes"])?;
    reject_admin(restored, &["recover", file, "--yes"], "INVALID_ARGUMENT")?;
    let s = server(restored)?;
    let device = exchange(&s, &invite(restored, "removed")?).await?;
    let fresh = device["token"].as_str().ok_or("missing device")?;
    assert_eq!(append(&s, fresh, 0, b"record\n").await?["code"], "DELETED");
    let data = post(&s, fresh, "search", json!({"query":"record"})).await?;
    assert_eq!(data["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(data["items"][0]["id"], devices[2].1);
    for (old, _) in &devices {
        assert_eq!(append(&s, old, 0, b"x").await?["code"], "UNAUTHORIZED");
    }
    drop(s);
    for n in [&name, &original] {
        sqlx::query(&format!("DROP DATABASE {n} WITH (FORCE)"))
            .execute(&db)
            .await?;
    }
    std::fs::remove_dir_all(tmp)?;
    Ok(())
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn rejects_untrusted_frames_without_creating_a_session() -> Test<()> {
    isolated(check_rejects_untrusted_frames_without_creating_a_session).await
}

async fn check_rejects_untrusted_frames_without_creating_a_session(url: String) -> Test<()> {
    let user = format!("invalid{}", Uuid::new_v4().simple());
    let s = server(&url)?;
    let http = client()?;
    let key = invite(&url, &user)?;
    let db = sqlx::PgPool::connect(&url).await?;
    sqlx::query("UPDATE invitations SET expires_at=now()-interval '1 second' WHERE uid=(SELECT uid FROM accounts WHERE handle=$1)").bind(&user).execute(&db).await?;
    assert_eq!(exchange(&s, &key).await?["code"], "UNAUTHORIZED");
    assert_eq!(exchange(&s, "invalid").await?["code"], "UNAUTHORIZED");
    let device = exchange(&s, &invite(&url, &user)?).await?;
    let token = device["token"].as_str().ok_or("missing device")?;
    let key = json!({"provider":"codex","native_id":"abc","repo":"org/team"});
    let request = |body: Vec<u8>| {
        http.post(format!("{}/sync/append", s.1))
            .bearer_auth(token)
            .header("content-type", "application/octet-stream")
            .body(body)
            .send()
    };
    for frame in [
        vec![],
        vec![0, 0, 1],
        vec![0, 0, 0, 8, b'['],
        vec![0, 0, 0, 1, b'%', b'b'],
    ] {
        assert_eq!(request(frame).await?.status(), 422);
    }
    for (field, val) in [
        ("provider", json!("fake")),
        ("native_id", json!(" ")),
        ("repo", json!("a\nb")),
        ("version", json!(2)),
        ("uid", json!(0)),
        ("offset", json!("-1")),
        ("offset", json!("9223372036854775807")),
    ] {
        let mut header = key.clone();
        header["version"] = json!(1);
        header["offset"] = json!("0");
        header[field] = val;
        let bytes = serde_json::to_vec(&header)?;
        let frame = [&(bytes.len() as u32).to_be_bytes()[..], &bytes, b"a"].concat();
        assert_eq!(request(frame).await?.status(), 422, "{field}");
    }
    assert_eq!(request(block(0, &vec![0; 1_048_577])).await?.status(), 413);
    assert_eq!(request(vec![0; 1_100_000]).await?.status(), 413);
    let gap = append(&s, token, 1, b"x").await?;
    assert_eq!(gap["end"], "0");
    assert_eq!(
        post(&s, token, "sync/inspect", key.clone()).await?["status"],
        "ABSENT"
    );
    let data = append(&s, token, 0, b"\xff\0bad").await?;
    let id = data["id"].as_str().ok_or("missing session")?;
    let mut wrong = key.clone();
    wrong["repo"] = json!("org/other");
    assert_eq!(
        post(&s, token, "sync/inspect", wrong).await?["code"],
        "CONFLICT"
    );
    let page = post(&s, token, "sessions/read", json!({"id":id})).await?;
    assert_eq!(page["content"], "/wBiYWQ=");
    // A repeat withdrawal must not collect an unrelated unreferenced repository.
    let db = sqlx::PgPool::connect(&url).await?;
    for expected in [true, false] {
        if !expected {
            sqlx::query("INSERT INTO repositories(canonical_ref) VALUES ('other/project')")
                .execute(&db)
                .await?;
        }
        let result: Value = http
            .delete(format!("{}/sessions/{id}", s.1))
            .bearer_auth(token)
            .send()
            .await?
            .json()
            .await?;
        assert_eq!(result["removed"], expected);
        if !expected {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM repositories WHERE canonical_ref='other/project')",
            )
            .fetch_one(&db)
            .await?;
            assert!(exists);
        }
    }
    assert_eq!(
        post(&s, token, "sync/inspect", key).await?["status"],
        "DELETED"
    );
    admin(&url, &["user", "delete", &user, "--yes"])?;
    Ok(())
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn query_limits_and_cursor_identity() -> Test<()> {
    isolated(check_query_limits_and_cursor_identity).await
}

async fn check_query_limits_and_cursor_identity(url: String) -> Test<()> {
    let user = format!("pages{}", Uuid::new_v4().simple());
    let s = server(&url)?;
    let device = exchange(&s, &invite(&url, &user)?).await?;
    let token = device["token"].as_str().ok_or("missing device")?;
    let bytes = b"{\"role\":\"assistant\",\"content\":\"aaaa\"}\nraw\n";
    let data = append(&s, token, 0, bytes).await?;
    let id = data["id"].as_str().ok_or("missing session")?;
    for (path, payload, code) in [
        ("sessions/list", json!({"limit":0}), "INVALID_ARGUMENT"),
        ("sessions/list", json!({"limit":51}), "INVALID_ARGUMENT"),
        (
            "sessions/list",
            json!({"query":"forbidden"}),
            "INVALID_ARGUMENT",
        ),
        (
            "sessions/list",
            json!({"from":"not-a-date"}),
            "INVALID_ARGUMENT",
        ),
        (
            "sessions/list",
            json!({"author":format!("{user}-missing")}),
            "UNKNOWN_AUTHOR",
        ),
        (
            "search",
            json!({"query":"x","regex":true}),
            "INVALID_ARGUMENT",
        ),
        (
            "search",
            json!({"query":"x".repeat(4097)}),
            "INVALID_ARGUMENT",
        ),
        ("grep", json!({}), "INVALID_ARGUMENT"),
        (
            "grep",
            json!({"query":r"\b","regex":true,"author":user}),
            "INVALID_ARGUMENT",
        ),
        (
            "grep",
            json!({"query":".*","regex":true}),
            "INVALID_ARGUMENT",
        ),
        (
            "sessions/read",
            json!({"id":id,"start":"-1"}),
            "INVALID_ARGUMENT",
        ),
        (
            "sessions/read",
            json!({"id":id,"format":"other"}),
            "INVALID_ARGUMENT",
        ),
        (
            "sessions/read",
            json!({"id":id,"revision":"999"}),
            "INVALID_RANGE",
        ),
        (
            "sessions/read",
            json!({"id":id,"length":131073}),
            "INVALID_RANGE",
        ),
        (
            "sessions/read",
            json!({"id":id,"start":"2","revision":"1"}),
            "INVALID_RANGE",
        ),
        (
            "sessions/read",
            json!({"id":id,"cursor":"a".repeat(8193)}),
            "INVALID_CURSOR",
        ),
    ] {
        assert_eq!(
            post(&s, token, path, payload).await?["code"],
            code,
            "{path}"
        );
    }
    let body = post(
        &s,
        token,
        "sessions/read",
        json!({"id":id,"format":"compact"}),
    )
    .await?;
    assert_eq!(body["content"], "YWFhYQpyYXcK");
    let page = post(&s, token, "sessions/read", json!({"id":id,"length":1})).await?;
    assert_eq!(
        post(
            &s,
            token,
            "sessions/read",
            json!({"id":id,"cursor":page["next_cursor"],"start":"1"})
        )
        .await?["code"],
        "INVALID_CURSOR"
    );
    let empty = post(
        &s,
        token,
        "sessions/read",
        json!({"id":id,"start":bytes.len().to_string()}),
    )
    .await?;
    assert_eq!(empty["content"], "");
    assert_eq!(empty["complete"], true);
    let mut args = json!({"author":user,"query":"aa","limit":1});
    let first = post(&s, token, "grep", args.clone()).await?;
    assert_eq!(first["items"][0]["role"], "assistant");
    let start = first["items"][0]["start"]
        .as_str()
        .ok_or("match")?
        .parse::<usize>()?;
    args["cursor"] = first["next_cursor"].clone();
    for shift in 1..=2 {
        let next = post(&s, token, "grep", args.clone()).await?;
        assert_eq!(next["items"][0]["start"], (start + shift).to_string());
        assert_eq!(next["complete"], shift == 2);
        args["cursor"] = next["next_cursor"].clone();
    }
    args["cursor"] = first["next_cursor"].clone();
    args["query"] = json!("raw");
    assert_eq!(
        post(&s, token, "grep", args.clone()).await?["code"],
        "INVALID_CURSOR"
    );
    let regex = post(
        &s,
        token,
        "grep",
        json!({"author":user,"query":"a{4}","regex":true}),
    )
    .await?;
    assert_eq!(regex["items"][0]["start"], start.to_string());
    append(&s, token, bytes.len() as u64, b"more\n").await?;
    args["query"] = json!("aa");
    assert_eq!(
        post(&s, token, "grep", args).await?["code"],
        "INVALID_CURSOR"
    );
    admin(&url, &["user", "delete", &user, "--yes"])?;
    Ok(())
}

fn reject_admin(url: &str, args: &[&str], code: &str) -> Test<()> {
    let output = cmd(url, args).output()?;
    assert_eq!(
        output.status.code(),
        Some(if code == "INVALID_ARGUMENT" { 2 } else { 4 })
    );
    assert!(
        output.stdout.is_empty(),
        "rejected command printed an invitation or success output"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(code),
        "expected {code}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn invitation_limits_and_purge_consent_protect_existing_access() -> Test<()> {
    isolated(check_invitation_limits_and_purge_consent_protect_existing_access).await
}

async fn check_invitation_limits_and_purge_consent_protect_existing_access(
    url: String,
) -> Test<()> {
    let s = server(&url)?;
    let handle = format!("7_{}.-{}", Uuid::new_v4().simple(), "z".repeat(27));
    assert_eq!(handle.len(), 63);
    for invalid in [
        "",
        "_prefix",
        "ContainsUpper",
        "bad/name",
        "two words",
        &"a".repeat(64),
    ] {
        reject_admin(
            &url,
            &["user", "invite", "--handle", invalid],
            "INVALID_ARGUMENT",
        )?;
    }
    for ttl in ["0", "-1", "1441", "bad"] {
        reject_admin(
            &url,
            &["user", "invite", "--handle", &handle, "--ttl", ttl],
            "INVALID_ARGUMENT",
        )?;
    }
    let purge = ["user", "delete", &handle, "--yes"];
    assert_eq!(admin(&url, &purge)?, "Account absent");
    let ticket = admin(&url, &["user", "invite", "--handle", &handle, "--ttl", "1"])?;
    let spare = admin(
        &url,
        &["user", "invite", "--handle", &handle, "--ttl", "1440"],
    )?;
    assert_ne!(ticket, spare);
    let account = exchange(&s, &ticket).await?;
    assert_eq!(account["handle"], handle);
    let device = account["device"].as_str().ok_or("missing device")?;
    let token = account["token"].as_str().ok_or("missing credential")?;
    assert_eq!(append(&s, token, 0, b"abc").await?["status"], "COMMITTED");
    reject_admin(&url, &["user", "delete", &handle], "INVALID_ARGUMENT")?;
    reject_admin(
        &url,
        &["user", "delete", &handle, "--force"],
        "INVALID_ARGUMENT",
    )?;
    assert_eq!(
        admin(&url, &["user", "delete", &handle, "--dry-run"])?,
        "Dry run: 1 sessions, 3 bytes, 1 devices, 1 invitations"
    );
    assert_eq!(append(&s, token, 3, b"d").await?["end"], "4");
    for _ in 0..2 {
        assert_eq!(
            admin(&url, &["device", "revoke", device])?,
            "Device inactive"
        );
        assert_eq!(append(&s, token, 4, b"x").await?["code"], "UNAUTHORIZED");
    }
    assert_eq!(
        admin(&url, &purge)?,
        "Deleted: 1 sessions, 4 bytes, 0 devices, 1 invitations"
    );
    assert_eq!(admin(&url, &purge)?, "Account absent");
    assert_eq!(exchange(&s, &spare).await?["code"], "UNAUTHORIZED");
    Ok(())
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn corrupt_chunk_sequences_never_return_a_truncated_success() -> Test<()> {
    isolated(check_corrupt_chunk_sequences_never_return_a_truncated_success).await
}

async fn check_corrupt_chunk_sequences_never_return_a_truncated_success(url: String) -> Test<()> {
    let user = format!("gap{}", Uuid::new_v4().simple());
    let server = server(&url)?;
    let account = exchange(&server, &invite(&url, &user)?).await?;
    let token = account["token"].as_str().ok_or("missing device")?;
    let initial = append(&server, token, 0, b"start").await?;
    let id = initial["id"].as_str().ok_or("missing session")?;
    assert_eq!(append(&server, token, 5, b"end").await?["end"], "8");
    let read = || post(&server, token, "sessions/read", json!({"id":id}));
    assert_eq!(read().await?["content"], "c3RhcnRlbmQ=");

    let db = sqlx::PgPool::connect(&url).await?;
    for position in [0_i64, 5] {
        let deleted = sqlx::query("DELETE FROM chunks WHERE sid=$1 AND byte_offset=$2")
            .bind(id)
            .bind(position)
            .execute(&db)
            .await?;
        assert_eq!(deleted.rows_affected(), 1);
        let response = read().await?;
        assert_eq!(response["code"], "UNAVAILABLE");
        assert!(response.get("content").is_none());
        assert_eq!(
            append(&server, token, 0, b"startend").await?["code"],
            "UNAVAILABLE"
        );
    }
    // A corrupt size must fail the scan budget before fetching any chunks.
    sqlx::query("UPDATE activity SET size=134217729 WHERE sid=$1")
        .bind(id)
        .execute(&db)
        .await?;
    let scan = post(
        &server,
        token,
        "grep",
        json!({"query":"start","author":user}),
    )
    .await?;
    assert_eq!(scan["code"], "SCAN_LIMIT");
    admin(&url, &["user", "delete", &user, "--yes"])?;
    Ok(())
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL and CREATEDB"]
async fn incompatible_schema_never_admits_users_or_leaks_database_errors() -> Test<()> {
    isolated(|url| async move {
        let db = sqlx::PgPool::connect(&url).await?;
        // Simulate a database already owned by a different application.
        sqlx::query("CREATE TABLE accounts(owner_note text)")
            .execute(&db)
            .await?;
        sqlx::query("INSERT INTO accounts VALUES ('synthetic-private-marker')")
            .execute(&db)
            .await?;
        reject_admin(&url, &["migrate"], "MIGRATION")?;
        let result = cmd(&url, &["user", "invite", "--handle", "visitor"]).output()?;
        assert_eq!(result.status.code(), Some(4));
        assert!(result.stdout.is_empty());
        let message = String::from_utf8(result.stderr)?;
        assert!(message.contains("UNAVAILABLE"));
        assert!(!message.contains("synthetic-private-marker"));
        assert!(!message.contains("SELECT "));
        assert!(!message.contains(&url));
        let note: String = sqlx::query_scalar("SELECT owner_note FROM accounts")
            .fetch_one(&db)
            .await?;
        assert_eq!(note, "synthetic-private-marker");
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn tool_output_is_raw_only_even_after_reindexing() -> Test<()> {
    isolated(|url| async move {
        let s = server(&url)?;
        let device = exchange(&s, &invite(&url, "sam")?).await?;
        let token = device["token"].as_str().ok_or("device")?;
        let bytes = b"{\"name\":\"maana_search\",\"text\":\"hiddenword\"}\n{\"role\":\"user\",\"text\":\"visibleword\"}\n";
        assert_eq!(append(&s, token, 0, bytes).await?["status"], "COMMITTED");
        for rebuild in [false,true] {
            if rebuild { admin(&url, &["reindex"])?; }
            let hidden = json!({"query":"hiddenword"});
            assert_eq!(post(&s, token, "search", hidden.clone()).await?["items"],json!([]));
            assert_eq!(post(&s, token, "grep", hidden).await?["items"].as_array().ok_or("raw matches")?.len(), 1);
            assert_eq!(post(&s, token, "search", json!({"query":"visibleword"})).await?["items"].as_array().ok_or("search matches")?.len(), 1);
        }
        Ok(())
    }).await
}

#[path = "support/pages.rs"]
mod pages;

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn full_size_upload_preserves_exact_digest_until_last_repository_withdrawal() -> Test<()> {
    use sha2::{Digest, Sha256};
    isolated(|url| async move {
        // A second migration against an existing instance must be harmless.
        admin(&url, &["migrate"])?;
        admin(&url, &["migrate"])?;
        let s = server(&url)?;
        let http = client()?;
        let mut tickets = Vec::new();
        for notice in ["Created account same", "Additional device for same"] {
            let result = cmd(&url, &["user", "invite", "--handle", "same"]).output()?;
            assert!(result.status.success());
            let token = String::from_utf8(result.stdout)?.trim().to_owned();
            let message = String::from_utf8(result.stderr)?;
            assert!(message.starts_with(notice));
            assert!(!message.contains(&token));
            tickets.push(token);
        }
        let auth = exchange(&s, &tickets[0]).await?;
        let token = auth["token"].as_str().ok_or("device")?;
        let key = json!({"provider":"claude","native_id":"n".repeat(512),"repo":"r".repeat(512)});
        assert_eq!(
            post(&s, token, "sync/inspect", key.clone()).await?["status"],
            "ABSENT"
        );
        for field in ["native_id", "repo"] {
            let mut invalid = key.clone();
            invalid[field] = json!("n".repeat(513));
            assert_eq!(
                post(&s, token, "sync/inspect", invalid).await?["code"],
                "INVALID_ARGUMENT"
            );
        }

        // A declared header longer than the message is malformed. The HTTP
        // envelope must reject oversized input before the protocol decoder.
        const HEADER: usize = 8192;
        const PAYLOAD: usize = 1 << 20;
        let send = |body: Vec<u8>| {
            http.post(format!("{}/sync/append", s.1))
                .bearer_auth(token)
                .header("content-type", "application/octet-stream")
                .body(body)
                .send()
        };
        for (extra, expected) in [(0, 422), (1, 413)] {
            let malformed = vec![0xff; 4 + HEADER + PAYLOAD + extra];
            assert_eq!(send(malformed).await?.status().as_u16(), expected);
        }
        let mut metadata = key.clone();
        metadata["offset"] = json!("0");
        metadata["version"] = json!(1);
        let mut header = serde_json::to_vec(&metadata)?;
        header.resize(HEADER, b' ');
        let bytes = vec![0x21; PAYLOAD];
        let body = [&(HEADER as u32).to_be_bytes()[..], &header, &bytes].concat();
        let reply: Value = send(body).await?.error_for_status()?.json().await?;
        assert_eq!(reply["status"], "COMMITTED");
        let id = reply["id"].as_str().ok_or("session id")?;
        let inspection = post(&s, token, "sync/inspect", key.clone()).await?;
        assert_eq!(inspection["end"], PAYLOAD.to_string());
        assert_eq!(
            inspection["sha256"],
            format!("{:x}", Sha256::digest(&bytes))
        );

        // Two sessions share the same repository. Only the last withdrawal
        // may remove the repository name from durable storage.
        metadata["native_id"] = json!("another");
        let second = serde_json::to_vec(&metadata)?;
        let body = [&(second.len() as u32).to_be_bytes()[..], &second, b"more"].concat();
        let second: Value = send(body).await?.error_for_status()?.json().await?;
        let db = sqlx::PgPool::connect(&url).await?;
        for (sid, remaining) in [
            (id, 1_i64),
            (second["id"].as_str().ok_or("second session")?, 0),
        ] {
            let result: Value = http
                .delete(format!("{}/sessions/{sid}", s.1))
                .bearer_auth(token)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            assert_eq!(result["removed"], true);
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM repositories WHERE canonical_ref=$1")
                    .bind("r".repeat(512))
                    .fetch_one(&db)
                    .await?;
            assert_eq!(count, remaining);
        }
        assert_eq!(
            post(&s, token, "sync/inspect", key).await?["status"],
            "DELETED"
        );
        Ok(())
    })
    .await
}
