#!/usr/bin/env bash
# Checks the files attached to a published release:
#
#   scripts/ci/verify-release.sh <tag> <commit> [<file for the image digests>]
#
# `SHA256SUMS` must carry an attestation that release-prepare.yml, in this
# repository and on a GitHub-hosted runner, made it from that commit. Every
# file it lists must be attached with that content, and nothing else may be.
# With a third argument, the list of images that were tested for the release
# (`bookclerk-<version>-images.json`) is copied there.
# Needs gh with GH_TOKEN, and GITHUB_REPOSITORY.
set -euo pipefail

tag=${1:?usage: verify-release.sh <tag> <commit>}
sha=${2:?usage: verify-release.sh <tag> <commit>}
images=${3:-}
# The script changes folders, so a relative file is named from here.
[[ -z "$images" || "$images" == /* ]] || images=$PWD/$images
repo=${GITHUB_REPOSITORY:?}

cd "$(dirname "$0")/../.."
# Only a plain v<major>.<minor>.<patch> goes further.
printf '%s' "$tag" | python3 scripts/image_release_tags.py >/dev/null

files=$(mktemp -d)
trap 'rm -rf "$files"' EXIT
gh release download "$tag" --repo "$repo" --dir "$files"
if ! [[ -f "$files/SHA256SUMS" ]]; then
  echo "::error::$tag has no SHA256SUMS; prepare a release with release-prepare.yml" >&2
  exit 1
fi
gh attestation verify "$files/SHA256SUMS" --repo "$repo" \
  --signer-workflow "$repo/.github/workflows/release-prepare.yml" \
  --source-digest "$sha" --deny-self-hosted-runners >/dev/null \
  || { echo "::error::$tag: SHA256SUMS was not made by release-prepare.yml from $sha" >&2; exit 1; }
cd "$files"
sha256sum --check --strict SHA256SUMS
# `sha256sum` reports what is listed and missing; this, what is not listed.
unlisted=$(comm -13 <(awk '{print $2}' SHA256SUMS | LC_ALL=C sort) \
  <(find . -type f ! -name SHA256SUMS -printf '%P\n' | LC_ALL=C sort))
if [[ -n "$unlisted" ]]; then
  echo "::error::$tag has files its SHA256SUMS does not list: $unlisted" >&2
  exit 1
fi
if [[ -n "$images" ]]; then
  cp "bookclerk-${tag#v}-images.json" "$images" \
    || { echo "::error::$tag does not say which images were tested" >&2; exit 1; }
fi
echo "$tag ships what was tested on $sha"
