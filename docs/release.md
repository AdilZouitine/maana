# Native dry run

PRs rehearse releases on Linux x86-64 and ARM64. For a macOS rehearsal,
run Native release rehearsal from the Actions tab and choose `macos`.
PRs still check compilation on both macOS architectures.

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

The rehearsal installs in a temporary prefix, tests replacement and
rejects altered inputs. Temporary files are discarded. The database recovery
exercise runs separately in the PostgreSQL suite.

For a trusted native bundle set MAANA_BUNDLE to the directory containing
`maana`, `SHA256SUMS` and `SHA256SUMS.sig`. Set MAANA_SIGNERS to an
independently authenticated OpenSSH allowed-signers file with identity
`maana` for the `maana-release` namespace. Run `scripts/install` to place
the client in `~/.local/bin`. Arguments are passed to `maana init`.
The installer refuses to overwrite an unmanaged or locally modified binary.

For a source installation, leave both variables unset and follow the
[CLI installation instructions](../README.md#install-the-cli). Update the
pinned Git revision in `scripts/install` when shipping a new CLI. This path
trusts the installer and builds the locked Git snapshot. Supplying either
bundle variable selects signed installation and requires both variables.
Signature or checksum failures stop installation without a source fallback.
