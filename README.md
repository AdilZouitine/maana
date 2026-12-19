# Maana

Maana stores explicitly shared development sessions in PostgreSQL 17.
Set DATABASE_URL for an empty dedicated database and run
`cargo run --locked -p maana-server -- serve` to apply migrations and listen
on 127.0.0.1:8080. See [recovery](docs/recovery.md) for withdrawal replay.

## Run locally

Use macOS or Linux, rustup, Bash, jq, Git, OpenSSH and a disposable
PostgreSQL 17 database with psql. The stable toolchain installs from
rust-toolchain.toml. Put Syft, Gitleaks 8.30.1 and the following Cargo
tools on PATH. The workflow files pin installation actions and record commands.

```sh
cargo install --locked cargo-nextest@0.9.154 cargo-llvm-cov@0.9.4 cargo-mutants@27.1.0 cargo-deny@0.22.3 cargo-codspeed@6.2.0 cargo-fuzz@0.13.2
rustup toolchain install nightly-2026-05-01 --profile minimal -c miri,rust-src
export BASE_SHA=$(git rev-parse origin/main) HEAD_SHA=$(git rev-parse HEAD)
export PGDATABASE=maana_ci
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
See [synthetic probes](docs/smoke.md), [release rehearsal](docs/release.md)
and [contribution rules](CONTRIBUTING.md). The probes exercise the test
tools independently of the product. Product metrics are inapplicable until
production code is present.
