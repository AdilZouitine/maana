# Verification scope

Run from the root of a clean checkout. Use synthetic data and a dedicated
PostgreSQL 17 database with CREATEDB privileges. The integration tests
exercise account deletion and recovery. Never point them at a shared database.

The server receives its SQLx pool through Axum state. Run integration tests
against real PostgreSQL and use the public API or CLI for ordinary setup.
Reserve direct writes for isolated cases that require an expired invitation,
missing index entries, orphaned data, corrupt storage or a conflicting schema.
Each server test creates a private database and drops it after the case.
Assert the public outcome and inspect stored state when needed to detect
unintended changes.

| Command | Evidence |
| --- | --- |
| scripts/ci check | Formatting, Clippy, workspace compilation, imports and test registry |
| scripts/ci test | CI regressions, tool tests, nextest, doctests, Proptest, Loom and corpus replay |
| scripts/ci e2e | PostgreSQL, schema checks, CLI, two devices, recovery, independent MCP client, search and automated enrollment |
| scripts/ci coverage --full | Workspace LLVM line coverage and domain thresholds. Set MAANA_TEST_DATABASE_URL to include database and external process tests |
| scripts/ci mutants --full | Mutation testing includes PostgreSQL cases. Set MAANA_TEST_DATABASE_URL to a disposable database with CREATEDB and install PostgreSQL 17 client tools |
| scripts/ci bench | Local smoke check of three count cases and four retry cases |
| scripts/ci nightly | Subprocess probes, Loom, Miri on the sign predicate and binary prefix retries and bounded sign and prefix fuzzing |
| tests/compose.sh | Fresh Compose stack, watcher, search, persistence, byte comparison and withdrawal |
| tests/install.sh | Piped source install, signed bundle upgrades and rejection of changed files |

The search fixture separates six tuning cases and 54 held-out queries.
The ten isolated enrollment runs use generated agent configurations.
Human onboarding and live editor compatibility require separate validation.
Benchmark simulations exercise execution and provide no production latency guarantee.

Scheduled runs add 30 minutes per fuzz target via `scripts/ci fuzz --extended`.
The two-hour soak repeatedly appends records to one session, retries the same
bytes and checks search and grep before withdrawing the session. For a shorter
local run, build the workspace, set MAANA_QUALITY_DATABASE_URL to a disposable
database and run `cargo run --locked --manifest-path tests/quality/Cargo.toml -- soak 30`.

## Performance measurements

The GitHub benchmark job builds the binaries, runs them under the CodSpeed
CPU simulator and requires an upload ID. It runs on PRs and pushes to main.
Compare results on [CodSpeed](https://codspeed.io/AdilZouitine/maana).
The local `scripts/ci bench` command checks that all seven cases execute.
Simulated CPU costs do not measure server response time.
