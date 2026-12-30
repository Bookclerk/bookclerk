# The import jobs' Containers: scripts/wikidata-job.ts, and
# scripts/podcast-job.ts and scripts/librivox-job.ts when their objects start
# them
# (docs/adr/global-catalog.md#wikidata-import). Built from tools/catalog:
# only the scripts and the modules they import, and the runtime
# dependencies.
FROM node:26-trixie-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e

WORKDIR /job
COPY package.json package-lock.json ./
RUN npm ci --omit=dev --ignore-scripts && npm cache clean --force
COPY *.ts ./
COPY scripts/ scripts/
RUN mkdir /work && chown node:node /work

USER node
EXPOSE 8080
CMD ["node", "scripts/wikidata-job.ts"]
