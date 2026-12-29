# ClusterFuzzLite build image for the cargo-fuzz targets under fuzz/.
# base-builder-rust provides nightly Rust, cargo-fuzz and the sanitizers.
# Its Ubuntu release must match the clusterfuzzlite-run-fuzzers image pinned
# in .clusterfuzzlite/actions/*/Dockerfile: the fuzzers link against this
# image's glibc and run in that one. Dependabot bumps both in one pull
# request (docs/contributing/fuzzing.md#run-fuzzers-image).
FROM gcr.io/oss-fuzz-base/base-builder-rust:v1@sha256:a7dbc7e68e33c4cc6b5fb4457cfbd0403fa9817306903e4fb1e15fed5bf3cf93
# The image's pinned nightly predates the workspace's rust-version (1.94).
# Bump this date together with that MSRV.
ENV RUSTUP_TOOLCHAIN=nightly-2026-10-17
RUN rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --component rust-src,llvm-tools
# The packages apt-packages lists, from several mirrors so an outage of
# Ubuntu's own archive does not fail the build.
COPY .clusterfuzzlite/apt-packages .clusterfuzzlite/install-packages.sh /tmp/cflite/
RUN /tmp/cflite/install-packages.sh && rm -rf /tmp/cflite
COPY . $SRC/bookclerk
WORKDIR $SRC/bookclerk
COPY .clusterfuzzlite/build.sh $SRC/
