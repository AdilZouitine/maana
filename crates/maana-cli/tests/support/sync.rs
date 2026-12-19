use super::*;
use std::fs;

fn write(root: &Path, id: &str, data: &str) -> Result<()> {
    fs::write(
        root.join(format!("{id}.jsonl")),
        format!("{{\"sessionId\":\"{id}\",\"repo\":\"org/repo\"}}\n{data}"),
    )?;
    Ok(())
}

#[test]
fn no_history_and_pause_are_session_wide() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(root, "old", "")?;
    let (mut policy, _) = select(
        BTreeMap::from([("claude".into(), root.canonicalize()?)]),
        &["org/repo".into()],
        "none",
    )?;
    write(root, "old", "{}\n")?;
    write(root, "new", "")?;
    write(root, "stable", "")?;
    assert_eq!(eligible(&policy)?.len(), 2);
    pause(&mut policy)?;
    write(root, "new", "{}\n")?;
    write(root, "during", "")?;
    let mut policy: Policy = serde_json::from_slice(&serde_json::to_vec(&policy)?)?;
    assert!(eligible(&policy)?.is_empty());
    resume(&mut policy)?;
    let allowed = eligible(&policy)?;
    assert_eq!(allowed.len(), 1);
    assert_eq!(allowed[0].native_id, "stable");
    exclude(&mut policy, "claude:stable")?;
    assert!(eligible(&policy)?.is_empty());
    Ok(())
}

#[test]
fn ambiguous_and_symlinked_sources_never_publish() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(root, "bad", "{\"repo\":\"org/other\"}\n")?;
    write(root, "ok", "")?;
    std::os::unix::fs::symlink(root.join("ok.jsonl"), root.join("link.jsonl"))?;
    let (policy, _) = select(
        BTreeMap::from([("cursor".into(), root.canonicalize()?)]),
        &["org/repo".into()],
        "all",
    )?;
    let allowed = eligible(&policy)?;
    assert_eq!(allowed.len(), 1);
    assert_eq!(allowed[0].native_id, "ok");
    Ok(())
}

#[test]
fn codex_preserves_every_byte_and_rejects_mixed_ids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut data = br#"{"type":"session_meta","payload":{"id":"abc","repo":"org/repo"}}
{"type":"new_event"}
"#
    .to_vec();
    data.extend_from_slice(b"{\"partial\":\"\xff");
    let path = root.join("rollout.jsonl");
    fs::write(&path, &data)?;
    let (policy, _) = select(
        BTreeMap::from([("codex".into(), root.canonicalize()?)]),
        &["org/repo".into()],
        "all",
    )?;
    let sessions = eligible(&policy)?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sources::read(&sessions[0])?, data);
    fs::write(
        &path,
        br#"{"type":"session_meta","payload":{"id":"abc","repo":"org/repo"}}
{"type":"session_meta","payload":{"id":"def","repo":"org/repo"}}
"#,
    )?;
    assert!(sources::read(&sessions[0]).is_err());
    assert!(eligible(&policy)?.is_empty());
    Ok(())
}

#[test]
fn interrupted_pause_cannot_be_resumed_without_reference() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().canonicalize()?;
    let (mut policy, _) = select(
        BTreeMap::from([("codex".into(), path)]),
        &["org/repo".into()],
        "all",
    )?;
    dir.close()?;
    pause(&mut policy)?;
    assert!(!enabled(&policy));
    assert!(resume(&mut policy).is_err());
    assert!(eligible(&policy)?.is_empty());
    Ok(())
}

