#!/usr/bin/env bash
# Checks the `bookclerk` command of a freshly built desktop package on this
# computer (Linux or macOS), which must be one to throw away:
#
#   packaging/desktop/smoke.sh <package.deb | package.AppImage | package.dmg>
#
# The command starts the way the docs say, finds its helpers where the
# package keeps them, and opens a new library through the packaged, jailed
# database plugin. The window itself needs a screen and is not opened; the
# platform archive built from the same programs is what proves a library can be
# used (packaging/platform/smoke.py). The license files and the bill of
# materials are in the package too, and on macOS every program is signed
# (packaging/sign/verify.sh).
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

# licensed <runtime folder>: the license files and the bill of materials are in the installed package.
licensed() {
  for file in LICENSE TRADEMARK.md THIRD-PARTY-NOTICES.txt SBOM.cdx.json; do
    if [[ ! -s "$1/$file" ]]; then
      echo "::error::the package has no $file in $1" >&2
      exit 1
    fi
  done
}

case "$package" in
  *.deb)
    sudo apt-get install -y "$package"
    licensed /usr/lib/Bookclerk/runtime
    if [[ ! -s /usr/share/doc/bookclerk/copyright ]]; then
      echo "::error::the package has no /usr/share/doc/bookclerk/copyright" >&2
      exit 1
    fi
    check bookclerk
    check bookclerk-desktop cli
    ;;
  *.AppImage)
    chmod +x "$package"
    (cd "$work" && "$package" --appimage-extract >/dev/null)
    licensed "$work/squashfs-root/usr/lib/Bookclerk/runtime"
    # The system libraries it carries keep their own copyright files.
    webkit=("$work"/squashfs-root/usr/share/doc/libwebkit2gtk-4.1-0*/copyright)
    if [[ ! -s "${webkit[0]}" ]]; then
      echo "::error::the AppImage has no copyright file for WebKitGTK" >&2
      exit 1
    fi
    check "$package" cli
    ;;
  *.dmg)
    mounted="$work/disk"
    hdiutil attach -nobrowse -readonly -mountpoint "$mounted" "$package" >/dev/null
    cp -R "$mounted/Bookclerk.app" "$work/"
    contents="$work/Bookclerk.app/Contents"
    licensed "$contents/Resources/runtime"
    bash "$(dirname "$0")/../sign/verify.sh" "$work/Bookclerk.app"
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
