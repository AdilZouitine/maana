mod config;
mod http;
mod read;
mod service;
mod state;
mod sync;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use http::Api;
use serde_json::{Value, json};
use state::State;
use std::{
    fmt, fs,
    io::{self, IsTerminal, Read, Write},
    path::Path,
    process::ExitCode,
};

#[derive(Debug)]
struct Failure {
    code: u8,
    message: String,
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Failure {}
fn failure(code: u8, message: impl Into<String>) -> anyhow::Error {
    Failure {
        code,
        message: message.into(),
    }
    .into()
}

#[derive(Parser)]
#[command(
    version,
    about = "Search shared development sessions. Publishing requires explicit consent.",
    max_term_width = 80
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    non_interactive: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}
#[derive(Subcommand)]
enum Cmd {
    /// Show local connection and sharing status
    #[command(after_help = "Example: maana status")]
    Status,
    /// Connect a device using a one-time invitation
    #[command(after_help = "Example: maana init --server https://team.example.org --agent codex")]
    Init(Setup),
    /// Change integrations or explicitly select repositories
    #[command(
        after_help = "Example: maana configure --mode share --source codex --repo org/app --dry-run"
    )]
    Configure(Setup),
    #[command(flatten)]
    Query(read::Command),
    /// Reconcile approved sessions once
    #[command(after_help = "Example: maana sync --dry-run")]
    Sync {
        #[arg(long)]
        dry_run: bool,
    },
    /// Pause local uploads
    #[command(after_help = "Example: maana off")]
    Off,
    /// Resume, excluding new and changed sessions
    #[command(after_help = "Example: maana on")]
    On,
    /// Permanently exclude a local session
    #[command(after_help = "Example: maana exclude codex:SESSION")]
    Exclude { id: String },
    /// Withdraw a remote session and prevent automatic reimport
    #[command(after_help = "Example: maana delete SESSION --dry-run")]
    Delete {
        id: String,
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long, alias = "yes")]
        apply: bool,
    },
    /// Verify device, connectivity and MCP
    #[command(after_help = "Example: maana doctor --json")]
    Doctor,
    /// Follow selected sources until interrupted
    #[command(after_help = "Example: maana daemon --foreground")]
    Daemon {
        #[arg(long, required = true)]
        foreground: bool,
    },
    /// Forget local access and remove managed integrations
    #[command(after_help = "Example: maana uninstall --apply")]
    Uninstall {
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long, alias = "yes")]
        apply: bool,
    },
}
#[derive(Args, Default)]
struct Setup {
    #[arg(long)]
    server: Option<String>,
    #[arg(long)]
    token_stdin: bool,
    #[arg(long,value_parser=["read","share"])]
    mode: Option<String>,
    #[arg(long)]
    agent: Vec<String>,
    #[arg(long)]
    source: Vec<String>,
    #[arg(long)]
    repo: Vec<String>,
    #[arg(long, default_value = "none")]
    history: String,
    #[arg(long, conflicts_with = "apply")]
    dry_run: bool,
    #[arg(long)]
    apply: bool,
    /// Register the per-user background service
    #[arg(long)]
    service: bool,
}

fn ask(text: &str) -> Result<String> {
    eprint!("{text} ");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}
fn confirm(text: &str) -> Result<bool> {
    Ok(matches!(ask(text)?.to_lowercase().as_str(), "y" | "yes"))
}

