use super::*;
use rustix::fs::{CWD, Dir, Mode, OFlags, openat};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Component;

const MAX_FILE: u64 = 134_217_728; // 128 MiB
const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK);
const MAX_DEPTH: usize = 16;

pub(super) fn root(provider: &str) -> Result<PathBuf> {
    let (home, directory, subdir) = match provider {
        "codex" => ("CODEX_HOME", ".codex", "sessions"),
        "claude" => ("CLAUDE_CONFIG_DIR", ".claude", "projects"),
        "cursor" => ("CURSOR_HOME", ".cursor", "projects"),
        _ => bail!("unknown source"),
    };
    let key = format!("MAANA_{}_ROOT", provider.to_ascii_uppercase());
    let path = if let Some(path) = std::env::var_os(key) {
        PathBuf::from(path)
    } else {
        std::env::var_os(home)
            .map(PathBuf::from)
            .unwrap_or(
                PathBuf::from(std::env::var_os("HOME").context("missing HOME")?).join(directory),
            )
            .join(subdir)
    };
    ensure!(
        path.is_absolute() && path.parent().is_some(),
        "invalid source root"
    );
    Ok(path)
}

fn owned(owner: u32) -> Result<()> {
    ensure!(
        owner == rustix::process::geteuid().as_raw(),
        "source owner mismatch"
    );
    Ok(())
}

fn open_dir(root: &Path) -> Result<File> {
    ensure!(
        root.is_absolute() && root.parent().is_some(),
        "invalid source root"
    );
    let flags = DIRECTORY_FLAGS;
    let mut folder = File::from(openat(CWD, "/", flags, Mode::empty())?);
    for part in root.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                folder = File::from(openat(&folder, name, flags, Mode::empty())?);
            }
            _ => bail!("invalid source root"),
        }
    }
    owned(folder.metadata()?.uid())?;
    Ok(folder)
}

fn snapshot(dir: &File, name: &OsStr) -> Result<Vec<u8>> {
    let flags = FILE_FLAGS;
    let mut file = File::from(openat(dir, name, flags, Mode::empty())?);
    let before = file.metadata()?;
    owned(before.uid())?;
    ensure!(
        before.is_file() && before.nlink() == 1 && before.len() <= MAX_FILE,
        "unsupported source file"
    );
    let mut bytes = Vec::new();
    (&mut file).take(before.len()).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    let current = File::from(openat(dir, name, flags, Mode::empty())?).metadata()?;
    ensure!(
        before.len() == bytes.len() as u64
            && before.len() == after.len()
            && before.ctime() == after.ctime()
            && before.ctime_nsec() == after.ctime_nsec()
            && before.dev() == current.dev()
            && before.ino() == current.ino()
            && current.nlink() == 1,
        "source changed during read"
    );
    Ok(bytes)
}

pub(super) fn read(session: &Session) -> Result<Vec<u8>> {
    let dir = open_dir(session.path.parent().context("missing directory")?)?;
    let data = snapshot(&dir, session.path.file_name().context("missing file")?)?;
    ensure!(
        digest(&data) == session.digest,
        "source changed before upload"
    );
    Ok(data)
}

pub(super) fn scan(roots: &BTreeMap<String, PathBuf>) -> Result<Inventory> {
    let mut seen = Inventory::default();
    for (provider, path) in roots {
        ensure!(
            matches!(provider.as_str(), "cursor" | "codex" | "claude"),
            "unknown source"
        );
        let dir = open_dir(path).context("cannot open source root securely")?;
        walk(&dir, path, provider, 0, &mut seen)?;
    }
    Ok(seen)
}

