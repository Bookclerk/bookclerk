#!/usr/bin/env bash
# Boots a built image twice on one fresh /config volume and checks that the
# bundled platform plugins are installed, trusted and running jailed.
#
#   packaging/docker/smoke.sh bookclerkd:ci
#
# First boot: bookclerkd must install sqlite, local, embedder, media_download and metadata_files from the
# image's bundle and load the sqlite database guest under the default ("required")
# isolation. Then a person's first use of it: sign in, create the Owner, add an
# audiobook and find it stored (packaging/smoke/library.py). Second boot:
# nothing is reinstalled, the database still loads and the book is still there.
# The image must not override the isolation defaults, and its health check must
# call both boots healthy.
#
# Needs docker, curl and python3.
set -euo pipefail

image=${1:?usage: smoke.sh <image>}
port=${SMOKE_PORT:-18787}
name="bookclerk-smoke-$$"
volume="bookclerk-smoke-config-$$"
# A throwaway passphrase for this volume only, handed in as a mounted secret
# file (BOOKCLERK_AUTH_PASSWORD_FILE) the way the docs recommend, never on
# argv or in the container's environment. The second boot unwraps the key the
# first boot minted with it.
secrets=$(mktemp -d)
library="$(cd "$(dirname "$0")/.." && pwd)/smoke/library.py"
(umask 0022 && printf 'smoke-%s\n' "$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')" >"$secrets/auth-password")

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker volume rm "$volume" >/dev/null 2>&1 || true
  rm -rf "$secrets"
}
trap cleanup EXIT

if docker image inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$image" \
  | grep -E '^BOOKCLERK_(PLUGIN|MEDIA)_ISOLATION='; then
  echo "::error::the image overrides the isolation defaults" >&2
  exit 1
fi

# The license, the trademark policy, the third-party notices and the bills of
# materials are in the image, readable by the user it runs as.
docker run --rm --entrypoint sh "$image" -euc '
  cd /opt/bookclerk
  for file in LICENSE TRADEMARK.md THIRD-PARTY-NOTICES.txt SBOM.cdx.json SBOM-system.cdx.json; do
    if ! [ -s "$file" ] || ! [ -r "$file" ]; then
      echo "::error::the image has no readable /opt/bookclerk/$file" >&2
      exit 1
    fi
  done
'

docker run --rm --entrypoint cat "$image" /opt/bookclerk/SBOM-system.cdx.json | python3 -c '
import json, sys
names = {item["name"] for item in json.load(sys.stdin)["components"]}
missing = {"libc6", "ca-certificates"} - names
if missing:
    sys.exit(f"::error::SBOM-system.cdx.json lacks {sorted(missing)}")
'

# boot <label> <first|again>: start the daemon, wait until the image's own
# health check passes, use the library, keep the daemon's log in $logs.
boot() {
  docker run -d --name "$name" \
    -v "$volume:/config" \
    -e BOOKCLERK_DAEMON_LISTEN=0.0.0.0:8787 \
    -v "$secrets/auth-password:/run/secrets/bookclerk-auth-password:ro" \
    -e BOOKCLERK_AUTH_PASSWORD_FILE=/run/secrets/bookclerk-auth-password \
    -p "127.0.0.1:$port:8787" \
    "$image" >/dev/null
  local healthy=no used=no
  for _ in $(seq 1 90); do
    if [ "$(docker inspect -f '{{.State.Health.Status}}' "$name")" = healthy ]; then
      healthy=yes
      break
    fi
    if [ "$(docker inspect -f '{{.State.Running}}' "$name")" != true ]; then
      break
    fi
    sleep 2
  done
  if [ "$healthy" = yes ]; then
    curl -fsS "http://127.0.0.1:$port/health" >/dev/null || healthy=no
  fi
  if [ "$healthy" = yes ] && use_library "$2"; then used=yes; fi
  logs=$(docker logs "$name" 2>&1)
  echo "----- $1 boot log -----"
  printf '%s\n' "$logs"
  if [ "$healthy" != yes ]; then
    echo "::error::$1 boot: the container did not become healthy" >&2
    docker inspect -f '{{json .State.Health}}' "$name" >&2
    exit 1
  fi
  if [ "$used" != yes ]; then
    echo "::error::$1 boot: the library could not be used" >&2
    exit 1
  fi
  docker rm -f "$name" >/dev/null
}

# stored: the path and digest of every audio file on the config volume, where
# a new library keeps its books until told otherwise.
stored() {
  docker exec "$name" sh -euc \
    'find /config/Audiobooks -type f -name "*.mp3" -exec sha256sum {} +'
}

# use_library <first|again>: use the running library as its owner does, and
# compare the stored book with the one the first boot stored.
use_library() {
  local token=
  if [ "$1" = first ]; then
    token=$(docker exec "$name" bookclerk daemon token) || return 1
  fi
  BOOKCLERK_SMOKE_TOKEN=$token python3 "$library" "$1" \
    --url "http://127.0.0.1:$port" --state "$secrets/library.json" || return 1
  if [ "$1" = first ]; then
    book=$(stored)
    # The one file, with the bytes that were sent (their digest is in the
    # state file).
    [ "$(wc -l <<<"$book")" -eq 1 ] && [ -n "$book" ] \
      && grep -qF "\"sha256\": \"${book%% *}\"" "$secrets/library.json"
  else
    [ "$(stored)" = "$book" ]
  fi
}

# expect <label> <pattern>: the last boot log contains the pattern.
expect() {
  if ! grep -qE "$2" <<<"$logs"; then
    echo "::error::$1: log has no match for: $2" >&2
    exit 1
  fi
}

# refuse <label> <pattern>: the last boot log does not contain the pattern.
refuse() {
  if grep -qE "$2" <<<"$logs"; then
    echo "::error::$1: log unexpectedly matches: $2" >&2
    exit 1
  fi
}

boot first first
# The first boot must have wrapped the new key with the file's password.
header=$(docker run --rm -v "$volume:/config" --entrypoint head "$image" -c 4 /config/master.key)
if [ "$header" != BCK2 ]; then
  echo "::error::first boot: master.key is ${header:-missing}, not password-wrapped (BCK2)" >&2
  exit 1
fi
expect first 'installed bundled platform plugin.*sqlite|sqlite.*installed bundled platform plugin'
expect first 'installed bundled platform plugin.*local|local.*installed bundled platform plugin'
expect first 'installed bundled platform plugin.*embedder|embedder.*installed bundled platform plugin'
expect first 'installed bundled platform plugin.*media_download|media_download.*installed bundled platform plugin'
expect first 'installed bundled platform plugin.*metadata_files|metadata_files.*installed bundled platform plugin'
expect first 'loaded external database plugin'
refuse first 'could not install the (platform plugins bundled|bundled platform plugin)|did not install the bundled platform plugin'

boot second again
refuse second 'installed bundled platform plugin|updated platform plugin from the bundled copy'
expect second 'loaded external database plugin'
refuse second 'minted data-encryption key'

echo "smoke test passed"