fn required(state: Option<State>) -> Result<State> {
    state.ok_or_else(|| failure(3, "not connected, run maana init --server URL"))
}
fn identity(api: &Api, token: &str) -> Result<Value> {
    ensure!(
        !token.is_empty() && token.len() <= 1024,
        "invalid invitation"
    );
    api.post("/v1/devices", &json!({"invitation":token}))
}
fn invitation(
    token_stdin: bool,
    interactive: bool,
    prompt: impl FnOnce(&'static str) -> io::Result<String>,
) -> Result<String> {
    let mut token = String::new();
    if token_stdin {
        io::stdin()
            .take(1026)
            .read_to_string(&mut token)
            .context("cannot read invitation")?;
    } else if interactive {
        token = prompt("Invitation: ")?;
    } else {
        return Err(failure(2, "use --token-stdin to supply the invitation"));
    }
    Ok(token)
}

fn setup(mut opts: Setup, init: bool, interactive: bool, dir: &Path) -> Result<Value> {
    let previous = state::load(dir)?;
    let server = match opts
        .server
        .as_deref()
        .or_else(|| previous.as_ref().map(|s| s.server.as_str()))
    {
        Some(url) => http::endpoint(url)?,
        None if interactive => http::endpoint(&ask("Server URL:")?)?,
        None => return Err(failure(2, "--server is required")),
    };
    if let Some(old) = &previous {
        ensure!(
            server == old.server,
            "uninstall local access before switching servers"
        )
    }
    if interactive && !opts.dry_run {
        if opts.mode.is_none() && init {
            opts.mode = Some(
                if confirm("Share sessions as well as searching? [y/N]")? {
                    "share"
                } else {
                    "read"
                }
                .into(),
            );
        }
        if opts.agent.is_empty() {
            for name in ["codex", "cursor", "claude"] {
                let path = config::path(name)?;
                if (path.exists() || (name != "claude" && path.parent().is_some_and(Path::exists)))
                    && confirm(&format!("Connect {name} via MCP? [y/N]"))?
                {
                    opts.agent.push(name.to_owned());
                }
            }
        }
    }
    let share = opts.mode.as_deref() == Some("share");
    if !share
        && (!opts.source.is_empty()
            || !opts.repo.is_empty()
            || opts.service
            || opts.history != "none")
    {
        return Err(failure(2, "select --mode share to configure publication"));
    }
    if share && interactive && !opts.dry_run {
        if opts.source.is_empty() {
            opts.source = ask("Read sources (codex, claude, cursor, space separated):")?
                .split_whitespace()
                .map(str::to_owned)
                .collect();
        }
        if opts.repo.is_empty() {
            opts.repo = ask("Share repositories (owner/name, space separated):")?
                .split_whitespace()
                .map(str::to_owned)
                .collect();
        }
        if opts.history == "none" {
            let choice = ask("History [none], 7d, 30d or all:")?;
            if !choice.is_empty() {
                opts.history = choice;
            }
        }
        if !opts.service {
            opts.service = confirm("Install a background service on this machine? [y/N]")?;
        }
    }
    if share && (opts.source.is_empty() || opts.repo.is_empty()) {
        return Err(failure(2, "--source and --repo are required for sharing"));
    }
    let mut edits = Vec::new();
    for agent in &opts.agent {
        let edit = config::plan(agent, false)?;
        if !edits.iter().any(|e: &config::Edit| e.path == edit.path) {
            edits.push(edit);
        }
    }
    let mut policy = previous
        .as_ref()
        .map(|s| s.policy.clone())
        .unwrap_or_default();
    let preview = if share {
        let (mut selection, plan) = sync::configure(&opts.source, &opts.repo, &opts.history)?;
        sync::reconfigure(&policy, &mut selection)?;
        policy = selection;
        plan
    } else {
        if opts.mode.as_deref() == Some("read") {
            sync::disable(&mut policy);
        }
        sync::status(&policy)
    };
    let changes = edits
        .iter()
        .map(|e| json!({"agent":e.agent,"path":e.path,"changed":e.changed()}))
        .collect::<Vec<_>>();
    let mut result = json!({"server":server,"integrations":changes,"sharing":preview,"uploads":0,"service":opts.service,"dry_run":opts.dry_run});
    if opts.dry_run {
        return Ok(result);
    }
    if interactive && !opts.apply {
        eprintln!("{}", serde_json::to_string_pretty(&result)?);
        let question = if share {
            "Start sharing? [y/N]"
        } else {
            "Apply? [y/N]"
        };
        if !confirm(question)? {
            return Ok(json!({"cancelled":true}));
        }
    } else if share && !opts.apply {
        return Err(failure(
            2,
            "review --dry-run, then explicitly pass --apply to share",
        ));
    }
    let mut state = if let Some(existing) = previous {
        existing.api()?.verify()?;
        existing
    } else {
        if !init {
            return Err(failure(3, "run maana init first"));
        }
        let token = invitation(opts.token_stdin, interactive, rpassword::prompt_password)?;
        let auth = identity(&Api::new(&server, "")?, token.trim())?;
        let get = |key: &str| {
            auth[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .context("invalid enrollment response")
        };
        let s = State {
            server,
            version: 1,
            device: get("device")?,
            token: get("token")?,
            handle: get("handle")?,
            agents: vec![],
            policy: Default::default(),
            last_sync: None,
            last_error: None,
        };
        state::save(dir, &s)?;
        s.api()?.verify()?;
        s
    };
    for edit in edits {
        edit.apply().map_err(|_| {
            failure(
                6,
                format!("connected, retry maana configure --agent {}", edit.agent),
            )
        })?;
        if edit.changed() && !state.agents.contains(&edit.agent) {
            state.agents.push(edit.agent);
            state::save(dir, &state)?;
        }
    }
    result["mcp"] = read::check()
        .map_err(|_| failure(6, "device connected, MCP check failed, run maana doctor"))?;
    state.policy = policy;
    state::save(dir, &state)?;
    if opts.service {
        service::start()
            .map_err(|_| failure(6, "selection saved, use maana daemon --foreground"))?;
    }
    result["next"] = json!(if share && !opts.service {
        "Run maana sync or maana daemon --foreground"
    } else if result["mcp"]["empty"] == true {
        "No sessions shared yet"
    } else {
        "Try asking your agent to list shared sessions"
    });
    Ok(result)
}

fn reconcile(dir: &Path, mut state: State, dry_run: bool) -> Result<Value> {
    let api = state.api()?;
    if !dry_run && sync::enabled(&state.policy) {
        // Do not admit uploads if the policy cannot be durably stored.
        state::save(dir, &state)?;
    }
    let result = sync::run(&mut state.policy, &api, dry_run);
    if !dry_run {
        state.last_error = result.as_ref().err().map(error_code);
        if result.is_ok() && sync::enabled(&state.policy) {
            state.last_sync = Some(std::time::UNIX_EPOCH.elapsed()?.as_secs());
        }
        state::save(dir, &state)?;
    }
    result
}

fn execute(cli: Cli) -> Result<Option<Value>> {
    let interactive = !cli.non_interactive
        && !cli.json
        && io::stdin().is_terminal()
        && io::stderr().is_terminal();
    let dir = state::dir()?;
    let cmd = cli.cmd.unwrap_or(Cmd::Status);
    // Take the writer lock exactly once. Only setup can create a device directory.
    let write = match &cmd {
        Cmd::Init(opts) | Cmd::Configure(opts) => !opts.dry_run,
        Cmd::Sync { dry_run: false }
        | Cmd::Off
        | Cmd::On
        | Cmd::Exclude { .. }
        | Cmd::Delete { dry_run: false, .. }
        | Cmd::Uninstall { dry_run: false, .. } => dir.try_exists()?,
        _ => false,
    };
    let _guard = write
        .then(|| state::lock(&dir, "write.lock", true))
        .transpose()?;
    let value = match cmd {
        Cmd::Init(opts) => setup(opts, true, interactive, &dir)?,
        Cmd::Configure(opts) => setup(opts, false, interactive, &dir)?,
        Cmd::Status => match state::load(&dir)? {
            None => json!({"connected":false,"sharing":false,"next":"maana init --server URL"}),
            Some(s) => {
                json!({"connected":true,"server":s.server,"device":s.device,"handle":s.handle,"agents":s.agents,"sharing":sync::status(&s.policy),"last_sync":s.last_sync,"last_error":s.last_error,"next":"maana doctor"})
            }
        },
        Cmd::Query(cmd) => {
            return read::execute(cmd, &required(state::load(&dir)?)?.api()?, cli.json);
        }
        Cmd::Doctor => {
            let s = required(state::load(&dir)?)?;
            let me = s.api()?.verify()?;
            let mcp = read::check().map_err(|_| failure(6, "MCP self-check failed"))?;
            let integrations=s.agents.iter().map(|a|json!({"agent":a,"configured":config::plan(a,false).is_ok_and(|edit|!edit.changed())})).collect::<Vec<_>>();
            json!({"identity":me,"version":1,"mcp":mcp,"integrations":integrations,"collector":sync::status(&s.policy),"last_error":s.last_error})
        }
        Cmd::Sync { dry_run } => reconcile(&dir, required(state::load(&dir)?)?, dry_run)?,
        Cmd::Off | Cmd::On | Cmd::Exclude { .. } => {
            let mut s = required(state::load(&dir)?)?;
            let value = match cmd {
                Cmd::Off => {
                    if sync::enabled(&s.policy) {
                        let active = sync::pending_pause(&s.policy);
                        let original = std::mem::replace(&mut s.policy, active);
                        state::save(&dir, &s)?;
                        s.policy = original;
                    }
                    sync::pause(&mut s.policy)?
                }
                Cmd::Exclude { id } => sync::exclude(&mut s.policy, &id)?,
                _ => sync::resume(&mut s.policy)?,
            };
            state::save(&dir, &s)?;
            value
        }
        Cmd::Delete { id, dry_run, apply } => {
            let mut s = required(state::load(&dir)?)?;
            if !dry_run && (apply || interactive && confirm("Delete the remote copy? [y/N]")?) {
                let result = s.api()?.delete(&id)?;
                if sync::exclude(&mut s.policy, &id).is_ok() {
                    state::save(&dir, &s)?;
                }
                result
            } else {
                json!({"id":id,"deleted":false,"next":"pass --apply to remove the central copy"})
            }
        }
        Cmd::Uninstall { dry_run, apply } => {
            if let Some(s) = state::load(&dir)? {
                if !dry_run && (apply || interactive && confirm("Forget local access? [y/N]")?) {
                    let mut incomplete = service::stop().is_err();
                    for agent in &s.agents {
                        incomplete |= config::plan(agent, true)
                            .and_then(|edit| edit.apply())
                            .is_err();
                    }
                    for name in ["state.json", "config.toml"] {
                        fs::remove_file(dir.join(name))?;
                    }
                    if incomplete {
                        return Err(failure(
                            6,
                            "local access removed, check modified agent or service settings",
                        ));
                    }
                    json!({"uninstalled":true,"remote_deleted":false})
                } else {
                    json!({"agents":s.agents,"next":"pass --apply to forget local access"})
                }
            } else {
                json!({"uninstalled":true})
            }
        }
        Cmd::Daemon { .. } => {
            let s = required(state::load(&dir)?)?;
            ensure!(sync::enabled(&s.policy), "sharing is disabled or paused");
            let _daemon = state::lock(&dir, "daemon.lock", false)?;
            sync::watch(&s.policy, || daemon_tick(&dir, &s.device))?;
            return Ok(None);
        }
    };
    Ok(Some(value))
}

fn daemon_tick(dir: &Path, device: &str) -> Result<bool> {
    let _guard = state::lock(dir, "write.lock", true)?;
    let Some(current) = state::load(dir)? else {
        return Ok(false);
    };
    if current.device != device {
        return Ok(false);
    }
    if sync::enabled(&current.policy) {
        reconcile(dir, current, false)?;
    }
    Ok(true)
}
// Machine-readable output never passes through the terminal formatter.
fn error_code(err: &anyhow::Error) -> u8 {
    err.downcast_ref::<Failure>().map_or(5, |f| f.code)
}
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect(),
        Value::Array(values) => values.iter().map(text).collect::<Vec<_>>().join(", "),
        Value::Null => String::from("unknown"),
        _ => value.to_string(),
    }
}