#[test]
fn inspect_after_lost_ack_does_not_repeat_upload() -> Result<()> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;
    let dir = tempfile::tempdir()?;
    write(dir.path(), "allowed", "{}\n")?;
    write(dir.path(), "excluded", "{}\n")?;
    let (mut policy, _) = select(
        BTreeMap::from([("claude".into(), dir.path().canonicalize()?)]),
        &["org/repo".into()],
        "all",
    )?;
    exclude(&mut policy, "claude:excluded")?;
    let bytes = fs::read(dir.path().join("allowed.jsonl"))?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let api = Api::new(&format!("http://{}", listener.local_addr()?), "test")?;
    let server = std::thread::spawn(move || -> Result<()> {
        for request in 0..4 {
            let (mut socket, _) = listener.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut reader = BufReader::new(&mut socket);
            let mut header = String::new();
            while !header.ends_with("\r\n\r\n") {
                ensure!(reader.read_line(&mut header)? > 0, "incomplete request");
            }
            let size: usize = header
                .to_lowercase()
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .context("missing size")?
                .parse()?;
            let mut body = vec![0; size];
            reader.read_exact(&mut body)?;
            if request == 1 {
                ensure!(
                    header.starts_with("POST /v1/sync/append "),
                    "expected append"
                );
                ensure!(body.ends_with(&bytes), "unexpected payload");
                continue; // commit, then drop the socket before ACK
            }
            ensure!(
                header.starts_with("POST /v1/sync/inspect "),
                "unexpected upload"
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&body)?,
                json!({"native_id":"allowed","repo":"org/repo","provider":"claude"})
            );
            let response=if request==0{json!({"status":"ABSENT","end":"0"})}
                else{json!({"status":"LIVE","id":"sid","sha256":digest(&bytes),"end":bytes.len().to_string()})}.to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                response.len(),
                response
            )?;
        }
        Ok(())
    });
    let preview = run(&mut policy, &api, true)?;
    assert_eq!(preview["eligible"], 1);
    assert_eq!(run(&mut policy, &api, false)?["sessions"][0]["id"], "sid");
    assert_eq!(run(&mut policy, &api, false)?["uploaded"], 0);
    server
        .join()
        .map_err(|_| anyhow::anyhow!("probe panicked"))??;
    exclude(&mut policy, "sid")?;
    assert!(eligible(&policy)?.is_empty());
    Ok(())
}

#[test]
fn shared_prefix_is_verified_before_skipping_any_bytes() -> Result<()> {
    struct Prefix {
        before: Vec<u8>,
        ack: usize,
        calls: std::cell::Cell<usize>,
    }
    impl upload::Remote for Prefix {
        fn inspect(&self, _: &Value) -> Result<Value> {
            Ok(
                json!({"status":"LIVE","id":"sid","end":self.before.len().to_string(),"sha256":digest(&self.before)}),
            )
        }
        fn append_bytes(&self, header: &Value, bytes: &[u8]) -> Result<Value> {
            let start: usize = header["offset"]
                .as_str()
                .context("missing offset")?
                .parse()?;
            assert_eq!(
                start,
                self.before.len() + self.calls.get() * maana_core::BLOCK_LIMIT
            );
            assert!(bytes.len() <= maana_core::BLOCK_LIMIT);
            self.calls.set(self.calls.get() + 1);
            Ok(json!({"status":"ALREADY_COMMITTED","id":"sid","end":self.ack.to_string()}))
        }
    }
    let item = sources::parse(br#"{"sessionId":"abc","repo":"org/team"}"#, "cursor")
        .context("synthetic cursor")?;
    let data = vec![42u8; maana_core::BLOCK_LIMIT + 100];
    let mut remote = Prefix {
        before: data[..50].to_vec(),
        ack: data.len(),
        calls: std::cell::Cell::new(0),
    };
    upload::send(&remote, &item, &data)?;
    assert_eq!(remote.calls.get(), 2);
    remote.calls.set(0);
    remote.before = data.clone();
    remote.before[10] = 0;
    assert!(upload::send(&remote, &item, &data).is_err());
    assert!(upload::send(&remote, &item, &data[..23]).is_err());
    assert_eq!(remote.calls.get(), 0);
    remote.before.clear();
    remote.ack = 1;
    assert!(upload::send(&remote, &item, &data).is_err());
    Ok(())
}

#[test]
fn explicit_selection_and_repeated_configuration_preserve_exclusions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let roots = BTreeMap::from([("claude".into(), dir.path().canonicalize()?)]);
    let repos = ["org/repo".into()];
    assert!(select(roots.clone(), &[], "all").is_err());
    assert!(select(BTreeMap::new(), &repos, "all").is_err());
    assert!(select(roots.clone(), &repos, "anything").is_err());
    assert!(eligible(&Policy::default())?.is_empty());
    let (mut original, _) = select(roots.clone(), &repos, "none")?;
    write(dir.path(), "one", "")?;
    write(dir.path(), "two", "")?;
    exclude(&mut original, "claude:one")?;
    for history in ["none", "all"] {
        let (mut next, _) = select(roots.clone(), &repos, history)?;
        reconfigure(&original, &mut next)?;
        let sessions = eligible(&next)?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].native_id, "two");
    }
    pause(&mut original)?;
    let (mut next, _) = select(roots, &repos, "all")?;
    assert!(reconfigure(&original, &mut next).is_err());
    assert!(watch(&original, || Ok(false)).is_err());
    Ok(())
}

