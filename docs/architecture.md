# Dependency boundaries (V11)

Keep domain types and consumer-owned ports in `mana-core`. Keep runtime
configuration, system access, SQL, transport and provider formats out of domain
rules. Applications orchestrate ports. Adapters implement them. Compose
dependencies at binary startup. CLI and server may use core and must remain
independent of each other. Keep adapter families independent even inside one
binary. Use a consumer-owned port when a use case needs multiple adapters.

Run `python3 scripts/architecture.py` from the checkout. The command checks
normal Cargo dependencies across all features by package ID, including renamed
and indirect dependencies. A separate locked Rust syntax helper parses every
Rust file under each product's src directory, including inline modules, grouped
imports, reexports, and qualified paths. The checker explores each reachable
vertex once per origin and reports a shortest violating path. Parse and Cargo
errors fail the check. Run the synthetic tests with
`python3 -m unittest discover -s tests/ci -p test_architecture.py`.

## Review assumptions

The reachability argument applies to the extracted graph. A closed set of
visited vertices containing the origin and excluding every forbidden vertex
excludes forbidden paths of any finite length. Review extraction separately.

- Use conventional module paths. Review macros, aliases, globs, generated code,
  custom module locations, feature gates, and build scripts for hidden edges.
  The syntax helper runs before expansion and lacks compiler name resolution.
- The check conservatively includes inline tests and inactive source branches.
  Cargo build and dev edges are outside the runtime graph.
- Update the infrastructure and system deny lists with dependency changes.
  Check DTO ownership, provider-specific details, global state and side effects
  in review even if the import paths pass.
