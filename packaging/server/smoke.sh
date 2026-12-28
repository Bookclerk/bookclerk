#!/usr/bin/env bash
# Installs the server's Debian package on this computer, which must run
# systemd and be one to throw away, and checks what a person gets:
#
#   packaging/server/smoke.sh <bookclerk-server.deb>
#
# The service runs at once and answers on loopback only. Its Owner signs in,
# adds an audiobook and finds it stored (packaging/smoke/library.py). The
# `bookclerk` command reaches the library through sudo and refuses without it.
# A newer package restarts the service on the same library, a removal keeps
# it, installing again finds the book in it, and the command still opens it
# when a systemd credential protects its key. The unit's hardening and the
# library folder's permissions are checked too.
# Needs sudo, curl, ss, dpkg-deb and python3.
set -euo pipefail

package=$(realpath "${1:?usage: smoke.sh <bookclerk-server.deb>}")
url=http://127.0.0.1:8787
library="$(cd "$(dirname "$0")/.." && pwd)/smoke/library.py"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fail() {
  echo "::error::$1" >&2
  # Without the lines for each database request, which bury the reason.
  sudo journalctl -u bookclerkd --no-pager -o cat \
    | grep -v '"level":"DEBUG"\|^database request$' | tail -n 60 >&2 || true
  sudo bookclerk plugins list >&2 || true
  exit 1
}

# healthy <label>: waits for the service to answer.
healthy() {
  for _ in $(seq 1 90); do
    if curl -fsS "$url/health" >/dev/null 2>&1; then return; fi
    sleep 2
  done
  fail "$1: bookclerkd did not answer /health"
}

sudo apt-get install -y "$package"
systemctl is-enabled --quiet bookclerkd || fail "the service is not enabled"
healthy "install"
for file in /usr/lib/bookclerk/{LICENSE,TRADEMARK.md,THIRD-PARTY-NOTICES.txt,SBOM.cdx.json} \
  /usr/share/doc/bookclerk-server/copyright; do
  [[ -s "$file" ]] || fail "the package has no $file"
done
curl -fsS "$url/" | grep -qi "<!doctype html>" || fail "the web app is not served"

# Every address the service listens on is loopback.
pid=$(systemctl show --property MainPID --value bookclerkd)
listening=$(sudo ss -Hltnp | grep "pid=$pid," | awk '{print $4}')
[[ -n "$listening" ]] || fail "the service listens on nothing"
while read -r address; do
  case "$address" in
    127.0.0.1:* | "[::1]:"*) ;;
    *) fail "the service listens beyond this computer: $address" ;;
  esac
done <<<"$listening"

bookclerk version
if refusal=$(bookclerk library accounts smoke-secret 2>&1); then
  fail "the command opened the service's library without sudo"
fi
[[ "$refusal" == *sudo* && "$refusal" != *smoke-secret* ]] \
  || fail "the refusal doesn't say to use sudo, or repeats the arguments"
sudo bookclerk library accounts
# A link to finish the setup with, checked but not printed: it signs in.
sudo bookclerk login 2>/dev/null | grep -q "http://localhost:8787/" \
  || fail "bookclerk login printed no link"
owner=$(sudo stat -c %U /var/lib/bookclerk/library.db)
[[ "$owner" == bookclerk ]] || fail "library.db belongs to $owner"
mode=$(sudo stat -c %a /var/lib/bookclerk)
[[ "$mode" == 700 ]] || fail "other users can open /var/lib/bookclerk (mode $mode)"

# The unit keeps its hardening: 3.8 of 10 as shipped, where lower is better.
systemd-analyze security --no-pager --threshold=45 bookclerkd \
  || fail "the service is more exposed than its unit should leave it"

# Another library, named by an option, is the caller's own.
other=$(mktemp -d)
bookclerk --bookclerk-files "$other" library accounts
[[ -O "$other/library.db" ]] || fail "--bookclerk-files did not work as the caller"
rm -rf "$other"

