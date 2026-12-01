# ClusterFuzzLite build image for the cargo-fuzz targets under fuzz/.
# base-builder-rust provides nightly Rust, cargo-fuzz and the sanitizers.
FROM gcr.io/oss-fuzz-base/base-builder-rust:v1@sha256:99ce521d18330119973205ac941a46f3aa5a1b13eb41d193127d1a1321e95c84
# The image's pinned nightly predates the workspace's rust-version (1.94).
# Bump this date together with that MSRV.
ENV RUSTUP_TOOLCHAIN=nightly-2026-10-17
RUN rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --component rust-src
# The packages apt-packages lists, from the .deb files the workflow fetched
# into .clusterfuzzlite/debs when there are any (they survive an Ubuntu
# archive outage), else from apt.
COPY .clusterfuzzlite/ /tmp/cflite/
COPY scripts/ci/install-debs.sh /tmp/cflite/
RUN /tmp/cflite/install-packages.sh && rm -rf /tmp/cflite
COPY . $SRC/bookclerk
WORKDIR $SRC/bookclerk
COPY .clusterfuzzlite/build.sh $SRC/
