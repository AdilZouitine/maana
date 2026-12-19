use crate::{Api, sync};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub version: u8,
    pub server: String,
    pub token: String,
    pub device: String,
    pub handle: String,
    pub policy: sync::Policy,
    pub agents: Vec<String>,
    pub last_sync: Option<u64>,
    pub last_error: Option<u8>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u8,
    server: String,
    device: String,
}
impl State {
    pub fn api(&self) -> Result<Api> {
        Api::new(&self.server, &self.token)
    }
}

pub fn home() -> Result<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME").context("HOME is unset")?);
    ensure!(home.is_absolute(), "HOME must be absolute");
    Ok(home)
}

fn host() -> Result<String> {
    #[cfg(target_os = "macos")]
    let key = {
        let out = std::process::Command::new("/usr/sbin/ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()?;
        String::from_utf8(out.stdout)?
            .lines()
            .find(|line| line.contains("\"IOPlatformUUID\""))
            .and_then(|line| line.split('"').nth(3))
            .context("missing device identifier")?
            .to_owned()
    };
    #[cfg(not(target_os = "macos"))]
    let key = fs::read_to_string("/etc/machine-id")
        .or_else(|_| fs::read_to_string("/var/lib/dbus/machine-id"))
        .context("missing device identifier")?;
    ensure!(key.trim().len() >= 16, "invalid device identifier");
    Ok(format!("{:x}", Sha256::digest(key.trim().as_bytes())))
}

pub fn dir() -> Result<PathBuf> {
    let root = env::var_os("MAANA_HOME")
        .map(PathBuf::from)
        .unwrap_or(home()?.join(".maana"));
    ensure!(root.is_absolute(), "MAANA_HOME must be absolute");
    let dir = root.join(host()?);
    validate_path(&dir)?;
    Ok(dir)
}

pub fn validate_path(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && !path
                .components()
                .any(|c| c == std::path::Component::ParentDir),
        "unsafe path"
    );
    for parent in path.ancestors() {
        #[cfg(target_os = "macos")]
        if [Path::new("/var"), Path::new("/tmp")].contains(&parent) {
            continue;
        }
        if let Ok(meta) = parent.symlink_metadata() {
            ensure!(
                !meta.is_symlink(),
                "refusing symbolic link at {}",
                parent.display()
            );
            ensure!(
                !meta.is_dir() || !parent.join(".git").try_exists()?,
                "refusing to write inside a Git repository"
            );
        }
    }
    Ok(())
}

pub fn lock(dir: &Path, name: &str, wait: bool) -> Result<File> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    private(dir)?;
    let path = dir.join(name);
    validate_path(&path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    if wait {
        file.lock()?;
    } else {
        file.try_lock().context("daemon is already running")?;
    }
    Ok(file)
}

fn private(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(
        !meta.is_symlink()
            && meta.uid() == rustix::process::getuid().as_raw()
            && meta.mode() & 0o077 == 0,
        "unsafe permissions on {}",
        path.display()
    );
    Ok(())
}

pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    validate_path(path)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

pub fn load(dir: &Path) -> Result<Option<State>> {
    if !dir.try_exists()? {
        return Ok(None);
    }
    private(dir)?;
    let path = dir.join("state.json");
    let config = dir.join("config.toml");
    if !path.try_exists()? && !config.try_exists()? {
        return Ok(None);
    }
    private(&path)?;
    private(&config)?;
    let settings: Settings = toml::from_str(&fs::read_to_string(config)?)
        .map_err(|_| crate::failure(5, "invalid device configuration"))?;
    let state: State = serde_json::from_slice(&fs::read(path)?).context("invalid device state")?;
    ensure!(
        state.version == 1
            && settings.version == 1
            && !state.token.is_empty()
            && state.device == settings.device
            && state.server == settings.server,
        "invalid or incompatible device state"
    );
    Ok(Some(state))
}
pub fn save(dir: &Path, state: &State) -> Result<()> {
    let config = dir.join("config.toml");
    if !config.try_exists()? {
        let settings = Settings {
            version: 1,
            server: state.server.clone(),
            device: state.device.clone(),
        };
        write(&config, toml::to_string(&settings)?.as_bytes())?;
    }
    write(&dir.join("state.json"), &serde_json::to_vec(state)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn credentials_are_private_and_bound_to_the_declared_device() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path().join("device");
        let _lock = lock(&root, "daemon.lock", false)?;
        assert!(lock(&root, "daemon.lock", false).is_err());
        let mut state = State {
            version: 1,
            server: "https://example.invalid".into(),
            token: "synthetic-credential".into(),
            device: "first".into(),
            handle: "sam".into(),
            policy: Default::default(),
            agents: vec![],
            last_sync: None,
            last_error: None,
        };
        save(&root, &state)?;
        let config = fs::read_to_string(root.join("config.toml"))?;
        assert!(!config.contains(&state.token));
        assert_eq!(load(&root)?.context("device missing")?.token, state.token);
        for (version, server, token, device) in [
            (2, "https://example.invalid", "synthetic", "first"),
            (1, "https://other.invalid", "synthetic", "first"),
            (1, "https://example.invalid", "", "first"),
            (1, "https://example.invalid", "synthetic", "second"),
        ] {
            state.version = version;
            state.server = server.into();
            state.token = token.into();
            state.device = device.into();
            save(&root, &state)?;
            assert!(load(&root).is_err());
        }
        let path = root.join("state.json");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(private(&path).is_err());
        assert!(validate_path(&root.join("../other")).is_err());
        fs::create_dir(root.join(".git"))?;
        assert!(write(&path, b"unsafe").is_err());
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/support/state_boundaries.rs"]
mod boundary_tests;
