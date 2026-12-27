#!/usr/bin/env bash
# Starts a newer image on the library an older one made, and checks that the
# library is kept:
#
#   packaging/docker/upgrade.sh <older image> <newer image>
#
# The older image starts on a fresh volume; its Owner signs in, adds an
# audiobook and finds it stored (packaging/smoke/library.py). The newer image
# then starts on the same volume: the same Owner signs in with the same
# password and finds the same book, byte for byte. Then the older image starts
# on it again and must find it too, as someone who undoes an update expects.
# Only a newer released layout may keep it out: then a recovery point is the
# way back (docs/server/install.md#going-back-to-an-earlier-version).
#
# Until a schema is released, a build refuses a library whose layout differs
# from its own (docs/server/backups.md#updating-bookclerk). With
# UPGRADE_UNRELEASED=1 that refusal is reported and accepted, after checking
# that the older image still opens the library it left alone. Any other
# failure, and every refusal without the variable, fails.
#
# Needs docker, curl and python3.
set -euo pipefail

older=${1:?usage: upgrade.sh <older image> <newer image>}
newer=${2:?usage: upgrade.sh <older image> <newer image>}
port=${SMOKE_PORT:-18788}
name="bookclerk-upgrade-$$"
volume="bookclerk-upgrade-config-$$"
work=$(mktemp -d)
library="$(cd "$(dirname "$0")/.." && pwd)/smoke/library.py"

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker volume rm "$volume" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

fail() {
  # Without the lines for each database request, which bury the reason.
  docker logs "$name" 2>&1 | grep -v '"level":"DEBUG"' | tail -n 100 >&2 || true
  echo "::error::$1" >&2
  exit 1
}

# start <image>: run it on the volume; fails when it does not come up.
start() {
  docker run -d --name "$name" -v "$volume:/config" \
    -e BOOKCLERK_DAEMON_LISTEN=0.0.0.0:8787 -p "127.0.0.1:$port:8787" "$1" >/dev/null
  for _ in $(seq 1 90); do
    if curl -fsS "http://127.0.0.1:$port/health" >/dev/null 2>&1; then return 0; fi
    if [ "$(docker inspect -f '{{.State.Running}}' "$name")" != true ]; then return 1; fi
    sleep 2
  done
  return 1
}

# stop: the way `docker compose up` replaces a container.
stop() {
  docker stop -t 60 "$name" >/dev/null
  docker rm "$name" >/dev/null
}

# stored: the path and digest of every audio file on the volume.
stored() {
  docker exec "$name" sh -euc \
    'find /config/Audiobooks -type f -name "*.mp3" -exec sha256sum {} +'
}

# again <label>: the Owner finds the book the older image stored.
again() {
  python3 "$library" again --url "http://127.0.0.1:$port" --state "$work/library.json" \
    || fail "$1: the library was not kept"
  [ "$(stored)" = "$book" ] || fail "$1: the stored book changed"
}

start "$older" || fail "the older image did not start"
token=$(docker exec "$name" bookclerk daemon token)
BOOKCLERK_SMOKE_TOKEN=$token python3 "$library" first \
  --url "http://127.0.0.1:$port" --state "$work/library.json" \
  || fail "the older image could not be used"
book=$(stored)
[ -n "$book" ] || fail "the older image stored no book"
# The digest of what was uploaded is in the state file.
grep -qF "\"sha256\": \"${book%% *}\"" "$work/library.json" \
  || fail "the older image did not store the bytes that were sent"
stop

if start "$newer"; then
  again "upgrade"
  stop
  if start "$older"; then
    again "return to the older image after the update"
    echo "the newer image keeps the older one's library, and the older one opens it again"
  elif grep -q 'newer than this binary' <<<"$(docker logs "$name" 2>&1)"; then
    echo "::notice::The newer image changed the database layout, so going back to the older one takes the recovery point made before the update."
  else
    fail "the older image no longer starts after the update"
  fi
  exit 0
fi
if [ "${UPGRADE_UNRELEASED:-}" != 1 ] \
  || ! grep -q 'unreleased schema checksum' <<<"$(docker logs "$name" 2>&1)"; then
  fail "the newer image did not start on the older one's library"
fi
docker rm -f "$name" >/dev/null
start "$older" || fail "the older image no longer starts after the newer one refused its library"
again "return to the older image"
echo "::notice::The database layout changed between these builds and none is released yet, so the newer image refused the library and left it as it was."
