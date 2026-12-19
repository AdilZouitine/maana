use super::*;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::process::{Command, Stdio};

struct Closed;
impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn version_exit_and_empty_connection_summary() {
    assert_eq!(
        dispatch(Cli::try_parse_from(["maana", "--version"]), Closed),
        ExitCode::SUCCESS
    );
    let summary =
        display(&json!({"mcp":{"tested":true},"server":"local","next":"No sessions shared yet"}));
    assert!(summary.contains("No sessions shared yet"));
    assert!(!summary.contains("Restart"));
}

#[test]
fn paused_daemon_waits_but_replaced_device_stops() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("private");
    let state = State {
        version: 1,
        device: "old".into(),
        handle: "sam".into(),
        server: "http://localhost".into(),
        token: "dummy".into(),
        agents: vec![],
        policy: Default::default(),
        last_sync: None,
        last_error: None,
    };
    state::save(&dir, &state)?;
    assert!(!daemon_tick(&dir, "new")?);
    assert!(daemon_tick(&dir, "old")?);
    fs::remove_file(dir.join("state.json"))?;
    fs::remove_file(dir.join("config.toml"))?;
    assert!(!daemon_tick(&dir, "old")?);
    Ok(())
}

// Exercise interactive paths in a child so HOME and stdin are isolated from the test runner.
#[test]
fn concurrent_editor_change_is_preserved_and_local_access_can_be_removed() -> Result<()> {
    const MARKER: &str = "MAANA_TEST_EDITOR_RACE";
    if std::env::var_os(MARKER).is_none() {
        let home = tempfile::tempdir()?;
        let mut child = Command::new(std::env::current_exe()?)
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
            .env("HOME", home.path().canonicalize()?)
            .env(MARKER, home.path().canonicalize()?)
            .args([
                "--exact",
                "commands::concurrent_editor_change_is_preserved_and_local_access_can_be_removed",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .context("missing stdin")?
            .write_all(b"yes\ninvitation\n")?;
        let result = child.wait_with_output()?;
        ensure!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return Ok(());
    }
    let sandbox = state::home()?;
    ensure!(
        std::env::var_os(MARKER).as_deref() == Some(sandbox.as_os_str())
            && sandbox.read_dir()?.next().is_none(),
        "expected an empty isolated home"
    );
    assert_eq!(
        dispatch(Cli::try_parse_from(["maana", "status"]), Closed),
        ExitCode::FAILURE
    );
    let dir = state::dir()?;
    let path = config::path("codex")?;
    fs::create_dir_all(path.parent().context("missing parent")?)?;
    let concurrent = path.clone();
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let origin = format!("http://{}", socket.local_addr()?);
    let server = std::thread::spawn(move || -> Result<()> {
        for reply in [
            json!({"handle":"sam","token":"dummy","device":"first"}),
            json!({"version":1}),
            json!({"handle":"sam","device":"first"}),
        ] {
            let (mut client, _) = socket.accept()?;
            let mut reader = BufReader::new(&client);
            let mut size = 0;
            loop {
                let mut line = String::new();
                ensure!(reader.read_line(&mut line)? > 0, "incomplete request");
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = n.trim().parse()?;
                }
            }
            reader.read_exact(&mut vec![0; size])?;
            if !concurrent.exists() {
                fs::write(&concurrent, "[mcp_servers.maana]\ncommand='other'\n")?;
            }
            write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
                reply.to_string().len()
            )?;
        }
        Ok(())
    });
    let opts = Setup {
        server: Some(origin.clone()),
        agent: vec!["codex".into()],
        mode: Some("read".into()),
        history: "none".into(),
        token_stdin: true,
        ..Default::default()
    };
    let err = setup(opts, true, true, &dir)
        .err()
        .context("concurrent edit accepted")?;
    assert_eq!(error_code(&err), 6);
    assert!(err.to_string().contains("configure --agent codex"));
    // Close any pending accept if verification regresses and skips a request.
    let _ = std::net::TcpStream::connect(origin.trim_start_matches("http://"));
    server
        .join()
        .map_err(|_| anyhow::anyhow!("stub failed"))??;
    let mut state = required(state::load(&dir)?)?;
    state.agents.push("codex".into());
    state::save(&dir, &state)?;
    let err = execute(Cli::try_parse_from(["maana", "uninstall", "--apply"])?)
        .err()
        .context("occupied entry overwritten")?;
    assert_eq!(error_code(&err), 6);
    assert!(state::load(&dir)?.is_none());
    assert!(fs::read_to_string(path)?.contains("other"));
    Ok(())
}

#[test]
fn interactive_invitation_uses_the_hidden_prompt() -> Result<()> {
    let value = invitation(false, true, |label| {
        assert_eq!(label, "Invitation: ");
        Ok("synthetic".into())
    })?;
    assert_eq!(value, "synthetic");
    Ok(())
}

#[test]
fn sync_preview_never_writes_or_updates_last_success() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("device");
    let source = root.path().join("sessions");
    fs::create_dir(&source)?;
    let mut policy = serde_json::to_value(sync::Policy::default())?;
    policy["roots"] = json!({"codex":source.canonicalize()?});
    policy["repos"] = json!(["org/team"]);
    policy["history"] = json!("none");
    let make_state = || -> Result<State> {
        Ok(State {
            version: 1,
            device: "test".into(),
            handle: "user".into(),
            server: "http://localhost".into(),
            token: "fixture".into(),
            policy: serde_json::from_value(policy.clone())?,
            agents: vec![],
            last_sync: None,
            last_error: Some(4),
        })
    };
    let plan = reconcile(&dir, make_state()?, true)?;
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["eligible"], 0);
    assert!(!dir.exists());
    let result = reconcile(&dir, make_state()?, false)?;
    assert_eq!(result["enabled"], true);
    let saved = required(state::load(&dir)?)?;
    assert!(saved.last_sync.is_some() && saved.last_error.is_none());
    let mut disabled = make_state()?;
    disabled.policy = Default::default();
    let result = reconcile(&dir, disabled, false)?;
    assert_eq!(result["enabled"], false);
    assert!(required(state::load(&dir)?)?.last_sync.is_none());
    Ok(())
}

#[test]
fn doctor_or_unverified_setup_does_not_claim_verified_access() {
    assert_eq!(text(&Value::Null), "unknown");
    for data in [
        json!({"mcp":{"tested":true}}),
        json!({"server":"http://localhost"}),
    ] {
        assert!(!display(&data).contains("Verified all four"));
    }
}
