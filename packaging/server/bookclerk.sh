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

# plugin_named <word after `plugins`>: whether it names a plugin rather than
# one of the command's own verbs (RESERVED_PLUGIN_SUBCOMMANDS in
# crates/bookclerk-cli/src/cli_plugin.rs; a test there compares the lists).
plugin_named() {
  case "$1" in
    -*) return 1 ;;
    list | info | diagnose | doctor | approve | search | install | update | \
      rollback | versions | uninstall | deploy | undeploy | instances | \
      config | registry | db | help) return 1 ;;
  esac
}

# An option wins over its variable, as in the command itself. What follows a
# plugin's name is that plugin's, so the command reads no library from it.
files_dir=${BOOKCLERK_FILES_DIR:-}
config=${BOOKCLERK_CONFIG:-}
value_of=
verb=
for argument in "$@"; do
  case "$value_of" in
    files) files_dir=$argument ;;
    config) config=$argument ;;
  esac
  if [ -n "$value_of" ]; then
    value_of=
    continue
  fi
  if [ "$verb" = plugins ]; then
    if plugin_named "$argument"; then break; fi
    verb=read
  fi
  case "$argument" in
    --) break ;;
    --bookclerk-files | --bookclerkFiles) value_of=files ;;
    --config) value_of=config ;;
    --format) value_of=format ;;
    --bookclerk-files=* | --bookclerkFiles=*) files_dir=${argument#*=} ;;
    --config=*) config=${argument#*=} ;;
    -*) ;;
    *) verb=${verb:-$argument} ;;
  esac
done
if [ -n "$files_dir" ]; then name "$files_dir"; fi
if [ -n "$config" ]; then name "$config"; fi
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
