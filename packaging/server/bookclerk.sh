#!/bin/sh
# /usr/bin/bookclerk in the server's Debian package. The command works on the
# service's library, whose files belong to the `bookclerk` user, so root's
# commands run as that user. A caller who names another library, with
# BOOKCLERK_FILES_DIR, BOOKCLERK_CONFIG or the matching options, works on that
# one instead, as themselves. Naming the service's own library changes nothing:
# root's files in it would lock the service out.
set -eu

program=/usr/lib/bookclerk/bookclerk
library=/var/lib/bookclerk
credentials=/run/credentials/bookclerkd.service

# Which library the caller named: "" (none), "other" or "service". One path in
# the service's library is enough for "service".
named=

# resolve <path>: the absolute path, through every link.
resolve() {
  realpath -m -- "$1" 2>/dev/null || printf '%s\n' "$1"
}

# The library's folder may be a link to another disk.
resolved_library=$(resolve "$library")

# name <path>: notes a path the caller chose, as written and resolved, since a
# file in the library may be a link that leads out of it.
name() {
  for path in "$1" "$(resolve "$1")"; do
    case "$path" in
      "$library" | "$library"/* | "$resolved_library" | "$resolved_library"/*)
        named=service
        return
        ;;
    esac
  done
  [ "$named" = service ] || named=other
}

if [ -n "${BOOKCLERK_FILES_DIR:-}" ]; then name "$BOOKCLERK_FILES_DIR"; fi
if [ -n "${BOOKCLERK_CONFIG:-}" ]; then name "$BOOKCLERK_CONFIG"; fi
value_next=
for argument in "$@"; do
  if [ -n "$value_next" ]; then
    name "$argument"
    value_next=
    continue
  fi
  case "$argument" in
    --) break ;;
    --bookclerk-files | --bookclerkFiles | --config) value_next=yes ;;
    --bookclerk-files=* | --bookclerkFiles=* | --config=*) name "${argument#*=}" ;;
  esac
done
if [ "$named" = other ]; then
  exec "$program" "$@"
fi

case $(id -un) in
  root | bookclerk) ;;
  *)
    case "${1:-}" in
      # These say something about the command, not about the library.
      "" | help | -h | --help | -V | --version | version) exec "$program" "$@" ;;
    esac
    # The arguments may hold a secret, so the hint doesn't repeat them.
    echo "bookclerk: this computer's library belongs to the bookclerk service; run the command again with sudo" >&2
    exit 1
    ;;
esac

export BOOKCLERK_FILES_DIR="${BOOKCLERK_FILES_DIR:-$library}"
# The unit's credentials, such as the auth password that opens the library's
# key. systemd keeps them here while the service runs, for its user only.
if [ -z "${CREDENTIALS_DIRECTORY:-}" ] && [ -d "$credentials" ]; then
  export CREDENTIALS_DIRECTORY="$credentials"
fi
if [ "$(id -un)" = bookclerk ]; then
  exec "$program" "$@"
fi
export HOME="$library"
exec runuser -u bookclerk -- "$program" "$@"
