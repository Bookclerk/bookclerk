# Global catalog provider

A `metadata` plugin (id `catalog`) that reads and contributes to Bookclerk's global catalog,
the `bookclerk-catalog` Worker in [`tools/catalog`](../../../../tools/catalog/README.md).
It runs in `workerd` and reaches only `api.bookclerk.app`. The design is in
the [global catalog ADR](../../../../docs/adr/global-catalog.md).

> [!NOTE]
> The service is not deployed yet, so calls fail as unavailable. The
> plugin is tested against the Worker's own code.

## What it answers

- `lookup`: one record by ISBN, ASIN, or Open Library, Hardcover, catalog or
  [source id](../../../../docs/plugins/abi.md#source-ids) of an edition or
  work, with its authors, series, genres, description and cover address. A
  credit's `storeContributorId` is the person's catalog id. A recording has
  its narrators, length and whether it is abridged when LibriVox or enough
  libraries' stores say so.
  A translated work names its own catalog id and the original's.
- `editions`: the work each of up to 50 identifiers belongs to, by its
  catalog id, with that work's audio editions. All of them share each
  step's requests. The host asks this about the entries of public lists.
- `search`: works by title and author. The title's hash is looked up in the
  same index, the author is compared here, and the records name no
  identifier and no person id: a likeness fills gaps and never joins two
  works or two people.
- `passages`: the plot section of the work's English Wikipedia article.
- `person`: the introduction of the person's English Wikipedia article. An
  author is found through one of their books, by catalog id, Open Library id
  or name; anyone else by one of those ids.
- `health` answers without a request. `chapters` is not served.

## What the catalog learns

- A request carries only 20-bit prefixes of hashed identifiers and of
  catalog ids, never the identifiers, a title or a name.
- One identifier of a book is asked at a time, and another only when the
  first is unknown. A call for a plot or an author repeats the requests of
  the book's lookup, since reading that one record alone would name it.
- The records behind an identifier are read for a fixed run of at least four
  neighbours (`coverOf` in `src/protocol.ts`), so the chain from edition to
  work to authors does not single a book out. Up to three records of each
  identifier are read, and the first that still exists answers.
- Each sign-in uses a new Ed25519 key pair that is never stored. It hashes
  about 260,000 short texts, about a second, once an hour while the plugin
  is awake and again after the host has put it to sleep. A failed sign-in is
  not tried again for a minute.
- Requests go six at once at most, then one every 2.5 seconds, which stays
  under the 30 a minute the service allows.

## What it contributes

The default export's `scheduled` runs once an hour, unless the `contribute`
setting is off. It makes three walks, each once a day (`src/walk.ts`), and each
works when only its own part of `LIBRARY` is approved:

- `src/claims.ts` walks `env.LIBRARY.listings` and states what each store
  says about an edition, under the identifiers the store itself gives. A
  store plugin without a public package name is left out. A fact the
  service would not take is left out rather than cut.
- `src/contribute.ts` walks `env.LIBRARY.fingerprints` and offers the
  fingerprints of every copy that came from a store, under the ISBN or
  ASIN that store sells the edition as (`storeIdentifiers`), never under
  one a lookup found or another store gave. It uploads those the catalog
  answers `send` for.
- `src/heard.ts` walks `env.LIBRARY.vectors` and sends one vector of what is
  said in each transcribed copy that came from a store, named by its
  fingerprints. It sends only those of the platform embedder's models
  (`@embedder/`), cut to one byte a number. The plugin never sees the
  transcript.

How they send it:

- `signing_key` is a [generated secret](../../../../docs/plugins/manifest.md#settings):
  the seed of an Ed25519 key that signs contributions and nothing else.
- The key is registered, with about a minute of proof of work, when an
  offer, a claim or a vector is answered `unregistered`. The search yields every second or so,
  so lookups go on.
- `KV` holds each walk's place (`walk`, `walk:listings`, `walk:vectors`) and one
  `settled:<hash>` entry per copy or edition the catalog has answered for,
  which lasts 90 days. A copy's hash covers what was sent. An edition's
  covers its source and first identifier, and the entry holds hashes of what
  was said. A vector's covers its edition, files, model, the model's revision and format,
  and the entry holds a hash of the vector. So two vectors of one recording
  settle apart: each is sent once, and the catalog keeps the last. Either way a change is sent at the next walk.
- The catalog keeps the last thing a library says of an edition. Two listings
  of one edition that disagree would replace each other every day, so
  nothing said in the last week is said again.
- A run ends after five minutes, all walks together, or 64 MiB of uploads. A closed or
  unreachable catalog is left alone for six hours.
- A batch the catalog does not understand is offered again in halves, and
  the copy, listing or vector at fault is passed over for a week. After three in a row the
  catalog is left alone for a day.

The decisions are in the
[contribution ADR](../../../../docs/adr/fingerprint-contribution.md) and
under [Edition claims](../../../../docs/adr/global-catalog.md#edition-claims) and
[Content vectors](../../../../docs/adr/global-catalog.md#content-vectors).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/metadata-catalog
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```

`protocol.ts`, `client.ts`, `intake.ts`, `walk.ts`, `claims.ts`, `contribute.ts`
and `heard.ts` name no SDK type, because the service's tests
(`plugin-contract.test.ts` and `plugin-contribution.test.ts`) import them. The first also checks that
`test/fixtures/` holds what the service answers; when the service's answers
change, update the fixtures with it.

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
