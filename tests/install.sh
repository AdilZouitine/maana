#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export MAANA_BIN_DIR="$tmp/bin with spaces" MAANA_BUNDLE="$tmp" MAANA_SIGNERS="$tmp/signers"
ssh-keygen -q -t ed25519 -N '' -f "$tmp/key"
printf 'maana %s\n' "$(cat "$tmp/key.pub")" > "$MAANA_SIGNERS"
printf '#!/bin/sh\necho maana synthetic\n' >"$tmp/maana"
(cd "$tmp" && shasum -a 256 maana > SHA256SUMS && ssh-keygen -q -Y sign -f key -n maana-release SHA256SUMS)
install_client() { cat scripts/install | sh; }
reject() {
    if install_client >"$tmp/output" 2>&1; then
        echo 'unsafe installation accepted' >&2
        exit 1
    fi
}
install_client
install_client
bin=$MAANA_BIN_DIR/maana
cmp "$bin" "$tmp/maana"
printf 'changed\n' >>"$tmp/maana"
reject
cp "$bin" "$tmp/maana"
cp "$tmp/SHA256SUMS" "$tmp/original"
printf 'changed\n' >>"$tmp/SHA256SUMS"
reject
mv "$tmp/original" "$tmp/SHA256SUMS"
cmp "$bin" "$tmp/maana"
printf 'local\n' >"$bin"
reject
rm "$MAANA_BIN_DIR/.maana-owned"
reject
test "$(cat "$bin")" = local
rm "$bin"
ln -s "$tmp/maana" "$bin"
reject
test -L "$bin"
unset MAANA_SIGNERS MAANA_BUNDLE
export MAANA_BIN_DIR="$tmp/source"
install_client
"$MAANA_BIN_DIR/maana" --version
