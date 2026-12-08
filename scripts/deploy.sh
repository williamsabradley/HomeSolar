#!/usr/bin/env bash
# Deploy the current checkout to the live site: the docker compose stack (release build) on port
# ${HTTP_PORT:-9000}, then a smoke test, rolling back to the previous image if it fails.
#   scripts/deploy.sh            build the image, restart server + collector, smoke test
#   scripts/deploy.sh --no-build restart with the image already built
# Needs a git-ignored .env next to docker-compose.yml (see .env.example). The release build keeps its
# cargo target dir in a BuildKit cache mount, so later deploys are incremental. The database
# container is never recreated here.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
cd "$HS_ROOT"
[ -f .env ] || { echo ".env missing (copy .env.example and fill it in)" >&2; exit 1; }
PUBLIC_URL="${PUBLIC_URL:-$(set -a; . ./.env; echo "${PUBLIC_URL:-}")}"
PORT="$(set -a; . ./.env; echo "${HTTP_PORT:-9000}")"
VERSION="$(git rev-parse --short HEAD)"
LIVE="$(cat .deployed 2>/dev/null || true)"
echo "deploy: live=${LIVE:-none} new=$VERSION"

if docker image inspect homesolar:latest >/dev/null 2>&1; then
  docker tag homesolar:latest homesolar:prev
fi
if [ "${1:-}" != "--no-build" ]; then
  docker compose build --quiet server
fi
docker compose up -d --no-build server collector

smoke() {
  local jar; jar="$(mktemp)"
  for _ in $(seq 60); do curl -sf "localhost:$PORT/api/health" >/dev/null && break; sleep 2; done
  curl -sf "localhost:$PORT/api/health" >/dev/null || return 1
  curl -sf -c "$jar" -H 'content-type: application/json' \
    --data-binary @<(set -a; . ./.env; printf '{"username":"%s","password":"%s"}' "$ADMIN_USER" "$ADMIN_PASSWORD") \
    "localhost:$PORT/api/auth/login" >/dev/null || return 1
  sleep 15   # let the collector complete a few polls
  local st; st="$(curl -sf -b "$jar" "localhost:$PORT/api/collector/status")" || return 1
  echo "collector: $st"
  local n; n="$(curl -sf -b "$jar" "localhost:$PORT/api/live/latest" | grep -o '"tag_id"' | wc -l)"
  echo "live tags: $n"
  rm -f "$jar"
  [ "$n" -gt 0 ] || return 1
  if [ -n "$PUBLIC_URL" ]; then
    curl -sf -o /dev/null "$PUBLIC_URL/api/health" && echo "public: $PUBLIC_URL OK" || echo "WARNING: $PUBLIC_URL not reachable"
  fi
}

if smoke; then
  echo "$VERSION" > .deployed
  echo "deployed $VERSION"
else
  echo "SMOKE TEST FAILED — rolling back" >&2
  docker compose logs --tail 30 server collector >&2 || true
  if docker image inspect homesolar:prev >/dev/null 2>&1; then
    docker tag homesolar:prev homesolar:latest
    docker compose up -d --no-build --force-recreate server collector
  fi
  exit 1
fi