#[test]
fn resolves_clone_via_origin_and_rejects_mismatches() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let git = dir.path().join(".git");
    fs::create_dir(&git)?;
    fs::write(
        git.join("config"),
        "[remote \"origin\"]\n url = git@github.com:org/repo.git\n",
    )?;
    let mut event =
        json!({"sessionId":"ok","cwd":dir.path(),"message":{"role":"assistant","content":[] }});
    let row =
        sources::parse(&serde_json::to_vec(&event)?, "claude").context("missing tracked clone")?;
    assert_eq!(row.repo, "org/repo");
    assert_eq!(row.clones.len(), 1);
    event["repo"] = json!("org/conflict");
    assert!(sources::parse(&serde_json::to_vec(&event)?, "claude").is_none());
    Ok(())
}

#[test]
fn duplicate_identity_with_divergent_copy_is_never_sent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    write(dir.path(), "same", "")?;
    fs::copy(dir.path().join("same.jsonl"), dir.path().join("copy.jsonl"))?;
    let (policy, _) = select(
        BTreeMap::from([("cursor".into(), dir.path().canonicalize()?)]),
        &["org/repo".into()],
        "all",
    )?;
    assert_eq!(eligible(&policy)?.len(), 1);
    write(dir.path(), "same", "{}\n")?;
    let (_, preview) = select(policy.roots.clone(), &["org/repo".into()], "all")?;
    assert_eq!(preview["sessions"], 0);
    assert_eq!(preview["excluded"], 1);
    assert!(eligible(&policy)?.is_empty());
    Ok(())
}

#[test]
fn polling_recovers_a_changed_source_after_a_failed_tick() -> Result<()> {
    use std::time::Duration;
    let dir = tempfile::tempdir()?;
    let (policy, _) = select(
        BTreeMap::from([("claude".into(), dir.path().canonicalize()?)]),
        &["org/repo".into()],
        "all",
    )?;
    let mut attempts = 0;
    watcher::follow(
        &policy,
        || {
            attempts += 1;
            assert!(attempts <= 3, "unexpected retry after recovery");
            match attempts {
                1 => {
                    write(dir.path(), "first", "")?;
                    bail!("temporary outage")
                }
                2 => {
                    assert_eq!(eligible(&policy)?.len(), 1);
                    write(dir.path(), "second", "{}\n")?;
                    Ok(true)
                }
                _ => {
                    assert_eq!(eligible(&policy)?.len(), 2);
                    Ok(false)
                }
            }
        },
        Duration::from_millis(100),
        Duration::ZERO,
    )?;
    assert_eq!(attempts, 3);
    watch(&policy, || Ok(false))?;
    Ok(())
}

