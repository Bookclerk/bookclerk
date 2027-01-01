# The Container that embeds new episodes and their transcripts
# (text-embedder.ts, docs/adr/global-catalog.md#the-embedding-container): the
# server crates/bookclerk-text-vectors and the embedder plugin's default model.
# Built from the repository's root, since the server is a crate of the
# workspace. The model is part of the image, so the Container needs no network.
FROM rust:1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends jq \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src

# model.json is known by its SHA-256 and names the other files by theirs,
# which is also what the registry files them under.
COPY crates/bookclerk-plugins/platform/ai-embedder/models.json models.json
RUN set -eu; \
    model=$(jq -er .default models.json); \
    place=$(jq -er .registry models.json | cut -d/ -f2-)/$model; \
    token=$(curl -fsS "https://ghcr.io/token?scope=repository:$place:pull" | jq -er .token); \
    mkdir /model; \
    get() { \
      curl -fsSL --retry 3 -H "Authorization: Bearer $token" -o "/model/$1" \
        "https://ghcr.io/v2/$place/blobs/sha256:$2"; \
      echo "$2  /model/$1" | sha256sum -c -; \
    }; \
    get model.json "$(jq -er --arg model "$model" '.models[$model].model_json.sha256' models.json)"; \
    jq -er '.graph.model, .tokenizer.model, .base_rows.pack | "\(.file) \(.sha256)"' /model/model.json > files; \
    while read -r file sha256; do get "$file" "$sha256"; done < files

COPY . .
# Thin LTO links far faster than the release profile's.
RUN CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
    cargo build --release --locked -p bookclerk-text-vectors \
    && cp target/release/bookclerk-text-vectors /server

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
COPY --from=builder /model /model
COPY --from=builder /server /usr/local/bin/bookclerk-text-vectors
USER nobody
EXPOSE 8080
CMD ["bookclerk-text-vectors", "/model", "0.0.0.0:8080"]
