#!/usr/bin/env bash
# No downloads, network access, or Homebrew installation.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ssh-keygen -q -t ed25519 -N '' -f "$tmp/key"
export MAANA_SIGNERS="$tmp/signers"
printf 'maana %s\n' "$(cat "$tmp/key.pub")" > "$MAANA_SIGNERS"
args=(1.2.3)
for arch in mac-arm mac-intel linux-arm linux-intel; do
    dir=$tmp/$arch
    mkdir "$dir"
    printf 'synthetic %s\n' "$arch" >"$dir/maana"
    (cd "$dir" && shasum -a 256 maana > SHA256SUMS && ssh-keygen -q -Y sign -f "$tmp/key" -n maana-release SHA256SUMS)
    args+=("$dir" "https://example.invalid/$arch/maana")
done
scripts/homebrew "${args[@]}" >"$tmp/maana.rb"
ruby -c "$tmp/maana.rb"
[[ $(grep -c 'sha256 "' "$tmp/maana.rb") == 4 ]]
for arch in mac-arm mac-intel linux-arm linux-intel; do
    grep -A1 "/$arch/maana" "$tmp/maana.rb" | grep "$(cut -d' ' -f1 "$tmp/$arch/SHA256SUMS")" >/dev/null
done
reject() {
    if scripts/homebrew "$@" > "$tmp/bad.rb" 2>"$tmp/error"; then
        echo 'unverified input accepted' >&2
        exit 1
    fi
    [[ ! -s "$tmp/bad.rb" ]]
}
reject "${args[@]:0:8}" 'https://example.invalid/#{unsafe}/maana'
reject "${args[@]:0:8}" 'http://example.invalid/maana'
echo 'tampered' >>"$tmp/linux-intel/maana"
reject "${args[@]}"
printf "synthetic linux-intel\n" >"$tmp/linux-intel/maana"
echo 'tampered' >>"$tmp/mac-arm/SHA256SUMS"
reject "${args[@]}"
