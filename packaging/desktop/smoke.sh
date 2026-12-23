#!/usr/bin/env bash
# Checks the `bookclerk` command of a freshly built desktop package on this
# computer (Linux or macOS), which must be one to throw away:
#
#   packaging/desktop/smoke.sh <package.deb | package.AppImage | package.dmg>
#
# The command starts the way the docs say, finds its helpers where the
# package keeps them, and opens a new library through the packaged, jailed
# database plugin. The window itself needs a screen and is not opened.
set -euo pipefail

package=${1:?usage: smoke.sh <package>}
package=$(cd "$(dirname "$package")" && pwd)/$(basename "$package")
work=$(mktemp -d)
mounted=

cleanup() {
  if [[ -n "$mounted" ]]; then hdiutil detach "$mounted" >/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

# check <command...>: runs the command on a library of its own.
check() {
  export BOOKCLERK_FILES_DIR="$work/library"
  rm -rf "$BOOKCLERK_FILES_DIR"
  "$@" version
  "$@" library accounts
  if [[ ! -s "$BOOKCLERK_FILES_DIR/library.db" ]]; then
    echo "::error::$*: no library was created" >&2
    exit 1
  fi
}

case "$package" in
  *.deb)
    sudo apt-get install -y "$package"
    check bookclerk
    check bookclerk-desktop cli
    ;;
  *.AppImage)
    chmod +x "$package"
    check "$package" cli
    ;;
  *.dmg)
    mounted="$work/disk"
    hdiutil attach -nobrowse -readonly -mountpoint "$mounted" "$package" >/dev/null
    cp -R "$mounted/Bookclerk.app" "$work/"
    contents="$work/Bookclerk.app/Contents"
    check "$contents/MacOS/bookclerk-desktop" cli
    # Through a link, as the docs put it on the PATH.
    mkdir "$work/bin"
    ln -s "$contents/Resources/runtime/bookclerk" "$work/bin/bookclerk"
    check "$work/bin/bookclerk"
    ;;
  *)
    echo "usage: smoke.sh <package.deb | package.AppImage | package.dmg>" >&2
    exit 2
    ;;
esac
echo "the packaged bookclerk command works: $(basename "$package")"
