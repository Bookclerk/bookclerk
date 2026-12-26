# Hosted demo image: the production image plus the four storefront plugins,
# minus everything that could acquire a book. Built on
# the production builder and runtime stages of packaging/docker/Dockerfile
# from the same commit, so every crate and plugin in the demo is the version
# production ships, in one BuildKit build that never exports the builder:
#
#   docker buildx bake -f packaging/demo/docker-bake.hcl --load demo
#
# (from the repository root; the result is tagged bookclerk-demo:local).
# images-publish.yml and demo-deploy.yml both build it this way. The bake
# file builds the demo's binaries with thin LTO and parallel codegen units
# rather than the fat LTO shipped images use, which links far faster.
#
# The build context is this directory; the workflow writes version.txt (the
# commit) into it.
#
# What differs from production, and why:
#   - The storefronts (Audible, Libro.fm, Chirp, GraphicAudio) are staged
#     from the production builder, with their shipped network grants. Covers,
#     store icons and avatars are downloaded through the production image's
#     own `media_download` plugin and re-encoded by bookclerk-media-worker,
#     so the web app can load them from its own origin.
#   - No `local` output plugin: with no destination deployed, the host
#     refuses acquire work by its own fail-closed rules. The demo Worker
#     refuses the acquire routes before that (tools/demo/src/routes.ts).
#   - plugins.isolation and media.isolation = "best-effort": Cloudflare's
#     container kernel has no Landlock, so the host could not jail any guest
#     or image job otherwise. Decided for the demo only: it runs first-party
#     plugins, visitors cannot add others, and the media worker only
#     processes images there, so each visitor's own VM is the boundary. The
#     jail still applies seccomp, each guest's network policy and the media
#     worker's own process limits. Shipped builds keep "required".
#   - plugins.jail.session_cgroups = "off": the container delegates no
#     cgroup, so every start would warn about something nobody can change
#     here. The container's own size is the limit.
#   - bookclerkd listens on all interfaces inside the VM, where only the
#     Worker reaches it.
#   - The statement trace is not written to stderr (BOOKCLERK_LOG). Nobody
#     reads a container's stderr, and a page can make hundreds of database
#     requests on a quarter of a CPU. Problem reports still carry the trace:
#     the report ring keeps it whatever this filter says. In the bake it
#     would push the seed's own lines past BuildKit's log limit.
#   - The library is seeded at build time (the `seeded` stage, bake-seed.sh):
#     bookclerk-demo-seed adds a second library user with books, a wishlist
#     and an offline branch (crates/bookclerk-demo-seed), approves and
#     deploys the storefronts (their manifest grants, as the Worker does),
#     fetches each title's record from its store's catalog through them,
#     with the biographies and pictures of its authors, and writes through
#     the library code of this commit, never raw SQL. bookclerkd then downloads the default embedding
#     model, embeds the library with it and stores Sam's Discover shelves
#     (a container never downloads a model, so the image ships it under
#     /opt/bookclerk/models and the template ships the vectors), and
#     `--bake-finish` strips everything a container must make for itself
#     (master.key and the library secret fingerprint, the covers URL key,
#     leases, plugin sessions). The build fails if any of it is left.
#   - boot.sh copies that template into the container's empty files dir and
#     execs bookclerkd, which mints this container's own key. Without a
#     template, or when the copy fails, it seeds live as before; if that
#     fails too, bookclerkd still starts, with an empty library.

# The bake file points these at the production Dockerfile's stages.
ARG BUILDER=bookclerk-builder:demo
ARG RUNTIME=bookclerk:demo

