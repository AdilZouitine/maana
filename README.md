# MANA

MANA aims to let a team search and read development sessions that members
explicitly choose to share. This bootstrap contains the verification environment.
The client and server are inert. There is no usable service or installer yet.

## Run locally

Use macOS or Linux, rustup, Python 3.11+, Git, OpenSSH and a disposable
PostgreSQL 17 database with psql. The stable toolchain installs from
rust-toolchain.toml. Put uv, Syft, Gitleaks 8.30.1 and the following Cargo
tools on PATH. The workflow files pin installation actions and record commands.

```sh
cargo install --locked cargo-nextest@0.9.154 cargo-llvm-cov@0.9.4 cargo-mutants@27.1.0 cargo-deny@0.22.3 cargo-codspeed@6.2.0 cargo-fuzz@0.13.2
rustup toolchain install nightly-2026-05-01 --profile minimal -c miri,rust-src
export BASE_SHA=$(git rev-parse origin/main) HEAD_SHA=$(git rev-parse HEAD)
export DATABASE_URL=postgresql://localhost/mana_ci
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

For stacked PRs use the exact event base, including when it differs from
origin/main. Use `--full` with coverage or mutants for a whole-tree check.
See [the merge procedure](docs/gate.md), [architecture](docs/architecture.md),
[synthetic probes](docs/smoke.md), [release rehearsal](docs/release.md)
and [contribution rules](CONTRIBUTING.md).

## Scope

Only reviewed empty entry points are exempt from the source registry.
Product coverage, mutation and performance have no eligible targets yet.
Review the registry and evidence for each new module. The bootstrap jobs run
without shared caches or publication. PR jobs time out in 5–15 minutes each.
The nightly budget is three hours. Measure warm PR duration separately against
the five-minute goal. Performance remains informational until at least 20
comparable measurements and a noise study. No service baseline is available.
Add product-specific fuzz campaigns, crash recovery, search quality, migration,
upgrade and two-hour soak scenarios with their first applicable targets.