# Naming the service's own library still works as its user, so root leaves no
# file there that the service can't read.
sudo sh -c "umask 077
  BOOKCLERK_FILES_DIR=/var/lib/bookclerk bookclerk config set library.auto_acquire false
  bookclerk --bookclerk-files /var/lib/bookclerk/ config set library.auto_acquire false"
owner=$(sudo stat -c %U /var/lib/bookclerk/config.toml)
[[ "$owner" == bookclerk ]] || fail "config.toml belongs to $owner"

# stored: the path and digest of every audio file in the service's library.
stored() {
  sudo find /var/lib/bookclerk/Audiobooks -type f -name '*.mp3' -exec sha256sum {} +
}

# again <label>: the Owner signs in and finds the book as it was stored.
again() {
  python3 "$library" again --url "$url" --state "$work/library.json" \
    || fail "$1: the library was not kept"
  [[ "$(stored)" == "$book" ]] || fail "$1: the stored book changed"
}

BOOKCLERK_SMOKE_TOKEN=$(sudo bookclerk daemon token) python3 "$library" first \
  --url "$url" --state "$work/library.json" || fail "the library could not be used"
book=$(stored)
[[ -n "$book" ]] || fail "no book was stored"
# The digest of what was uploaded is in the state file.
grep -qF "\"sha256\": \"${book%% *}\"" "$work/library.json" \
  || fail "the stored book does not hold the bytes that were sent"

# The same programs under a higher version: what dpkg does with an update.
# Uncompressed, since packing them well takes minutes.
key=$(sudo sha256sum /var/lib/bookclerk/master.key)
dpkg-deb -R "$package" "$work/newer"
sed -i -E 's/^(Version: .*)$/\1+smoke/' "$work/newer/DEBIAN/control"
dpkg-deb --root-owner-group -Znone --build "$work/newer" "$work/newer.deb" >/dev/null
chmod 755 "$work"
sudo apt-get install -y "$work/newer.deb"
[[ "$(dpkg-query -W -f '${Version}' bookclerk-server)" == *+smoke ]] || fail "the update was not installed"
[[ "$(systemctl show --property MainPID --value bookclerkd)" != "$pid" ]] \
  || fail "the update did not restart the service"
healthy "update"
again "update"

# And back, which is how docs/server/install.md undoes an update.
sudo apt-get install -y --allow-downgrades "$package"
healthy "return to the earlier version"
again "return to the earlier version"
sudo apt-get remove -y bookclerk-server
if systemctl is-active --quiet bookclerkd; then fail "the service still runs"; fi
sudo apt-get install -y "$package"
healthy "install after removal"
[[ "$(sudo sha256sum /var/lib/bookclerk/master.key)" == "$key" ]] \
  || fail "installing again changed the library's key"
again "install after removal"

# The command opens a key that the unit's own credential protects.
sudo install -m 0600 /dev/stdin /etc/bookclerk-smoke-password <<<"smoke-$RANDOM$RANDOM$RANDOM"
sudo install -D -m 0644 /dev/stdin /etc/systemd/system/bookclerkd.service.d/smoke.conf <<<"[Service]
LoadCredential=bookclerk-auth-password:/etc/bookclerk-smoke-password"
sudo systemctl daemon-reload
sudo systemctl restart bookclerkd
healthy "restart with an auth password"
sudo bookclerk config master-key status | tee /dev/stderr | grep -q BCK2 \
  || fail "the auth password did not wrap the library's key"
sudo bookclerk login 2>/dev/null | grep -q "http://localhost:8787/" \
  || fail "the command can't open the wrapped key"

sudo apt-get purge -y bookclerk-server
if systemctl is-active --quiet bookclerkd; then fail "the service still runs"; fi
sudo test -f /var/lib/bookclerk/library.db || fail "purging deleted the library"
echo "the server package works"