FROM ${BUILDER} AS storefronts
WORKDIR /src
# The link settings the builder stage got (see docker-bake.hcl).
ARG RELEASE_LTO=true
ARG RELEASE_CODEGEN_UNITS=1
# Reuses the release build the production image already made.
#
# The seed links the host's library and plugin-host crates, and Cargo unifies
# features across the packages of one invocation. Built beside the
# storefronts, those crates (sqlx, sea-orm, reqwest, rustls...) got a
# different feature set and recompiled from scratch. So the seed builds in
# the exact package set `cargo package-platform` built (`build-app --platform
# --print` lists it), where every dependency is already fresh and only the
# seed itself compiles. The storefronts, which share none of the library
# stack, build in their own invocation; stage-plugins then only lays out
# what was built. The observability store comes along so the demo keeps its
# own logs, traces and metrics; the seed sets it to `memory_only`, so it
# needs no files destination and acquire still fails closed.
RUN set -eu; \
    export CARGO_PROFILE_RELEASE_LTO="$RELEASE_LTO" \
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS="$RELEASE_CODEGEN_UNITS"; \
    packages="$(cargo build-app --platform --print)"; \
    test -n "$packages"; \
    platform="$(printf '%s\n' "$packages" | sed 's/^/-p /')"; \
    cargo build --release $platform -p bookclerk-demo-seed; \
    cargo build --release \
      -p bookclerk-plugin-source-audible \
      -p bookclerk-plugin-observability-store; \
    cargo stage-plugins --release --skip-build --plugin audible --plugin libro --plugin chirp --plugin graphicaudio --plugin store \
    && mkdir -p /out \
    && cp -a target/plugin-artifacts/. /out/ \
    && test "$(find /out -mindepth 2 -maxdepth 2 -name plugin.toml | wc -l)" -eq 5 \
    && install -m 0755 target/release/bookclerk-demo-seed /bookclerk-demo-seed

# The notices of the production image, plus what the demo adds to it.
ARG BUILD_COMMIT=
RUN BOOKCLERK_BUILD_COMMIT="$BUILD_COMMIT" cargo package-notices --out /notices \
      -p bookclerk-demo-seed \
      -p bookclerk-plugin-source-audible \
      -p bookclerk-plugin-observability-store

FROM ${RUNTIME} AS demo-base
USER root
RUN test -x /opt/bookclerk/bookclerk-media-worker \
    && for manifest in /opt/bookclerk/plugins/*/plugin.toml; do \
         if grep -qx 'id = "local"' "$manifest"; then rm -rf "$(dirname "$manifest")"; fi; \
       done \
    && ! grep -rqx 'id = "local"' /opt/bookclerk/plugins \
    && grep -rqx 'id = "sqlite"' /opt/bookclerk/plugins \
    && grep -rqx 'id = "media_download"' /opt/bookclerk/plugins
COPY --from=storefronts /out/ /opt/bookclerk/storefronts/
COPY --from=storefronts /bookclerk-demo-seed /opt/bookclerk/bookclerk-demo-seed
COPY --from=storefronts /notices/ /opt/bookclerk/
RUN test -s /opt/bookclerk/LICENSE \
    && test -s /opt/bookclerk/TRADEMARK.md \
    && grep -q bekko-embedding /opt/bookclerk/THIRD-PARTY-NOTICES.txt
COPY version.txt /opt/bookclerk/DEMO_VERSION
ENV BOOKCLERK_PLUGIN_DIRS=/opt/bookclerk/storefronts \
    BOOKCLERK_PLUGIN_ISOLATION=best-effort \
    BOOKCLERK_PLUGIN_JAIL_SESSION_CGROUPS=off \
    BOOKCLERK_MEDIA_ISOLATION=best-effort \
    BOOKCLERK_DAEMON_LISTEN=0.0.0.0:8787 \
    BOOKCLERK_LOG=bookclerk=info,warn,sql_trace=off
USER bookclerk

# Seeds the template with network access (the storefronts' catalogs) and
# runs bookclerkd once to store Sam's Discover shelves. Same layout and
# plugin paths as the final image, so the baked plugin keys match.
FROM demo-base AS seeded
USER root
RUN install -d -o bookclerk -g bookclerk -m 0700 /seed /seed-models
COPY --chmod=0755 bake-seed.sh /usr/local/bin/bake-seed
USER bookclerk
ENV BOOKCLERK_FILES_DIR=/seed \
    BOOKCLERK_CONFIG=/seed/config.toml \
    BOOKCLERK_DEMO_MODELS_OUT=/seed-models
RUN /usr/local/bin/bake-seed

FROM demo-base
# The embedding model before the template: a seed refresh replaces only the
# template's layer (Dockerfile.refresh), so the model's 141 MB ship once.
COPY --from=seeded --chown=bookclerk:bookclerk /seed-models /opt/bookclerk/models
COPY --from=seeded --chown=bookclerk:bookclerk /seed /opt/bookclerk/seeded
COPY --chmod=0755 boot.sh /opt/bookclerk/demo-boot.sh
# A session's container has a quarter of a CPU, and its Worker already watches
# whether it answers.
HEALTHCHECK NONE
# Copy the baked library into the empty files dir (or seed live without
# one), then hand the process over to bookclerkd.
ENTRYPOINT ["/opt/bookclerk/demo-boot.sh"]
