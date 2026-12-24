#!/usr/bin/env bash
# Boots a built image twice on one fresh /config volume and checks that the
# bundled platform plugins are installed, trusted and running jailed.
#
#   packaging/docker/smoke.sh bookclerkd:ci
#
# First boot: bookclerkd must install sqlite, local, embedder, media_download and metadata_files from the
# image's bundle and load the sqlite database guest under the default ("required")
# isolation. Second boot: nothing is reinstalled and the database still loads.
# The image must not override the isolation defaults.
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

# The license, the trademark policy and the third-party notices are in the
# image, readable by the user it runs as.
docker run --rm --entrypoint sh "$image" -euc '
  cd /opt/bookclerk
  for file in LICENSE TRADEMARK.md THIRD-PARTY-NOTICES.txt; do
    if ! [ -s "$file" ] || ! [ -r "$file" ]; then
      echo "::error::the image has no readable /opt/bookclerk/$file" >&2
      exit 1
    fi
  done
'

# boot <label>: start the daemon, wait for /health, keep its log in $logs.
boot() {
  docker run -d --name "$name" \
    -v "$volume:/config" \
    -e BOOKCLERK_DAEMON_LISTEN=0.0.0.0:8787 \
    -v "$secrets/auth-password:/run/secrets/bookclerk-auth-password:ro" \
    -e BOOKCLERK_AUTH_PASSWORD_FILE=/run/secrets/bookclerk-auth-password \
    -p "127.0.0.1:$port:8787" \
    "$image" >/dev/null
  local healthy=no
  for _ in $(seq 1 90); do
    if curl -fsS "http://127.0.0.1:$port/health" >/dev/null 2>&1; then
      healthy=yes
      break
    fi
    if [ "$(docker inspect -f '{{.State.Running}}' "$name")" != true ]; then
      break
    fi
    sleep 2
  done
  logs=$(docker logs "$name" 2>&1)
  echo "----- $1 boot log -----"
  printf '%s\n' "$logs"
  if [ "$healthy" != yes ]; then
    echo "::error::$1 boot: bookclerkd did not answer /health" >&2
    exit 1
  fi
  docker rm -f "$name" >/dev/null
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

boot first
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

boot second
refuse second 'installed bundled platform plugin|updated platform plugin from the bundled copy'
expect second 'loaded external database plugin'
refuse second 'minted data-encryption key'

echo "smoke test passed"
