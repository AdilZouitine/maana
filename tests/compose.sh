#!/usr/bin/env bash
# End-to-end test of a fresh Compose volume. Never touches the default project.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
cargo build --locked -p maana-cli
tmp=$(mktemp -d)
tmp=$(cd "$tmp" && pwd -P)
bin=$PWD/target/debug/maana
project="maana-test-$$"
compose() { docker compose -p "$project" "$@"; }
daemon=
shutdown() {
    if [[ -n $daemon ]]; then kill "$daemon" 2>/dev/null || true; wait "$daemon" || true; fi
    compose down -v
    rm -rf "$tmp"
}
trap shutdown EXIT
export MAANA_PORT=${MAANA_PORT:-18982}
compose up --build --wait -d
admin() { compose exec -T server maana-server "$@"; }
client() { env -i HOME="$tmp" MAANA_SCAN_SECONDS=2 MAANA_CODEX_ROOT="$tmp/sessions" "$bin" --non-interactive "$@"; }
mkdir "$tmp/sessions"
admin user invite --handle sam | client init --server "http://127.0.0.1:$MAANA_PORT" --token-stdin --agent codex --json | jq -e '.data.mcp.tested and .data.mcp.empty'
client configure --mode share --repo team/probe --source codex --apply --json | jq -e '.ok'
env -i HOME="$tmp" MAANA_SCAN_SECONDS=2 "$bin" daemon --foreground >"$tmp/watch.log" 2>&1 &
daemon=$!
printf '%s\n' '{"type":"session_meta","payload":{"id":"docker-test","repo":"team/probe"}}' '{"role":"user","text":"containermarker"}' > "$tmp/sessions/example.jsonl"
id=
for ((i=0;i<60;i++)); do
    kill -0 "$daemon"
    id=$(client search containermarker --json | jq -r '.data.items[0].id // empty')
    if [[ -n $id ]]; then break; fi
    sleep 0.25
done
[[ -n $id ]]
kill "$daemon"
wait "$daemon" || true
daemon=
compose down
compose up --wait -d
client read "$id" >"$tmp/actual"
cmp "$tmp/sessions/example.jsonl" "$tmp/actual"
client delete "$id" --apply --json | jq -e '.data.removed'
client sync --json | jq -e '.data.uploaded == 0'
client grep containermarker --json | jq -e '.data.items==[]'
echo 'Docker persistence, notification sync, search and withdrawal passed'