#[test]
fn payload_limit_retries_same_position_in_smaller_blocks() -> Result<()> {
    use maana_core::BLOCK_LIMIT;
    use std::cell::RefCell;
    struct Limited(RefCell<Vec<(usize, usize)>>);
    impl upload::Remote for Limited {
        fn inspect(&self, _: &Value) -> Result<Value> {
            Ok(json!({"status":"ABSENT","end":"0"}))
        }
        fn append_bytes(&self, header: &Value, bytes: &[u8]) -> Result<Value> {
            let start: usize = header["offset"]
                .as_str()
                .context("missing offset")?
                .parse()?;
            assert!(!bytes.is_empty());
            assert!(self.0.borrow().len() < 3, "upload failed to advance");
            self.0.borrow_mut().push((start, bytes.len()));
            if bytes.len() > BLOCK_LIMIT / 2 {
                return Err(crate::failure(5, "TOO_LARGE (HTTP 413)"));
            }
            Ok(json!({"status":"COMMITTED","id":"record","end":(start+bytes.len()).to_string()}))
        }
    }
    let item = sources::parse(br#"{"sessionId":"abc","repo":"org/team"}"#, "cursor")
        .context("cursor fixture")?;
    let remote = Limited(RefCell::default());
    let bytes = vec![42; BLOCK_LIMIT];
    assert_eq!(
        upload::send(&remote, &item, &bytes)?,
        Some(("record".into(), BLOCK_LIMIT))
    );
    assert_eq!(
        remote.0.into_inner(),
        [
            (0, BLOCK_LIMIT),
            (0, BLOCK_LIMIT / 2),
            (BLOCK_LIMIT / 2, BLOCK_LIMIT / 2)
        ]
    );
    Ok(())
}

#[test]
fn invalid_or_terminal_remote_state_prevents_upload() -> Result<()> {
    struct Inspection(Value);
    impl upload::Remote for Inspection {
        fn inspect(&self, _: &Value) -> Result<Value> {
            Ok(self.0.clone())
        }
        fn append_bytes(&self, _: &Value, _: &[u8]) -> Result<Value> {
            bail!("must never append")
        }
    }
    let item = sources::parse(br#"{"sessionId":"abc","repo":"org/team"}"#, "cursor")
        .context("cursor fixture")?;
    for (response, expected) in [
        (
            json!({"status":"ABSENT","end":"1"}),
            "unexpected inspection",
        ),
        (
            json!({"status":"UNKNOWN","end":"0"}),
            "unexpected inspection",
        ),
        (json!({"status":"LIVE","end":"0"}), "missing session ID"),
        (
            json!({"status":"LIVE","id":"","end":"0"}),
            "session identity changed",
        ),
        (json!({"status":"ABSENT","end":"-1"}), "invalid offset"),
        (json!({"status":"ABSENT","end":0}), "missing end"),
    ] {
        let error = upload::send(&Inspection(response), &item, b"x")
            .err()
            .context("expected rejection")?;
        assert!(error.to_string().contains(expected));
    }
    assert_eq!(
        upload::send(
            &Inspection(json!({"status":"DELETED","end":"0"})),
            &item,
            b"x"
        )?,
        None
    );
    Ok(())
}

#[test]
fn no_retry_after_revocation() -> Result<()> {
    struct Revoked(std::cell::Cell<u8>);
    impl upload::Remote for Revoked {
        fn inspect(&self, _: &Value) -> Result<Value> {
            Ok(json!({"status":"ABSENT","end":"0"}))
        }
        fn append_bytes(&self, _: &Value, _: &[u8]) -> Result<Value> {
            self.0.set(self.0.get() + 1);
            assert_eq!(self.0.get(), 1);
            Err(crate::failure(3, "REVOKED"))
        }
    }
    let item = sources::parse(br#"{"sessionId":"abc","repo":"org/team"}"#, "cursor")
        .context("cursor fixture")?;
    let api = Revoked(std::cell::Cell::new(0));
    assert!(upload::send(&api, &item, b"x").is_err());
    assert_eq!(api.0.get(), 1);
    Ok(())
}

#[test]
fn pending_pause_crash_and_read_only_disable_are_fail_closed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (active, _) = select(
        BTreeMap::from([("claude".into(), dir.path().canonicalize()?)]),
        &["org/repo".into()],
        "all",
    )?;
    let mut restarted: Policy =
        serde_json::from_slice(&serde_json::to_vec(&pending_pause(&active))?)?;
    assert_eq!(status(&restarted)["needs_selection"], true);
    assert!(resume(&mut restarted).is_err());
    dir.close()?;
    disable(&mut restarted);
    assert_eq!(status(&restarted)["sources"], json!([]));
    resume(&mut restarted)?;
    assert!(!enabled(&restarted));
    assert!(eligible(&restarted)?.is_empty());
    Ok(())
}

#[test]
fn history_requires_a_verified_date_and_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    fs::create_dir(root.join("nested"))?;
    let recent = json!({"sessionId":"recent","repo":"org/repo","timestamp":jiff::Timestamp::now().to_string()});
    fs::write(
        root.join("nested/recent.jsonl"),
        serde_json::to_vec(&recent)?,
    )?;
    write(&root, "undated", "")?;
    write(&root, "old", "{\"timestamp\":\"2000-01-01T00:00:00Z\"}\n")?;
    fs::write(root.join("invalid.jsonl"), b"{malformed}\n")?;
    fs::write(root.join(".hidden.jsonl"), b"{}")?;
    let repo = ["https://github.com/org/repo.git".into()];
    for mode in ["7d", "30d"] {
        let (policy, preview) = select(
            BTreeMap::from([("cursor".into(), root.clone())]),
            &repo,
            mode,
        )?;
        assert_eq!(preview["sessions"], 1);
        assert_eq!(preview["excluded"], 3);
        assert_eq!(eligible(&policy)?[0].native_id, "recent");
    }
    for bad in [
        "..",
        "org//repo",
        "org/../repo",
        "https://unrelated.example/org/repo",
    ] {
        assert!(sources::repository(bad).is_none());
    }
    assert!(configure(&["unknown".into()], &repo, "all").is_err());
    Ok(())
}

#[test]
fn ambiguous_origin_or_untrusted_metadata_cannot_select_a_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let child = root.join("child");
    fs::create_dir(&child)?;
    let mut row = json!({"sessionId":"ok","repo":"org/team","cwd":child});
    let parse = |row: &Value| -> Result<bool> {
        Ok(sources::parse(&serde_json::to_vec(row)?, "cursor").is_some())
    };
    assert!(!parse(&row)?);
    let git = root.join(".git");
    fs::create_dir(&git)?;
    let origin = "[remote \"origin\"]\nurl = git@github.com:org/team.git\n";
    fs::write(git.join("config"), origin)?;
    assert!(parse(&row)?);
    fs::write(git.join("config"), origin.repeat(2))?;
    assert!(!parse(&row)?);
    row["cwd"] = json!("relative/path");
    assert!(!parse(&row)?);
    row["cwd"] = Value::Null;
    for id in ["", "with\nnewline", "x/y"] {
        row["sessionId"] = json!(id);
        assert!(!parse(&row)?);
    }
    assert!(sources::parse(b"[]", "codex").is_none());
    assert!(sources::parse(br#"{"sessionId":"ok","repo":"org/team"}"#, "other").is_none());
    Ok(())
}

#[test]
fn interrupted_inventory_discards_old_resume_permission() -> Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let (mut policy, _) = select(
        BTreeMap::from([("claude".into(), root.clone())]),
        &["org/repo".into()],
        "all",
    )?;
    pause(&mut policy)?;
    assert_eq!(status(&policy)["needs_selection"], false);
    let mut interrupted = pending_pause(&policy);
    assert!(resume(&mut interrupted).is_err());
    assert!(!enabled(&interrupted));
    assert!(sources::scan(&BTreeMap::from([("claude".into(), root.join("../"))])).is_err());
    Ok(())
}

#[test]
fn repeated_pause_keeps_the_original_inventory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    write(&root, "before", "")?;
    write(&root, "backup", "")?;
    fs::rename(root.join("backup.jsonl"), root.join("backup.jsonl.bak"))?;
    let (mut policy, preview) = select(
        BTreeMap::from([("claude".into(), root.clone())]),
        &["org/repo".into()],
        "all",
    )?;
    assert_eq!(preview["sessions"], 1);
    assert_eq!(preview["excluded"], 0);
    pause(&mut policy)?;
    write(&root, "during", "")?;
    assert_eq!(pause(&mut policy)?["paused"], true);
    resume(&mut policy)?;
    let allowed = eligible(&policy)?;
    assert_eq!(allowed.len(), 1);
    assert_eq!(allowed[0].native_id, "before");
    Ok(())
}

