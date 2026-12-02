#!/usr/bin/env bash
# Runs inside `docker run --memory=1g --memory-swap=1g --cpus=1`.
# The release binaries are already built on the host.
# GitHub's job-container shell is dash; this file is started with bash.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export DEBIAN_FRONTEND=noninteractive
# envelope-container.sh names the packages (ENVELOPE_PACKAGES).
read -ra packages <<<"${ENVELOPE_PACKAGES:?envelope-container.sh sets ENVELOPE_PACKAGES}"
# Prefer the .deb files CI fetched (ENVELOPE_DEBS), which install without
# reaching Ubuntu's archive; fall back to apt when there are none or they no
# longer fit the image (docs/contributing/ci.md#apt-packages-in-ci).
if ! { [[ -n "${ENVELOPE_DEBS:-}" ]] && compgen -G "${ENVELOPE_DEBS}/*.deb" >/dev/null \
  && bash "${ROOT}/scripts/ci/install-debs.sh" "${ENVELOPE_DEBS}" "${packages[@]}"; }; then
  apt-get update
  apt-get install -y --no-install-recommends "${packages[@]}"
  rm -rf /var/lib/apt/lists/*
fi

[[ -n "${ENVELOPE_SEED_BIN:-}" && -x "${ENVELOPE_SEED_BIN}" ]] || {
  echo "envelope: seed binary is not available inside the container" >&2
  exit 1
}
"${ENVELOPE_SEED_BIN}" --ignored --nocapture

set +e
if [[ -n "${ENVELOPE_CALIBRATION_PAIRS:-}" ]]; then
  python3 "${ROOT}/scripts/bench/calibrate_envelope.py"
else
  bash "${ROOT}/scripts/bench/small-vps.sh"
fi
status=$?
set -e
if [[ -n "${BOOKCLERK_FILES_DIR:-}" ]]; then
  chmod -R a+rX "$(dirname "${BOOKCLERK_FILES_DIR}")" || true
fi
exit "${status}"
