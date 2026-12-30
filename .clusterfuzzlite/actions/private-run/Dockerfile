# The ClusterFuzzLite run-fuzzers image this action runs in, pinned by tag
# and digest. Kept in a Dockerfile so Dependabot bumps it in the same
# base-images pull request as the builder in .clusterfuzzlite/Dockerfile:
# the fuzzers link against the builder's glibc, so both must be built on
# the same Ubuntu release (docs/contributing/fuzzing.md#run-fuzzers-image).
# Both actions pin the same reference; the triage step in cflite-batch.yml
# reads it from .clusterfuzzlite/actions/private-run/Dockerfile.
FROM gcr.io/oss-fuzz-base/clusterfuzzlite-run-fuzzers:v1@sha256:6a9adbb502f3867f071c42a0f94a8fbfb12a4b9c14dbfd0b7925ee4278e8eb21
