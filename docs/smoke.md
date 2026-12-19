# Verification probes

Run the following commands at the repository root. Each returns a nonzero
exit status on failure. All inputs are synthetic.

| Command | Scope |
| --- | --- |
| scripts/ci test | CI regressions, Rust unit tests, Proptest, Loom and corpus replay |
| scripts/ci e2e | PostgreSQL transaction, terminal detection, MCP over stdio and generated subprocess commands |
| scripts/ci coverage --full | LLVM line coverage with a 100% threshold on the synthetic predicate |
| scripts/ci mutants --full | Mutations of the synthetic predicate |
| scripts/ci bench | CodSpeed and Divan with 100, 1,000 and 10,000 integers. No timings without a measurement runner |
| scripts/ci nightly | Subprocess tests, Loom, Miri and fuzzing with seed 8 and 1,000 runs |

Use a disposable PostgreSQL database for e2e. The transaction creates a
temporary table, checks duplicate rejection and rolls back. Keep all probe
reports separate from product metrics.