fn display(data: &Value) -> String {
    if let Some(items) = data["items"].as_array() {
        let mut lines = Vec::new();
        if items.is_empty() {
            lines.push("No matching sessions.".to_string());
        }
        for item in items {
            lines.push(format!(
                "{}  {}  {}  {}",
                text(&item["id"]),
                text(&item["author"]),
                text(&item["source"]),
                text(&item["repo"])
            ));
            lines.push(format!(
                "  {} ({})  {} bytes  revision {}",
                text(&item["date"]),
                text(&item["date_origin"]),
                text(&item["size"]),
                text(&item["revision"])
            ));
            if item["excerpt"].is_string() {
                lines.push(format!(
                    "  {} [{}..{})  {}",
                    text(&item["role"]),
                    text(&item["start"]),
                    text(&item["end"]),
                    text(&item["excerpt"])
                ));
            }
        }
        if let Some(cursor) = data["next_cursor"].as_str() {
            lines.push(format!(
                "More results available. Repeat with --cursor {cursor}"
            ));
        }
        return lines.join("\n");
    }
    if data["connected"] == false {
        return "Maana   Not connected\nNext    maana init --server URL".to_owned();
    }
    if data["connected"] == true {
        let sharing = &data["sharing"];
        let mode = if sharing["paused"] == true {
            "Paused"
        } else if sharing["enabled"] == true {
            "Enabled"
        } else {
            "Off"
        };
        let last = data["last_sync"]
            .as_i64()
            .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
            .map_or_else(|| "Never".to_owned(), |time| time.to_string());
        return format!(
            "Maana       {}\nAccount     {}\nDevice      {}\nAgents      {}\nSharing     {mode}\nRepos       {}\nLast sync   {last}\nLast error  {}\nNext        {}",
            text(&data["server"]),
            text(&data["handle"]),
            text(&data["device"]),
            text(&data["agents"]),
            text(&sharing["repos"]),
            data["last_error"]
                .as_u64()
                .map_or_else(|| "None".into(), |n| n.to_string()),
            text(&data["next"])
        );
    }
    if data["mcp"]["tested"] == true && data["server"].is_string() {
        let mut message = format!(
            "Maana   {}\nAccess  Connected\nMCP     Verified all four read tools\n",
            text(&data["server"])
        );
        if let Some(agents) = data["integrations"].as_array() {
            for agent in agents {
                message.push_str(&format!(
                    "{}  {}  {}\n",
                    text(&agent["agent"]),
                    if agent["changed"] == true {
                        "configured"
                    } else {
                        "unchanged"
                    },
                    text(&agent["path"])
                ));
            }
            if !agents.is_empty() {
                message.push_str("Restart your editor or start a new session to load MCP.\n");
            }
        }
        if data["sharing"]["warning"].is_string() {
            message.push_str(&format!("{}\n", text(&data["sharing"]["warning"])));
        }
        message.push_str(&format!("Next    {}", text(&data["next"])));
        return message;
    }
    format!("{data:#}")
}
fn report(code: u8, message: &str, json: bool) -> ExitCode {
    if json {
        println!(
            "{}",
            json!({"version":1,"ok":false,"error":{"code":code,"message":message},"next_action":if code==2{"maana --help"}else{"maana doctor"}})
        );
    } else {
        eprintln!("{message}");
    }
    ExitCode::from(code)
}
fn main() -> ExitCode {
    dispatch(Cli::try_parse(), io::stdout())
}
fn dispatch(parsed: std::result::Result<Cli, clap::Error>, mut out: impl Write) -> ExitCode {
    let cli = match parsed {
        Ok(cli) => cli,
        Err(e) if !e.use_stderr() => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            return report(
                2,
                &e.to_string(),
                std::env::args_os().any(|s| s == "--json"),
            );
        }
    };
    let json = cli.json;
    match execute(cli) {
        Ok(data) => {
            if let Some(data) = data {
                let result = if json {
                    json!({"version":1,"ok":true,"next_action":data.get("next"),"data":data})
                        .to_string()
                } else {
                    display(&data)
                };
                if writeln!(out, "{result}").is_err() {
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => report(error_code(&e), &e.to_string(), json),
    }
}

#[cfg(test)]
mod presentation {
    use super::*;
    #[test]
    fn plain_text_preserves_provenance_and_escapes_control_characters() {
        let listing = display(
            &json!({"items":[{"id":"abc","author":"sam","source":"cursor","repo":"org/team","date":"today","date_origin":"file","size":12,"revision":"v1","role":"user","start":0,"end":12,"excerpt":"Hi\n\u{1b}[m"}],"next_cursor":"page2"}),
        );
        for part in [
            "abc  sam  cursor  org/team",
            "today (file)",
            "12 bytes",
            "revision v1",
            "user [0..12)",
            "Hi  [m",
            "--cursor page2",
        ] {
            assert!(listing.contains(part), "{listing}");
        }
        assert_eq!(display(&json!({"items":[]})), "No matching sessions.");
        assert!(display(&json!({"connected":false})).contains("maana init"));
        for (sharing, mode) in [
            (json!({"paused":true,"enabled":true}), "Paused"),
            (json!({"enabled":true}), "Enabled"),
            (json!({}), "Off"),
        ] {
            let status = display(
                &json!({"connected":true,"sharing":sharing,"agents":["cursor","codex"],"last_sync":0,"last_error":4}),
            );
            for part in [mode, "cursor, codex", "1970-01-01", "Last error  4"] {
                assert!(status.contains(part));
            }
        }
        let init = display(
            &json!({"server":"http://localhost","mcp":{"tested":true},"integrations":[{"agent":"cursor","changed":true},{"agent":"codex","changed":false}],"sharing":{"warning":"check selection"},"next":"maana sync"}),
        );
        for part in [
            "cursor  configured",
            "codex  unchanged",
            "Restart",
            "check selection",
            "maana sync",
        ] {
            assert!(init.contains(part));
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/commands.rs"]
mod commands;
