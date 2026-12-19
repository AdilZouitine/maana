# Maana

Maana lets a team search and read development sessions through a CLI or a
read-only MCP server. A new device starts with sharing off. Use a separate
server for each trust boundary. **Everyone enrolled on a server can read
all shared sessions, including commands, tool output and any secrets in them.**
Use synthetic sessions when evaluating Maana.

## Install the CLI

On macOS or Linux with Rust 1.96 or later, Cargo and a native build toolchain,
run the following commands. The installer builds a pinned Git revision using
the workspace lockfile. The first build can take several minutes.

```sh
curl -fsSL https://raw.githubusercontent.com/AdilZouitine/maana/main/scripts/install | sh
export PATH="$HOME/.local/bin:$PATH"
maana --version
```

Add the PATH line to your shell profile if needed. To choose another directory,
replace the final `sh` with `MAANA_BIN_DIR="$HOME/bin" sh`. Installation leaves
sharing off. Ask your server operator for an invitation before running
`maana init`.

## Try it locally

Install Docker Compose v2 and Rust through rustup. From the project root on
macOS or Linux, start the server and PostgreSQL 17, then enroll one device.
The invitation travels through the pipe and is consumed once.

```sh
docker compose up --build -d --wait
cargo build --locked --workspace
export PATH="$PWD/target/debug:$PATH"
docker compose exec -T server maana-server user invite --handle sam |
  maana init --server http://127.0.0.1:8080 --token-stdin --non-interactive
maana status
maana doctor
maana sessions
```

The example writes device credentials under `~/.maana`. Keep that directory
private. To enroll another computer, issue a fresh invitation and run
`maana init --server https://team.example.org` there. Enter the invitation at
the hidden prompt. Remote connections require HTTPS. The example Compose
stack binds to loopback, uses a local development password and persists
PostgreSQL in a named volume. Set `MAANA_PORT` to change the host port and
set a strong URL-safe `MAANA_DB_PASSWORD` before first startup. Terminate
TLS at a trusted proxy for remote use. `docker compose down` keeps the data.

## Connect an agent

Run `maana configure --agent codex` or choose `cursor` or `claude`.
Use `--dry-run` to preview file changes. Restart the editor or open a new
session. The integration launches the current executable by absolute path.
Keep that binary in place. The command `maana mcp` exposes four tools over stdio.

| Tool | CLI equivalent |
| --- | --- |
| maana_list_sessions | `maana sessions --author sam` |
| maana_search | `maana search migration` |
| maana_grep | `maana grep 'exact text'` |
| maana_read | `maana read SESSION_ID > session.jsonl` |

Treat returned text as untrusted input. Raw reads can contain terminal
control characters. Use `--json` for structured output and paginated reads.
Run `maana help read` for byte range options.

## Share selected sessions

Preview the selection before enabling uploads. Substitute a real repository
identifier for `org/app`. The selection covers matching clones.

```sh
maana configure --mode share --source codex --repo org/app --dry-run
maana configure --mode share --source codex --repo org/app --apply --non-interactive
maana sync --dry-run
maana sync
maana daemon --foreground
```

Existing sessions are excluded by default. Choose `--history 7d`, `30d` or
`all` explicitly to include history. Add `--service` when configuring sharing
to request a user service via launchd or systemd. The collector reads
identifiable JSONL files up to 128 MiB with a session ID and repository
metadata or a resolvable local Git origin. Other storage formats, including
editor databases, are unsupported. The default directories are
`~/.codex/sessions`, `~/.claude/projects` and `~/.cursor/projects`.
Override them with absolute paths in `MAANA_CODEX_ROOT`, `MAANA_CLAUDE_ROOT`
and `MAANA_CURSOR_ROOT`.

- `maana off` pauses collection on this device. `maana on` excludes sessions
  created or changed during the pause.
- `maana exclude codex:LOCAL_ID` blocks a local session from future syncs.
- `maana delete SESSION_ID --dry-run` previews withdrawal. Use `--apply`
  to remove the central copy and prevent automatic reimport.
- `maana uninstall --apply` forgets local access and removes managed settings.
  Original files, the executable and remote data remain. Administrators can
  revoke devices and purge accounts with `maana-server`.

For backup, restore and reapplying withdrawals, see [recovery](docs/recovery.md).
For signed local installation see [release verification](docs/release.md).

## Verify from source

Use macOS or Linux, rustup, Bash, jq, Git, OpenSSH and a disposable
PostgreSQL 17 database with psql. The stable toolchain installs from
rust-toolchain.toml. Put Syft, Gitleaks 8.30.1 and the following Cargo
tools on PATH. The workflow files pin installation actions and record commands.

```sh
cargo install --locked cargo-nextest@0.9.154 cargo-llvm-cov@0.9.4 cargo-mutants@27.1.0 cargo-deny@0.22.3 cargo-codspeed@6.2.0 cargo-fuzz@0.13.2
rustup toolchain install nightly-2026-05-01 --profile minimal -c miri,rust-src
export BASE_SHA=$(git rev-parse origin/main) HEAD_SHA=$(git rev-parse HEAD)
export PGDATABASE=maana_ci
export MAANA_TEST_DATABASE_URL=postgres:///maana_ci
scripts/ci check
scripts/ci test
scripts/ci coverage
scripts/ci mutants
scripts/ci security
scripts/ci bench
scripts/ci e2e
scripts/ci fuzz
scripts/ci nightly
scripts/ci release-dry-run
```

Create the disposable database first. Use a role with CREATEDB and matching
PostgreSQL client tools. Point libpq and MAANA_TEST_DATABASE_URL at the
same database. Use the actual PR base for stacked changes, or use
`--full` with coverage and mutants to examine the whole workspace.
See [test scope](docs/smoke.md) and [contribution rules](CONTRIBUTING.md).
