# The ClusterFuzzLite run-fuzzers image this action runs in, pinned by tag
# and digest. Kept in a Dockerfile so Dependabot bumps it in the same
# base-images pull request as the builder in .clusterfuzzlite/Dockerfile:
# the fuzzers link against the builder's glibc, so both must be built on
# the same Ubuntu release (docs/contributing/fuzzing.md#run-fuzzers-image).
# Both actions pin the same reference; the triage step in cflite-batch.yml
# reads it from .clusterfuzzlite/actions/private-run/Dockerfile.
FROM gcr.io/oss-fuzz-base/clusterfuzzlite-run-fuzzers:v1@sha256:5812d79f0deedb1382c43785d122de53860eb0294c13aeec7fb01dd2eb22c3f1
