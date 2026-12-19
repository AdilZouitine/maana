# Native dry run

From a clean checkout run `scripts/ci release-dry-run` on each supported
Linux and macOS CPU architecture. Use the pinned Rust toolchain, Syft with
SPDX JSON support, and OpenSSH with Ed25519 and SSH signing support. No
signing credential, repository write permission or publishing token is needed.

The script builds the locked workspace in release mode. It checks Syft's
Cargo.lock inventory against package names and versions from Cargo metadata.
This inventory includes development dependencies and makes no claim to list
system libraries. The allowlist contains the two native executables, license,
SPDX document, SHA256SUMS and its detached signature. The disposable key
stays outside that directory. The trusted signer list is separate too.
Only a rehearsal signature is produced. Production provenance remains open.

The smoke test installs each inert binary into an isolated temporary prefix,
runs it with no input, replaces it atomically with the same build and repeats
the check. Removal must leave a pre-existing unrelated file unchanged. There
is no previous distribution, product installer or database migration yet.
Extend the rehearsal when these appear to exercise version upgrades,
rollback and migration on real installations. All temporary outputs are
discarded. Any failed subprocess, extra file, signature error, missing
package or checksum mismatch fails the run.