#[test]
fn polling_recovers_when_root_is_missing_at_registration() -> Result<()> {
    use std::time::Duration;
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?.join("source");
    fs::create_dir(&root)?;
    let (policy, _) = select(
        BTreeMap::from([("claude".into(), root.clone())]),
        &["org/repo".into()],
        "all",
    )?;
    fs::remove_dir(&root)?;
    let mut scans = 0;
    watcher::follow(
        &policy,
        || {
            scans += 1;
            assert!(scans <= 2, "unexpected retry after recovery");
            if scans == 1 {
                assert!(eligible(&policy).is_err());
                fs::create_dir(&root)?;
                write(&root, "recovered", "")?;
                return Ok(true);
            }
            assert_eq!(eligible(&policy)?[0].native_id, "recovered");
            Ok(false)
        },
        Duration::ZERO,
        Duration::ZERO,
    )?;
    assert_eq!(scans, 2);
    Ok(())
}

#[test]
fn retry_budget_preserves_last_transport_error() -> Result<()> {
    struct Offline(std::cell::Cell<u8>);
    impl upload::Remote for Offline {
        fn inspect(&self, _: &Value) -> Result<Value> {
            self.0.set(self.0.get() + 1);
            Err(crate::failure(4, "offline"))
        }
        fn append_bytes(&self, _: &Value, _: &[u8]) -> Result<Value> {
            anyhow::bail!("unexpected upload")
        }
    }
    let item = sources::parse(br#"{"sessionId":"abc","repo":"org/team"}"#, "cursor")
        .context("cursor fixture")?;
    let api = Offline(std::cell::Cell::new(0));
    let err = upload::send(&api, &item, b"x")
        .err()
        .context("unexpected success")?;
    assert!(err.to_string().contains("offline"));
    assert_eq!(api.0.get(), 4);
    Ok(())
}

#[test]
fn dated_selection_includes_both_endpoints_and_excludes_future_sessions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let at = "2026-03-31T12:00:00Z"
        .parse::<jiff::Timestamp>()?
        .as_second();
    for (id, when) in [
        ("prior", "2026-03-01T11:59:59Z"),
        ("month", "2026-03-01T12:00:00Z"),
        ("older", "2026-03-24T11:59:59Z"),
        ("week", "2026-03-24T12:00:00Z"),
        ("today", "2026-03-31T12:00:00Z"),
        ("future", "2026-03-31T12:00:01Z"),
    ] {
        write(&root, id, &json!({"timestamp":when}).to_string())?;
    }
    for (mode, expected) in [
        ("7d", &["today", "week"][..]),
        ("30d", &["month", "older", "today", "week"][..]),
    ] {
        let (policy, preview) = select_at(
            BTreeMap::from([("claude".into(), root.clone())]),
            &["org/repo".into()],
            mode,
            at,
        )?;
        let ids: Vec<_> = eligible(&policy)?
            .into_iter()
            .map(|s| s.native_id)
            .collect();
        assert_eq!(ids, expected);
        assert_eq!(preview["sessions"], expected.len());
    }
    Ok(())
}

