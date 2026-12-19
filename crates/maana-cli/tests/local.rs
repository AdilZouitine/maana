use anyhow::Result;
use serde_json::Value;
use std::{
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, args: &[&str]) -> Result<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_maana"))
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
        .env("HOME", root)
        .args(args)
        .arg("--json")
        .output()?)
}

#[test]
fn dry_run_cannot_consume_or_write() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = run(
        root.path(),
        &[
            "init",
            "--non-interactive",
            "--agent",
            "codex",
            "--server",
            "https://example.invalid",
            "--token-stdin",
            "--dry-run",
        ],
    )?;
    assert!(result.status.success());
    let reply: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(reply["ok"], true);
    assert_eq!(root.path().read_dir()?.count(), 0);
    Ok(())
}

#[test]
fn no_prompt_or_enrollment_without_mandate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (args, code) in [
        (&["status"][..], 0),
        (&["sessions"][..], 3),
        (&["init", "--server", "https://example.invalid"][..], 2),
        (
            &[
                "init",
                "--server",
                "http://example.invalid",
                "--token-stdin",
            ][..],
            2,
        ),
        (
            &[
                "configure",
                "--mode",
                "share",
                "--server",
                "https://example.invalid",
            ][..],
            2,
        ),
        (&["uninstall", "--apply"][..], 0),
        (&["not-a-command"][..], 2),
    ] {
        let output = run(dir.path(), args)?;
        assert_eq!(output.status.code(), Some(code));
        let reply: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(reply["ok"], code == 0);
        assert_eq!(reply["version"], 1);
        assert!(reply.get("next_action").is_some());
    }
    Ok(())
}

#[test]
fn symlink_config_is_rejected_before_enrollment() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let foreign = dir.path().join("foreign");
    std::fs::write(&foreign, "preserve")?;
    std::fs::create_dir(dir.path().join(".codex"))?;
    std::os::unix::fs::symlink(&foreign, dir.path().join(".codex/config.toml"))?;
    let output = run(
        dir.path(),
        &[
            "init",
            "--server",
            "https://example.invalid",
            "--agent",
            "codex",
            "--dry-run",
        ],
    )?;
    assert_eq!(output.status.code(), Some(5));
    assert_eq!(std::fs::read_to_string(foreign)?, "preserve");
    Ok(())
}

