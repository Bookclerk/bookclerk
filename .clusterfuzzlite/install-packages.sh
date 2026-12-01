#!/bin/bash -eu
# Installs the packages .clusterfuzzlite/apt-packages lists while the image
# builds. The workflows fetch them first (.github/actions/cflite-apt-debs) into
# .clusterfuzzlite/debs, from main's cached copy when Ubuntu's archive is down,
# so the build installs those files without reaching a mirror. A local build
# without them, or a set that no longer fits the image, uses apt.
# See docs/contributing/ci.md#apt-packages-in-ci.

here="$(cd "$(dirname "$0")" && pwd)"
mapfile -t packages < <(grep -v '^#' "$here/apt-packages" | grep -v '^$')
if ls "$here"/debs/*.deb >/dev/null 2>&1 && bash "$here/install-debs.sh" "$here/debs" "${packages[@]}"; then
  exit 0
fi
# The workflow fetched nothing because the base image already has them all.
missing=0
for package in "${packages[@]}"; do
  case "$(dpkg-query -W -f '${db:Status-Abbrev}' "$package" 2>/dev/null || true)" in
    "ii "*) ;;
    *) missing=1 ;;
  esac
done
if [ "$missing" -eq 0 ]; then
  exit 0
fi
apt-get update
apt-get install -y --no-install-recommends "${packages[@]}"
