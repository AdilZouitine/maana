#!/usr/bin/env bash
# Synthetic inputs only. The supplied PostgreSQL database must be disposable.
set -Eeuo pipefail
umask 077
cd "$(dirname "$0")/.."
: "${MAANA_E2E_DATABASE_URL:?set a disposable PostgreSQL connection URL}"
if [[ -z ${MAANA_BIN_DIR:-} ]]; then
cargo build --quiet --locked --workspace --bins
bin=$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd -P)
else
    bin=$MAANA_BIN_DIR
fi
tmp=$(mktemp -d)
tmp=$(cd "$tmp" && pwd -P)
handle="probe_$(basename "$tmp" | tr '[:upper:]' '[:lower:]')"
pid=
watcher=
created=false
admin() { DATABASE_URL="$MAANA_E2E_DATABASE_URL" "$bin/maana-server" "$@"; }
cleanup() {
    if [[ -n $watcher ]]; then kill "$watcher" 2>/dev/null || true; wait "$watcher" || true; fi
    if [[ -n $pid ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" || true
    fi
    if [[ $created == true ]]; then
        admin user delete "$handle" --yes >/dev/null
    fi
    rm -rf "$tmp"
}
trap cleanup EXIT
trap 'echo "Maana end-to-end failed at line $LINENO" >&2' ERR

start() {
    : > "$tmp/server.log"
    DATABASE_URL="$MAANA_E2E_DATABASE_URL" MAANA_BIND="${addr:-127.0.0.1:0}" "$bin/maana-server" serve 2>"$tmp/server.log" &
    pid=$!
    for ((attempt=0;attempt<200;attempt++)); do
        kill -0 "$pid"
        addr=$(awk '/^Maana listening on 127\.0\.0\.1:[0-9]+$/ {print $NF}' "$tmp/server.log")
        if [[ -n $addr ]] && MAANA_BIND="$addr" admin healthcheck 2>/dev/null; then
            return
        fi
        sleep 0.1
    done
    echo "health check failed" >&2
    return 1
}
device() {
    local home="$tmp/$1"
    shift
    env -i ${LLVM_PROFILE_FILE:+LLVM_PROFILE_FILE="$LLVM_PROFILE_FILE"} HOME="$home" PATH="$PATH" MAANA_CODEX_ROOT="$tmp/source" "$bin/maana" --non-interactive "$@"
}
request() {
    local name=$1
    shift
    device "$name" --json "$@" > "$tmp/result"
    jq -e '.version == 1 and .ok' "$tmp/result" >/dev/null
}
reject() {
    local expected=$1 name=$2 rc=0
    shift 2
    device "$name" --json "$@" > "$tmp/result" || rc=$?
    [[ $rc == "$expected" ]]
    jq -e '.ok == false' "$tmp/result" >/dev/null
}
verify() { jq -e ".data | $1" "$tmp/result" >/dev/null; }
source_file() {
    printf '{"type":"session_meta","payload":{"id":"%s","repo":"%s"}}\n' "$1" "${2:-org/test}" > "$tmp/source/$1.jsonl"
}
mkdir "$tmp/one" "$tmp/two" "$tmp/source" "$tmp/replay"
start
connect=(init --server "http://$addr" --token-stdin --mode read)
admin user invite --handle "$handle" >"$tmp/invitation" 2>"$tmp/notice"
grep -q '^Created account ' "$tmp/notice"
created=true
request one "${connect[@]}" --dry-run < "$tmp/invitation"
[[ ! -e "$tmp/one/.maana" ]]
request one "${connect[@]}" --agent codex < "$tmp/invitation"
verify '.mcp.tested and .mcp.tools == 4 and .uploads == 0'
reject 3 replay "${connect[@]}" < "$tmp/invitation"
admin user invite --handle "$handle" 2>"$tmp/notice" | request two "${connect[@]}"
grep -q '^Additional device ' "$tmp/notice"
request two doctor
verify '.mcp.tested'
source_file old
share=(configure --mode share --source codex --repo org/test --history none)
request one "${share[@]}" --dry-run
verify '.sharing.sessions == 0'
reject 2 one "${share[@]}"
request one status
verify '.sharing.enabled == false'
for name in one two; do
    request "$name" "${share[@]}" --apply
done

printf '{"text":"never publish history"}\n' >> "$tmp/source/old.jsonl"
source_file other org/private
source_file blocked
source_file modified
for name in one two; do
    request "$name" exclude codex:blocked
    request "$name" off
    request "$name" off
done
source_file during
printf '{"text":"written during pause"}\n' >> "$tmp/source/modified.jsonl"
for name in one two; do
    request "$name" sync
    verify '.paused and .uploaded == 0'
    request "$name" on
done

source_file shared
file="$tmp/source/shared.jsonl"
printf '{"role":"user","text":"phase' >> "$file"
request one sync --dry-run
verify '.eligible == 1 and .uploaded == 0'
request two sessions --author "$handle"
verify '.items == []'
request one sync
verify '.eligible == 1 and .uploaded > 0'
id=$(jq -er '.data.sessions[0].id' "$tmp/result")
request one read "$id" --length 20
cursor=$(jq -er '.data.next_cursor' "$tmp/result")
revision=$(jq -er '.data.revision' "$tmp/result")
kill "$pid"
wait "$pid"
pid=
start
printf 'boundary"}\n' >> "$file"
request two sync
verify '.eligible == 1 and .uploaded > 0'
request one sync
verify '.eligible == 1 and .uploaded == 0'
request two read "$id" --cursor "$cursor"
jq -e --arg revision "$revision" '.data.start == "20" and .data.revision == $revision' "$tmp/result" >/dev/null
request one grep phaseboundary --author "$handle"
verify '.items | length == 1'
request one search phaseboundary --author "$handle"
verify '.items | length == 1'
device two read "$id" >"$tmp/read"
cmp -s "$file" "$tmp/read"
request two sessions --author "$handle"
verify '.items | length == 1'

sed 's/phase/bogus/' "$file" > "$tmp/changed"
mv "$tmp/changed" "$file"
reject 5 two sync
device one read "$id" >"$tmp/after"
cmp -s "$tmp/after" "$tmp/read"
cp "$tmp/read" "$file"
request one delete unknown-session --apply
verify '.removed == false'
request one delete "$id" --dry-run
verify '.deleted == false'
request one delete "$id" --apply
verify '.removed'
reject 5 two read "$id" --cursor "$cursor"
request two sync
verify '.uploaded == 0 and .sessions[0].status == "DELETED"'
request two grep phaseboundary --author "$handle"
verify '.items == []'
request two sessions --author "$handle"
verify '.items == []'
request one uninstall --apply
verify '.uninstalled'
cmp -s "$tmp/read" "$file"
mkdir "$tmp/archived"
mv "$tmp/source/"{old,modified,blocked,during}.jsonl "$tmp/archived/"
admin user invite --handle "$handle" 2>"$tmp/notice" | request one "${connect[@]}"
request one configure --mode share --source codex --repo org/test --history all --apply
request one sync
verify 'any(.sessions[]; .local_id == "codex:shared" and .status == "DELETED")'
request two grep phaseboundary --author "$handle"
verify '.items == []'
admin user delete "$handle" --dry-run >/dev/null
request two doctor
admin user invite --handle "$handle" >"$tmp/stale" 2>"$tmp/notice"
admin user delete "$handle" --yes >/dev/null
watcher=
created=false
admin user invite --handle "$handle" >"$tmp/invitation" 2>"$tmp/notice"
grep -q '^Created account ' "$tmp/notice"
created=true
reject 3 two doctor
reject 3 replay "${connect[@]}" < "$tmp/stale"
request replay "${connect[@]}" < "$tmp/invitation"
request replay sessions --author "$handle"
verify '.items == []'
reject 5 replay configure --server https://example.invalid
reject 5 replay daemon --foreground
request replay uninstall --dry-run
request replay doctor
# A foreign service with the same name must be preserved during uninstall.
case $(uname -s) in
  Darwin) unit="$tmp/replay/Library/LaunchAgents/org.maana.sync.plist" ;;
  *) unit="$tmp/replay/.config/systemd/user/maana.service" ;;
esac
mkdir -p "$(dirname "$unit")"
printf 'unmanaged\n' > "$unit"
reject 6 replay "${share[@]}" --service --apply
[[ $(cat "$unit") == unmanaged ]]
env -i ${LLVM_PROFILE_FILE:+LLVM_PROFILE_FILE="$LLVM_PROFILE_FILE"} HOME="$tmp/replay" PATH="$PATH" MAANA_SCAN_SECONDS=2 "$bin/maana" daemon --foreground >"$tmp/daemon.log" 2>&1 &
watcher=$!
for ((i=0;i<80;i++)); do
    kill -0 "$watcher"
    request replay status
    if jq -e '.data.last_sync != null' "$tmp/result" >/dev/null; then break; fi
    sleep 0.1
done
verify '.last_sync != null'
reject 5 replay daemon --foreground
request replay uninstall --apply
for ((i=0;i<100;i++)); do
    if ! kill -0 "$watcher" 2>/dev/null; then break; fi
    sleep 0.1
done
if kill -0 "$watcher" 2>/dev/null; then exit 1; fi
wait "$watcher"
watcher=
[[ $(cat "$unit") == unmanaged ]]
echo "Maana end-to-end passed (two devices, restart, sharing, search, withdrawal, purge, daemon)"
