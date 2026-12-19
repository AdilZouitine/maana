# Synthetic validation probes

Run `python3 scripts/smoke.py COMMAND` from the checkout. These probes are isolated
in `tools/smoke` with their own Rust and Python lockfiles. Never merge their
reports into product metrics. An error, timeout or missing executable fails the
command. No remote benchmark upload is needed.

| COMMAND | What it exercises |
| --- | --- |
| test | Cargo tests, boundary and corpus replay, Proptest monotonicity and a Loom atomic counter |
| e2e | PostgreSQL, pseudo-terminal vs pipe, a Python MCP SDK client speaking to a synthetic stdio peer, including refusal of an unknown tool |
| coverage | cargo-llvm-cov with LLVM tools, requiring every line of the tiny sign predicate |
| mutants | cargo-mutants against that predicate, including a change from strict to non-strict comparison |
| bench | cargo-codspeed 6.2 simulation with Divan on 100, 1,000 and 10,000 integers. Outside a measurement runner these cases are checked but performance is unmeasured |
| nightly | Hypothesis state machine driving subprocesses, Loom, Miri and a cargo-fuzz probe with seed 8, 1,000 runs and 32-byte cap |

For e2e set `DATABASE_URL` to a disposable PostgreSQL test database, for example
`postgresql://localhost/mana_ci`. Only host and sslmode query parameters are supported.
Install psql and allow temporary tables. The probe checks a duplicate primary key
and rolls back. The Python cases use uv and Python 3.11 or newer. Install
nightly-2026-05-01 with miri and rust-src for nightly.

Run individual probes with postgres, terminal, mcp, hypothesis, loom, miri, fuzz
or codspeed. The fuzz harness puts newly discovered inputs in a temporary directory.
Keep minimized, synthetic failures under review before adding them to the regression
corpus. The short probe does not replace 30-minute nightly campaigns for product targets.