#[test]
fn interactive_setup_requires_confirmation() -> Result<()> {
    use std::{fs::File, io::Write};
    for (answers, expected) in [
        (
            "https://example.invalid\ny\ny\ncodex\norg/test\n7d\ny\nn\n",
            "cancelled",
        ),
        ("https://example.invalid\ny\nn\nn\n", "preselected"),
        ("https://example.invalid\nn\nn\nn\n", "cancelled"),
        ("https://example.invalid\ny\nn\n\n\n\nn\n", "invalid"),
    ] {
        let home = tempfile::tempdir()?;
        std::fs::create_dir(home.path().join(".codex"))?;
        std::fs::create_dir(home.path().join("sessions"))?;
        let tty = nix::pty::openpty(None, None)?;
        let mut master = File::from(tty.master);
        let mut child = Command::new(env!("CARGO_BIN_EXE_maana"))
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
            .env("HOME", home.path())
            .env(
                "MAANA_CODEX_ROOT",
                home.path().join("sessions").canonicalize()?,
            )
            .arg("init")
            .args(if expected == "preselected" {
                &[
                    "--source",
                    "codex",
                    "--repo",
                    "org/test",
                    "--history",
                    "7d",
                    "--service",
                ][..]
            } else {
                &[]
            })
            .stdin(tty.slave.try_clone()?)
            .stderr(tty.slave)
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        master.write_all(answers.as_bytes())?;
        let reader = std::thread::spawn(move || {
            let mut transcript = String::new();
            // Linux reports EIO when the slave closes.
            let _ = std::io::Read::read_to_string(&mut master, &mut transcript);
            transcript
        });
        for _ in 0..250 {
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if child.try_wait()?.is_none() {
            child.kill()?;
            child.wait()?;
            anyhow::bail!("setup timeout");
        }
        let output = child.wait_with_output()?;
        let transcript = reader
            .join()
            .map_err(|_| anyhow::anyhow!("terminal reader failed"))?;
        assert!(transcript.contains("Connect codex"));
        if expected == "preselected" {
            assert!(!transcript.contains("Install a background service"));
        }
        if answers.contains("7d") {
            assert!(
                transcript.contains("Start sharing?") && transcript.contains("Full transcripts")
            );
            assert!(transcript.contains(r#""history": "7d""#));
            assert!(transcript.contains(r#""agent": "codex""#));
        }
        if expected == "invalid" {
            assert_eq!(output.status.code(), Some(2));
        } else {
            assert!(output.status.success(), "{transcript}");
            let response: Value = serde_json::from_slice(&output.stdout)?;
            assert_eq!(response["cancelled"], true);
        }
        assert!(!home.path().join(".codex/config.toml").exists());
    }
    Ok(())
}

#[test]
fn invalid_options_never_grant_consent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for extra in [
        &["--source", "cursor"][..],
        &["--repo", "org/test"],
        &["--service"],
        &["--history", "all"],
        &["--mode", "share", "--source", "codex"],
        &["--mode", "share", "--repo", "org/test"],
    ] {
        let mut args = vec!["init", "--server", "https://example.invalid", "--dry-run"];
        args.extend_from_slice(extra);
        let result = run(dir.path(), &args)?;
        assert_eq!(result.status.code(), Some(2));
        let reply: Value = serde_json::from_slice(&result.stdout)?;
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|s| s.contains("shar"))
        );
    }
    for (args, code) in [
        (&["init"][..], 2),
        (
            &[
                "init",
                "--server",
                "https://example.invalid",
                "--token-stdin",
            ],
            5,
        ),
        (&["configure", "--server", "https://example.invalid"], 3),
    ] {
        assert_eq!(run(dir.path(), args)?.status.code(), Some(code));
    }
    Ok(())
}

#[test]
fn rejects_empty_or_oversized_invitation_before_exchange() -> Result<()> {
    use std::{io::Write, process::Stdio};
    for input in [Vec::new(), vec![b'a'; 1025]] {
        let home = tempfile::tempdir()?;
        let mut child = Command::new(env!("CARGO_BIN_EXE_maana"))
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
            .env("HOME", home.path())
            .args([
                "init",
                "--server",
                "http://127.0.0.1:1",
                "--json",
                "--token-stdin",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("stdin missing"))?
            .write_all(&input)?;
        let result = child.wait_with_output()?;
        assert_eq!(result.status.code(), Some(5));
        let reply: Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(reply["error"]["message"], "invalid invitation");
        let status: Value = serde_json::from_slice(&run(home.path(), &["status"])?.stdout)?;
        assert_eq!(status["data"]["connected"], false);
    }
    Ok(())
}

#[test]
fn unknown_agent_is_rejected_without_writing_a_configuration() -> Result<()> {
    let home = tempfile::tempdir()?;
    let result = run(
        home.path(),
        &[
            "init",
            "--dry-run",
            "--server",
            "https://example.invalid",
            "--agent",
            "unrecognized",
        ],
    )?;
    assert_eq!(result.status.code(), Some(2));
    let body: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(body["error"]["message"], "choose cursor, claude or codex");
    assert_eq!(home.path().read_dir()?.count(), 0);
    Ok(())
}

#[test]
fn default_provider_directories_are_scoped_to_the_selected_home() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().canonicalize()?;
    for (provider, relative) in [
        ("codex", ".codex/sessions"),
        ("cursor", ".cursor/projects"),
        ("claude", ".claude/projects"),
    ] {
        let path = home.join(relative);
        std::fs::create_dir_all(&path)?;
        let result = run(
            &home,
            &[
                "init",
                "--server",
                "https://example.invalid",
                "--mode",
                "share",
                "--source",
                provider,
                "--repo",
                "org/team",
                "--dry-run",
            ],
        )?;
        let body: Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(
            body["data"]["sharing"]["sources"][provider],
            serde_json::json!(path)
        );
        assert_eq!(body["data"]["uploads"], 0);
        assert!(!home.join(".maana").exists());
    }
    Ok(())
}

#[test]
fn previews_deduplicate_agents_and_noninteractive_commands_never_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().canonicalize()?;
    let preview = run(
        &home,
        &[
            "init",
            "--server",
            "https://example.invalid",
            "--agent",
            "cursor",
            "--agent",
            "cursor",
            "--agent",
            "codex",
            "--dry-run",
        ],
    )?;
    assert!(preview.status.success());
    assert!(preview.stderr.is_empty());
    let reply: Value = serde_json::from_slice(&preview.stdout)?;
    let integrations = reply["data"]["integrations"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("no preview"))?;
    assert_eq!(integrations.len(), 2);
    assert_eq!(integrations[0]["agent"], "cursor");
    assert_eq!(integrations[1]["agent"], "codex");
    assert!(!home.join(".maana").exists());
    let missing = run(&home, &["init"])?;
    let reply: Value = serde_json::from_slice(&missing.stdout)?;
    assert!(missing.stderr.is_empty());
    assert_eq!(reply["error"]["message"], "--server is required");
    let plain = Command::new(env!("CARGO_BIN_EXE_maana"))
        .arg("invalid")
        .output()?;
    assert_eq!(plain.status.code(), Some(2));
    assert!(plain.stdout.is_empty());
    assert!(String::from_utf8_lossy(&plain.stderr).contains("invalid"));
    Ok(())
}
