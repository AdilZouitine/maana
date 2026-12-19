# Contributing to Maana

Describe the behavior and a counterexample before implementation. Test public
interfaces, inject failures deterministically and cover rejection paths.
Use typed errors and explicit state. Avoid panics on external input, unsafe
code and logging credentials. Run rustfmt and Clippy on the pinned toolchain.

Use synthetic data. Keep test fixtures and generated files out of product
coverage. Register new sources in scripts/targets.json with their domain,
tests, contract, fixtures and benchmark. Include verification results and any
unmeasured behavior in the pull request.

Version the crates together using SemVer. Before 1.0, bump minor for breaking
changes. Commit lockfiles, review dependency licenses and advisories, and pin
actions by full commit. Review changes to CI, thresholds and migrations.
