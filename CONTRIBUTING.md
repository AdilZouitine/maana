# Contributing

Start with the invariant, failure model, allowed inputs, progress assumptions
and a small example that fails when a guard is removed. Use Lean for pure
properties and TLA+ for concurrency outside the worktree. Document the mapping
from observations to model steps and linearization points. Keep bounded searches,
theorems, measurements and environment assumptions distinct. A second reviewer
checks the mapping, assumptions and mutants. Invalidate the verdict on any
head or base change. Follow [the gate procedure](docs/gate.md) before landing.

Use Given/When/Then tests at public boundaries with injected port fakes, real
adapter tests and deterministic fault injection. Avoid arbitrary sleeps and
retries. Keep generated data and harnesses out of product coverage. Register each
production file in scripts/targets.json with domain, tests, contract, fixtures and
benchmark. Exercise both successful and rejected operations. Run [local checks](README.md)
and include the relevant measurements and limitations in the PR.

Follow [architecture rules](docs/architecture.md). Changes to workflows, targets,
thresholds, migrations, privacy, compatibility or exceptions need independent
review. For migrations, review keys, dependencies through 4NF, DDL, backup,
restore, withdrawal replay and old-client behavior before opening reads.
Any proposal to permit unsafe needs a separate safety contract and review.

## Versions and dependencies

Version the three crates together using SemVer. While pre-1.0, bump minor for
breaking changes and document migrations. Reject unsupported protocol versions
before writes. Keep stable pinned in rust-toolchain.toml and nightly isolated.
Commit lockfiles. Review dependency provenance, licenses, advisory status,
features and build scripts on updates. Pin actions by full commit. Keep the
existing MIT license and confirm distribution rights with the maintainer before
publishing. No release publication from PRs.