#[test]
fn changed_selection_never_restores_prior_publication_scope() -> Result<()> {
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let roots =
        |dir: &Path| -> Result<_> { Ok(BTreeMap::from([("claude".into(), dir.canonicalize()?)])) };
    write(first.path(), "before", "")?;
    let repos = ["org/repo".into()];
    let (old, _) = select(roots(first.path())?, &repos, "all")?;
    for (root, repo, history) in [
        (second.path(), "org/repo", "all"),
        (first.path(), "org/other", "all"),
        (first.path(), "org/repo", "none"),
    ] {
        let (mut new, preview) = select(roots(root)?, &[repo.into()], history)?;
        assert_eq!(preview["sessions"], 0);
        reconfigure(&old, &mut new)?;
        assert!(eligible(&new)?.is_empty());
    }
    Ok(())
}

#[test]
fn successful_sync_counts_only_admitted_bytes_and_records_completion() -> Result<()> {
    struct Store;
    impl upload::Remote for Store {
        fn inspect(&self, _: &Value) -> Result<Value> {
            Ok(json!({"status":"ABSENT","end":"0"}))
        }
        fn append_bytes(&self, header: &Value, bytes: &[u8]) -> Result<Value> {
            assert_ne!(header["native_id"], "private");
            assert!(!bytes.is_empty());
            Ok(json!({"status":"COMMITTED","id":header["native_id"],"end":bytes.len().to_string()}))
        }
    }
    let dir = tempfile::tempdir()?;
    let mut total = 0;
    for id in ["one", "two"] {
        write(dir.path(), id, "")?;
        total += fs::metadata(dir.path().join(format!("{id}.jsonl")))?.len();
    }
    write(dir.path(), "private", "")?;
    let (mut policy, _) = select(
        BTreeMap::from([("claude".into(), dir.path().canonicalize()?)]),
        &["org/repo".into()],
        "all",
    )?;
    exclude(&mut policy, "claude:private")?;
    let preview = run(&mut policy, &Store, true)?;
    assert_eq!(preview["excluded"], 1);
    assert_eq!(preview["uploaded"], 0);
    assert!(status(&policy)["last_success"].is_null());
    let sent = run(&mut policy, &Store, false)?;
    assert_eq!(sent["uploaded"], total);
    assert!(status(&policy)["last_success"].is_number());
    let mut disabled = Policy::default();
    run(&mut disabled, &Store, false)?;
    assert!(status(&disabled)["last_success"].is_null());
    Ok(())
}

