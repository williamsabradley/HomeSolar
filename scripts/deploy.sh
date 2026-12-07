#!/usr/bin/env bash
# Deploy the current checkout to the live site (~/homesolar-run, port 9000) with smoke test + rollback.
#   scripts/deploy.sh            build + deploy + smoke test
#   scripts/deploy.sh --no-build deploy already-built artifacts
#   scripts/deploy.sh --full     rebuild and restart everything
# By default only what changed since the live VERSION is rebuilt: web-only changes swap the static
# files in place (no Rust build, no restart); Rust/migration changes rebuild and restart.
# Uses debug binaries (deps are built with opt-level=1) so each deploy is an incremental build on this
# 1-CPU host; the final Docker image uses --release.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
RUN="${HOMESOLAR_RUN:-$HOME/homesolar-run}"
PUBLIC_URL="${PUBLIC_URL:-https://solar.intelligentapc.com}"
cd "$HS_ROOT"
MODE="${1:-}"
LIVE="$(cat "$RUN/VERSION" 2>/dev/null || true)"
NEED_WEB=1 NEED_RUST=1
if [ "$MODE" != "--full" ] && [ -n "$LIVE" ] && git cat-file -e "$LIVE^{commit}" 2>/dev/null && [ -x "$RUN/bin/server" ]; then
  CHANGED="$(git diff --name-only "$LIVE" HEAD)"
  grep -q '^web/' <<<"$CHANGED" || NEED_WEB=0
  grep -qE '^(crates/|db/|Cargo\.(toml|lock)$|registers\.yaml$)' <<<"$CHANGED" || NEED_RUST=0
fi
echo "deploy: live=${LIVE:-none} web=$NEED_WEB rust=$NEED_RUST"
if [ "$NEED_WEB$NEED_RUST" = "00" ]; then echo "nothing to deploy"; exit 0; fi
if [ "$MODE" != "--no-build" ]; then
  if [ "$NEED_WEB" = 1 ]; then
    [ -d web/node_modules ] || scripts/npm install --no-audit --no-fund >/dev/null
    scripts/npm run build >/dev/null
  fi
  [ "$NEED_RUST" = 1 ] && { scripts/cargo build -q 2>&1 | grep -v '^warning' || true; }
fi
if [ "$NEED_RUST" = 0 ]; then
  # Static files only: the server reads them from disk, so swap in place without a restart.
  rm -rf "$RUN/web.prev"; cp -a "$RUN/web" "$RUN/web.prev"
  rm -rf "$RUN/web.new" && cp -a web/dist "$RUN/web.new" && rm -rf "$RUN/web" && mv "$RUN/web.new" "$RUN/web"
  git rev-parse --short HEAD > "$RUN/VERSION"
  curl -sf localhost:9000/ >/dev/null && echo "deployed $(cat "$RUN/VERSION") (web only)"
  exit 0
fi
BIN="$HS_TARGET/debug"
[ -x "$BIN/server" ] && [ -x "$BIN/collector" ] || { echo "binaries missing in $BIN" >&2; exit 1; }

# Stage new release next to the current one, keeping the previous for rollback.
rm -rf "$RUN/bin.prev" "$RUN/web.prev"
[ -d "$RUN/bin" ] && cp -a "$RUN/bin" "$RUN/bin.prev"
[ -d "$RUN/web" ] && cp -a "$RUN/web" "$RUN/web.prev"
[ -f "$RUN/registers.yaml" ] && cp "$RUN/registers.yaml" "$RUN/registers.yaml.prev"
mkdir -p "$RUN/bin"
# Copy-then-rename: running binaries can't be overwritten in place ("Text file busy").
for b in server collector; do cp "$BIN/$b" "$RUN/bin/.$b.new" && mv -f "$RUN/bin/.$b.new" "$RUN/bin/$b"; done
rm -rf "$RUN/web" && cp -a web/dist "$RUN/web"
cp registers.yaml "$RUN/registers.yaml"
git rev-parse --short HEAD > "$RUN/VERSION"

smoke() {
  local jar; jar="$(mktemp)"
  for _ in $(seq 60); do curl -sf localhost:9000/api/health >/dev/null && break; sleep 2; done
  curl -sf localhost:9000/api/health >/dev/null || return 1
  curl -sf -c "$jar" -H 'content-type: application/json' \
    --data-binary @<(set -a; . "$RUN/env"; printf '{"username":"%s","password":"%s"}' "$ADMIN_USER" "$ADMIN_PASSWORD") localhost:9000/api/auth/login >/dev/null || return 1
  sleep 15   # let the collector complete a few polls
  local st; st="$(curl -sf -b "$jar" localhost:9000/api/collector/status)" || return 1
  echo "collector: $st"
  local n; n="$(curl -sf -b "$jar" localhost:9000/api/live/latest | grep -o '"tag_id"' | wc -l)"
  echo "live tags: $n"
  [ "$n" -gt 0 ] || return 1
  curl -sf -o /dev/null "$PUBLIC_URL/api/health" && echo "public: $PUBLIC_URL OK" || echo "WARNING: $PUBLIC_URL not reachable"
  rm -f "$jar"
}

"$RUN/start.sh"
if smoke; then
  echo "deployed $(cat "$RUN/VERSION")"
else
  echo "SMOKE TEST FAILED — rolling back" >&2
  tail -20 "$RUN/logs/server.log" >&2
  if [ -d "$RUN/bin.prev" ]; then
    rm -rf "$RUN/bin" "$RUN/web"; mv "$RUN/bin.prev" "$RUN/bin"; mv "$RUN/web.prev" "$RUN/web"
    [ -f "$RUN/registers.yaml.prev" ] && mv "$RUN/registers.yaml.prev" "$RUN/registers.yaml"
    "$RUN/start.sh"
  fi
  exit 1
fi
