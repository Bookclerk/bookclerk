# The Wikidata import job's Container (scripts/wikidata-job.ts,
# docs/adr/global-catalog.md#wikidata-import). Built from tools/catalog:
# only the scripts and the modules they import, and the runtime
# dependencies.
FROM node:26-trixie-slim@sha256:e6bedef217677b276c591795e169840edd9096dbf13f29df8ef8d1856b8820bc

WORKDIR /job
COPY package.json package-lock.json ./
RUN npm ci --omit=dev --ignore-scripts && npm cache clean --force
COPY *.ts ./
COPY scripts/ scripts/
RUN mkdir /work && chown node:node /work

USER node
ENV WIKIDATA_WORK=/work
EXPOSE 8080
CMD ["node", "scripts/wikidata-job.ts"]
