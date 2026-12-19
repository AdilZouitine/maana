use super::*;
use crate::{Cli, State, execute};
use clap::Parser;

#[test]
fn uninstall_requires_consent_and_preserves_foreign_services() -> Result<()> {
    // Isolate HOME and the session bus without changing the parent test process.
    if env::var_os("MAANA_SERVICE_TEST_ROOT").is_none() {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?;
        let mut child = Command::new(env::current_exe()?)
            .args([
                "--exact",
                "service::tests::uninstall_requires_consent_and_preserves_foreign_services",
                "--nocapture",
            ])
            .env_clear()
            .envs(env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
            .env("HOME", &root)
            .env("MAANA_SERVICE_TEST_ROOT", &root)
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}/missing", root.display()),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // A piped "yes" must never authorize noninteractive removal.
        std::io::Write::write_all(&mut child.stdin.take().context("test input")?, b"yes\n")?;
        let result = child.wait_with_output()?;
        ensure!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "isolated service test failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        return Ok(());
    }
    let root = PathBuf::from(env::var_os("MAANA_SERVICE_TEST_ROOT").context("missing home")?);
    ensure!(
        state::home()? == root && !root.join(".maana").exists(),
        "expected empty isolated home"
    );
    let (file, definition) = unit()?;
    assert!(file.starts_with(&root));
    assert!(definition.contains("daemon") && definition.contains("--foreground"));
    state::write(&file, b"unmanaged")?;
    assert!(start().is_err());
    let dir = state::dir()?;
    state::save(
        &dir,
        &State {
            version: 1,
            server: "https://example.invalid".into(),
            token: "synthetic".into(),
            device: "device".into(),
            handle: "sam".into(),
            policy: Default::default(),
            agents: vec![],
            last_sync: None,
            last_error: None,
        },
    )?;
    for option in ["--dry-run", "--non-interactive"] {
        execute(Cli::try_parse_from([
            "maana",
            "--json",
            "uninstall",
            option,
        ])?)?;
        assert!(state::load(&dir)?.is_some());
    }
    let mut previous = state::load(&dir)?.context("missing enrollment")?;
    execute(Cli::try_parse_from([
        "maana",
        "--json",
        "uninstall",
        "--apply",
    ])?)?;
    assert!(state::load(&dir)?.is_none());
    assert_eq!(fs::read_to_string(&file)?, "unmanaged");
    previous.agents.push("cursor".into());
    state::save(&dir, &previous)?;
    let foreign = root.join(".cursor/mcp.json");
    state::write(&foreign, b"broken json")?;
    let error = execute(Cli::try_parse_from([
        "maana",
        "--json",
        "uninstall",
        "--apply",
    ])?)
    .err()
    .context("missing partial uninstall error")?;
    assert_eq!(
        error
            .downcast_ref::<crate::Failure>()
            .context("missing failure")?
            .code,
        6
    );
    assert!(state::load(&dir)?.is_none());
    assert_eq!(fs::read_to_string(foreign)?, "broken json");
    fs::remove_file(&file)?;
    fs::create_dir(&file)?;
    assert!(stop().is_err());
    fs::remove_dir(&file)?;
    assert!(start_with("/usr/bin/false").is_err());
    assert!(!file.exists());
    start_with("/usr/bin/true")?;
    assert_eq!(fs::read_to_string(&file)?, definition);
    start()?;
    stop_with("/usr/bin/true")?;
    assert!(!file.exists());
    Ok(())
}
