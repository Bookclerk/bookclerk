#!/usr/bin/env bash
# Runs upgrade.sh from the image people have now to a newer one:
#
#   packaging/docker/upgrade-published.sh <repository> <newer image>
#
# That is the repository's `latest`. Before the first release it is `edge`,
# whose database layout may still differ from the newer image's, so a refusal
# to open it is accepted (see upgrade.sh). A repository with neither has
# nobody to upgrade. The registry answers "denied" for a package that doesn't
# exist as well as for one this caller may not read, so that answer fails,
# unless UPGRADE_FORK=1 says that this is a fork, which may have none.
set -euo pipefail

repository=${1:?usage: upgrade-published.sh <repository> <newer image>}
newer=${2:?usage: upgrade-published.sh <repository> <newer image>}
here=$(dirname "$0")

for tag in latest edge; do
  found=
  # A registry that fails to answer is no proof that the tag is missing.
  for _ in 1 2 3; do
    if answer=$(docker manifest inspect "$repository:$tag" 2>&1 >/dev/null); then
      found=yes
      break
    elif grep -qiE 'no such manifest|manifest unknown|not found' <<<"$answer" \
      || { [ "${UPGRADE_FORK:-}" = 1 ] && grep -qiE 'denied|unauthorized' <<<"$answer"; }; then
      found=no
      break
    fi
    sleep 5
  done
  case "$found" in
    yes)
      echo "upgrading from $repository:$tag"
      docker pull --quiet "$repository:$tag"
      [ "$tag" = latest ] || export UPGRADE_UNRELEASED=1
      exec bash "$here/upgrade.sh" "$repository:$tag" "$newer"
      ;;
    no) ;;
    *)
      echo "::error::$repository:$tag: $answer" >&2
      exit 1
      ;;
  esac
done
echo "::notice::$repository has no published image to upgrade from"
