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

| File                         | What it does                                                                                              |
| ---------------------------- | --------------------------------------------------------------------------------------------------------- |
| `worker.ts`                  | The Worker: health check, `robots.txt`, sign-in, the batched lookup, autocomplete, records, vectors, facts, search, MCP, the intake of fingerprints and edition claims, the fingerprint lookup and match, the hourly folds and the merge of the fingerprint layers; also the `CatalogBooks` entrypoint our own Workers bind |
| `access.ts`                  | Signed access tokens and their tiers                                                                      |
| `session.ts`                 | Sign-in: sans-IO parser, proof of work and signature check behind the tokens the `catalog` plugin gets             |
| `contributor.ts` | Contributor keys: registration with a minute of work, and the signing headers every contribution carries |
| `fingerprint-offer.ts` | Sans-IO parser for fingerprint offers: which prints a plugin holds, by edition identifier and file |
| `prints.ts` | Sans-IO parsers for uploaded prints and clips to match, and the comparisons that say two prints, or a clip and a stretch of one, are one recording |
| `intake.ts` | The intake database: registered keys, asks, witnesses, comparison verdicts and the vesting rule |
| `cleanup.ts` | The daily cleanup: finds the files of generations nothing uses any more, and deletes them where that is switched on |
| `migrations/` | The intake database's schema (D1), and the folds' bookkeeping |
| `edition-claim.ts` | Sans-IO parser for edition claims: what a library's stores say about an edition |
| `claim-intake.ts` | Records edition claims in the intake database and answers each |
| `claim-fold.ts` | The claim fold: publishes each fact two libraries state, under a lease of its own |
| `claim-files.ts` | The contributed set: its shard files' names, its manifest, and lookups that read it beside the base index |
| `fingerprint-files.ts` | The published fingerprint set: prints files, postings files and the manifest that names their layers |
| `snappy.ts` | Snappy decoding for pages of the fingerprint files, with every length checked |
| `fingerprint-fold.ts` | The fold: publishes newly vested prints from the intake as one layer, under a lease |
| `fingerprint-merge.ts` | The merge: rewrites small layers of the fingerprint set as larger ones, a few shards a run |
| `fingerprint-match.ts` | Reads of the fingerprint set: prints by digest prefix, and the print a clip of audio is from |
| `plugin-contract.test.ts`    | The `catalog` plugin's client against this Worker, and the answers its unit tests replay                           |
| `plugin-contribution.test.ts` | The `catalog` plugin contributing fingerprints and store facts to this Worker |
| `lookup-request.ts`          | Sans-IO parser for lookup request bodies                                                                  |
| `book-reads.ts`              | What the `CatalogBooks` entrypoint answers our own Workers: books by typed title, pasted identifier or id |
| `storage.ts`                 | The manifest and index files in the private bucket, read in cached blocks                                 |
| `bucket.ts` | The private Backblaze B2 bucket over B2's native API (Backblaze's SDK): sign-in, reads, range reads, writes, listings, deletes |
| `b2-replies.ts` | Sans-IO checks of the B2 replies the bucket uses: session hosts and bucket id, listings, upload URLs |
| `claims.ts` | Durable Object that records generation claims once (B2 has no conditional writes) and keeps the fold's lease |
| `ids.ts`                     | Catalog ids: minting, text form, buckets                                                                  |
| `identifiers.ts`             | Identifier normalization (ISBN, OCLC, LCCN, Open Library, ASIN, and any source's own ids by label) and index keys |
| `names.ts`                   | Name normalization and the exact and phonetic keys of the name index                                      |
| `name-request.ts`            | Sans-IO parser for autocomplete request bodies                                                            |
| `name-runs.ts`               | Sorted name entries the import writes between steps, with sparse indexes                                  |
| `name-files.ts`              | The autocomplete files as Parquet: writing and prefix reads by row group                                  |
| `name-import.ts`             | The import's autocomplete and record phases: merge, plan, partition                                       |
| `records.ts`                 | Catalog records: what an edition, work or person record holds, and the records route's answers            |
| `vector-files.ts`            | Work vectors as Parquet: int8 quantizing, writing, prefix reads and the vector manifest                   |
| `vector-request.ts`          | Sans-IO parser for vector request bodies                                                                  |
| `vector-pack.ts`             | Packs an embedding job's output lines into vector files                                                   |
| `work-texts.ts`              | The text each work is embedded from                                                                       |
| `search.ts`                  | Search by words and meaning: which bytes to read, the score, copies folded |
| `search-files.ts`            | The search files: manifest, rows, centers, word table and posting lists, written and read |
| `search-terms.ts`            | Cuts a text into stems, for the build and the search alike |
| `search-request.ts`          | Sans-IO parser for search bodies |
| `search-build.ts`            | Groups works by meaning and collects their words, for the build |
| `mcp-request.ts`             | Sans-IO checks of an MCP POST: JSON-RPC body and transport headers                                        |
| `mcp-tools.ts`               | The MCP tools' descriptions and argument checks (identifiers, names, themes, records and `identify_audio`)        |
| `mcp-server.ts`              | Answers MCP discovery, the tool list and tool calls over the catalog files                                |
| `ol-dump.ts`                 | Sans-IO parser for Open Library dump lines                                                                |
| `wikidata-dump.ts`           | Sans-IO parser and text filters for Wikidata dump lines                                                   |
| `wikidata-facts.ts`          | Wikidata facts filed under identifier index keys and catalog ids, their files, manifest and answers                       |
| `languages.ts` | Language names to the codes Open Library uses |
| `translations.ts` | Which works are translations of which, from Wikidata's claims about their editions |
| `librivox-feed.ts` | Sans-IO parser for pages of LibriVox's catalog feed |
| `librivox-records.ts` | LibriVox recordings as catalog records: their works, narrators and chapters, files and manifest |
| `podcast-export.ts` | Sans-IO checks of Podcast Index's export rows and the choice of which shows are listed |
| `podcast-records.ts` | Podcasts as catalog records: their ids, lookup labels, titles and embedding texts |
| `podcast-files.ts` | The podcast files, named by content, with their manifest and the state kept between runs |
| `xml.ts` | A small, forgiving XML reader for podcast feeds |
| `podcast-feed.ts` | Sans-IO parser of podcast feeds: episodes, their own notes, and the schedule a feed states |
| `show-episodes.ts` | Each podcast's file of episodes: brings it up to date, and answers a page of it |
| `podcast-tags.ts` | What a feed's Podcasting 2.0 tags say of a show and of its episodes |
| `feed-values.ts` | Texts, numbers, dates and web addresses as feeds write them |
| `podcast-schedule.ts` | When a podcast's feed is checked again |
| `podcast-similar.ts` | The podcasts most like one, by what their episodes are about |
| `podcast-hubs.ts` | WebSub: the hub a feed names, asking it to call, and the calls it makes |
| `podcast-notices.ts` | The Durable Object that keeps hubs' calls until the hourly run |
| `open-address.ts` | Which addresses may be asked: hosts on the open internet only |
| `podcast-signals.ts` | Sans-IO parsers of Podping notices and Podcast Index's change files |
| `feed-state.ts` | What is remembered of each feed between checks, and which episodes are new, changed or removed |
| `feed-check.ts` | Asks for feeds within limits and works out what changed, one round at a time |
| `feed-parts.ts` | One part's round over the bucket, the hour's announcements and the lists of changed shows |
| `feed-runs.ts` | The Workflow that runs the feed checks every hour |
| `apple-claim.ts` | Takes the Apple Podcasts numbers libraries found, and keeps those two agree on |
| `embed-queue.ts`   | The queue that has files of new episodes and changed shows embedded side by side                 |
| `transcript.ts` | Sans-IO reader of episodes' transcripts: their text, the passages to embed, and what is no transcript |
| `text-embedder.ts` | The Durable Object whose Container turns texts into vectors for those queues |
| `embed-answer.ts` | Sans-IO reader of that Container's answers |
| `embed.Dockerfile` | That Container's image: the server `crates/bookclerk-text-vectors` and the model |
| `transcript-embed.ts` | Reads the transcripts that are due and writes their episodes' rows again |
| `episode-embed.ts` | Has a piece of such a file embedded and keeps its words and vectors as rows                      |
| `episode-sets.ts` | The search sets of episodes and shows: their manifest, their files in pieces, and what a newer set takes from older ones |
| `episode-search.ts` | Searches the episodes' sets at once, and the shows', and says what counts in each |
| `moment-build.ts` | Checks publication grants against live episode rows and builds an optional passage index offline |
| `moment-search.ts` | Checks the passage snapshot and finds the best matching cue per episode |
| `show-about.ts` | What the episodes' sets say of each show for the shows' own: its hosts, whom it recommends and the middle of its episodes |
| `search-languages.ts` | Guesses the language of a search and numbers the languages of rows |
| `episode-set-build.ts` | Builds one of them from the rows |
| `episode-import.ts` | The Durable Object that builds the running month's set, and the shows', every day |
| `episode-job.ts` | What that object and its job say to each other, and the object's steps |
| `inflate.ts`                 | Resumable gzip decoder that stops at DEFLATE block boundaries                                             |
| `parquet-index.ts`           | The identifier index as Parquet files: writing and lookups by row group                                   |
| `index-runs.ts`              | Packed, sorted index rows the import writes between steps                                                 |
| `ol-import.ts`               | The Open Library import's steps: decode (editions, then authors and works), merge, partition, publish     |
| `changes.ts` | Joins the base's records with those changed since |
| `embed-changes.ts` | Makes vectors for the works whose text changed, a range of ids at a time |
| `embed-workflow.ts` | Runs that as a Workflow, and starts it for new changes |
| `ol-schedule.ts` | Finds a new Open Library dump and starts its import, of the changes or of everything |
| `import-workflow.ts`         | The import as a Workflow, over the bucket and HTTP range reads                                            |
| `scripts/measure-dump.ts`    | Measures decoding, parsing and the index on a dump sample                                                 |
| `scripts/import-local.ts`     | Runs the Open Library import on a workstation, from downloaded dumps into a folder laid out like the bucket |
| `scripts/export-texts.ts`    | Writes each work's embedding text from the joined record files, and with `--search` the works a search covers                                            |
| `scripts/pack-vectors.ts`    | Packs an embedding job's vectors into files and prints the manifest entry                                 |
| `scripts/build-search.ts` | Builds the search files from the exported works and the embedding job's vectors |
| `scripts/filter-wikidata.ts` | Filters a Wikidata dump to books and the people, series, genres, awards, languages and works they link to, and the people LibriVox numbers |
| `wikidata-job-protocol.ts` | What the Wikidata import object and job say to each other, and the object's steps |
| `catalog-outbound.ts` | What the Worker answers a Container's job that reads the catalog's own files |
| `import-switch.ts` | Which sources the schedule may import by itself |
| `import-object.ts` | What the Durable Objects that run an import job in a Container share |
| `podcast-import.ts` | The Durable Object that looks for a new Podcast Index export and runs the weekly import |
| `podcast-job.ts` | What the Podcast Index import object and job say to each other, and the object's steps |
| `wikidata-import.ts` | The Durable Object that runs the Wikidata import job in its Container |
| `Dockerfile` | The import jobs' Container image |
| `scripts/job-server.ts` | The server an import job answers its object with, inside its Container |
| `scripts/podcast-job.ts` | The weekly Podcast Index import job inside its Container |
| `scripts/podcast-steps.ts` | That job's steps: the live list, the download and the import |
| `scripts/wikidata-job.ts` | The Wikidata import job inside its Container: runs the steps, serves the files |
| `scripts/wikidata-steps.ts` | The job's steps: the filter, the plot and bio fetches and the pack |
| `wikipedia-plot.ts` | Sans-IO reader for Wikipedia article replies and the plot sections kept in book facts |
| `scripts/fetch-plots.ts` | Reads the plot section of each kept book's English Wikipedia article, or the introduction of each kept person's |
| `scripts/pack-wikidata.ts`   | Packs the filtered Wikidata entities into facts files, record files and their manifest                                  |
| `scripts/pack-support.ts` | What the packing scripts share: lookups in a catalog generation, and sorted runs merged into record files |
| `scripts/catalog-source.ts` | The catalog generation a pack joins to: a folder, or the live one over HTTP |
| `scripts/fetch-librivox.ts` | Downloads LibriVox's catalog feed into a folder of pages |
| `scripts/pack-librivox.ts` | Packs those pages into LibriVox record files and their manifest |
| `scripts/import-podcasts.ts` | Lists Podcast Index's popular shows as catalog files, writing only what changed since the last run |
| `scripts/seed-feeds.ts` | Reads the listed podcasts' feeds for the first time, on a workstation |
| `scripts/seed-episodes.ts` | Takes the episodes found there, or the listed shows, to an embedding job, and its vectors back as rows |
| `scripts/build-episodes.ts` | Builds search sets of episodes or shows |
| `scripts/episode-job.ts` | The daily build of those sets inside its Container |
| `scripts/episode-steps.ts` | That job's steps: the rows and the build |
| `librivox-job.ts` | The LibriVox import object's steps over its job |
| `librivox-import.ts` | The Durable Object that starts the weekly LibriVox import and runs its job in a Container |
| `entity-files.ts` | The files that keep what a full Wikidata pass found, for later joins, and their manifest |
| `scripts/kept-entities.ts` | Cuts the Wikidata filter's output into those files, and brings it back |
| `scripts/librivox-job.ts` | The weekly LibriVox import job inside its Container |
| `scripts/librivox-steps.ts` | That job's steps: the feed, the kept Wikidata entities and the pack |
| `scripts/lines.ts` | Lines of the files the scripts hand each other |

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
hourly, and the daily build of their search), besides that one
`podcast-transcripts` (what is said in the episodes), or `vectors` (embeds
what Open Library changed). Separate several with commas, and run the
workflow after changing it. A [paired podcast release](#paired-podcast-release)
overrides all three podcast switches.

The first deploy also creates the intake database for contributions
(`INTAKE`), and every deploy applies the migrations it lacks.

Once a day the Worker logs the folders in the bucket that no generation in
use needs, with their number of files and since when. To have it delete the
ones unused for 30 days, set the Actions variable `CATALOG_CLEANUP` to
`delete` and run the workflow (see
[Cleanup](../../docs/adr/global-catalog.md#cleanup)).

## Bucket

The block reader requests a complete object when a Parquet file fits
inside the requested blocks. A real slice requires a partial response.
Both paths check the exact byte count before caching the data.
The podcast staging and verification replays also fetch a batch of
public book records to test the combined record layers.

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

Build the shows' two sets last, with `shows,alike` in place of the set: they
take hosts, recommendations and similar shows from the episodes' sets in
`<out>`. Keep each set's `about`, `gone` and `works` pieces there.
When a later month removes or replaces episodes, the offline `alike`
build streams older rows to exclude those episodes. The daily job reads
these pieces from the bucket on demand. A truncated file aborts the build.

The `alike` build also recovers the original sum of episode vectors when
a show spans sets and a version 2 summary kept only its direction. It
reads the affected `works` pieces without changing them. To update an
existing similarity index, build `alike` with a fresh generation against
a staging copy of the manifest and pieces. To save the sums permanently,
include the affected sets before `alike` (for example `seed-00,alike`)
and supply all their original `podcasts/found/` rows along with the show
rows. Verify counts and generations before switching the manifest. Keep
the previous files and manifest for rollback.

`shows` in place of the parts and of the set does the same with the shows of
the first list. Give that set the day as its generation (`YYYY-MM-DD`), and
copy `podcasts/found/shows/` to the bucket too: the daily build makes the
shows' sets again from all of its rows.

For subsequent feed changes the source hour determines the month of the
episode and any transcript enrichment. A retry after the closing build
leaves a marker under `podcasts/late-transcripts/`. Keep that prefix
until the scheduler confirms a later build covered the missed rows.
Transcripts first become due the hour after embedding. Keep all files
under the source month, including `<piece>.<sha256>.jsonl.gz` batches.
Retries can succeed on different episodes, and the build combines those
results with any older files named `<piece>.jsonl.gz`.

Copy `<out>/podcasts/search/` to the bucket, its `manifest.json` last: it puts
the sets live. The order for a first run is `podcasts/search/`, then
`podcasts/episodes/`, then `podcasts/feeds/`.

### Upgrading podcast search from version 1

Before switching a populated catalog to version 2, copy the live version 1
manifest to `<out>/podcasts/search/manifest.json` and assemble **all** of its
original `podcasts/found/` rows under `<folder>`, including the seed rows
from the workstation. Pause the daily build while taking the snapshot and
switching versions. Choose a generation unused by any live or retired set.

```bash
node --max-old-space-size=24000 scripts/build-episodes.ts all <generation> <folder> <out> --publish --upgrade
```

This rebuilds the episodes in order and then both show sets if the catalog
had shows. A missing set of rows aborts the run and leaves the local manifest
in place. Upload the new files first. Switch the manifest together with the
Worker and resume the daily build. Keep the old manifest and files for rollback.
Version 2 search and scheduled builds refuse version 1 files.

### Searching within podcast episodes

`POST /catalog/v1/podcasts/moments/search` uses the episode search token,
rate limits and JSON input. A search for words spoken in an episode can
find it even if its title and notes omit those words. The response has
`meaning: true` and a `moments` array with `show`, `id`, `score` and, when
available and authorized, `startMs`. Resolve the episode through the
ordinary episode listing. A missing release, stale snapshot or missing
query vector returns 503. Ordinary episode search works independently.

The endpoint is off until an operator publishes an approved release.
Neither transcript ingestion nor a contribution enables it. To prepare one
locally with the TypeScript modules in this directory, follow these steps.

1. Use `parseEpisodeSets` on the matching catalog manifest. Keep the
   source files and the release review on the local workstation. Verify
   permission to index each episode's transcript and separately to publish
   playback positions. A transcript link by itself grants neither.
2. For those episodes only, use `transcriptPassages` from `transcript.ts`,
   embed each passage locally as a document and use `quantize` from
   `vector-files.ts`. Discard text after embedding. Keep each 32-digit
   episode key, its int8 vector and the optional `startMs`. Use one model
   revision throughout.
3. Call `buildMoments` with those `passages`, the model's `revision`, an
   unused `generation`, the parsed `sets`, a local byte-range `read` function
   and a separate `grants` map from approved episode key to `MomentGrant`.
   The grant names the source set, its generation and its zero-based row,
   and states whether the review covers positions. Any missing grant,
   mismatched key or subsequent removal stops the build.
4. Test the returned `rows` and `centers` with `searchMoments` offline.
   Only after approval and staging, store those bytes privately at
   `momentPath(manifest, "rows")` and `momentPath(manifest, "centers")`.
   Activate by writing the returned manifest as JSON at `MOMENTS_KEY` last.
   Never upload grants, source transcripts or local evaluation data.

Withdraw a release by removing its manifest. Reuse a previous manifest
only if its permissions and source generations are still current. Every
episode generation change requires review and a fresh snapshot. The
[design and evaluation](../../docs/adr/global-catalog.md#podcast-passage-search)
give the storage limits and the measured retrieval tradeoffs.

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

Cold isolates at the same location can share a successful check of the
three public source versions. Only generation names are stored under
the bucket, title root and five-minute window. The reader recomputes the
root before using the entry and defers to any fresher local manifests.
No request or response is stored in this check. Server-Timing includes
whole manifest reads as well as block and range reads.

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
secret. Only the session, lookup, record and book search routes are reachable. No
intake, scheduled tasks, imports or production routes are bound. Only use title-stage.toml with wrangler dev --remote.

Each preview opens a separate Cloudflare cache named for its expiry time.
The first request starts with empty block and range caches. Later requests
in that run can reuse immutable reads. A fresh namespace does not flush
upstream storage, the model service or a running isolate. Check the hit and
bucket counts in the replay log when comparing initial and warm latencies.
Never deploy it as the public Worker. The job stops the preview proxy. The gateway refuses traffic after its deadline.

The job compares the public plugin answers for fixed examples with and
without the titles header. It checks complete results, requires a single
indexed lookup, and measures HTTP time including response bodies but
excluding sign-in and client pacing. First reads can hit existing caches.
Use verify after rollout to repeat this check against production alone.

### Book search verification

Keep the four files and the manifest under a private, immutable
`book-search/v1/<sha256>/search/` prefix. The digest is that of the exact
manifest bytes. Copy the binaries into the generation folder with their
original names. Compare each remote SHA-256 and size against the build
before copying and checking the manifest. The first candidate is
`ol-2026-11-30-d` with 1,994,721 works and 1,918,528,768 bytes of indexes.

| File | SHA-256 |
| --- | --- |
| centers.bin | `723efeab9ae73c0a7747d4e7557c7b61a2c74553722327cf053589ea088bb42b` |
| postings.bin | `64e4a9fb010df66ec4e9224426d43a75e278235f6b214ee9225e7b8ed7318f0d` |
| terms.bin | `3acf3ebf9a8f986e66e1db6f9054fbd0e7177496f85317dbec576d5c92253aeb` |
| works.bin | `7fa6e66a9dfbe56f82d97ccfe2c7ccdce57b22d928f4058cefb3844c720804ab` |
| manifest.json | `ed28e7b53f64d9917392cd5baacb8c994dffad59f143f38119fd2a6306087983` |

1. Dispatch `catalog-deploy` with `title_build=stage-search`. This runs
   the temporary preview with the pinned digest and the SearchWords service.
   `scripts/edge-search.ts` uses a real signed session, 44 fixed title queries
   and 12 topic queries. `scripts/book-replay.json` contains the top ten
   public IDs from running `searchBooks` locally with the saved query vectors.
2. Inspect failures, use of meaning, leading IDs and overlap with that
   reference. The first pass may hit warm caches. Repeats and three-way
   requests are reported separately. Timings include transfer and exclude
   sign-in and pacing. The embedding time overlaps the lexical reads.
3. Only after validation, select that SHA-256 with the repository variable
   `CATALOG_BOOK_SEARCH`, run a normal main deploy and choose
   `title_build=verify-search` for the live replay. Restore the previous
   digest or set `off` and redeploy to return to `search/manifest.json`.
   Selection never rewrites the source vectors or the previous generation.

#### Preview results for the described works

The [first run](https://github.com/Bookclerk/bookclerk/actions/runs/53055038855)
returned all 56 reference winners. The first search took 6.44 seconds
including a 1.5 second model timeout. It used words alone, so the hybrid
check stopped the run. The other 55 used both signals. The median was
694 ms and p95 was 1,567 ms. The
[second run](https://github.com/Bookclerk/bookclerk/actions/runs/53055346482)
used the same revision and already cached ranges.

| Requests | Median | p95 | p99 | Same first result | Shared top-ten IDs |
| --- | ---: | ---: | ---: | ---: | ---: |
| 56 distinct | 176 ms | 247 ms | 1,735 ms | 56 | 543 of 560 |
| 12 repeated | 95 ms | 115 ms | 115 ms | 12 | 116 of 120 |
| 12 in groups of three | 214 ms | 1,539 ms | 1,539 ms | 12 | 116 of 120 |

All 80 used meaning and returned HTTP 200. These comparisons measure
agreement with local ranking, including the local misses, and do not
establish relevance on their own. The small samples make p99 the slowest
observation. The timings include the preview proxy.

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
within alternatives. When merging name and semantic matches, a complete
multiword author credit follows whole titles and precedes scattered name
matches. A work with no title or author of its own can display those of
a confirmed edition.

For book details, `CatalogBooks` samples up to 12 confirmed editions per
work and 30 per reply. For a ranked list, the catalog starts each
work’s first edition as soon as that work arrives. It requests the
remaining editions in rounds so each title gets a turn before any
title gets another. Completion order never breaks a tie. Only the
private service binding can request the longer window for recommendations
and sibling books of a confirmed series.
It waits up to seven seconds for missing editions after the work phase,
using the same reads as the usual 3.2-second list lookup.
A short read budget includes manifest loading and caps
the work, cover and edition reads at one shared deadline.
For the cover, prefer a matching edition with
links to multiple bibliographic catalogs, then a paginated edition
with an ISBN. An image ID can still refer to a placeholder.
When the sample has more than one eligible print
ISBN, `printIsbns` lists up to six distinct ISBN-13s with the representative
first. New Open Library imports retain an explicit print binding.
Among comparable matches, an unambiguous paperback comes first and a
library binding comes last. For older imports, a specialist library
imprint can lower an edition's rank.

On a single work with more than 12 linked editions, look up the
[edition priorities](#work-editions-for-store-lookups) alongside the
jacket. An ebook can supply up to three matching identifiers in
`ebookIsbns`, with the selected edition first.
When the selected recording has an ISBN, `audioIsbns` can list up to
three distinct audiobook ISBNs, including that one first. Alternatives
must match the full title and have no language conflict. They may
identify different recordings. Keep each recording's identifiers,
credits and prices together. The catalog has no prices or condition
data. Callers must verify those with each store.

Bare terms such as `audio` and `English` can match the format or language
as well as names. Use `media:audio` or `language:English` to require those
fields. Series positions match whole values, so `position:1` excludes
`1.5`. An author prefix can find longer credits even when a shorter
name matches exactly. Without a field index, a query such as
`tolkien OR author:herbert` looks up both names in one lexical pass and
checks the author restriction on the second alternative.

For a description longer than 32 words, place `author:"Frank Herbert"`,
`-abridged` or `NOT author:herbert` outside quoted prose. The planner
reserves room for these conditions first and sends only the remaining
prose to the embedding model. Quoted reviews and a dash on its own are
ordinary text. An oversized condition cannot yield an unrestricted search.

When the hybrid index returns a full page with semantic matches for
at least four non-common words, free-text search keeps that ordering
without expanding prefixes in the metadata index. This shortcut is
disabled for explicit conditions, alternatives and pending changes.
With three distinct non-common words and a full semantic page the
reader still checks the complete name intersection. When that misses,
it tries each pair of stems for up to four candidates and verifies the
full name with spelling tolerance. Partial name or plot hits alone cannot
displace the semantic page through these probes. Language and format
hints, short pages and lexical-only results keep the broader lookups.
A word longer than the dictionary limit can still be searched by
meaning. Every candidate is checked for replacement or deletion first.
A required phrase or field cannot silently lose an oversized word.

The Worker reads the work release from `FIELD_GENERATIONS.work`.
An unconfigured generation supports free text and positive conditions
provable from the title and author display row. Requests requiring
other facts return 503. Malformed filters return 400. Per query the
planner caps extra metadata reads at 320 requests and 8 MiB with six
reads in flight. It never caches response bodies, search text or filters.

Constrained queries start ranked and field reads together, sharing those
six storage slots. Simple searches can still finish without consulting
metadata. For a structured name or identifier filter with at least seven
characters, the planner can prove a required key is absent before asking
for an embedding. This returns an empty list with `meaning: false`. It
skips that shortcut on an updated base. An empty candidate page alone
never proves absence.

When a short posting determines which blocks must be read in the next
rounds, the reader combines contiguous ranges of the same posting file.
It validates each block separately and preserves the four-round cursor.
Within one request, later probes can use the same slices. For verification
it also reads neighboring evidence together, allowing gaps up to 4 KiB,
64 KiB extra overall and at most 256 KiB per range. Only bytes left in
the existing budget can fill gaps. Each requested slice must still name
the expected work. Neither gaps nor internal references reach the caller.

### Search by plot

A person who remembers a story can describe it without a title, author
or special syntax. For plain prose of at least six words, reuse the one
query embedding to compare against descriptions alone. The ordinary
index also considers titles and subjects. Keeping both indexes preserves
literal lookups and works that lack useful descriptions. Exact title
results take precedence. Explicit constraints, alternatives, identifiers,
pending field updates, rewritten recommendation phrases and internal
title-and-author expansions bypass this channel. The optional index has a 2.6-second deadline once the vector
arrives. A missing index or incompatible model leaves the usual ranking
available.

Build from the same ordered `search.jsonl` as ranked search. Include
titled, credited works with at least 50 characters of cleaned synopsis.
Each vector combines the document's chunks using the same embedding model
as the existing work vectors. Omit title, author and genre prefixes.
The following commands assume the external embedding job has written
little-endian binary16 vectors to `plots.f16` and matching lower-case hex
IDs to `plots.ids`, one per line.

```sh
node scripts/export-plots.ts search.jsonl > texts.jsonl
# Encode texts.jsonl with the pinned document encoder before continuing.
node --max-old-space-size=5000 scripts/build-plots.ts search.jsonl plots counts.tsv plots.bin
```

The counts file is an aggregate of Open Library's public reading log and
ratings exports. The tab-separated header starts with `workKey`, `want`,
`reading`, `read`, `ratings` and includes `catalogHex` for the corresponding
work. Count shelf entries and rating submissions, ignoring stopped reads
and star values. Store a single byte proportional to the logarithm of
one plus the sum, capped at 2,500. This describes public activity.
It is neither a quality rating nor a sales count. The build takes no
private library data or Discord events.

Upload to `search/plots/v1/<sha256>.bin` in the private catalog bucket.
Verify the entire object by SHA-256 before rotating the layout, model
revision, public work fields and routing pin together in
`plot-search.ts` and `worker.ts`. Run the
[paired retrieval check](scripts/plot-eval.md) on both familiar and
low-activity descriptions before release.

The binary contains the cluster directory, a contiguous sample of
4,096 active works and all rows in semantic order. A query can read up
to five additional partitions totalling at most 2,400 rows. The optional
lookup can use three of the six shared read slots. A valid directory
is required. Keep complete ranges that arrive within 2.5 seconds,
including the independent sample when a partition times out. Leave
the final 100 ms of the 2.6-second budget for merging. Compare
cosine similarity first and ignore poor matches before applying a bounded
activity bonus. Retrieve up to six neighbors from the full index plus
five from the sample. Reward agreement with regular retrieval and
deduplicate before trimming the page. Scores are ranking signals and
do not measure the probability of an identification.

### Building and selecting sharded book search

Routed book requests allow 2.5 seconds for a vector, including cold model
startup. This overlaps term lookup. A late or unavailable vector falls
back to words with `meaning: false`. Single-set book and podcast requests
retain the 1.5 second allowance. These are model deadlines only.

On the immutable base, a short book search can skip low-scoring word
hits after reading the first 18 separate rows, including reserved titles.
The remaining word weights are in descending order. Even with a perfect
semantic match, or with no vector, a later hit must be able to tie the
last distinct result to affect the page. Compare rounded scores and keep
all possible ties. If the page is short, titles need replacements or
the model is unavailable, finish reading the ordinary shortlist.

Run these offline from `tools/catalog`. The input is a read-only, private
snapshot of the published bucket, including its record layers and
`vectors/manifest.json`. For the first base, use the original record
snapshot that produced the seed. Seed vectors lack individual text
hashes. Retain that snapshot and the previous release until rollback
is no longer needed. Keep the output directory separate from the input.

```sh
node --max-old-space-size=6400 scripts/build-routed.ts base "$out" "$seed" bookclerk-a8m-1 "$queue"
node scripts/build-routed.ts verify "$out" "$pin"
node scripts/routed-replay.ts "$out" "$pin" "$reference" "$new_reference"
```

The build prints a pin with a SHA-256 and the manifest length. Verify
the entire referenced graph before using that pin. For replay,
`$reference` holds the unchanged generation d `search/manifest.json`,
`queries.json` and `queries.f32`. It reports old first results retained,
candidate range counts, bytes, response sizes, process CPU time and
elapsed p50, p95 and p99 for the 56 public queries. File-read
times separate the manifest, lexical directory, centers and work
rows. The remainder includes decoding, scoring and scheduling. The
optional final path receives the routing pin, public queries and top
ten ids in edge replay order, using lexical results for numeric titles.
These are local reader timings with saved query vectors. Review the output
and check it in as `scripts/routed-book-replay.json`. Dispatch `stage-search`
with the matching `routing` and optional `field_sets` to include inference,
cache and B2 latency. The replay rejects a reference for a different pin.
Use `verify-search` after deployment.

For a separate plot check, [book-plots.json](scripts/book-plots.json)
pairs 24 descriptions with one target work id each. Embed each
description with the packed `bookclerk-a8m-1` model and look for that
id in the first ten hybrid results. An alternate record for the
same book counts as a miss. This is a small tuning set for known
works, so it cannot establish general search quality.

On the 42,132,697-work local release, the original ranking found
1 of those 24 ids in the first ten. Giving distinct words more
weight for descriptive searches found 10, including 4 in first place.
For comparison, the 1,994,721-work generation d found 6. This change
preserved the first result for all 56 public hybrid replay queries
and the entire top ten for all 44 title queries in the local release.
All runs here used the same packed query model.

The initial build joins public person names and direct edition links,
then partitions works by stable id before clustering and indexing.
Reserve space for the serving files, scratch and checkpoints. Size the
job against one partition and the source manifests first. The full
seed alone has 42,132,697 vectors and 384 signed bytes per vector.
Each invocation uses a new, private embedding queue file. An interrupted
run can use the same output location and a fresh queue path. Completed
shards are reused only for identical source projections, vectors and
model settings. Preserve the `search/scratch/shards/v1/` checkpoints
and `search/scratch/dependencies/v1/` links for future builds.

For the normal edition contribution fold, use the published claim
manifests in two read-only snapshots. The builder compares only the
changed record shards. Identical entries under a new file name require
no work. It rejects a missing successor manifest, backwards sequence or
changes to other sources. It never reads pending claims or the intake
database. Run this after the fold finishes and before old files retire.

```sh
node scripts/build-routed.ts claims "$out" "$next" bookclerk-a8m-1 "$queue" "$old" "$pin"
```

Keep the new queue and its adjacent files private. On success, pass
each nonempty `$queue.work.jsonl` and `$queue.edition.jsonl` to the
[metadata update builder](#apply-incremental-metadata-changes) for its
collection. They contain complete replacements and removal markers.
Work and edition replacements carry the credits of the current
records. Edition rows also carry the linked work's series names.
Discard partial outputs after an error and retry with a fresh queue path.
For a change affecting only unlinked editions, `metadata: true` comes
with a new routing pin. It advances the source snapshot without adding
a work overlay. Select that pin with the edition update and use
`$next` as the next comparison's old snapshot, so a later withdrawal
can remove the edition. Only a result with `unchanged: true` keeps
the previous pin and snapshot.
Verify the generated releases in one preview before selecting them
together. New releases remain operator-controlled.

For batches spanning other published sources, write all changed public ids, one
per line, to `$changes`, including removals, newly linked records and
works with refreshed embeddings. Supply the snapshot of the selected
pin as `$old` and the new complete snapshot as `$next`.

```sh
node scripts/build-routed.ts delta "$out" "$next" bookclerk-a8m-1 "$queue" "$old" "$pin" "$changes"
node --max-old-space-size=6400 scripts/build-routed.ts compact "$out" "$next" bookclerk-a8m-1 "$queue" "$old" "$pin"
```

Use one of these commands per batch. Delta reads only the relevant
dependency partitions, record and vector ranges. It projects both
owners of moved editions and suppresses old rows for replacements
and deletions. Include the work id when restoring a deleted work.
The builder retains direct edition links through deletion and compaction,
then checks each edition's current owner before restoring an alias.
If an older base was built while the owner was absent, supply its
current edition ids as well or compact from the restored snapshot.
If the command reports `unchanged`, keep the last pin
and its source snapshot. Compact after two overlays, for more than
16,384 affected works, or sooner when replacement reads grow. Compaction
walks the complete current snapshot, reuses unchanged shards and
rebuilds the global directories. A changed vector seed requires a
fresh matched base.

The queue contains JSON lines with the 32-hex-digit work `id` and
canonical format-4 `text` for missing or stale embeddings. Keep it
private. Use the compatible embedding job only for those texts.
A newer vector must carry the text hash used by `embed-changes.ts`.
Until it does, each affected work remains searchable by words. No
build command invokes inference or starts a scheduled job.

Use the existing catalog B2 credentials only in a trusted build job.
Passing `--b2` in place of `"$out"` for a build or verification uses
private B2 objects, including the builder's scratch. To stage just the
serving graph from a verified local build, run the following in the
authorized staging job. The job can use `B2_KEY_ID` and
`B2_APPLICATION_KEY`. On the build workstation, use Node's
`--env-file` flag before the script path with a private file containing
`KEY_ID`, `APP_KEY` and `BUCKET_ID`. The client checks the bucket
name and supplied id at sign-in. Keep secret values out of arguments.

```sh
node scripts/build-routed.ts stage "$out" "$pin"
node scripts/build-routed.ts verify --b2 "$pin"
```

Staging verifies each digest and byte count under `search/routed/v1/`,
checks center coverage and samples rows and term pages with the
production readers. It runs up to four transfers at a time and writes
the manifest last. Rerunning safely reads back existing objects and
uploads only missing ones. It leaves dependencies and queues
on the builder. Select the verified `SEARCH_ROUTING` pin in the
isolated preview first. After validation, deploy that single pin
through the normal GitHub Actions release. It takes precedence over
`BOOK_SEARCH`. Invalid pins fail closed. To roll back, redeploy the
prior pin or remove the routed override to use the existing book
selection. Retain the prior objects during this window.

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

### Paired podcast release

The optional `PODCAST_RELEASE` selects a read-only snapshot. Its value is
the SHA-256 of the lowercase SHA-256 hex of `podcasts/manifest.json`,
one ASCII colon and the lowercase SHA-256 hex of
`podcasts/search/manifest.json`, with no newline. Keep the files under
`podcast-release/v2/<pin>/` with their bucket-relative paths intact.
The Worker checks both digests together, even when a route needs just one.
It scopes cached ranges to that prefix and keeps pending reads request-local.

For Discord episode pages, set `CATALOG_PODCAST_DETAILS` to the SHA-256
of the optional display manifest at `podcast-details/v1/<digest>/manifest.json`.
This sets the Worker variable `PODCAST_DETAILS`. Upload all page files before
the manifest and verify that its release matches `PODCAST_RELEASE`. The
reader checks the manifest, shard and show before returning public fields.
Clear the setting or use `off` to disable the supplement. These files
contain display metadata only and do not extend episode search coverage.

For Discord searches of up to ten shows or episodes, the catalog gives
the usual ranking two seconds before also preparing a word-only fallback.
Both paths share index reads within the request and honor removals. A
nonempty fallback can supply the menu after a transient storage failure
or in the final 1.5 seconds of the 17-second budget. These responses
set `meaning: false`. An empty fallback never cuts short a search
by meaning alone. Invalid index data still fails the request.

### Work editions for store lookups

Use the same 1,024 joined work and edition partitions used to build
the public fields. Run `node scripts/build-edition-order.ts joined order.bin`.
Check the output, upload it to `editions/v1/<sha256>.bin` in the private
bucket and verify its complete SHA-256 on readback. Pin its key and
base generation together in `work-editions.ts`.

The November 30 build read 42,133,417 works. It retained 166,186 edition
IDs for 36,763 works in 64 MiB. It checks the work link, title, original
language when available and ISBN, then takes turns across ebook, print
and audio. Each 4 KiB page has its own digest. A single-work detail read
keeps its first edition and tries up to eleven of the suggested IDs.
For a large work, start the first edition and author reads while waiting
for that page. The page may use at most two seconds and half the remaining
edition budget. Time beyond 950 ms comes out of the remaining edition reads.
Only links that are still confirmed on the work and edition can supply
identifiers. A missing, late or damaged page falls back to catalog order.
No prices are stored here.

### Work covers for book cards

The live Open Library base and the jacket projection must match. For each
monthly snapshot, stream the unmodified works dump through the catalog
parser. Keep the first positive signed 32-bit cover number for each work.
The offline packer checks duplicate IDs and capacity before publishing.

```sh
node scripts/build-covers.ts ol_dump_works_2026-11-30.txt.gz covers.bin
```

Upload the finished binary to the printed immutable key in the private
catalog bucket. Verify its SHA-256 by reading the entire object back.
Update `COVER_GENERATION` and `COVER_PATH` in `work-covers.ts` together.
A different base generation automatically skips this supplement.
The November 30 build packed 9,640,575 work jackets into 256 MiB.
The busiest page holds 203 of 225 available slots. A larger page or a
different partitioning scheme needs a new format version before overflow.

One cached 4 KiB page covers each 16-bit work prefix. The reader checks
the version, prefix, count, digest and remaining 14 ID bytes. Only
titled works requested with details can start this read. It runs alongside
edition discovery with a 1.25 second limit. The edition's own jacket wins.
No format, recording, price or ownership is inferred from a work cover.

### Podcast artwork, publisher pages and episodes

The Discord service binding uses an episode's own artwork first, then
the show's. It can recover missing images, bylines, descriptions,
language and recent episodes from the listed public feed. Indexed
pages keep their original order and cursors. For a show with no
indexed episodes, a feed menu lists up to 32 complete entries, ten
at a time, using the same stable IDs as the scheduled import. A click
resolves the exact ID or fails. It never selects by position.

Only the first three visible search hits and the requested detail
page are eligible. Hits from the same show share one read. The
reader accepts canonical public HTTPS feed paths in `podcast-artwork.ts`,
checks any redirect against the same list, and stops at one redirect,
256 KiB or 1.2 seconds. It sends the catalog user agent and an RSS/XML
accept header. Reader identities, search text and episode selections
stay out of the feed request.

Every successful feed read hands off public metadata with `waitUntil`.
Discord can display the result before ingestion finishes. Catalog
objects named `artwork-<part>` on `PODCAST_NOTICES` key data by show
number and check the feed address digest. A refresh lease prevents
duplicate work. Store only the public display fields and validated
artwork and publisher website URLs. Show pages and episode links are
validated separately from media and feed URLs. Never retain raw XML, enclosure URLs or original GUIDs
in these objects. Reuse images for seven days and refresh listings
after 30 minutes. Back off failures for ten minutes. The current and
previous menus can answer clicks for up to a day from each import.

This supplemental catalog data is available under a release pin.
It leaves the immutable snapshot and global episode search unchanged.
With no pin and `podcast-feeds` enabled, the Worker also submits the
show ID for the regular feed import. Artwork never requires Apple.

Before publishing, verify every content-named catalog file, feed list and
state file against the show manifest. Require the original state used to
produce the sets. Enumerate each search set with `setPieces`, checking size,
model, revision and dimensions. Verify the transfer against the local
inventory before writing either manifest. Omit scratch files, change feeds,
contributed audio and transcripts. The recovered seed pairs
`state-5a0a774ffa7208d7.txt` with four episode sets (9,563,310 episodes in
16 feed partitions), shows and alike (216,700 shows apiece). Episode coverage
is partial. The seed does not grant rights to publish transcript content.

For this seed the public field generations are
`show=public-pod-1,episode=public-pod-2`. Verify the metadata files against
the same source before selecting them alongside the release. Their
generation names are separate from the manifest digest. Disable these
two collections or restore the matching selections when rolling back.
Both preview and deployment reject a mismatched release or overlay.
To add a new pair, verify the fields and update the approved mapping in
`scripts/select-index.ts`. Other collections can run independently.

The episode page route uses only reviewed public pages under the same
release prefix, if present. It returns 404 when a page is missing and
503 when the pair is unavailable. The hourly change route returns 503
while pinned. A client should retain its last live cursor.

Run `catalog-deploy` with `stage-podcasts` on the review branch, compare
the 24 fixed local searches, repeats and concurrent reads, then set
`CATALOG_PODCAST_RELEASE` to the validated pin. After deploying main run
`verify-podcasts`. Revert to the preceding pin or `off` and redeploy for
rollback.

Keep `podcast-index`, `podcast-feeds` and `podcast-transcripts` out of
`CATALOG_SCHEDULED_IMPORTS` before switching. Drain existing feed workflows
first. A configured pin blocks new runs, callbacks and queue processing,
even if someone enables these switches. The next tick stops a running
podcast import or search build. Queue messages are acknowledged and the
original waiting files remain in the live bucket. Intake and vesting of
Apple claims in D1 continue.

Before enabling any live podcast job, remove the pin, verify the matching
show state, search sets, feed state and original build rows, and review
the waiting files and resource budget. A read-only snapshot alone
cannot seed live imports. All scheduled imports default to off.

### Measure production workload costs

Run `catalog-deploy.yml` with `title_build=usage` to get the preceding
15 minutes of aggregate Worker counters. For a controlled sample, use
`title_build=sample` after activating a verified book index. This signs in
as a normal reader. It sends 24 title lookups, 24 batches of eight public
work prefixes and 24 thematic searches in separate windows. The final
step reads aggregate Cloudflare analytics for those windows. No requests
are made on behalf of users. The logs contain timings and counts only.

Each CPU mean is the sum of CPU microseconds divided by 1,000 and by
requests. The forecast requires the expected count with no errors for
each measured Worker. Repeat when unrelated traffic or delayed analytics
prevent a match. Include both the catalog and embedding Worker CPU for
hybrid searches. A service binding adds no inbound request charge.

The [Workers Standard rates](https://developers.cloudflare.com/workers/platform/pricing/)
assume one account with its included usage available. The five scenarios
use 2,500 installations over 30 days. Each installation's daily request
total includes its hybrid calls. Add a million public searches per month
and count 5,500 daily Discord lookups as hybrid calls. Compare the
all-title, equal-mix and all-record estimates for the remaining calls.
These are scenarios, since the live mix, cache reuse and size of each
record batch can vary. Price ingestion, storage, D1, other Workers and
build jobs separately.

### API search capacity

All keys use the same reader, ranking, filters and result limits. The existing
basic, contributor and steward bindings allow 30, 300 and 1,200 calls per
minute per key at a Cloudflare location. In addition a Worker isolate admits
3, 6 or 12 simultaneous discovery requests per key, respectively. Saturation
returns 429 with a one-second retry interval, while the minute limit returns
60 seconds. These are local capacity controls and do not provide a global
concurrency guarantee. A client should bound concurrency on its side too.

Ordinary installations keep their short-lived anonymous read keys and do
no entitlement read. To provision a higher-capacity API client, use a
dedicated public key for the existing signed session protocol. An operator
records its unpadded base64url SHA-256 key id, tier and absolute expiry in
D1. Use a parameterized statement with the approved values.

```sql
INSERT INTO catalog_capacity (key_id, tier, expires)
VALUES (?, ?, ?)
ON CONFLICT (key_id) DO UPDATE SET tier=excluded.tier, expires=excluded.expires;
```

The API client sends `X-Catalog-Capacity: registered` on the signed
session request. The service looks up the verified key id after validation.
Unknown and expired keys receive basic access. A grant caps the lifetime
of the signed token at its own expiry or one hour, whichever is earlier.
To stop renewals delete the grant by key id. An already issued token remains
valid until its stated expiry. Keep contribution keys separate. Billing,
customer records and contractual uptime terms remain outside the Worker.
