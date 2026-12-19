# Maana

[![Codecov coverage](https://codecov.io/gh/AdilZouitine/maana/branch/main/graph/badge.svg)](https://app.codecov.io/gh/AdilZouitine/maana)
[![CodSpeed benchmarks](https://img.shields.io/endpoint?url=https://codspeed.io/badge.json)](https://codspeed.io/AdilZouitine/maana)

**Maana means “with us” in Darija, the Arabic spoken in Morocco.** It lets
you and your team search the conversations you choose to share from your
coding agents.

A commit shows what changed. The chat with your agent often explains why.
It might be the only place where you wrote down an edge case, a fix that
failed, or the reason you chose a simpler design. As more work happens in
these chats, more of what your team knows stays on individual machines.

Maana makes that knowledge easier to find. You can learn how a teammate
solved a problem and get a feel for their taste in code. For example, why
did they prefer two small functions over a new class?

## One team, one place to search

Sam works on a workstation and a laptop. Yousra works on her own laptop.
They both share selected agent chats with the same Maana server. When Sam
switches to his laptop, he can read his earlier chat and see what Yousra tried.

![Sam and Yousra share two agent chats with one Maana server. Sam searches for NCCL error on his laptop and finds both chats.](docs/shared-sessions.png)

You can also use Maana on your own. Enroll each machine with a fresh
invitation for the same account. You can then search your shared chats
from either machine.

**Sharing is off by default.** Everyone on the same server can read every shared
chat, including commands, tool output and any secrets in them. Only share
with people you trust. Use a separate server for private work and use
test data when trying Maana.

## Find a discussion

A training job fails. You can ask your coding agent for help.

> Search Maana for NCCL errors from December 3, 2026 through today, across
> all users. What did people try? Include the session ID for each example.

Or run this command to search from midnight UTC on December 3, 2026
up to the current time. Leave out `--author` to include everyone.

```sh
maana search 'NCCL error' \
  --from 2026-12-03T00:00:00Z \
  --to "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
```

The dates refer to when the server last received new content for a session.
They do not filter individual messages. The start time is included and the
end time is excluded.

Each result shows a session ID, author, repository and a short excerpt.
Replace `SESSION_ID` with an ID from the results to save the full chat.

```sh
maana read SESSION_ID > session.jsonl
```

## How search works

1. You choose which agent and repository to share. Maana sends new content
   from matching sessions to your team's server.
2. The server keeps the original chat and indexes complete records in
   PostgreSQL. It splits long records into smaller pieces.
3. Maana filters sessions by date, author, repository or agent. It looks
   for pieces that contain all your search words and ranks matches higher
   when the words are close together.
4. You get the best match from each session, with the most relevant first.
   For an exact, case-sensitive phrase, use `maana grep 'NCCL error'`.

## Install the CLI

The [v0.1.0 preview](https://github.com/AdilZouitine/maana/releases/tag/v0.1.0)
includes binaries for Linux x86-64 and ARM64, plus a universal macOS build.
The installer uses curl and tar. It checks the download before installing
the CLI. You do not need Rust. The Linux builds target Debian 12 or a
compatible glibc system. The Mac build has no Apple notarization.

```sh
curl -fsSL https://github.com/AdilZouitine/maana/releases/download/v0.1.0/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
maana --version
```

Add the PATH line to your shell profile to keep it. To change the install
folder, replace the final `sh` with `MAANA_BIN_DIR="$HOME/bin" sh`.

To build from source, install Rust 1.96 or later, Cargo and a C compiler.
Run these commands from the project root.

```sh
cargo install --locked --path crates/maana-cli --root "$HOME/.cargo"
export PATH="$HOME/.cargo/bin:$PATH"
maana --version
```

If your team already runs Maana, ask for a one-time invitation. Replace
the example URL with your server address and enter the invitation at the
hidden prompt.

```sh
maana init --server https://team.example.org
maana doctor
```

## Run your own server on Linux

For a quick start, use the [prebuilt Docker image and Compose file](https://github.com/AdilZouitine/maana/releases/tag/v0.1.0).
The release page has the download, checksum and enrollment commands.
You need Docker with Compose v2. You can skip the source build below.

To build your own image, start in the project root. If you only installed
the CLI, get the server files first.

```sh
git clone https://github.com/AdilZouitine/maana.git
cd maana
```

Choose one of the two ways below. Both expose the server only on this
machine at `http://127.0.0.1:8080`. Keep the credentials in `~/.maana`
private. For remote access, put the server behind an HTTPS proxy.

### Start everything with Compose

Compose builds the [Dockerfile](Dockerfile), starts PostgreSQL 17 and
waits for the server to be ready. The last two commands create an account
for Sam and send a one-time invitation straight to the CLI.

```sh
docker compose up --build -d --wait
docker compose exec -T server maana-server user invite --handle sam |
  maana init --server http://127.0.0.1:8080 --token-stdin --non-interactive
maana doctor
maana sessions
```

Run `docker compose down` to stop both containers. PostgreSQL keeps the
data in a named volume. Compose uses a local test password by default.
For a private deployment, set `MAANA_DB_PASSWORD` to a strong URL-safe
value before the first start and keep it for later starts. Set `MAANA_PORT`
to change the host port and use that port in the CLI URL.

### Build and serve with the Dockerfile

The Dockerfile builds the server. It needs a separate PostgreSQL database.
This example needs OpenSSL and uses Compose only for the database.
Keep the same shell open
so the password stays available. Save it securely for future starts.

```sh
export MAANA_DB_PASSWORD="$(openssl rand -hex 24)"
docker compose -p maana-local up -d --wait db
docker build -t maana-server:local .
export DATABASE_URL="postgresql://maana:${MAANA_DB_PASSWORD}@db/maana"
docker run -d --name maana-local-server --network maana-local_default \
  -e DATABASE_URL -e MAANA_BIND=0.0.0.0:8080 \
  -p 127.0.0.1:8080:8080 maana-server:local
```

The server sets up its tables on startup. Once the health check passes,
enroll the first device.

```sh
docker exec maana-local-server maana-server healthcheck
docker exec maana-local-server maana-server user invite --handle sam |
  maana init --server http://127.0.0.1:8080 --token-stdin --non-interactive
maana doctor
maana sessions
```

Stop the server and database while keeping the database volume.

```sh
docker stop maana-local-server
docker rm maana-local-server
docker compose -p maana-local down
unset DATABASE_URL MAANA_DB_PASSWORD
```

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
