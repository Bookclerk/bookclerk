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

| File                          | What it does                                                                                                                                                                                                                                                                                                                |
| ----------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `worker.ts`                   | The Worker: health check, `robots.txt`, sign-in, the batched lookup, autocomplete, records, vectors, facts, search, MCP, the intake of fingerprints and edition claims, the fingerprint lookup and match, the hourly folds and the merge of the fingerprint layers; also the `CatalogBooks` entrypoint our own Workers bind |
| `access.ts`                   | Signed access tokens and their tiers                                                                                                                                                                                                                                                                                        |
| `session.ts`                  | Sign-in: sans-IO parser, proof of work and signature check behind the tokens the `catalog` plugin gets                                                                                                                                                                                                                      |
| `contributor.ts`              | Contributor keys: registration with a minute of work, and the signing headers every contribution carries                                                                                                                                                                                                                    |
| `fingerprint-offer.ts`        | Sans-IO parser for fingerprint offers: which prints a plugin holds, by edition identifier and file                                                                                                                                                                                                                          |
| `prints.ts`                   | Sans-IO parsers for uploaded prints and clips to match, and the comparisons that say two prints, or a clip and a stretch of one, are one recording                                                                                                                                                                          |
| `intake.ts`                   | The intake database: registered keys, asks, witnesses, comparison verdicts and the vesting rule                                                                                                                                                                                                                             |
| `migrations/`                 | The intake database's schema (D1), and the folds' bookkeeping                                                                                                                                                                                                                                                               |
| `edition-claim.ts`            | Sans-IO parser for edition claims: what a library's stores say about an edition                                                                                                                                                                                                                                             |
| `claim-intake.ts`             | Records edition claims in the intake database and answers each                                                                                                                                                                                                                                                              |
| `claim-fold.ts`               | The claim fold: publishes each fact two libraries state, under a lease of its own                                                                                                                                                                                                                                           |
| `claim-files.ts`              | The contributed set: its shard files' names, its manifest, and lookups that read it beside the base index                                                                                                                                                                                                                   |
| `fingerprint-files.ts`        | The published fingerprint set: prints files, postings files and the manifest that names their layers                                                                                                                                                                                                                        |
| `snappy.ts`                   | Snappy decoding for pages of the fingerprint files, with every length checked                                                                                                                                                                                                                                               |
| `fingerprint-fold.ts`         | The fold: publishes newly vested prints from the intake as one layer, under a lease                                                                                                                                                                                                                                         |
| `fingerprint-merge.ts`        | The merge: rewrites small layers of the fingerprint set as larger ones, a few shards a run                                                                                                                                                                                                                                  |
| `fingerprint-match.ts`        | Reads of the fingerprint set: prints by digest prefix, and the print a clip of audio is from                                                                                                                                                                                                                                |
| `plugin-contract.test.ts`     | The `catalog` plugin's client against this Worker, and the answers its unit tests replay                                                                                                                                                                                                                                    |
| `plugin-contribution.test.ts` | The `catalog` plugin contributing fingerprints and store facts to this Worker                                                                                                                                                                                                                                               |
| `lookup-request.ts`           | Sans-IO parser for lookup request bodies                                                                                                                                                                                                                                                                                    |
| `book-reads.ts`               | What the `CatalogBooks` entrypoint answers our own Workers: books by typed title, pasted identifier or id                                                                                                                                                                                                                   |
| `storage.ts`                  | The manifest and index files in the private bucket, read in cached blocks                                                                                                                                                                                                                                                   |
| `bucket.ts`                   | The private Backblaze B2 bucket over B2's native API (Backblaze's SDK): sign-in, reads, range reads, writes, listings, deletes                                                                                                                                                                                              |
| `b2-replies.ts`               | Sans-IO checks of the B2 replies the bucket uses: session hosts and bucket id, listings, upload URLs                                                                                                                                                                                                                        |
| `claims.ts`                   | Durable Object that records generation claims once (B2 has no conditional writes) and keeps the fold's lease                                                                                                                                                                                                                |
| `ids.ts`                      | Catalog ids: minting, text form, buckets                                                                                                                                                                                                                                                                                    |
| `identifiers.ts`              | Identifier normalization (ISBN, OCLC, LCCN, Open Library, ASIN, and any source's own ids by label) and index keys                                                                                                                                                                                                           |
| `names.ts`                    | Name normalization and the exact and phonetic keys of the name index                                                                                                                                                                                                                                                        |
| `name-request.ts`             | Sans-IO parser for autocomplete request bodies                                                                                                                                                                                                                                                                              |
| `name-runs.ts`                | Sorted name entries the import writes between steps, with sparse indexes                                                                                                                                                                                                                                                    |
| `name-files.ts`               | The autocomplete files as Parquet: writing and prefix reads by row group                                                                                                                                                                                                                                                    |
| `name-import.ts`              | The import's autocomplete and record phases: merge, plan, partition                                                                                                                                                                                                                                                         |
| `records.ts`                  | Catalog records: what an edition, work or person record holds, and the records route's answers                                                                                                                                                                                                                              |
| `vector-files.ts`             | Work vectors as Parquet: int8 quantizing, writing, prefix reads and the vector manifest                                                                                                                                                                                                                                     |
| `vector-request.ts`           | Sans-IO parser for vector request bodies                                                                                                                                                                                                                                                                                    |
| `vector-pack.ts`              | Packs an embedding job's output lines into vector files                                                                                                                                                                                                                                                                     |
| `work-texts.ts`               | The text each work is embedded from                                                                                                                                                                                                                                                                                         |
| `search.ts`                   | Search by words and meaning: which bytes to read, the score, copies folded                                                                                                                                                                                                                                                  |
| `search-files.ts`             | The search files: manifest, rows, centers, word table and posting lists, written and read                                                                                                                                                                                                                                   |
| `search-terms.ts`             | Cuts a text into stems, for the build and the search alike                                                                                                                                                                                                                                                                  |
| `search-request.ts`           | Sans-IO parser for search bodies                                                                                                                                                                                                                                                                                            |
| `search-build.ts`             | Groups works by meaning and collects their words, for the build                                                                                                                                                                                                                                                             |
| `mcp-request.ts`              | Sans-IO checks of an MCP POST: JSON-RPC body and transport headers                                                                                                                                                                                                                                                          |
| `mcp-tools.ts`                | The MCP tools' descriptions and argument checks (identifiers, names, themes, records and `identify_audio`)                                                                                                                                                                                                                  |
| `mcp-server.ts`               | Answers MCP discovery, the tool list and tool calls over the catalog files                                                                                                                                                                                                                                                  |
| `ol-dump.ts`                  | Sans-IO parser for Open Library dump lines                                                                                                                                                                                                                                                                                  |
| `wikidata-dump.ts`            | Sans-IO parser and text filters for Wikidata dump lines                                                                                                                                                                                                                                                                     |
| `wikidata-facts.ts`           | Wikidata facts filed under identifier index keys and catalog ids, their files, manifest and answers                                                                                                                                                                                                                         |
| `languages.ts`                | Language names to the codes Open Library uses                                                                                                                                                                                                                                                                               |
| `translations.ts`             | Which works are translations of which, from Wikidata's claims about their editions                                                                                                                                                                                                                                          |
| `librivox-feed.ts`            | Sans-IO parser for pages of LibriVox's catalog feed                                                                                                                                                                                                                                                                         |
| `librivox-records.ts`         | LibriVox recordings as catalog records: their works, narrators and chapters, files and manifest                                                                                                                                                                                                                             |
| `podcast-export.ts`           | Sans-IO checks of Podcast Index's export rows and the choice of which shows are listed                                                                                                                                                                                                                                      |
| `podcast-records.ts`          | Podcasts as catalog records: their ids, lookup labels, titles and embedding texts                                                                                                                                                                                                                                           |
| `podcast-files.ts`            | The podcast files, named by content, with their manifest and the state kept between runs                                                                                                                                                                                                                                    |
| `inflate.ts`                  | Resumable gzip decoder that stops at DEFLATE block boundaries                                                                                                                                                                                                                                                               |
| `parquet-index.ts`            | The identifier index as Parquet files: writing and lookups by row group                                                                                                                                                                                                                                                     |
| `index-runs.ts`               | Packed, sorted index rows the import writes between steps                                                                                                                                                                                                                                                                   |
| `ol-import.ts`                | The Open Library import's steps: decode (editions, then authors and works), merge, partition, publish                                                                                                                                                                                                                       |
| `import-workflow.ts`          | The import as a Workflow, over the bucket and HTTP range reads                                                                                                                                                                                                                                                              |
| `scripts/measure-dump.ts`     | Measures decoding, parsing and the index on a dump sample                                                                                                                                                                                                                                                                   |
| `scripts/import-local.ts`     | Runs the Open Library import on a workstation, from downloaded dumps into a folder laid out like the bucket                                                                                                                                                                                                                 |
| `scripts/export-texts.ts`     | Writes each work's embedding text from the joined record files, and with `--search` the works a search covers                                                                                                                                                                                                               |
| `scripts/pack-vectors.ts`     | Packs an embedding job's vectors into files and prints the manifest entry                                                                                                                                                                                                                                                   |
| `scripts/build-search.ts`     | Builds the search files from the exported works and the embedding job's vectors                                                                                                                                                                                                                                             |
| `scripts/filter-wikidata.ts`  | Filters a Wikidata dump to books and the people, series, genres, awards, languages and works they link to, and the people LibriVox numbers                                                                                                                                                                                  |
| `wikidata-job-protocol.ts`    | What the Wikidata import object and job say to each other, and the object's steps                                                                                                                                                                                                                                           |
| `wikidata-import.ts`          | The Durable Object that runs the Wikidata import job in its Container                                                                                                                                                                                                                                                       |
| `Dockerfile`                  | The Wikidata import job's Container image                                                                                                                                                                                                                                                                                   |
| `scripts/wikidata-job.ts`     | The Wikidata import job inside its Container: runs the filter, the plot fetch and the pack, serves the files                                                                                                                                                                                                                |
| `wikipedia-plot.ts`           | Sans-IO reader for Wikipedia article replies and the plot sections kept in book facts                                                                                                                                                                                                                                       |
| `scripts/fetch-plots.ts`      | Reads the plot section of each kept book's English Wikipedia article                                                                                                                                                                                                                                                        |
| `scripts/pack-wikidata.ts`    | Packs the filtered Wikidata entities into facts files, record files and their manifest                                                                                                                                                                                                                                      |
| `scripts/pack-support.ts`     | What the packing scripts share: lookups in a catalog generation on disk, and sorted runs merged into record files                                                                                                                                                                                                           |
| `scripts/fetch-librivox.ts`   | Downloads LibriVox's catalog feed into a folder of pages                                                                                                                                                                                                                                                                    |
| `scripts/pack-librivox.ts`    | Packs those pages into LibriVox record files and their manifest                                                                                                                                                                                                                                                             |
| `scripts/import-podcasts.ts`  | Lists Podcast Index's popular shows as catalog files, writing only what changed since the last run                                                                                                                                                                                                                          |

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

The catalog's files live in a private Backblaze B2 bucket, reached over
B2's native API. `wrangler.toml` names the bucket (`B2_BUCKET`); an
application key restricted to that bucket is set as two secrets:

```bash
npx wrangler secret put B2_KEY_ID
npx wrangler secret put B2_APPLICATION_KEY
```

Give the bucket a lifecycle rule that keeps only the last version of each
file: manifests are rewritten in place, and B2 otherwise keeps every
version.

The first generation is built on a workstation and copied to the bucket;
later ones come from the Workflow. Put the editions, authors and works
dumps of one date in a folder and run:

```bash
node scripts/import-local.ts ol-2026-11-30 <dump folder> <out folder>
```

It runs the Workflow's own steps and goes on where it stopped when run
again. Upload `index/`, `names/`, `records/` and `claims/`, then
`manifest.json` last, so readers never see a manifest whose files are
missing. The November 2026 dumps need about 140 GB of free disk: 18 GB of
dumps, 70 GB of scratch files and 50 GB of output (scaled up from a
sample run).

The LibriVox recordings are built the same way. The download takes about
half an hour and goes on where it stopped when run again; the pack joins
the recordings to a catalog generation on disk and to the output of
`scripts/filter-wikidata.ts`:

```bash
node scripts/fetch-librivox.ts <pages folder>
node scripts/pack-librivox.ts <pages folder> <out folder> librivox-2026-12-25 <catalog folder> ol-2026-11-30 <Wikidata filter folder>
```

Upload `librivox/<generation>/`, then `librivox/manifest.json` last. Pack
again whenever the catalog generation or the Wikidata filter output
changes, since either can tie more recordings to their works. Give every
pack a generation name never used before: the Worker caches files by
their path for a year, so a changed file under an old name would not be
read. The script refuses a generation its output folder already holds.

The podcasts come from Podcast Index's weekly export. Download
`https://public.podcastindex.org/podcastindex_feeds.db.tgz` (1.8 GB,
5.2 GB unpacked), unpack it, and run the import with the day the export
was made on:

```bash
node scripts/import-podcasts.ts podcastindex_feeds.db 2026-12-26 <empty out folder> <published folder>
```

The published folder holds the live `podcasts/manifest.json` and the
`podcasts/state-….txt` file it names; leave it out the first time. The run
takes about two minutes and writes:

- `podcasts/`: the changed files and the new manifest. Upload the files
  first and `podcasts/manifest.json` last.
- `changes/texts.jsonl`: `{"id", "text"}` for each show to embed, one a
  line. Embed them before the manifest is published, since the next run
  takes them as done.
- `changes/removed.txt`: the ids of shows taken off the list.
- `changes/expired.txt`: files to delete from the bucket once the manifest
  is live.

`--min-score` sets the lowest popularity score listed (9 by default); shows
that score 7 or more and publish regularly are listed too. A run that would
change the list by more than a tenth stops; look at the export, then pass
`--accept-change`.

To measure a dump sample, download an editions dump (or its first tens of
megabytes) from Open Library and run:

```bash
npm run measure -- ol_dump_editions_latest.txt.gz 40
```
