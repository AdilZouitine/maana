use crate::state;
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::PathBuf,
    process::{Command, Stdio},
};

fn unit() -> Result<(PathBuf, String)> {
    let binary = env::current_exe()?.canonicalize()?;
    let path = binary.to_str().context("invalid executable path")?;
    ensure!(
        !path.contains(['\n', '\r', '"', '%', '$', '\\', '&', '<', '>']),
        "unsupported service path"
    );
    let home = state::home()?;
    #[cfg(target_os = "macos")]
    return Ok((
        home.join("Library/LaunchAgents/org.maana.sync.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>org.maana.sync</string>
<key>ProgramArguments</key><array><string>{path}</string><string>daemon</string><string>--foreground</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
        ),
    ));
    #[cfg(not(target_os = "macos"))]
    Ok((
        home.join(".config/systemd/user/maana.service"),
        format!(
            "[Unit]\nDescription=Maana sync\n[Service]\nExecStart=\"{path}\" daemon --foreground\n[Install]\nWantedBy=default.target\n"
        ),
    ))
}

#[cfg(target_os = "macos")]
const MANAGER: &str = "/bin/launchctl";
#[cfg(not(target_os = "macos"))]
const MANAGER: &str = "/usr/bin/systemctl";

fn toggle(manager: &str, enable: bool, path: &std::path::Path) -> Result<()> {
    let mut cmd = Command::new(manager);
    #[cfg(target_os = "macos")]
    cmd.arg(if enable { "bootstrap" } else { "bootout" })
        .arg(format!("gui/{}", rustix::process::getuid().as_raw()))
        .arg(path);
    #[cfg(not(target_os = "macos"))]
    cmd.args(["--user", if enable { "enable" } else { "disable" }, "--now"])
        .arg(path.file_name().context("missing service name")?);
    ensure!(
        cmd.stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success(),
        "user service manager unavailable"
    );
    Ok(())
}

pub fn start() -> Result<()> {
    start_with(MANAGER)
}

fn start_with(manager: &str) -> Result<()> {
    ensure!(
        env::var_os("MAANA_HOME").is_none(),
        "custom state directory needs foreground mode"
    );
    let (path, text) = unit()?;
    state::validate_path(&path)?;
    if path.try_exists()? {
        ensure!(fs::read_to_string(&path)? == text, "service name occupied");
        return Ok(());
    }
    state::write(&path, text.as_bytes())?;
    if let Err(e) = toggle(manager, true, &path) {
        fs::remove_file(path)?;
        return Err(e);
    }
    Ok(())
}

pub fn stop() -> Result<()> {
    stop_with(MANAGER)
}

fn stop_with(manager: &str) -> Result<()> {
    let (path, text) = unit()?;
    if path.try_exists()? && fs::read_to_string(&path)? == text {
        state::validate_path(&path)?;
        let _ = toggle(manager, false, &path);
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/support/service.rs"]
mod tests;
