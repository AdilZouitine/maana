# Working on MANA

Read CONTRIBUTING.md and the assigned contract first. Keep each change to one
dependency-ready planning item in an isolated worktree. Only the coordinator
integrates commits, edits shared manifests and submits the stack. PR 01 must
pass before adding product behavior.

State the contract and a counterexample, model privately, get a failing public
behavior test, implement and rerun checks on the integrated SHA. Keep all models,
formal logs and certificates outside Git. Never publish real conversations,
credentials or private evidence. Use synthetic fixtures only.

Keep the domain independent of transport, storage and system APIs. Define atomic
ports at the consumer. Use explicit state, typed errors, distinct identity and
offset types and exhaustive matches. Avoid global state, implicit mutation,
secret-bearing Debug output and panics on external input. Unsafe Rust is forbidden.
