# Shared helpers for scripts/. Each git checkout (main or worktree) gets its OWN cargo target dir,
# because cargo's freshness check is mtime-based and a shared target dir can silently serve a binary
# built from another checkout's sources. A new target dir is seeded by copying the legacy shared one
# (so dependencies don't recompile from scratch).
HS_CACHE="${HOMESOLAR_CACHE:-$HOME/.cache/homesolar}"
HS_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HS_TARGET_KEY="$(printf %s "$HS_ROOT" | sha1sum | cut -c1-12)"
HS_TARGET="$HS_CACHE/targets/$HS_TARGET_KEY"
hs_ensure_target() {
  [ -d "$HS_TARGET" ] && return 0
  mkdir -p "$HS_CACHE/targets"
  # Serialise seeding so two concurrent cargo calls don't both copy (or nest copies).
  exec 9>"$HS_TARGET.lock"
  flock 9
  if [ ! -d "$HS_TARGET" ]; then
    if [ -d "$HS_CACHE/target/debug" ]; then
      echo "seeding cargo target dir for $HS_ROOT (one-time copy)…" >&2
      cp -a "$HS_CACHE/target" "$HS_TARGET.tmp.$$" && mv "$HS_TARGET.tmp.$$" "$HS_TARGET"
      rm -rf "$HS_TARGET/debug/incremental"
    else
      mkdir -p "$HS_TARGET"
    fi
    echo "$HS_ROOT" > "$HS_TARGET/.checkout"
  fi
  flock -u 9
  exec 9>&-
}
