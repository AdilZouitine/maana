use reqwest::Client;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::Duration,
};
use uuid::Uuid;

type Test<T> = Result<T, Box<dyn std::error::Error>>;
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
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL"]
async fn concurrent_mutations_and_retries() -> Test<()> {
    let url = std::env::var("MAANA_TEST_DATABASE_URL")?;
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
    assert_eq!(append(&s, second, 2, b"cdef").await?["end"], "6");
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
    admin(restored, &["restore", path, "--yes"])?;
    let closed = cmd(restored, &["user", "invite", "--handle", "visitor"]).output()?;
    assert!(String::from_utf8_lossy(&closed.stderr).contains("RECOVERY_REQUIRED"));
    assert!(
        !cmd(restored, &["recover", path, "--yes"])
            .output()?
            .status
            .success()
    );
    admin(restored, &["recover", file, "--yes"])?;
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
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL"]
async fn rejects_untrusted_frames_without_creating_a_session() -> Test<()> {
    let url = std::env::var("MAANA_TEST_DATABASE_URL")?;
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
    for expected in [true, false] {
        let result: Value = http
            .delete(format!("{}/sessions/{id}", s.1))
            .bearer_auth(token)
            .send()
            .await?
            .json()
            .await?;
        assert_eq!(result["removed"], expected);
    }
    assert_eq!(
        post(&s, token, "sync/inspect", key).await?["status"],
        "DELETED"
    );
    admin(&url, &["user", "delete", &user, "--yes"])?;
    Ok(())
}

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL"]
async fn query_limits_and_cursor_identity() -> Test<()> {
    let url = std::env::var("MAANA_TEST_DATABASE_URL")?;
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
