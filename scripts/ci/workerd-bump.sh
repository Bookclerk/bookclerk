#!/usr/bin/env bash
# Apply the workerd pin bump to this checkout and check it is the bump the run
# chose.
#
#   scripts/ci/workerd-bump.sh <cooldown days> [expected tree id]
#
# workerd-pin-bump.yml applies the bump in three jobs: the one that picks the
# release, the one that builds and runs it, and the one that opens the pull
# request with the automation App's token. The last takes nothing from the
# second, which ran a workerd nobody has reviewed; it makes the bump again
# with main's scripts. The id of the resulting git tree covers every changed
# byte, so equal ids mean all three hold the same pin and the same digests.
#
# Leaves the bump as uncommitted changes and appends `tag=` and `tree=` to
# $GITHUB_OUTPUT. Fails when the tree is not the expected one, which also
# happens when another release cleared the cooldown between two jobs; the
# next daily run picks that one.

set -euo pipefail

cooldown="${1:?usage: workerd-bump.sh <cooldown days> [expected tree id]}"
expected="${2:-}"

python3 scripts/bump-workerd-pin.py --cooldown-days "$cooldown" --write
python3 scripts/sync-workerd-pin.py --check

tag="$(python3 -c 'import json; print(json.load(open("crates/bookclerk-workerd/workerd-pin.json"))["release_tag"])')"
if [[ ! "$tag" =~ ^v1\.[0-9]{8}(\.[0-9]+)?$ ]]; then
  echo "::error::not a workerd release tag" >&2
  exit 1
fi

git add --all
tree="$(git write-tree)"
git reset --quiet
if [[ -n "$expected" && "$tree" != "$expected" ]]; then
  echo "::error title=workerd pin bump::this job made another bump ($tag) than the one the run chose; nothing is published" >&2
  exit 1
fi

echo "workerd $tag, tree $tree"
{
  echo "tag=$tag"
  echo "tree=$tree"
} >>"${GITHUB_OUTPUT:-/dev/null}"
