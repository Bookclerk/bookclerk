# shellcheck shell=bash
# Sourced by the workflows that build on images already in the registry.

# published_digest <repository> <tag> <commit>: prints the digest behind the
# tag when its attestation says images-publish.yml, in this repository, built
# it from that commit on a GitHub-hosted runner. The tag alone proves nothing:
# anyone who can write to the packages can move it. Returns 1 otherwise.
published_digest() {
  local repo=$1 tag=$2 sha=$3 manifest digest
  manifest=$(docker buildx imagetools inspect "$repo:$tag" --format '{{json .Manifest}}' 2>/dev/null) || return 1
  digest=$(python3 scripts/demo_image.py digest <<<"$manifest") || return 1
  verified_digest "$repo" "$digest" "$sha"
}

# verified_digest <repository> <digest> <commit>: prints the digest when it
# has that provenance. Returns 1 otherwise.
verified_digest() {
  local repo=$1 digest=$2 sha=$3
  [[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || return 1
  if ! gh attestation verify "oci://$repo@$digest" \
    --repo "$GITHUB_REPOSITORY" \
    --signer-workflow "$GITHUB_REPOSITORY/.github/workflows/images-publish.yml" \
    --source-digest "$sha" --deny-self-hosted-runners >/dev/null; then
    echo "::warning::$repo@$digest has no provenance from images-publish.yml for $sha" >&2
    return 1
  fi
  printf '%s\n' "$digest"
}
