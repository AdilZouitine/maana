#!/usr/bin/env bash
# Automated disposable-home checks with a prebuilt local binary.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${MAANA_QUALITY_DATABASE_URL:?set a disposable PostgreSQL connection URL}"
cargo build --quiet --locked --workspace --bins
export MAANA_BIN_DIR
MAANA_BIN_DIR=$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd -P)
cargo run --quiet --locked --manifest-path tests/quality/Cargo.toml -- adoption
