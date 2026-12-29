#!/usr/bin/env bash
# Runs the tests a release candidate must pass by name, because each guards
# against losing somebody's settings or books:
#
#   scripts/ci/release-blockers.sh <settings | buckets | b2>
#
# CI runs these with the rest of the suite. Here they run on the commit about
# to be released, and a test that was renamed, filtered out or ignored fails
# as loudly as one that broke. `release-prepare.yml` calls each group; its run
# is the record (docs/contributing/packaging.md#preparing-a-release).
set -euo pipefail

cd "$(dirname "$0")/../.."
log=$(mktemp)
trap 'rm -f "$log"' EXIT

# named <package> <target option> <test>...: every test ran and passed.
named() {
  local package=$1 target=$2 missing=0 test
  shift 2
  cargo test --locked -p "$package" "$target" ${TEST_NAME:+"$TEST_NAME"} -- "$@" 2>&1 | tee "$log"
  for test in "$@"; do
    if ! grep -qE "^test (.*::)?$test \.\.\. ok$" "$log"; then
      echo "::error::$package: $test did not run and pass" >&2
      missing=1
    fi
  done
  return "$missing"
}

case "${1:-}" in
  settings)
    # A refused settings change keeps what somebody else saved meanwhile, and
    # the secrets the kept settings name. The router's tests start the jailed
    # platform plugins.
    cargo build --locked -p bookclerk-jail -p bookclerk-workerd -p bookclerk-media-worker \
      -p bookclerk-plugin-database-sqlite -p bookclerk-plugin-destination-local
    TEST_NAME=router named bookclerkd --test \
      refused_cutover_preserves_an_acknowledged_concurrent_revision \
      refused_cutover_and_oidc_put_keep_resolvable_secrets
    ;;
  buckets)
    # Moving or deleting a file never takes the one that replaced it.
    named bookclerkd-media --lib \
      bucket_cleanup_keeps_a_replacement_after_the_last_listing \
      bucket_moves_and_deletes_only_the_listed_source_version \
      bucket_prune_keeps_replacements_and_objects_without_a_listed_identity \
      an_unconfirmed_first_bucket_removal_does_not_reoffer_the_rest
    named bookclerk-storage --lib conditioned_move_keeps_an_upload_replaced_at_delete
    ;;
  b2)
    # The plugin links the SDK's folder, and installing it builds the SDK.
    npm ci --prefix packages/plugin-sdk
    cd crates/bookclerk-plugins/optional/destination-b2
    npm ci
    npm test
    ;;
  *)
    echo "usage: release-blockers.sh <settings | buckets | b2>" >&2
    exit 2
    ;;
esac
echo "the $1 release tests passed on $(git rev-parse HEAD)"