#[test]
fn rejecting_a_single_byte_never_retries_an_empty_payload() -> Result<()> {
    struct Reject(std::cell::Cell<bool>);
    impl upload::Remote for Reject {
        fn inspect(&self, _: &Value) -> Result<Value> {
            Ok(json!({"status":"ABSENT","end":"0"}))
        }
        fn append_bytes(&self, _: &Value, bytes: &[u8]) -> Result<Value> {
            assert!(!self.0.replace(true), "retried a rejected single byte");
            assert_eq!(bytes, b"x");
            Err(crate::failure(5, "TOO_LARGE (HTTP 413)"))
        }
    }
    let item =
        sources::parse(br#"{"sessionId":"abc","repo":"org/team"}"#, "cursor").context("fixture")?;
    let remote = Reject(std::cell::Cell::new(false));
    let error = upload::send(&remote, &item, b"x")
        .err()
        .context("unexpected success")?;
    assert_eq!(error.to_string(), "TOO_LARGE (HTTP 413)");
    Ok(())
}

#[test]
fn retry_jitter_is_bounded_and_additive() {
    for (ms, expected) in [(0, 200), (199, 299), (500, 200), (913, 213)] {
        assert_eq!(upload::retry_delay(200, ms).as_millis(), expected);
    }
}

#[test]
fn watcher_only_registers_canonical_directories() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let link = root.join("alias");
    std::os::unix::fs::symlink(&root, &link)?;
    let file = root.join("file");
    fs::write(&file, b"")?;
    let policy = Policy {
        roots: BTreeMap::from([
            ("claude".into(), root.clone()),
            ("cursor".into(), link),
            ("codex".into(), file),
        ]),
        ..Policy::default()
    };
    let watched = watcher::register(&policy, Some(Vec::new()), |paths, path| {
        paths.push(path.to_owned())
    });
    assert_eq!(watched, Some(vec![root]));
    Ok(())
}

#[test]
fn only_changes_or_watcher_errors_trigger_reconciliation() {
    use notify::{
        Event, EventKind,
        event::{AccessKind, ModifyKind},
    };
    assert!(!watcher::needs_scan(Ok(Event::new(EventKind::Access(
        AccessKind::Read
    )))));
    assert!(watcher::needs_scan(Ok(Event::new(EventKind::Modify(
        ModifyKind::Any
    )))));
    assert!(watcher::needs_scan(Err(notify::Error::generic(
        "lost events"
    ))));
}
