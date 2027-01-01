# Global catalog

The `bookclerk-catalog` Worker is Bookclerk's shared catalog of book facts:
works, expressions, editions, people and the identifiers that point at them.
It starts from Open Library's monthly dumps and grows with facts Bookclerk
nodes have already resolved. Nodes reach it only through the `catalog`
plugin. The design is in the
[global catalog ADR](../../docs/adr/global-catalog.md).

> [!NOTE]
> The Worker is not deployed yet: [Deploy](#deploy) lists what it needs.
> It will serve `api.bookclerk.app/catalog/`, and starts no import by itself
> until one is turned on.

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
| `cleanup.ts`                  | The daily cleanup: finds the files of generations nothing uses any more, and deletes them where that is switched on                                                                                                                                                                                                         |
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
| `librivox-job.ts` | The LibriVox import object's steps over its job |
| `librivox-import.ts` | The Durable Object that starts the weekly LibriVox import and runs its job in a Container |
| `podcast-export.ts`           | Sans-IO checks of Podcast Index's export rows and the choice of which shows are listed                                                                                                                                                                                                                                      |
| `podcast-records.ts`          | Podcasts as catalog records: their ids, lookup labels, titles and embedding texts                                                                                                                                                                                                                                           |
| `podcast-files.ts`            | The podcast files, named by content, with their manifest and the state kept between runs                                                                                                                                                                                                                                    |
| `xml.ts`                      | A small, forgiving XML reader for podcast feeds                                                                                                                                                                                                                                                                             |
| `podcast-feed.ts`             | Sans-IO parser of podcast feeds: episodes, their own notes, and the schedule a feed states                                                                                                                                                                                                                                  |
| `show-episodes.ts`            | Each podcast's file of episodes: brings it up to date, and answers a page of it                                                                                                                                                                                                                                             |
| `podcast-tags.ts`             | What a feed's Podcasting 2.0 tags say of a show and of its episodes                                                                                                                                                                                                                                                         |
| `feed-values.ts`              | Texts, numbers, dates and web addresses as feeds write them                                                                                                                                                                                                                                                                 |
| `podcast-schedule.ts`         | When a podcast's feed is checked again                                                                                                                                                                                                                                                                                      |
| `podcast-similar.ts`          | The podcasts most like one, by meaning                                                                                                                                                                                                                                                                                      |
| `podcast-hubs.ts`             | WebSub: the hub a feed names, asking it to call, and the calls it makes                                                                                                                                                                                                                                                     |
| `podcast-notices.ts`          | The Durable Object that keeps hubs' calls until the hourly run                                                                                                                                                                                                                                                              |
| `open-address.ts`             | Which addresses may be asked: hosts on the open internet only                                                                                                                                                                                                                                                               |
| `podcast-signals.ts`          | Sans-IO parsers of Podping notices and Podcast Index's change files                                                                                                                                                                                                                                                         |
| `feed-state.ts`               | What is remembered of each feed between checks, and which episodes are new, changed or removed                                                                                                                                                                                                                              |
| `feed-check.ts`               | Asks for feeds within limits and works out what changed, one round at a time                                                                                                                                                                                                                                                |
| `feed-parts.ts`               | One part's round over the bucket, the hour's announcements and the lists of changed shows                                                                                                                                                                                                                                   |
| `feed-runs.ts`                | The Workflow that runs the feed checks every hour                                                                                                                                                                                                                                                                           |
| `apple-claim.ts`              | Takes the Apple Podcasts numbers libraries found, and keeps those two agree on                                                                                                                                                                                                                                              |
| `episode-embed.ts`            | Has new episodes and changed shows embedded every hour and keeps their words and vectors as rows                                                                                                                                                                                                                            |
| `episode-sets.ts`             | The search sets of episodes and shows: their manifest, their files in pieces, and what a newer set takes from older ones                                                                                                                                                                                                    |
| `episode-search.ts`           | Searches the episodes' sets at once, and the shows'                                                                                                                                                                                                                                                                         |
| `episode-set-build.ts`        | Builds one of them from the rows                                                                                                                                                                                                                                                                                            |
| `episode-import.ts`           | The Durable Object that builds the running month's set, and the shows', every day                                                                                                                                                                                                                                           |
| `episode-job.ts`              | What that object and its job say to each other, and the object's steps                                                                                                                                                                                                                                                      |
| `inflate.ts`                  | Resumable gzip decoder that stops at DEFLATE block boundaries                                                                                                                                                                                                                                                               |
| `parquet-index.ts`            | The identifier index as Parquet files: writing and lookups by row group                                                                                                                                                                                                                                                     |
| `index-runs.ts`               | Packed, sorted index rows the import writes between steps                                                                                                                                                                                                                                                                   |
| `ol-import.ts`                | The Open Library import's steps: decode (editions, then authors and works), merge, partition, publish                                                                                                                                                                                                                       |
| `changes.ts`                  | Joins the base's records with those changed since                                                                                                                                                                                                                                                                           |
| `embed-changes.ts`            | Makes vectors for the works whose text changed, a range of ids at a time                                                                                                                                                                                                                                                    |
| `embed-workflow.ts`           | Runs that as a Workflow, and starts it for new changes                                                                                                                                                                                                                                                                      |
| `ol-schedule.ts`              | Finds a new Open Library dump and starts its import, of the changes or of everything                                                                                                                                                                                                                                        |
| `import-workflow.ts`          | The import as a Workflow, over the bucket and HTTP range reads                                                                                                                                                                                                                                                              |
| `scripts/measure-dump.ts`     | Measures decoding, parsing and the index on a dump sample                                                                                                                                                                                                                                                                   |
| `scripts/import-local.ts`     | Runs the Open Library import on a workstation, from downloaded dumps into a folder laid out like the bucket                                                                                                                                                                                                                 |
| `scripts/export-texts.ts`     | Writes each work's embedding text from the joined record files, and with `--search` the works a search covers                                                                                                                                                                                                               |
| `scripts/pack-vectors.ts`     | Packs an embedding job's vectors into files and prints the manifest entry                                                                                                                                                                                                                                                   |
| `scripts/build-search.ts`     | Builds the search files from the exported works and the embedding job's vectors                                                                                                                                                                                                                                             |
| `scripts/filter-wikidata.ts`  | Filters a Wikidata dump to books and the people, series, genres, awards, languages and works they link to, and the people LibriVox numbers                                                                                                                                                                                  |
| `wikidata-job-protocol.ts`    | What the Wikidata import object and job say to each other, and the object's steps                                                                                                                                                                                                                                           |
| `catalog-outbound.ts`         | What the Worker answers a Container's job that reads the catalog's own files                                                                                                                                                                                                                                                |
| `import-switch.ts`            | Which sources the schedule may import by itself                                                                                                                                                                                                                                                                             |
| `import-object.ts`            | What the Durable Objects that run an import job in a Container share                                                                                                                                                                                                                                                        |
| `podcast-import.ts`           | The Durable Object that looks for a new Podcast Index export and runs the weekly import                                                                                                                                                                                                                                     |
| `podcast-job.ts`              | What the Podcast Index import object and job say to each other, and the object's steps                                                                                                                                                                                                                                      |
| `wikidata-import.ts`          | The Durable Object that runs the Wikidata import job in its Container                                                                                                                                                                                                                                                       |
| `entity-files.ts` | The files that keep what a full Wikidata pass found, for later joins, and their manifest |
| `Dockerfile`                  | The import jobs' Container image                                                                                                                                                                                                                                                                                   |
| `scripts/job-server.ts`       | The server an import job answers its object with, inside its Container                                                                                                                                                                                                                                                      |
| `scripts/podcast-job.ts`      | The weekly Podcast Index import job inside its Container                                                                                                                                                                                                                                                                    |
| `scripts/podcast-steps.ts`    | That job's steps: the live list, the download and the import                                                                                                                                                                                                                                                                |
| `scripts/wikidata-job.ts`     | The Wikidata import job inside its Container: runs the steps, serves the files                                                                                                                                                                                                                                              |
| `scripts/wikidata-steps.ts`   | The job's steps: the filter, the plot and bio fetches and the pack                                                                                                                                                                                                                                                          |
| `scripts/kept-entities.ts` | Cuts the Wikidata filter's output into those files, and brings it back |
| `scripts/librivox-job.ts` | The weekly LibriVox import job inside its Container |
| `scripts/librivox-steps.ts` | That job's steps: the feed, the kept Wikidata entities and the pack |
| `wikipedia-plot.ts`           | Sans-IO reader for Wikipedia article replies and the plot sections kept in book facts                                                                                                                                                                                                                                       |
| `scripts/fetch-plots.ts`      | Reads the plot section of each kept book's English Wikipedia article, or the introduction of each kept person's                                                                                                                                                                                                             |
| `scripts/pack-wikidata.ts`    | Packs the filtered Wikidata entities into facts files, record files and their manifest                                                                                                                                                                                                                                      |
| `scripts/pack-support.ts`     | What the packing scripts share: lookups in a catalog generation, and sorted runs merged into record files                                                                                                                                                                                                                   |
| `scripts/lines.ts` | Lines of the files the scripts hand each other |
| `scripts/catalog-source.ts`   | The catalog generation a pack joins to: a folder, or the live one over HTTP                                                                                                                                                                                                                                                 |
| `scripts/fetch-librivox.ts`   | Downloads LibriVox's catalog feed into a folder of pages                                                                                                                                                                                                                                                                    |
| `scripts/pack-librivox.ts`    | Packs those pages into LibriVox record files and their manifest                                                                                                                                                                                                                                                             |
| `scripts/import-podcasts.ts`  | Lists Podcast Index's popular shows as catalog files, writing only what changed since the last run                                                                                                                                                                                                                          |
| `scripts/seed-feeds.ts`       | Reads the listed podcasts' feeds for the first time, on a workstation                                                                                                                                                                                                                                                       |
| `scripts/seed-episodes.ts`    | Takes the episodes found there, or the listed shows, to an embedding job, and its vectors back as rows                                                                                                                                                                                                                      |
| `scripts/build-episodes.ts`   | Builds search sets of episodes or shows                                                                                                                                                                                                                                                                                     |
| `scripts/episode-job.ts`      | The daily build of those sets inside its Container                                                                                                                                                                                                                                                                          |
| `scripts/episode-steps.ts`    | That job's steps: the rows and the build                                                                                                                                                                                                                                                                                    |

## Develop

```bash
npm ci
npm run typecheck
npm run lint
npm test
```

`npm test` runs the Worker's tests in the Workers runtime and the gzip
decoder's fuzz test in Node, where `node:zlib` is its oracle, with the test
that runs the Wikidata and LibriVox packs.

## Deploy

`.github/workflows/catalog-deploy.yml` deploys the Worker when this folder
changes on `main`, and on demand. It deploys nothing, and says what is
missing, until all of this is set:

1. The organization variable `DOMAIN`. The Worker is served at
   `api.<DOMAIN>`.
2. The secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`, with a
   token that covers `bookclerk-catalog` (see
   [API token permissions](../../docs/contributing/automation.md#api-token-permissions)
   and
   [First deploy of a new Worker](../../docs/contributing/automation.md#first-deploy-of-a-new-worker)).
3. The secrets `CATALOG_B2_KEY_ID` and `CATALOG_B2_APPLICATION_KEY`: a
   Backblaze application key limited to the catalog's bucket, able to list,
   read, write and delete files.

The first deploy creates the key that signs access tokens as the Worker
secret `TOKEN_SECRET`; nobody holds a copy.

A deploy with a new Container image does not stop an import that has run for
less than a week (`rollout_active_grace_period` in `wrangler.toml`): its work
is on the Container's own disk and would be lost.

Every scheduled import is off until the Actions variable
`CATALOG_SCHEDULED_IMPORTS` names its source: `openlibrary`, `wikidata` (the
dump every four months, and its join to newer Open Library files), `librivox`,
`podcast-index` (the weekly list of shows), `podcast-feeds` (their episodes,
hourly, and the daily build of their search) or `vectors` (embeds what Open
Library changed). Separate several with commas, and run the workflow after
changing it.

The first deploy also creates the intake database for contributions
(`INTAKE`), and every deploy applies the migrations it lacks.

Once a day the Worker logs the folders in the bucket that no generation in
use needs, with their number of files and since when. To have it delete the
ones unused for 30 days, set the Actions variable `CATALOG_CLEANUP` to
`delete` and run the workflow (see
[Cleanup](../../docs/adr/global-catalog.md#cleanup)).

## Bucket

The catalog's files live in a private Backblaze B2 bucket, reached over
B2's native API. `wrangler.toml` names the bucket (`B2_BUCKET`); an
application key restricted to that bucket is set as two secrets, by the
deploy or by hand:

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

Upload `librivox/<generation>/`, then `librivox/manifest.json` last. The
weekly import takes over from there, once it is turned on. It and the later
joins of Wikidata need what the filter kept, so upload that too:

```bash
node scripts/kept-entities.ts <Wikidata filter folder> <out folder> <Wikidata generation>
```

That writes `entities/<generation>/` and `entities/manifest.json`; the
manifest goes last again. Give every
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
- `changes/texts-000.jsonl` and on: `{"id", "show", "title", "text"}` for each show to
  embed, one a line, in files of about 4 MB. `changes/texts-count.txt` says how
  many there are. Embed them before the manifest is published, since the next run
  takes them as done.
- `changes/removed.txt`: `<id> <number>` for each show taken off the list.
- `changes/expired.txt`: files to delete from the bucket once the manifest
  is live.

Only the first list has to be made this way. Once `CATALOG_SCHEDULED_IMPORTS`
names `podcast-index`, the Worker looks for a new export every day and runs
the import in a Container. It logs `{"import": "podcast-index", "outcome": …}`
for each look and `{"podcast-index": …}` when a run ends. A list that changes
by more than a tenth is not published: run the import by hand, look at the
list, and pass `--accept-change`.

`--min-score` sets the lowest popularity score listed (9 by default); shows
that score 7 or more and publish regularly are listed too. A run that would
change the list by more than a tenth stops; look at the export, then pass
`--accept-change`.

The shows' episodes come from their feeds. The first time, read them on a
workstation from a folder that holds the import's output:

```bash
node scripts/seed-feeds.ts <folder> --parts 0-15
```

It asks every listed show's host for its feed, a part (about 3,450 shows)
at a time and four parts at once; `--at-once` sets another number. A run
that stops goes on when it is started again. It writes:

- `podcasts/feeds/`: what the hourly checks need to know of each feed. Copy
  it to the bucket last: a part's due feeds are checked from then on, once
  `CATALOG_SCHEDULED_IMPORTS` names `podcast-feeds`. Seeding only some of
  the 64 parts makes a trial.
- `podcasts/episodes/`: a file of episodes for each show.
- `podcasts/changes/<hour>/`: every episode found, to embed. Never copy
  these to the bucket: the hourly run would embed them all again.

To make them searchable, embed them and build a set of about six parts at a
time, the first being `seed-00`:

```bash
node scripts/seed-episodes.ts texts <folder> 0-5 texts.jsonl
# The embedding job reads texts.jsonl and writes {"id", "vector"} lines in the same order.
node scripts/seed-episodes.ts rows <folder> 0-5 vectors.jsonl seed-00 <model> <revision>
node --max-old-space-size=24000 scripts/build-episodes.ts seed-00 <generation> <folder> <out> --publish
```

`shows` in place of the parts and of the set does the same with the shows of
the first list. Give that set the day as its generation (`YYYY-MM-DD`), and
copy `podcasts/found/shows/` to the bucket too: the daily build makes the
shows' set again from all of its rows.

Copy `<out>/podcasts/search/` to the bucket, its `manifest.json` last: it puts
the sets live. The order for a first run is `podcasts/search/`, then
`podcasts/episodes/`, then `podcasts/feeds/`.

To measure a dump sample, download an editions dump (or its first tens of
megabytes) from Open Library and run:

```bash
npm run measure -- ol_dump_editions_latest.txt.gz 40
```

## Title index

Send an authenticated `POST /catalog/v1/lookup` with `X-Catalog-View: titles`
and one prefix, for example `{"prefixes":["84b76"]}`. Use the first five
hex digits of the existing exact title key. Keep the author and the full
key on the client. The header tells the service this is a title search.

The optional `titles` array expands the normal JSON lookup answer. On a
hit, `rows[prefix]` contains exact title rows only. Each tuple gives the
title key, scheme 16 and work id in hex. Convert the id with
`catalogId("W", hex)`, then match the work by `id` and its
`data.authors` against person ids in the same array. A summary has
`id`, `type` (work or person) and the available `data`, `description`,
`plot`, `resolved` and `wikidata` fields from the records API. Missing
author records are possible. The plugin compares names, aliases and
pseudonyms locally. Without `titles`, use the original lookup rows and
follow the complete cover run. Never request a single selected work.
Older clients, other views and batches continue to use the original API.

### GitHub Actions build

Run the manual `catalog-deploy` workflow with `title_build` set to
`plan` to read the live manifests and report input sizes. Set it to
`build` for a private B2 build. Both modes skip deployment. The remote
builder requires no local scratch disk. It groups work references by
id, streams the sorted records, routes person summaries to the title
partitions that requested them and packs 16 shards per partition.
It buffers up to 2 MiB per active partition in each of two sets of
256 partitions, plus decoded records for one partition and Parquet
input. Test peak memory on representative data before sizing a container.
The build reports compressed scratch bytes and peak process RSS.

Temporary chunks under `titles/scratch/v2/<snapshot hash>/<run id>/` are
compressed and checked against SHA-256 digests. After the join the builder
saves the ordered chunk keys and digests to `joined.bin` under that
snapshot. A retry during packing rereads those chunks, skips the source
scan and join, and reuses finished shards. Only run one builder per
snapshot. A missing or corrupt chunk invalidates the checkpoint and
fails the attempt. Run again to rebuild it. Earlier interruptions and
failures after packing require another join.

After packing the builder deletes the checkpoint and its temporary keys.
A hard kill can leave chunks behind. For unattended use consider
a B2 lifecycle rule limited to that scratch prefix with a retention
period longer than the maximum build duration. No rule is installed here.

Only missing durable shards are uploaded. The builder rechecks source
versions before publishing the map last. A completed snapshot skips the
Parquet scan and all scratch work. All retries can reuse previously uploaded
shards. Budget for scratch uploads and reads as
well as source reads and changed shards. B2 downloads to GitHub are
outside the Cloudflare transfer arrangement.

The new map becomes eligible for traffic after the release step below.
Leave `title_build` at `off` and `title_probe` unchecked for a normal
deployment on main.

### Local build and release

1. Take a read-only snapshot with the original paths. Include
   `manifest.json`, its base and change index and record files, and
   Wikidata and LibriVox manifests and record files where published.
   Embeddings, contribution and podcast files are unnecessary.
2. From `tools/catalog` run `npm ci`, then
   `node scripts/build-titles.ts /path/to/snapshot /path/to/output`.
   Keep that output directory for subsequent runs. Use a local SSD with
   space for the temporary SQLite join, immutable shards and prior builds.
   Only one builder should write to it at a time. After a crash, remove
   only its abandoned scratch database before retrying.
3. The final JSON line gives the new `root` and shard counts. A matching
   completed snapshot returns immediately after checking the referenced
   files exist. A changed source still requires scanning Parquet and
   joining records. Only changed inputs cause a shard to be packed.
   `bytes`, `packed` and `skipped` count newly written shards only.
4. Copy missing `titles/objects/v2/*.bin` to the same private B2 keys.
   Verify the copy and upload `<root>/shards.bin` last. Never mirror with
   deletion or overwrite published objects. Retain every object referenced
   by an active map or rollback snapshot. There is no scheduled pruning.
5. The deploy workflow defaults to the snapshot validated in Cloudflare staging.
   To override it, set the Actions variable `CATALOG_TITLE_INDEX` to the reported
   `titles/v2/<digest>` and deploy the catalog from main. The Worker
   matches it against Open Library, Wikidata and LibriVox. Rebuild and
   select a new root when those revisions change. The ordinary manifest
   cache can take five minutes to refresh. Set the variable to `off` and redeploy
   to disable the optimization.

A 128 KiB snapshot map holds 4,096 SHA-256 input digests. The Worker
keeps one map per isolate. Each object starts with a 10 KiB directory.
Its 256 entries hold a big-endian offset and byte count (four bytes
each) and a SHA-256 page digest. A zero length uses the original lookup.
Stored pages use an internal version marker. Responses name the current
catalog generation. Unchanged objects keep their range cache keys.

### Title benchmark

Choose `title_probe` together with `title_build=plan` for a read-only
comparison against the full current snapshot. A missing page or map
fails the comparison. With `title_build=build`, the same check runs
after publication.

#### Isolated rehearsal

Choose `title_probe` alone in the manual `catalog-deploy` workflow. It skips the
deployment job. Only the measurement step uses `CATALOG_B2_KEY_ID` and
`CATALOG_B2_APPLICATION_KEY`. The script obtains two complete public
title prefixes through ordinary API calls, verifies the B2 scratch join
resumes from a checkpoint and produces identical pages, then stores the
rehearsal pages under `titles/probes/v2/` and verifies
identical plugin results. The benchmark does not select a production
root or write catalog manifests. It reports aggregate vector sizes and
checks whether book and podcast search manifests exist. Rerunning reuses identical probe files.

The baseline sums legacy HTTP calls excluding sign-in and the requests
to complete each prefix. Indexed times measure direct B2 reads from the
runner. The first also fetches the map. These are different paths. For
end-to-end latency after deployment, compare signed-in plugin searches
with and without the header, checking that the indexed reply has
`titles`. To rehearse with live legacy queries and in-memory objects,
run `node scripts/title-probe.ts --memory`.

### Cloudflare title verification

Dispatch catalog-deploy with title_build set to stage and title_probe
unchecked. Wrangler starts a Cloudflare remote preview for up to 15
minutes of access, with independent session signing and a random gateway
secret. Only the session, lookup and record routes are reachable. No
intake, scheduled tasks, imports or production routes are bound. Only use title-stage.toml with wrangler dev --remote.
Never deploy it as the public Worker. The job stops the preview proxy. The gateway refuses traffic after its deadline.

The job compares the public plugin answers for fixed examples with and
without the titles header. It checks complete results, requires a single
indexed lookup, and measures HTTP time including response bodies but
excluding sign-in and client pacing. First reads can hit existing caches.
Use verify after rollout to repeat this check against production alone.

## Ranked book search

Send an authenticated `POST /catalog/v1/search` request to rank works
by text and meaning with optional public filters. For example,

```json
{
  "text": "political intrigue on another planet",
  "fields": { "language": "English", "media": "audio", "genre": "science fiction" },
  "limit": 20
}
```

The answer holds `books` with id, title, authors and score, and `meaning`
reports whether a compatible vector contributed. Use 1 to 50 for the
limit. Explicit search, `search_books` and `CatalogBooks.search` understand
`author:herbert`, `series:"Wheel of Time"`, `"small gods"`,
`tolkien OR herbert` and `fantasy -abridged`. REST also accepts the same
`fields` object described below. Conditions apply to all ranked hits,
including semantic ones. Edition facts are kept together. A print
edition in English and an audio edition in French cannot prove English
audio is available. Exact ISBNs and product codes take priority even
within alternatives. A work with no title or author of its own can
display those of a confirmed edition.

When the hybrid index returns a full page with semantic matches for
at least four non-common words, free-text search keeps that ordering
without expanding prefixes in the metadata index. This shortcut is
disabled for explicit conditions, alternatives and pending changes.
A word longer than the dictionary limit can still be searched by
meaning. Every candidate is checked for replacement or deletion first.
A required phrase or field cannot silently lose an oversized word.

The Worker reads the work release from `FIELD_GENERATIONS.work`.
An unconfigured generation supports free text and positive conditions
provable from the title and author display row. Requests requiring
other facts return 503. Malformed filters return 400. Per query the
planner caps extra metadata reads at 320 requests and 8 MiB with six
reads in flight. It never caches response bodies, search text or filters.

## Public metadata filters

Authenticated clients can explicitly POST JSON to `/catalog/v1/fields` with
the usual Bearer token. An example request follows.

```json
{
  "collection": "edition",
  "fields": { "publisher": "Signet Classic", "language": "eng", "year": 1993 },
  "limit": 10
}
```

The response includes the generation, collection, matchedFields, results
and next. Each result carries a stable id and a short display title.
Episodes also carry the numeric show ID. Use the usual record routes for
details. Repeat the original request with next as cursor until next is null.
A broad intersection can yield an empty page with a continuation. Restart
after a generation change. Invalid requests return 400. An unconfigured
collection or unreadable generation returns 503.

Use work, edition, person, series, show or episode. See PUBLIC_FIELDS in
[field-search.ts](field-search.ts) and the [projection](scripts/field-documents.ts).
The service intersects up to six fields and twelve distinct normalized
terms. The default page is ten hits, maximum twenty. Results follow build
order. Words may occur in different values on the same record. A
multi-term work query also checks that edition-specific facts belong
to one confirmed edition. Its cursor advances past rejected candidates.
Use a scheme-specific field such as isbn or asin to bind the identifier
to its scheme. Numeric filters such as year accept integers or strings.
Episode guest and host use explicit credits. Notes are independently
searchable. Transcript and captions filter link availability only.

Queries here send the selected filters to the Worker. Keep private title
lookups on the prefix path. Never forward them here automatically. Do not
log request bodies. B2 receives object keys and ranges. Hashed postings
can still be guessed and must remain private. Exclude intake, credentials,
private library records and transcript contents from exports.

### Build a separate generation

From tools/catalog, run the following for a local rehearsal.

```sh
node scripts/build-fields.ts edition trial-1 public-editions.jsonl ./trial-output
```

Supply a trusted, deduplicated public export in stable order. Each line
contains record (a RecordAnswer) and optional names (PublicNames). Episode
lines contain show, episode (PublishedEpisode) and optional showTitle.
Alternatively supply a local snapshot directory containing the matching
manifests, records and, for episodes, feed files. Confirmed edition links
supply alternate titles and series. Tentative work matches are ignored.
For people and series, the builder reads reverse links from public works
and editions. It indexes explicit author, translator and narrator credits
and linked series positions. Only the Wikidata records and current change
overlay can assert a public series ID, so the series projection skips the
unrelated layers. JSONL exports may supply these as `names.roles`
or `names.positions` after grouping by stable ID.
Missing feed files yield no episodes. Check source coverage before release.
If feed files are in another tree, set `FIELD_FEEDS` to its root containing
`podcasts/episodes/`. The show list still comes exclusively from the
snapshot argument. Verify that its state and feed IDs match before staging.

For ranked search, build a **work** generation from the public records
snapshot. The builder joins confirmed editions and person names. A JSONL
replacement can carry `record`, `editions` and a `people` object mapping
public person IDs to display names. Supply all linked records when replacing
a work. Use `FIELD_WORKS` for a subset matched to a particular search
release. It names the corresponding search export with 32-digit hex
`id` keys. Missing selected works fail the build.

```sh
FIELD_WORKS=./search.escaped.jsonl node scripts/build-fields.ts work trial-2 ./snapshot ./trial-output
```

When a shared join is already available, `FIELD_JOINED=1` treats the input
directory as 1,024 sorted gzip parts from `000.jsonl.gz` to `3ff.jsonl.gz`,
partitioned by the high ten work ID bits. Each line holds `work`, `editions`
and a `names` object keyed by person ID. With `FIELD_WAIT=1` the reader
waits up to 30 minutes per part for an atomic rename by the producer.

Keep `evidence-*.bin` and `corrections/` private alongside the posting
files. The first value holds work facts, the rest separate edition facts.
A row holds at most 4,096 values and 256 KiB. Truncation preserves complete
values only. The index still includes every posting. A truncated row cannot
prove an exclusion, and a required edition-specific combination must be
present in the retained values. Use the edition collection to search all
editions directly. Each immutable replacement points at a content-addressed
projection. Select this generation in the same deployment as the matching
book search. Stage and verify file sizes, ID coverage, fixture rankings,
filtered results and deletion markers before selection. Roll both settings
back together. Older work releases without evidence support single-term
field queries. Multi-term work queries and ranked filters require evidence.

The explicit --b2 output uses B2_KEY_ID and B2_APPLICATION_KEY for the
private catalog. Run a single writer per fresh generation. Scratch goes
under `fields/scratch/v1` and the work join uses `search/scratch/editions`
with a random run ID. Only owned scratch keys are
cleaned up. The writer stages fields/v1/<collection>/<generation>/ and
writes sizes.bin last. A failed run may leave partial objects. Retry
with a new generation. A full build processes one collection at a time.
With local output, `FIELD_BATCHED=1` checkpoints an ordered projection of
any collection. This is automatic for `FIELD_JOINED=1` work projections.
Restart the same command with the same input to verify its source and
reuse completed posting runs. The local `FIELD_RESERVE_GIB` setting checks
a free-space floor before each batch, reduction and label merge. On a
small staging volume, set `FIELD_PRUNE_RUNS=1` with `FIELD_BATCHED=1`.
Each completed reduction then verifies its packed output before removing
only its own temporary posting lists. A retry checks the same release
files and finishes any interrupted cleanup. The direct B2 writer
uses a fresh generation per run. Its posting buffers can take up to 1 GiB.
Snapshot name and series maps require additional memory proportional to
the source. Use pre-resolved JSONL for a smaller process.

Verify results and completeness before selecting a generation with the
FIELD_GENERATIONS Worker variable. Roll back by restoring the old selection.
Each collection uses a 768 KiB plus four byte directory map cached in the
isolate. A query reads term directories, up to four rounds of blocks and
grouped display rows. On large directories it first reads 20 KiB near the
estimated hash position. The boundary keys must prove that this covers every posting
for the term. Otherwise it fetches the whole directory. Contiguous
postings need no extra block read.

### Checkpoint a large work projection

The single-writer command suits smaller collections and subsets. For
a complete work projection over the shared public join, use
`scripts/build-field-batches.ts`. The inputs are the same 1,024 gzip
files as `FIELD_JOINED=1`. Use a fresh output folder with private
scratch storage. Each step below can restart with the same inputs and
generation. The last argument reserves free disk space in GiB.

```sh
mkdir -p trial-output
node scripts/build-field-batches.ts prepare trial-3 ./joined ./trial-output 0 1 20
node scripts/build-field-batches.ts reduce trial-3 ./joined ./trial-output 0 1 20
node scripts/build-field-batches.ts seal trial-3 ./joined ./trial-output 0 1 20
```

To run four producers, replace `0 1` with `0 4`, `1 4`, `2 4` and
`3 4` in separate processes on the same volume. Wait for all producers
before reducing. The reducers can split their 128 groups in the same
way. Run one seal step at the end. A producer expects at most 65,535
works per partition. It stores one digest per distinct term and compact
16-bit row lists. Each reduction combines the lists in catalog order
and writes the same posting format as the single-writer build.

Checkpoints under `fields/scratch/batches/<generation>/` pin input
digests, row counts and the fingerprints of the posting lists, display
labels and evidence files. Retries skip completed partitions. A changed
source needs a fresh generation. The seal step rechecks output
fingerprints and joins the labels before writing `sizes.bin`. Stage only
`fields/v1/work/<generation>/` in the private bucket. Exclude the input
exports and scratch directory. Retain the latter until verification in
case a build needs to be resumed.

### Apply incremental metadata changes

Once a base exists, append an update name and, after the first batch, the
previous update name to the same command. Each invocation writes one
cumulative object under the base. For example, after building trial-1 above,

```sh
node scripts/build-fields.ts edition trial-1 changes-1.jsonl ./trial-output batch-1
node scripts/build-fields.ts edition trial-1 changes-2.jsonl ./trial-output batch-2 batch-1
```

Supply complete replacement rows in the same JSONL format or deletion
markers such as `{"remove":"E030BCMRQ9XSWKPPT2SXJQP82JC"}`. Use canonical
keys, including the 32-character episodeKey for an episode. Last change
wins. Include all affected dependents, for example linked editions after
a work series correction. Feed only released changes. The caller is
responsible for collecting these changes and serializing publication.
Omitting the previous update starts again from the original base.

The writer returns the base, update and byte count for the collection's
FIELD_GENERATIONS entry. Verify it before switching. Restore an earlier
entry for rollback. Replacements match first. All changed IDs suppress
older hits even when a new value no longer matches. Continue paging through
short or empty pages. A new update invalidates old cursors. The Worker
caches one validated change file per collection. Compact into a fresh base
before exceeding 4,096 distinct pending IDs or 2 MiB. Multiple batches
never create a chain of reads on the request path. Missing selected files
fail closed. No scheduled fold or automatic production activation is set.

### Field posting formats

Each group of up to 4,096 matching IDs uses its own representation.
Consecutive IDs including singletons occupy only a directory entry.
Scattered IDs use a sorted list of 32-bit ordinals or a bitmap starting
at the first ordinal, whichever takes fewer bytes after 32-bit alignment.
Ties stay lists. The high 16 bits of the directory length word store the
bitmap cardinality, zero for lists and spans. Bit zero is the low bit of
the first byte. The reader checks size, endpoints, padding and cardinality
before consulting a bitmap. It iterates the shortest list or bitmap and
checks other terms for membership.

For the display rows the reader combines nearby ranges within an object,
spending at most 1 KiB extra across the page. Rows in gaps are never decoded
or returned. No bitmap is needed for the private title prefix directory.

### Stable book cluster reads

Set `ALIGN_BOOK_CLUSTERS = "on"` in a preview to test this option.
Leave it unset by default. Compare B2 traffic and cold tail latency
per location before enabling it on live traffic.

The last semantic cluster can be only partly scored. Many different
queries ask for the same cluster with different cutoffs. Since range
length is part of the cache key, the book reader fetches the whole final
cluster if that adds at most 512 KiB for the request. It passes only the
original prefix to scoring. Larger overreads stay clipped. This does not
change the candidate budget, the ranking or any stored file. The episode
and podcast readers keep their existing read policy.
