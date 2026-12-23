# The ClusterFuzzLite run-fuzzers image this action runs in, pinned by tag
# and digest. Kept in a Dockerfile so Dependabot bumps it in the same
# base-images pull request as the builder in .clusterfuzzlite/Dockerfile:
# the fuzzers link against the builder's glibc, so both must be built on
# the same Ubuntu release (docs/contributing/fuzzing.md#run-fuzzers-image).
# Both actions pin the same reference; the triage step in cflite-batch.yml
# reads it from .clusterfuzzlite/actions/private-run/Dockerfile.
FROM gcr.io/oss-fuzz-base/clusterfuzzlite-run-fuzzers:v1@sha256:0abdfc0ef8b3f5fc9c78dc38982e30ca40e9efa7d2a7babe2b59b118b6d0536c
