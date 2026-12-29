#!/usr/bin/env bash
# Checks the macOS signatures of a package:
#
#   packaging/sign/verify.sh <Bookclerk.app | folder>
#
# Every program in it must have an intact signature with the hardened runtime,
# which notarization asks for, and only `workerd` may compile code as it runs.
# With APPLE_SIGNING_IDENTITY set to a certificate's name, they must all be
# signed by it, and an app must be notarized; without one, the signatures are
# ad hoc and prove only that nothing changed since.
set -euo pipefail

target=${1:?usage: verify.sh <Bookclerk.app | folder>}
# `Bookclerk.app/` is the app too.
while [[ "$target" == ?*/ ]]; do target=${target%/}; done
identity=${APPLE_SIGNING_IDENTITY:--}

fail() {
  echo "::error::$1" >&2
  exit 1
}

# Read before the loop: a failed search or an unreadable file must not pass
# as "nothing to check".
files=$(mktemp)
trap 'rm -f "$files"' EXIT
find "$target" -type f -print0 > "$files" || fail "could not list $target"

# Whether a program's entitlements, as an XML property list on standard input,
# let it compile code (exactly true), or 1.
may_compile() {
  python3 -c 'import plistlib, sys
sys.exit(plistlib.loads(sys.stdin.buffer.read()).get("com.apple.security.cs.allow-jit") is not True)' 2>/dev/null
}

count=0
while IFS= read -r -d '' file; do
  [[ -r "$file" ]] || fail "$file can't be read"
  kind=$(file -E -b "$file") || fail "$file: its type can't be told"
  [[ "$kind" == Mach-O* ]] || continue
  count=$((count + 1))
  codesign --verify --strict "$file" || fail "$file: the signature is broken or missing"
  details=$(codesign --display --verbose=4 "$file" 2>&1)
  grep -qE '^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*runtime' <<<"$details" \
    || fail "$file has no hardened runtime"
  if [[ "$identity" != - ]] && ! grep -qxF "Authority=$identity" <<<"$details"; then
    fail "$file is not signed by $identity"
  fi
  entitlements=$(codesign --display --entitlements - --xml "$file" 2>/dev/null)
  if [[ "$(basename "$file")" == workerd ]]; then
    may_compile <<<"$entitlements" || fail "$file may not compile code"
  elif [[ "$entitlements" == *com.apple.security.cs.* ]]; then
    fail "$file weakens the hardened runtime: $entitlements"
  fi
done < "$files"
[[ "$count" -gt 0 ]] || fail "no program in $target"

if [[ "$target" == *.app ]]; then
  codesign --verify --deep --strict "$target" || fail "$target: the app's own signature is broken"
  if [[ "$identity" != - ]]; then
    xcrun stapler validate "$target" || fail "$target is not notarized"
    spctl --assess --type execute "$target" || fail "macOS would refuse $target"
  fi
fi
echo "$count programs signed in $target"
