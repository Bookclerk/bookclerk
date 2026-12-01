#!/usr/bin/env bash
# Install a directory of .deb files without reaching any apt mirror.
#
#   scripts/ci/install-debs.sh <dir>
#
# The directory holds a package set `apt-get install --download-only` fetched
# for this system: the packages asked for and every dependency the system did
# not have. Handing those files to a plain `apt-get install` is not enough:
# apt still prefers the mirrors' copy of each package and falls back to the
# local file last, and its unprivileged `_apt` downloader can't read files
# under the runner's home, so an archive outage fails the install anyway
# (2026-12-01). So this script:
#
# 1. Skips each package the system already has at the same or a newer
#    version, so a cached set never downgrades a newer runner image.
# 2. Copies the rest into a directory `_apt` can read.
# 3. Runs apt with no package sources at all: it resolves the files against
#    what is installed and fails before changing anything when a dependency
#    is missing, instead of leaving `dpkg -i`'s half-configured packages.
#
# Exits 0 with the packages installed, or non-zero with nothing changed, so a
# caller can fall back to the mirrors. Run it as root (or with sudo).
# See docs/contributing/ci.md#apt-packages-in-ci.

set -euo pipefail
shopt -s nullglob

dir="${1:?usage: install-debs.sh <dir>}"
debs=("$dir"/*.deb)
if [ "${#debs[@]}" -eq 0 ]; then
  echo "install-debs: no .deb files in ${dir}" >&2
  exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf "${work:?}"' EXIT
mkdir -p "$work/debs" "$work/lists/partial" "$work/sources.list.d"
chmod 755 "$work" "$work/debs"

wanted=0
for deb in "${debs[@]}"; do
  pkg="$(dpkg-deb -f "$deb" Package)"
  version="$(dpkg-deb -f "$deb" Version)"
  arch="$(dpkg-deb -f "$deb" Architecture)"
  name="$pkg"
  if [ "$arch" != "all" ]; then
    name="${pkg}:${arch}"
  fi
  installed="$(dpkg-query -W -f '${db:Status-Abbrev} ${Version}' "$name" 2>/dev/null || true)"
  case "$installed" in
    "ii "*)
      if dpkg --compare-versions "${installed##* }" ge "$version"; then
        continue
      fi
      ;;
  esac
  install -m 644 "$deb" "$work/debs/"
  wanted=$((wanted + 1))
done

if [ "$wanted" -eq 0 ]; then
  echo "install-debs: every package in ${dir} is already installed"
  exit 0
fi

export DEBIAN_FRONTEND=noninteractive
apt-get install -y --no-install-recommends \
  -o Dir::Etc::SourceList=/dev/null \
  -o Dir::Etc::SourceParts="$work/sources.list.d" \
  -o Dir::State::Lists="$work/lists" \
  -o Dir::Cache::pkgcache= \
  -o Dir::Cache::srcpkgcache= \
  "$work"/debs/*.deb
