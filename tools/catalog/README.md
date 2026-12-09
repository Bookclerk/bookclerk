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

| File | What it does |
| --- | --- |
| `worker.ts` | The Worker: health check and `robots.txt` for now |
| `ids.ts` | Catalog ids: minting, text form, buckets |
| `identifiers.ts` | Identifier normalization (ISBN, OCLC, LCCN, Open Library, ASIN) and index keys |
| `ol-dump.ts` | Sans-IO parser for Open Library dump lines |
| `inflate.ts` | Resumable gzip decoder that stops at DEFLATE block boundaries |
| `parquet-index.ts` | The identifier index as Parquet files: writing and lookups by row group |
| `scripts/measure-dump.ts` | Measures decoding, parsing and the index on a dump sample |

## Develop

```bash
npm ci
npm run typecheck
npm run lint
npm test
```

`npm test` runs the Worker's tests in the Workers runtime and the gzip
decoder's fuzz test in Node, where `node:zlib` is its oracle.

To measure a dump sample, download an editions dump (or its first tens of
megabytes) from Open Library and run:

```bash
npm run measure -- ol_dump_editions_latest.txt.gz 40
```
