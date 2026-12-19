mod sources;
mod upload;
mod watcher;

use crate::Api;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
pub(crate) use watcher::watch;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    roots: BTreeMap<String, PathBuf>,
    repos: BTreeSet<String>,
    history: String,
    blocked: BTreeSet<String>,
    baseline: BTreeSet<String>,
    unknown_paths: BTreeSet<String>,
    paused: bool,
    reference: Option<BTreeMap<String, String>>,
    remote_ids: BTreeMap<String, String>,
    last_success: Option<i64>,
}

#[derive(Default)]
struct Inventory {
    sessions: BTreeMap<String, Session>,
    ambiguous: BTreeSet<String>,
    unknown: BTreeSet<String>,
}

struct Session {
    provider: String,
    repo: String,
    native_id: String,
    started: Option<i64>,
    clones: BTreeSet<PathBuf>,
    digest: String,
    path: PathBuf,
    path_hash: String,
    size: usize,
}

impl Session {
    fn key(&self) -> String {
        format!("{}:{}", self.provider, self.native_id)
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

pub(crate) fn enabled(policy: &Policy) -> bool {
    !policy.roots.is_empty()
        && !policy.repos.is_empty()
        && !policy.paused
        && policy.reference.is_none()
        && matches!(policy.history.as_str(), "none" | "7d" | "30d" | "all")
}

fn select(
    roots: BTreeMap<String, PathBuf>,
    repos: &[String],
    history: &str,
) -> Result<(Policy, Value)> {
    select_at(roots, repos, history, now())
}

fn select_at(
    roots: BTreeMap<String, PathBuf>,
    repos: &[String],
    history: &str,
    selected_at: i64,
) -> Result<(Policy, Value)> {
    ensure!(
        !roots.is_empty() && !repos.is_empty(),
        "select a source and a repository"
    );
    let history = match history {
        "7" | "7d" => "7d",
        "30" | "30d" => "30d",
        "all" => "all",
        "none" => "none",
        _ => bail!("history must be none, 7d, 30d or all"),
    };
    let repos = repos
        .iter()
        .map(|name| sources::repository(name).context("invalid repository, use owner/name"))
        .collect::<Result<BTreeSet<_>>>()?;
    let inventory = sources::scan(&roots)?;
    let mut policy = Policy {
        roots,
        repos,
        history: history.into(),
        unknown_paths: inventory.unknown,
        ..Policy::default()
    };
    let cutoff = selected_at
        - if history == "7d" {
            7 * 86400
        } else {
            30 * 86400
        };
    let mut clones = BTreeSet::new();
    let mut sizes = Vec::new();
    for (key, session) in &inventory.sessions {
        if policy.repos.contains(&session.repo) {
            clones.extend(&session.clones);
        }
        if !policy.repos.contains(&session.repo)
            || inventory.ambiguous.contains(key)
            || history == "none"
            || (history != "all"
                && session
                    .started
                    .is_none_or(|t| t < cutoff || t > selected_at))
        {
            policy.baseline.insert(key.clone());
        } else {
            sizes.push(session.size);
        }
    }
    let preview = json!({"sources":policy.roots,"repositories":policy.repos,
        "clones":clones,"history":history,"sessions":sizes.len(),
        "bytes":sizes.iter().sum::<usize>(),"excluded":policy.baseline.len()+policy.unknown_paths.len(),
        "warning":"Full transcripts may contain secrets, commands and tool output. All team members can read them. Selection includes all clones of each repository."});
    Ok((policy, preview))
}

pub(crate) fn configure(
    sources: &[String],
    repos: &[String],
    history: &str,
) -> Result<(Policy, Value)> {
    let roots = sources
        .iter()
        .map(|provider| Ok((provider.to_owned(), sources::root(provider)?)))
        .collect::<Result<_>>()?;
    select(roots, repos, history)
}

pub(crate) fn reconfigure(old: &Policy, new: &mut Policy) -> Result<()> {
    ensure!(
        !old.paused || old.reference.is_none(),
        "sharing paused, run maana on before changing selection"
    );
    if enabled(old)
        && old.roots == new.roots
        && old.repos == new.repos
        && old.history == new.history
    {
        *new = old.clone();
    } else {
        new.blocked.extend(old.blocked.clone());
        new.remote_ids.extend(old.remote_ids.clone());
        new.unknown_paths.extend(old.unknown_paths.clone());
    }
    Ok(())
}

pub(crate) fn status(policy: &Policy) -> Value {
    json!({"enabled":enabled(policy),"paused":policy.paused,"sources":policy.roots.keys().collect::<Vec<_>>(),
        "repos":policy.repos,"excluded":policy.blocked.len(),"history":policy.history,
        "last_success":policy.last_success,"needs_selection":policy.paused && policy.reference.is_none()})
}

/// Clear publication authority without opening any source files.
pub(crate) fn disable(policy: &mut Policy) {
    policy.roots.clear();
    policy.repos.clear();
    policy.reference = None;
    policy.paused = false;
}

/// Persist this value before taking an inventory. If interrupted, a fresh
/// selection is required and a daemon restart cannot publish anything.
pub(crate) fn pending_pause(policy: &Policy) -> Policy {
    Policy {
        paused: true,
        reference: None,
        ..policy.clone()
    }
}

pub(crate) fn pause(policy: &mut Policy) -> Result<Value> {
    if enabled(policy) {
        policy.paused = true;
        policy.reference = sources::scan(&policy.roots).ok().map(|inventory| {
            policy.unknown_paths.extend(inventory.unknown);
            policy.blocked.extend(inventory.ambiguous);
            inventory
                .sessions
                .into_iter()
                .map(|(key, item)| (key, item.digest))
                .collect()
        });
    }
    Ok(status(policy))
}

pub(crate) fn resume(policy: &mut Policy) -> Result<Value> {
    if policy.paused {
        let baseline = policy
            .reference
            .as_ref()
            .context("missing pause inventory, reselect repositories")?;
        let current = sources::scan(&policy.roots)?;
        policy.unknown_paths.extend(current.unknown);
        policy.blocked.extend(current.ambiguous);
        for (key, prior) in baseline {
            if current
                .sessions
                .get(key)
                .is_none_or(|item| &item.digest != prior)
            {
                policy.blocked.insert(key.clone());
            }
        }
        for key in current.sessions.keys() {
            if !baseline.contains_key(key) {
                policy.blocked.insert(key.clone());
            }
        }
        policy.reference = None;
        policy.paused = false;
    }
    Ok(status(policy))
}

pub(crate) fn exclude(policy: &mut Policy, id: &str) -> Result<Value> {
    let key = if let Some(key) = policy.remote_ids.get(id) {
        key.clone()
    } else {
        sources::scan(&policy.roots)?
            .sessions
            .remove(id)
            .context("unknown session, use a local ID from maana sync --dry-run or a synced ID")?
            .key()
    };
    policy.blocked.insert(key);
    Ok(
        json!({"excluded":id,"warning":"An existing remote copy remains readable. Use maana delete with its server ID to withdraw it."}),
    )
}

fn admitted(policy: &Policy, key: &str, session: &Session) -> bool {
    policy.repos.contains(&session.repo)
        && !policy.baseline.contains(key)
        && !policy.blocked.contains(key)
        && !policy.unknown_paths.contains(&session.path_hash)
}

fn candidates(policy: &Policy) -> Result<(Vec<Session>, usize)> {
    if !enabled(policy) {
        return Ok((Vec::new(), 0));
    }
    let inventory = sources::scan(&policy.roots)?;
    let total = inventory.sessions.len() + inventory.unknown.len();
    let sessions: Vec<_> = inventory
        .sessions
        .into_iter()
        .filter_map(|(key, session)| {
            (admitted(policy, &key, &session) && !inventory.ambiguous.contains(&key))
                .then_some(session)
        })
        .collect();
    let excluded = total - sessions.len();
    Ok((sessions, excluded))
}

pub(crate) fn run(policy: &mut Policy, api: &impl upload::Remote, dry_run: bool) -> Result<Value> {
    let (sessions, excluded) = candidates(policy)?;
    let mut rows = Vec::new();
    let mut uploaded = 0;
    for session in &sessions {
        let key = session.key();
        let mut row = json!({"local_id":key,"repo":session.repo,"bytes":session.size});
        if !dry_run {
            let bytes = sources::read(session)?;
            if let Some((id, count)) = upload::send(api, session, &bytes)? {
                policy.remote_ids.insert(id.clone(), key);
                uploaded += count;
                row["id"] = Value::String(id);
                row["uploaded"] = json!(count);
            } else {
                policy.blocked.insert(key);
                row["status"] = json!("DELETED");
            }
        }
        rows.push(row);
    }
    if !dry_run && enabled(policy) {
        policy.last_success = Some(now());
    }
    Ok(
        json!({"dry_run":dry_run,"enabled":enabled(policy),"paused":policy.paused,"eligible":sessions.len(),
        "excluded":excluded,"bytes":sessions.iter().map(|s|s.size).sum::<usize>(),"uploaded":uploaded,"sessions":rows}),
    )
}

#[cfg(test)]
fn eligible(policy: &Policy) -> Result<Vec<Session>> {
    Ok(candidates(policy)?.0)
}

#[cfg(test)]
#[path = "../../tests/support/sync.rs"]
mod tests;
