# Global catalog

The `bookclerk-catalog` Worker is Bookclerk's shared catalog of book facts:
works, expressions, editions, people and the identifiers that point at them.
It starts from Open Library's monthly dumps and grows with facts Bookclerk
nodes have already resolved. Nodes reach it only through the `catalog`
plugin. The design is in the
[global catalog ADR](../../docs/adr/global-catalog.md).

> [!NOTE]
> Nothing here is deployed yet, and no import runs. A deploy workflow is
> added once the catalog's Cloudflare account is settled; the Worker will
> then serve `api.bookclerk.app/catalog/`.

## What is here

| File                         | What it does                                                                                          |
| ---------------------------- | ----------------------------------------------------------------------------------------------------- |
| `worker.ts`                  | The Worker: health check, `robots.txt`, the batched lookup, autocomplete, records, vectors, facts and MCP |
| `access.ts`                  | Signed access tokens and their tiers                                                                  |
| `lookup-request.ts`          | Sans-IO parser for lookup request bodies                                                              |
| `storage.ts`                 | The manifest and index files in the private bucket, read in cached blocks                             |
| `bucket.ts` | The private Backblaze B2 bucket over its S3 API: settings, reads, range reads, writes, listings, deletes |
| `s3-sign.ts` | AWS Signature Version 4 for the bucket's requests |
| `s3-list.ts` | Sans-IO parser for the bucket's `ListObjectsV2` replies |
| `claims.ts` | Durable Object that records generation claims once (B2 has no conditional writes) |
| `ids.ts`                     | Catalog ids: minting, text form, buckets                                                              |
| `identifiers.ts`             | Identifier normalization (ISBN, OCLC, LCCN, Open Library, ASIN) and index keys                        |
| `names.ts`                   | Name normalization and the exact and phonetic keys of the name index                                  |
| `name-request.ts`            | Sans-IO parser for autocomplete request bodies                                                        |
| `name-runs.ts`               | Sorted name entries the import writes between steps, with sparse indexes                              |
| `name-files.ts`              | The autocomplete files as Parquet: writing and prefix reads by row group                              |
| `name-import.ts`             | The import's autocomplete and record phases: merge, plan, partition                                   |
| `records.ts`                 | Catalog records: what an edition, work or person record holds, and the records route's answers        |
| `vector-files.ts`            | Work vectors as Parquet: int8 quantizing, writing, prefix reads and the vector manifest               |
| `vector-request.ts`          | Sans-IO parser for vector request bodies                                                              |
| `vector-pack.ts`             | Packs an embedding job's output lines into vector files                                               |
| `work-texts.ts`              | The text each work is embedded from                                                                   |
| `mcp-request.ts`             | Sans-IO checks of an MCP POST: JSON-RPC body and transport headers                                    |
| `mcp-tools.ts`               | The MCP tools' descriptions and argument checks                                                       |
| `mcp-server.ts`              | Answers MCP discovery, the tool list and tool calls over the catalog files                            |
| `ol-dump.ts`                 | Sans-IO parser for Open Library dump lines                                                            |
| `wikidata-dump.ts`           | Sans-IO parser and text filters for Wikidata dump lines                                               |
| `wikidata-facts.ts` | Wikidata facts filed under identifier index keys, their files, manifest and answers |
| `inflate.ts`                 | Resumable gzip decoder that stops at DEFLATE block boundaries                                         |
| `parquet-index.ts`           | The identifier index as Parquet files: writing and lookups by row group                               |
| `index-runs.ts`              | Packed, sorted index rows the import writes between steps                                             |
| `ol-import.ts`               | The Open Library import's steps: decode (editions, then authors and works), merge, partition, publish |
| `import-workflow.ts`         | The import as a Workflow, over the bucket and HTTP range reads                                        |
| `scripts/measure-dump.ts`    | Measures decoding, parsing and the index on a dump sample                                             |
| `scripts/export-texts.ts`    | Writes each work's embedding text from a generation's record files                                    |
| `scripts/pack-vectors.ts`    | Packs an embedding job's vectors into files and prints the manifest entry                             |
| `scripts/filter-wikidata.ts` | Filters a Wikidata dump to books and the people, series, genres and awards they link to |
| `scripts/pack-wikidata.ts` | Packs the filtered Wikidata entities into facts files and their manifest |

## Develop

```bash
npm ci
npm run typecheck
npm run lint
npm test
```

`npm test` runs the Worker's tests in the Workers runtime and the gzip
decoder's fuzz test in Node, where `node:zlib` is its oracle.

## Bucket

The catalog's files live in a private Backblaze B2 bucket. `wrangler.toml`
names its S3 endpoint and bucket (`B2_ENDPOINT`, `B2_BUCKET`); the
application key, limited to that bucket, is set as two secrets:

```bash
npx wrangler secret put B2_KEY_ID
npx wrangler secret put B2_APPLICATION_KEY
```

To measure a dump sample, download an editions dump (or its first tens of
megabytes) from Open Library and run:

```bash
npm run measure -- ol_dump_editions_latest.txt.gz 40
```