fn walk(dir: &File, path: &Path, provider: &str, depth: usize, seen: &mut Inventory) -> Result<()> {
    ensure!(depth <= MAX_DEPTH, "source nesting limit exceeded");
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes().starts_with(b".") {
            continue;
        }
        let child = path.join(name);
        let stat = rustix::fs::statat(dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)?;
        let ty = rustix::fs::FileType::from_raw_mode(stat.st_mode);
        match ty {
            rustix::fs::FileType::Directory => {
                let flags = DIRECTORY_FLAGS;
                let folder = File::from(openat(dir, name, flags, Mode::empty())?);
                owned(folder.metadata()?.uid())?;
                walk(&folder, &child, provider, depth + 1, seen)?;
            }
            rustix::fs::FileType::RegularFile
                if child.extension().is_some_and(|s| s == "jsonl") =>
            {
                let fingerprint = digest(child.as_os_str().as_bytes());
                let bytes =
                    snapshot(dir, name).context("unreadable, unstable or oversized transcript")?;
                if let Some(mut item) = parse(&bytes, provider) {
                    item.path = child;
                    item.path_hash = fingerprint;
                    let key = item.key();
                    if let Some(first) = seen.sessions.get(&key)
                        && (first.digest != item.digest || first.repo != item.repo)
                    {
                        seen.ambiguous.insert(key.clone());
                    }
                    seen.sessions.insert(key, item);
                } else {
                    seen.unknown.insert(fingerprint);
                }
            }
            rustix::fs::FileType::Symlink => {
                seen.unknown.insert(digest(child.as_os_str().as_bytes()));
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn repository(value: &str) -> Option<String> {
    let name = value.trim_end_matches('/').trim_end_matches(".git");
    let name = name
        .strip_prefix("https://github.com/")
        .or_else(|| name.strip_prefix("git@github.com:"))
        .or_else(|| name.strip_prefix("ssh://git@github.com/"))
        .unwrap_or(name);
    if name.split('/').count() < 2
        || name.split('/').any(|p| {
            p.is_empty()
                || matches!(p, "." | "..")
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    {
        return None;
    }
    Some(name.to_string())
}

// Read only local origin metadata. Never execute hooks or evaluate git includes.
fn origin(cwd: &str) -> Option<(String, PathBuf)> {
    let cwd = Path::new(cwd);
    if !cwd.is_absolute() {
        return None;
    }
    let cwd = cwd.canonicalize().ok()?;
    for repo in cwd.ancestors() {
        let git = repo.join(".git");
        if !git.exists() {
            continue;
        }
        let folder = open_dir(&git).ok()?;
        let data = snapshot(&folder, OsStr::new("config")).ok()?;
        let mut active = false;
        let mut found = None;
        for line in std::str::from_utf8(&data).ok()?.lines().map(str::trim) {
            if line.starts_with('[') {
                active = line == "[remote \"origin\"]";
            }
            if active
                && let Some((key, value)) = line.split_once('=')
                && key.trim() == "url"
            {
                if found.is_some() {
                    return None;
                }
                found = Some(repository(value.trim())?);
            }
        }
        return Some((found?, repo.to_owned()));
    }
    None
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

pub(super) fn parse(bytes: &[u8], provider: &str) -> Option<Session> {
    let mut ids = BTreeSet::new();
    let mut repos = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    let mut first = None;
    let mut lines = bytes.split(|b| *b == b'\n').peekable();
    while let Some(line) = lines.next() {
        if line.is_empty() {
            continue;
        }
        let event: Value = match serde_json::from_slice(line) {
            Ok(value) => value,
            Err(_) if lines.peek().is_none() => break,
            Err(_) => return None,
        };
        let row = if provider == "codex" && event["type"] == "session_meta" {
            &event["payload"]
        } else {
            &event
        };
        if !row.is_object() {
            return None;
        }
        if let Some(id) = match provider {
            "codex" if event["type"] == "session_meta" => Some(row["id"].as_str()?),
            "codex" => None,
            "cursor" | "claude" => row["sessionId"]
                .as_str()
                .or_else(|| row["session_id"].as_str()),
            _ => return None,
        } {
            if !valid_id(id) {
                return None;
            }
            ids.insert(id.to_owned());
        }
        if first.is_none()
            && let Some(ts) = row["timestamp"]
                .as_str()
                .or_else(|| event["timestamp"].as_str())
        {
            first = ts.parse::<jiff::Timestamp>().ok().map(|t| t.as_second());
        }
        for item in [
            &row["repo"],
            &row["repository"],
            &row["git"]["repository_url"],
            &row["git"]["repositoryUrl"],
        ] {
            if !item.is_null() {
                repos.insert(repository(item.as_str()?)?);
            }
        }
        for dir in [&row["cwd"], &row["payload"]["cwd"]] {
            if !dir.is_null() {
                dirs.insert(dir.as_str()?.to_owned());
            }
        }
    }
    if ids.len() != 1 {
        return None;
    }
    for dir in dirs {
        if let Some((name, path)) = origin(&dir) {
            repos.insert(name);
            paths.insert(path);
        } else {
            return None;
        }
    }
    if repos.len() != 1 {
        return None;
    }
    Some(Session {
        provider: provider.into(),
        native_id: ids.pop_first()?,
        repo: repos.pop_first()?,
        started: first,
        clones: paths,
        digest: digest(bytes),
        size: bytes.len(),
        path: PathBuf::new(),
        path_hash: String::new(),
    })
}

#[cfg(test)]
#[path = "../../tests/support/source_boundaries.rs"]
mod boundary_tests;
