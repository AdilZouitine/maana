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

The rehearsal installs in a temporary prefix, tests replacement and
rejects altered inputs. Temporary files are discarded. The database recovery
exercise runs separately in the PostgreSQL suite.

For a trusted native bundle set MAANA_BUNDLE to the directory containing
`maana`, `SHA256SUMS` and `SHA256SUMS.sig`. Set MAANA_SIGNERS to an
independently authenticated OpenSSH allowed-signers file with identity
`maana` for the `maana-release` namespace. Run `scripts/install` to place
the client in `~/.local/bin`. Arguments are passed to `maana init`.
The installer refuses to overwrite an unmanaged or locally modified binary.

Run `scripts/homebrew` with a version and four signed bundle directory and
HTTPS URL pairs in macOS ARM, macOS Intel, Linux ARM, Linux Intel order.
It emits a formula on stdout. `tests/homebrew.sh` exercises formula generation
offline. Publishing and production signing require separate credentials.
