#!/bin/bash -eu
# Installs the packages .clusterfuzzlite/apt-packages lists while the image
# builds, surviving an outage of Ubuntu's own archive.
#
# ClusterFuzzLite's build_fuzzers action builds this image from its own fresh
# clone of the repository, so CI can't hand the build pre-fetched .deb files
# the way .github/actions/apt-debs does for the runners. Instead apt gets
# several independent mirrors through a `mirror+file:` list and moves to the
# next one when a mirror fails or times out. apt checks every download
# against the archive's signed Release file, so a mirror can serve stale
# files but not altered ones.
# See docs/contributing/ci.md#apt-packages-in-ci.

here="$(cd "$(dirname "$0")" && pwd)"
mapfile -t packages < <(grep -v '^#' "$here/apt-packages" | grep -v '^$')

mirrors=/etc/apt/bookclerk-mirrors.txt
cat >"$mirrors" <<'LIST'
http://archive.ubuntu.com/ubuntu/
http://azure.archive.ubuntu.com/ubuntu/
http://mirrors.edge.kernel.org/ubuntu/
LIST
# Point the archive and security entries (one-line or deb822 sources) at it.
for sources in /etc/apt/sources.list /etc/apt/sources.list.d/*.list /etc/apt/sources.list.d/*.sources; do
  [ -f "$sources" ] || continue
  sed -i -E "s#https?://(archive|security)\.ubuntu\.com/ubuntu/?#mirror+file:${mirrors}#g" "$sources"
done

apt_opts=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30)
# Acquire::http::Timeout only catches a silent connection: a mirror that
# trickles bytes held one build in `apt-get update` until the job's six-hour
# limit (2026-12-15). Each attempt gets a wall-clock bound instead, and a
# stalled one is retried.
bounded() {
  local attempt
  for attempt in 1 2 3; do
    if timeout --kill-after=30s 10m "$@"; then
      return 0
    fi
    echo "install-packages: attempt $attempt of '$*' failed or stalled" >&2
  done
  return 1
}
bounded apt-get "${apt_opts[@]}" update
bounded apt-get "${apt_opts[@]}" install -y --no-install-recommends "${packages[@]}"
