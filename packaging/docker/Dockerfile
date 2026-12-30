# Production image: bookclerkd + CLI with the platform bundle.
#
# Build from the repository root:
#   docker build -f packaging/docker/Dockerfile -t bookclerkd .
#
# The image carries the `cargo package-platform` bundle under /opt/bookclerk:
# the hosts, bookclerk-media-worker, bookclerk-jail, bookclerk-workerd, the
# pinned workerd, and the sqlite, local, embedder, media_download and metadata_files platform plugins under plugins/.
# On first start (and after an image upgrade) bookclerkd installs those
# plugins into BOOKCLERK_FILES_DIR (/config) and records them in its install
# ledger, so a fresh volume boots with a working database and local output.
#
# Isolation stays at the shipped default ("required" for plugins and media):
# a host that cannot confine a guest refuses to run it. Docker's default
# seccomp profile allows Landlock since Docker 20.10.14; see
# docs/server/operations.md#docker.
#
# Volumes:
#   /config  BOOKCLERK_FILES_DIR (config.toml, library.db, master.key, plugins/)
#   /data    acquired audiobooks: `bookclerk plugins config set local root /data/Audiobooks`
#
# Operator auth is on by default (token sealed in library.db, or
# BOOKCLERK_OPERATOR_TOKEN). Wrap master.key at rest with a password mounted
# as a secret file and named by BOOKCLERK_AUTH_PASSWORD_FILE (preferred: it
# stays out of `docker inspect`), or BOOKCLERK_AUTH_PASSWORD. bookclerkd listens on loopback inside the container; to publish the
# port, override explicitly, e.g.:
#   -e BOOKCLERK_DAEMON_LISTEN=0.0.0.0:8787 -p 8787:8787
#
# HEALTHCHECK asks the daemon itself (`bookclerk daemon health`), so `docker
# ps`, Compose's `depends_on: condition: service_healthy` and an orchestrator
# know when the library answers. It signs in to nothing and opens no database.
#
# Bills of materials: /opt/bookclerk/SBOM.cdx.json lists what Bookclerk was
# built from, SBOM-system.cdx.json the Debian packages below it.
#
# Base images are pinned by digest; Dependabot (docker ecosystem) bumps them.
# The node major must equal the `nodejs` pin in /.tool-versions.

FROM node:26-trixie-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS ui
WORKDIR /src/ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY ui/ ./
# `tsc -b` also type-checks ui/visual, which imports the page lists kept with
# the Workers they describe; each needs its package.json to be read as a module.
COPY tools/site/package.json /src/tools/site/package.json
COPY tools/site/audit/pages.ts /src/tools/site/audit/pages.ts
COPY tools/diagnostics-collector/package.json /src/tools/diagnostics-collector/package.json
COPY tools/diagnostics-collector/visual/pages.ts /src/tools/diagnostics-collector/visual/pages.ts
RUN npm run build
# The minified SDK bundle bookclerk-workerd embeds, which is not committed.
WORKDIR /src/packages/plugin-sdk
COPY packages/plugin-sdk/ ./
RUN npm ci --no-audit --no-fund && npm run build

FROM rust:1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends capnproto \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
# Built in the ui stage, so package-platform finds a current ui/dist and SDK
# bundle and does not need Node here.
COPY --from=ui /src/ui/dist ui/dist
COPY --from=ui /src/packages/plugin-sdk/embed/bookclerk_plugin.min.js packages/plugin-sdk/embed/
# The release profile's link-time optimization. The defaults are
# Cargo.toml's (fat LTO, one codegen unit), what every shipped image uses.
# Only the hosted demo's build (packaging/demo/docker-bake.hcl) passes
# thin LTO and parallel codegen units, which links in a fraction of the time.
ARG RELEASE_LTO=true
ARG RELEASE_CODEGEN_UNITS=1
# The commit being built, which diagnostics reports carry (the build context
# has no .git to read it from). Empty leaves reports saying "unknown".
ARG BUILD_COMMIT=
# Release hosts + helpers + pinned workerd + sqlite/local/embedder/media_download/metadata_files, stamped and laid
# out exactly as the release archive. The bundle-local ledger is dropped: the
# host stamps its own ledger in BOOKCLERK_FILES_DIR when it installs the
# plugins.
RUN CARGO_PROFILE_RELEASE_LTO="$RELEASE_LTO" \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS="$RELEASE_CODEGEN_UNITS" \
    BOOKCLERK_BUILD_COMMIT="$BUILD_COMMIT" \
    cargo package-platform --out /dist \
    && bundle=$(find /dist -mindepth 1 -maxdepth 1 -type d -name 'bookclerk-*') \
    && test -n "$bundle" \
    && mv "$bundle" /opt/bookclerk \
    && rm -f /opt/bookclerk/install-ledger.json /opt/bookclerk/.plugin-mutation.lock \
    && test -x /opt/bookclerk/bookclerkd \
    && test -x /opt/bookclerk/bookclerk-jail \
    && test -x /opt/bookclerk/bookclerk-workerd \
    && test -x /opt/bookclerk/bookclerk-media-worker \
    && test -x /opt/bookclerk/workerd \
    && test -s /opt/bookclerk/LICENSE \
    && test -s /opt/bookclerk/TRADEMARK.md \
    && test -s /opt/bookclerk/THIRD-PARTY-NOTICES.txt \
    && test -s /opt/bookclerk/SBOM.cdx.json \
    && test -s /opt/bookclerk/ui/dist/index.html \
    && test "$(find /opt/bookclerk/plugins -mindepth 2 -maxdepth 2 -name plugin.toml | wc -l)" -ge 5

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --home /var/lib/bookclerk --create-home --shell /usr/sbin/nologin bookclerk \
    && mkdir -p /config /data/Audiobooks \
    && chown -R bookclerk:bookclerk /config /data
# Root-owned and read-only to the service user. The helpers and plugins/ must
# stay beside the host binaries: that is where the hosts look for them.
COPY --from=builder /opt/bookclerk /opt/bookclerk
COPY packaging/docker/system-sbom.sh /tmp/system-sbom.sh
RUN sh /tmp/system-sbom.sh > /opt/bookclerk/SBOM-system.cdx.json \
    && rm /tmp/system-sbom.sh
COPY config/config.example.toml /etc/bookclerk/config.example.toml
RUN ln -s /opt/bookclerk/bookclerk /usr/local/bin/bookclerk \
    && ln -s /opt/bookclerk/bookclerkd /usr/local/bin/bookclerkd
ENV BOOKCLERK_FILES_DIR=/config \
    BOOKCLERK_CONFIG=/config/config.toml \
    BOOKCLERK_DAEMON_LISTEN=127.0.0.1:8787
VOLUME ["/config", "/data"]
EXPOSE 8787
USER bookclerk
WORKDIR /config
# A first start installs the platform plugins and creates the library, which
# takes a while on a small machine; failures count only after that.
HEALTHCHECK --interval=30s --timeout=10s --start-period=180s --start-interval=5s --retries=3 \
    CMD ["/opt/bookclerk/bookclerk", "daemon", "health"]
ENTRYPOINT ["/opt/bookclerk/bookclerkd"]
