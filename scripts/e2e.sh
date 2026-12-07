#!/usr/bin/env bash
# End-to-end harness: builds, starts server + simulated collector against a fresh DB, logs in.
#   scripts/e2e.sh up <name> <port>   build web+rust, reset DB hs_<name>, start on <port>
#   scripts/e2e.sh curl <path> [curl args...]   authenticated request to the running instance
#   scripts/e2e.sh down               stop the processes
# State (pids, logs, cookie jar) lives in .e2e/ in the current checkout.
# The e2e server uses a throwaway login (admin / test-password), never the real one.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STATE="$ROOT/.e2e"
. "$(dirname "$0")/lib.sh"
BIN="$HS_TARGET/debug"
mkdir -p "$STATE"
cmd="${1:-}"; shift || true
case "$cmd" in
  up)
    name="${1:?name}"; port="${2:?port}"
    "$0" down || true
    [ -d "$ROOT/web/node_modules" ] || "$ROOT/scripts/npm" install --no-audit --no-fund >/dev/null
    "$ROOT/scripts/npm" run build >/dev/null
    (cd "$ROOT" && scripts/cargo build)
    # Binaries in the shared target dir are overwritten by other worktrees: keep a private copy.
    cp "$BIN/server" "$BIN/collector" "$STATE/"
    db="hs_${name//[^a-zA-Z0-9]/_}"
    docker exec homesolar-devdb psql -U homesolar -qc "DROP DATABASE IF EXISTS \"$db\" WITH (FORCE)" >/dev/null 2>&1 || true
    url="$("$ROOT/scripts/devdb" "$db")"
    export DATABASE_URL="$url" HTTP_PORT="$port" SIMULATOR=1 POLL_INTERVAL_S="${POLL_INTERVAL_S:-2}" \
      TZ="${TZ:-Australia/Perth}" ADMIN_USER=admin ADMIN_PASSWORD=test-password WEB_DIR="$ROOT/web/dist" REGISTERS_FILE="$ROOT/registers.yaml" MAX_DB_GB="${MAX_DB_GB:-10}"
    cd "$ROOT"
    nohup "$STATE/server" </dev/null >"$STATE/server.log" 2>&1 &
    echo $! >"$STATE/server.pid"
    for _ in $(seq 60); do curl -sf "localhost:$port/api/health" >/dev/null && break; sleep 1; done
    curl -sf "localhost:$port/api/health" >/dev/null || { tail -30 "$STATE/server.log"; exit 1; }
    nohup "$STATE/collector" </dev/null >"$STATE/collector.log" 2>&1 &
    echo $! >"$STATE/collector.pid"
    echo "$port" >"$STATE/port"
    curl -sf -c "$STATE/jar" -H 'content-type: application/json' \
      -d '{"username":"admin","password":"test-password"}' "localhost:$port/api/auth/login" >/dev/null
    echo "up: http://localhost:$port  db=$db  logs=$STATE/*.log"
    ;;
  curl)
    path="${1:?path}"; shift
    exec curl -sS -b "$STATE/jar" "$@" "localhost:$(cat "$STATE/port")$path"
    ;;
  down)
    for p in server collector; do
      [ -f "$STATE/$p.pid" ] && kill "$(cat "$STATE/$p.pid")" 2>/dev/null || true
      rm -f "$STATE/$p.pid"
    done
    ;;
  *) echo "usage: $0 up <name> <port> | curl <path> [args] | down"; exit 2 ;;
esac
