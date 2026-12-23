#!/bin/sh
# /usr/bin/bookclerk in the server's Debian package. The command works on the
# service's library, whose files belong to the `bookclerk` user, so root's
# commands run as that user. A caller who names another library, with
# BOOKCLERK_FILES_DIR, BOOKCLERK_CONFIG or the matching options, works on that
# one instead, as themselves.
set -eu

program=/usr/lib/bookclerk/bookclerk
credentials=/run/credentials/bookclerkd.service

if [ -n "${BOOKCLERK_FILES_DIR:-}" ] || [ -n "${BOOKCLERK_CONFIG:-}" ]; then
  exec "$program" "$@"
fi
for argument in "$@"; do
  case "$argument" in
    --) break ;;
    --bookclerk-files | --bookclerk-files=* | --bookclerkFiles | --bookclerkFiles=* | --config | --config=*)
      exec "$program" "$@"
      ;;
  esac
done

case $(id -un) in
  root | bookclerk) ;;
  *)
    case "${1:-}" in
      # These say something about the command, not about the library.
      "" | help | -h | --help | -V | --version | version) exec "$program" "$@" ;;
    esac
    echo "bookclerk: this computer's library belongs to the bookclerk service; run: sudo bookclerk $*" >&2
    exit 1
    ;;
esac

export BOOKCLERK_FILES_DIR=/var/lib/bookclerk
# The unit's credentials, such as the auth password that opens the library's
# key. systemd keeps them here while the service runs, for its user only.
if [ -z "${CREDENTIALS_DIRECTORY:-}" ] && [ -d "$credentials" ]; then
  export CREDENTIALS_DIRECTORY="$credentials"
fi
if [ "$(id -un)" = bookclerk ]; then
  exec "$program" "$@"
fi
export HOME=/var/lib/bookclerk
exec runuser -u bookclerk -- "$program" "$@"
