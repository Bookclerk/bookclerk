# ADR: Global catalog

- **Status:** Accepted
- **Date:** 2026-12-09 (revised the same day: access through one
  batching Worker, a private bucket, D1 only for fast-changing data, terms
  of service instead of CC0, and vector files; 2026-12-13: published
  files in Backblaze B2 instead of R2; 2026-12-27: contributed taste
  trains a taste layer instead of publishing neighbour lists, and rating
  counts come from Open Library; 2026-12-29: which podcasts are listed and
  how their files change)
- **Related:** [Library data model](library-data-model.md),
  [Library catalog network](library-catalog-network.md),
  [Metadata claims and file sync](metadata-claims-and-file-sync.md),
  [Series and contributor identity](entity-identity.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

Every Bookclerk install resolves the same books again: it asks Open
Library and the stores which works, expressions and editions an ISBN or
ASIN belongs to, and caches the answers as claims. That repeats work,
loads Open Library's API (1 request a second per anonymous client, and
bulk use is meant to go through its dumps), and leaves `catalog_id`, the
global id the [data model](library-data-model.md) reserves, unassigned.

A shared catalog fixes that, but it has to:

- hold facts about books for every media kind (print, ebook, audio,
  podcasts), never holdings, prices or anyone's library;
- start from Open Library's monthly dumps (about 9.2 GB of editions,
  2.9 GB of works and 0.5 GB of authors, gzip) and grow with facts that
  nodes have already resolved;
- cost little to run, since it serves free installs: at most about $40 a
  month in all, and bounded however many installs use it;
- reveal as little as possible about what any library holds;
- resist poisoning by a node that sends false facts;
- reach nodes only through a plugin, so the host gains no special case.

## Decision

### Service

The catalog is a Cloudflare Worker in `tools/catalog`, named
`bookclerk-catalog`, served under `api.bookclerk.app/catalog/`. The
shared API host leaves room for later APIs split by path.
`catalog-deploy.yml` deploys it. Until its secrets are set it deploys
nothing, and a deployed Worker starts no import by itself until one is
turned on ([Turning scheduled imports on](#turning-scheduled-imports-on)),
so the hand-built first generation can be tested as it is.

### Catalog ids

A catalog id is 128 bits written as a type letter (`W` work, `X`
expression, `E` edition, `P` person, `S` series) and 26 Crockford base32
characters. Its first 12 bits name one of 4,096 buckets. A work's
expressions and editions are minted in the work's bucket, so the records
of one work live in the same files. Ids are minted once and kept across
imports.

Records first seen from nodes get random ids. Records an import brings in
get ids derived from their own source key alone: the first 16 bytes of
SHA-256 over `bookclerk-catalog:ol:OL1M`. A rebuilt base therefore gives
every record the id it had before without reading the old one, even when
Open Library has moved an edition to another work. Such an edition keeps
a bucket of its own rather than its work's, and its work's record lists
it, so reading a work with its imported editions can touch more than one
bucket's files. Other sources derive ids the same way from their own
keys: a Wikidata series from `wd:Q…`, a LibriVox recording from
`librivox:47`, and a person only LibriVox names from
`librivox-author:431` or `librivox-reader:14`, since LibriVox numbers
authors and readers apart. A podcast's comes from `podcastindex:920666`.

### Storage: published files in B2, fast-changing data in D1

Data goes to the bucket when it is read far more than written and can
wait an hour to change, and to D1 when it must change or disappear at
once.

A Backblaze B2 bucket holds Apache Parquet files with no public access,
as immutable generations plus hourly delta files:

- the bases imported from Open Library, Wikidata, LibriVox and Podcast Index
  (works, expressions, editions, people, series and their relations);
- the identifier and name indexes, vectors and descriptions;
- contributed facts once they vest (vesting takes days of corroboration);
- the [taste layer](#taste-layer), trained in batch from the liked-book
  sets in an inbox prefix of the same bucket, and Open Library's
  [rating counts](#rating-counts).

Each set of files has a top-level prefix and a manifest of its own, so
one source's rebuild never rewrites another's. Beside the sets described
below (`index/`, `names/`, `records/`, `vectors/`, `wikidata/`,
`librivox/`, `podcasts/`, `fingerprints/` with its `postings/`, and
`contributed/`), these
names are reserved for sets that are designed and not built: `sketches/` and
`sketch-postings/` (hashed transcript sketches and their index),
`content-vectors/` and `window-vectors/` (vectors made from a
recording's transcript, by fingerprint digest).

The Worker reads them with range requests over B2's native API, through
Backblaze's TypeScript SDK (`@backblaze-labs/b2-sdk`, pinned while it is
pre-1.0) and [hyparquet](https://github.com/hyparam/hyparquet), a
dependency-free JavaScript reader, and keeps what it reads in
Cloudflare's cache, so a repeated read does not go back to the bucket.
The bucket's application key, restricted to this bucket, is a Worker
secret; each Worker isolate signs in once and keeps the session for up
to 23 hours. The native API was chosen over B2's S3-compatible one to
match the B2 storage plugin, and because the S3 API offers nothing the
catalog needs that the native one lacks. The bucket keeps only the last
version of each file, since manifests are rewritten in place.

B2 rather than R2, because the bill does not depend on the cache
working. B2 storage is $6.95 per TB a month with the first 10 GB free;
every API call but event notifications is free, and egress to
Cloudflare is free. R2 storage costs about twice as much and charges
per read ($0.36 per million after 10 million a month), so a cache that
holds less than hoped (it is per data centre and evicts unused blocks)
would cost about $100 a month at 300 million uncached block reads, and
nothing in B2. The cost is latency: a block that misses the cache takes
50 to 150 ms longer from B2 than from R2.

Because of that latency, a request never reads one piece after another
when it can help it. Manifests, prefixes and sources are read side by
side, eight prefixes at a time, since an invocation waits for at most six
connections. That limit also covers lookups in the cache, so what counts is
how many reads there are, not their bytes: the blocks of a footer or a row
group are one read and one cached answer. A block a read, as it was at
first, made 250 reads of B2 and 150 of the cache for the records under 50
prefixes, which took 6 to 8 seconds. Reading one piece after another took 5
to 9 seconds for a handful of records. The Worker also runs next to the
bucket (`[placement]` in `wrangler.toml`), not next to the caller: a request
crosses the distance once instead of on every read, and the block cache, kept
per data centre, is then shared by all callers.
Parsed footers stay in an isolate's memory up to about 32 MB.

B2 answers 503 when the server a file is on is busy, and wants the call
made again. So a call that fails for a moment is repeated up to three times,
after about 0.1, 0.4 and 1.2 seconds. An answer that read blocks carries a
`Server-Timing` header: how many reads the cache answered and how many went
to B2, how long both took together, and the slowest read from B2. It
names no file.

B2 does not accept conditional writes, so the one
write that must succeed only once, an import's claim on a generation
name, goes through a Durable Object (`CatalogClaims`) that serializes
the check and the write, and the claim is then copied to the bucket.

One D1 database holds what changes often and needs transactions:

- ratings (one row per patron token and edition) with running totals per
  edition, expression and work, updated in the same transaction;
- reviews, their moderation state, reports and takedowns, which must
  vanish at once;
- contribution intake: pending claims, corroboration counts, account
  weights and slashing. A vested claim moves to the bucket's deltas and is
  deleted from D1;
- the credit ledger: tiers, token issuance and, later, paid accounts.

A lookup answers from the bucket and adds ratings totals with one D1 query per
batch, cached for a few minutes; reviews have their own paged route. At
10 million ratings the database is about 1 to 2 GB, far under D1's 10 GB
limit, and its writes stay inside the included allowance.

Alternatives considered:

- **All of it in D1.** A full identifier index is about 80 to 100
  million rows across one or two databases near the 10 GB limit, and a
  full load writes about 100 million rows (about $100).
- **Nothing in D1.** Ratings, reviews and claims as bucket inbox files folded
  in every hour. Cheap, but a takedown or a changed rating would wait for
  the next fold, and counters need transactions.
- **SQLite files read over HTTP** (sqlite-wasm-http). Standard indexes,
  but three to five sequential requests per lookup, SQLite WASM on every
  node, and a library with few users.
- **A format of our own** (per-bucket files plus 65,536 hash-prefix
  files). Works, but is code to write and maintain that Parquet already
  provides.
- **A managed database** (Turso, Neon) or a VPS. About $40 to $60 a month
  at launch, or an operations burden, against a few dollars for the
  bucket.
- **R2 for the files.** Native bindings and conditional writes, and lower
  latency on a cache miss, but per-read charges that grow if caching
  holds less than planned (see above).

### Access: one batching Worker

Every read goes through the Worker; nothing in the bucket is served
directly. A request carries the catalog plugin's key and up to 50
lookups, so one Worker request answers a node's whole batch:

- The Worker checks the key and its tier, then counts the request
  against that key with Workers' rate-limiting binding, which can count
  by any key at no extra cost. Tiers set the allowance: a baseline for
  every install, more for contributors, and paid tiers later if the
  project sells access.
- A per-IP rate-limit rule (available on the free plan) and Cloudflare's
  DDoS protection stop floods before the Worker runs. Blocked requests
  are not billed, and requests never reach the bucket unless the Worker
  makes them.
- At 10,000 nodes doing about 200 lookups a day, that is about 1.2
  million Worker requests a month, inside what Workers Paid includes;
  100,000 nodes add about $0.60. Workers have no hard spending cap, so a
  usage alert watches the bill.

Alternatives considered:

- **Public files behind the CDN.** Free to serve, but there is no key,
  no quota and nothing to sell, and requests for files that do not exist
  reach the bucket and are billed.
- **WAF token authentication with a Snippet** (signed tokens checked
  before the cache). A flat $20 a month for the Pro plan, but Pro limits
  rates only by IP and cannot revoke a single token.
- **Vectorize** for embeddings. It counts every stored vector again each
  month as query usage, about $40 a month for one model at 10 million
  works, against cents for files.

### Sign-in

A plugin gets its token from `POST /catalog/v1/session`, the one POST route
that takes none. There is no account, no email and no CAPTCHA:

```json
{"v": 1, "key": "<Ed25519 public key>", "at": 1796800000, "nonce": 81234, "sig": "<signature>"}
```

- The plugin signs the text
  `bookclerk-catalog-session:v1:<route address>:<key>:<at>:<nonce>`. The
  address in it keeps one catalog from using a sign-in made for another.
- The SHA-256 of that text must start with 18 zero bits, about 260,000
  tries or a second of work in `workerd`. The work covers the time, so it
  cannot be done ahead and hoarded; the Worker accepts a time within five
  minutes of its own.
- The default answer is a `basic` token for an hour,
  `{"token", "tier", "expires_in"}`. Its key id is the SHA-256 of the
  public key. A malformed body answers 400, and a stale time, missing work
  or bad signature answers 403, each with an `error` naming which.
- A normal sign-in stores nothing. The same body sent again gets a token for the
  same key id and so shares its rate limit.

Clients using a dedicated API key can explicitly request a registered
capacity grant at sign-in. Only these clients trigger a D1 read by the
verified key id. All tiers share the same retrieval and ranking. The
per-key rate and isolate concurrency limits are listed in the
[operator guide](../../tools/catalog/README.md#api-search-capacity).
The manual [workload sample](../../tools/catalog/README.md#measure-production-workload-costs)
uses public fixtures and aggregate CPU counters for cost planning.
No catalog queries from users are collected for this purpose.

Reading needs no standing, so the plugin makes a new key pair for every
sign-in, which is when its token ends or the host has put the idle plugin
to sleep, and keeps neither key: the Worker cannot link one hour's reads to
the next hour's, and the library holds no secret for them. A second of
work is a brake on minting keys, not proof of a separate person. The
per-IP rule above stays the defence against a flood, and contributing
will need a lasting key registered with more work (see
[Contributions, trust and access](#contributions-trust-and-access)).

### Identifier index

Identifiers are normalized to one spelling before anything else touches
them: ISBN-10s become ISBN-13s and both check digits are verified, OCLC
numbers lose their `ocm`/`ocn`/`(OCoLC)` prefixes and leading zeros, LCCNs
follow the Library of Congress normalization, Open Library keys and
ASINs keep one case.

Those five schemes are shared by every source and fixed. Any other id
belongs to one source and is written as that source's **label** and its
value (`librivox:47`), so a plugin for a store the catalog has never seen
can use its ids without a change here:

- A label is 1 to 64 lowercase letters, digits, dashes and underscores,
  the first a letter or digit, so it never holds the colon. The shared schemes' names, `openlibrary`
  and `catalog` are reserved.
- LibriVox, Project Gutenberg, Goodreads, LibraryThing and Hardcover ids
  are numbers of at most 12 digits. Any other source's id is trimmed, printable,
  in composed form (NFC), at most 128 bytes, and compared exactly.
- An id names an edition or a work, and its row's code says which: 6 for
  an edition, 9 for a work (codes 1 to 5 are the shared schemes). One
  source may number both, so a reader matches the code as well as the
  key. LibraryThing gives all editions of a book one number, so its rows
  hold the id of the edition's work, and an edition with no work gets no
  such row.
- The label is part of the hashed key, so a row stores no label and new
  labels need no registry.

A label shows what a source calls itself, not who it is, so a source id
alone never merges two records.

The index key is the first 16 bytes of SHA-256 over `scheme:value`, or
`label:value` for a source's id. Rows (key, scheme code, catalog id) are
sorted by key and split into 4,096 files by the key's first 12 bits, in row groups of 1,500 rows. A file's footer
holds each row group's key range, so a reader:

1. fetches the footer once (about 6 KB for a full-size file) and caches
   it;
2. reads the one row group whose range covers the key (about 55 KB);
3. reads the record from the record file of the id's bucket.

Nodes send the first 20 bits of each key, never the key or the
identifier. The Worker answers with every row under that prefix (about 100) and the node keeps the one that matches, so the Worker learns a set
of about 100 identifiers, not which one a library holds.

One prefix hides a book; several prefixes about the same book would not,
because the Worker holds the links between them. The edition whose key is
in one bucket and whose work is in another is usually the only such
edition. So the `catalog` plugin follows two rules:

- It asks by one identifier of a book at a time, and by another only when
  the first is unknown. Later calls for the same book's plot or author
  repeat the lookup's requests instead of reading that one record alone.
- Before it reads the record behind a row, it cuts the answered rows of
  the same kind (identifiers of editions, or titles) into
  fixed runs of at least four, in key order, and reads the records, works
  and authors of the whole run. Every row of a run leads to the same
  requests, so repeated lookups do not narrow it down. Across one book's
  steps the Worker can tell the run, not the book in it. A bucket with
  fewer than four rows is read whole, so there the cover is smaller.
  When the Worker cuts an answer short, the run's later requests still go
  out before the call fails, so stopping early does not single out a book.

Placing many books at once (`editions`) sends all their prefixes
together, each with its whole run. If two of them were one book, that
request would show both of its runs. The host only asks this about the
entries of public lists, never about what a library holds.

Two cases stay weaker. A person whom no known book leads to is read alone,
by the id an earlier answer gave. And a book searched by its title because
it had no ISBN, then asked for by an ASIN the catalog does know, goes out
in two different runs that share only that book.

The rules hide a book from what one book's requests say. They do not hide
a pattern across books: a Worker that kept requests and compared them, by
key within an hour or by IP address for longer, could notice that two
runs share an author and infer both books. So the Worker keeps and logs
no requests, and that part is a promise about the service rather than a
property of the protocol.

### Name index

Titles, people and series are found by name through the same index and
the same lookup, so a name search needs no new route and the Worker never
sees the name:

- A name is normalized to one spelling: accents and case folded away,
  letters such as ß spelled out, `&` read as "and", every run of other
  characters made one space, and leading articles dropped ("The Hobbit"
  and "hobbit" are one name). Letters of every script are kept.
- Each name gets two keys: an exact key, SHA-256 over
  `name:<kind>:<normalized>`, and a phonetic key over
  `name:<kind>~:<phonetic>`. The phonetic form merges common spellings of
  one sound in each ASCII word (ph and f, c and k or s, silent initial
  letters), then drops later vowels and doubled letters, so "Sorceror"
  and "Sorcerer" share a key. Words with digits or other scripts keep
  their spelling.
- Kinds are `title`, `person` and `series`, stored as scheme codes 16, 18
  and 20 (one more for the phonetic key), above the identifier schemes.
- People and series get folds of their own before hashing. A person's
  life dates are dropped, `Last, First` becomes `First Last`, leading
  articles stay (a leading "A" or "L" is usually an initial, as in
  "A. A. Milne"), and runs of initials join, so "Tolkien, J. R. R., 1892-1973", "J.R.R. Tolkien" and
  "JRR Tolkien" are one name. A series loses the numbering after it
  ("Discworld ; 12", "Harry Potter #3") and a last word "series"; a list
  item that is only numbering ("v. 3") gets no key.
- A node hashes the name itself and sends the 20-bit prefixes of both
  keys. It ranks what comes back exact before phonetic, then checks the
  candidates against their records.
- A name key's rows hold work ids (titles and series) or person ids
  (people), so the scheme alone says what an id names. Title and series
  keys point at the edition's work, and the import keeps one row per name
  and work however many editions share it; an edition that names no work
  gets no name keys. A name
  key keeps at most 256 rows, so a title as common as "Poems" cannot put
  thousands of rows behind one lookup.

The import keys edition titles, with and without their subtitles, and up
to 8 series statements of each edition from the editions dump, and each
author's name and up to 8 alternate names (pen names, other spellings)
from the authors dump, pointing at the author's person id.

Prefix search for autocomplete cannot use hashed keys, so it gets a second
layout in the same bucket: Parquet files of (key, name, kind, catalog id)
sorted by key as UTF-8 bytes, 60,000 rows a file in row groups of 1,500,
under `names/<generation>/`. The `names` set's key is the normalized name;
the `sounds` set's key is its phonetic code, with the normalized name
beside it, and serves misspelled prefixes. The manifest lists each file's
path, first key and size, so the Worker picks the file a prefix falls in
without a request, reads its footer once, and reads only the row groups
whose key statistics can hold the prefix: one cached range read of about
70 KB per keystroke. On the sample the two sets take about 90 bytes a
name, 5 to 6 GB at full scale.

A node asks with `POST /catalog/v1/names` and a body such as
`{"prefix": "tolki", "kind": "person", "match": "sound", "limit": 20}`
(kind and match optional; at most 50 results), with the same token and
rate limit as lookups. The answer lists each match as its normalized name,
kind code and catalog id:

- A prefix that may be a person's is also read with its initials joined,
  as people's names are keyed ("J. R. R. Tolk" reads "jrr tolk"), and a
  last single letter is tried both as the next word and as one more
  initial. Each reading is searched and the matches merged.
- A prefix that may be a series' is also read with the series fold, so
  "Discworld series" finds "discworld"; the plain reading stays, so "39"
  still finds "39 clues".
- A sound match codes the words typed so far, but leaves off the end of
  the last word where a later letter could still change its code (c, s,
  t, p, d, g, h, as in "th" or "ce"), and also tries the last word as
  typed, since words with digits or other scripts keep their spelling
  ("apol" may grow into "apollo13"); with less than two settled letters
  of a single word it matches the spelling instead.
- One request reads at most four row groups (about 280 KB), so a broad
  prefix with a rare kind returns what those groups hold rather than
  reading a large part of a set. These requests carry the typed
  text, so unlike hashed lookups the Worker sees them; they are not logged.

The import builds the files from name runs: each decoding step writes one
run per set (and one of records, see [Records](#records)) beside its
index run, sorted by key, with the name forms of
every name key it emitted. After the index phases, merge steps merge each
set's runs (16 and at most 32 MB at a time) and write each merged run's
sparse index (every 256th key and its byte offset). A plan step per set
reads only the sparse indexes, picks keys that split the set into 128
parts of about equal size, and writes each part's byte range in each
merged run. Each partition step then streams its ranges through a merge
and writes its part's files as they fill. A part normally fits in 32 MB
and each range is read whole; a key shared by very many names cannot be
split between parts, so a larger part is read in pieces of those 32 MB
shared among its ranges, and files close at 60,000 rows or 16 MB of
names, so no part needs more memory than a typical one. Steps with no
names for a set (an import without the authors dump) open no merge
group. On the full dumps this adds about 30,000 bucket requests and 500
steps.

D1, FST dictionaries, trigram indexes and static site search were
considered and rejected: D1 would cost $7.50 to $20 a month plus about
$130 per full load for the names alone, an FST must sit whole in memory
(2 to 3 GB), and common trigrams sit in about a quarter of all names.

### Records

The data behind each id sits in record files that share the autocomplete
files' layout: one sorted set whose key is the id as 32 hex digits, whose
name column holds the record as JSON, and whose kind is the record's kind
(edition, work, person, a work's link to one of its editions, a work's or
edition's description, or a link between look-alike works). A work
lists its editions through link entries because imported editions keep
ids of their own, outside their work's bucket.

An entry is one source's statement about one record, and its kind names
the source (`RECORD_SOURCES` in `records.ts`): the kinds above are Open
Library's; Wikidata's facts about a work, an edition and a person, a
series, a series' link to one of its works and the format of a work's
edition are Wikidata's, and so are the links between a translated work and
its original (37 and 38); a work's or edition's plot and a person's bio are
Wikipedia's; a recording, its chapters, a work's links to its recordings
and a person only LibriVox names (31 to 35) are
[LibriVox's](#librivox-import), and a podcast and its description (39 and
40) are [Podcast Index's](#podcast-index-import), with 41 to 43 kept for
episodes. What libraries' stores say about an edition,
and a work's link to such an edition (23 and 22), are
[contributed](#edition-claims), and 24 is kept for vested claims about a
person. Four more codes (26 to 29) are kept for what audio fingerprints show
about recordings: two editions holding the same recording, the map of
positions between them, a segment that recurs across recordings, and a
partial overlap, which is kept apart so it never counts as merge
evidence. No record kind reuses a name kind's code. Each source's import writes and replaces only its own
kinds, in files of its own, so a new Open Library dump or a new Wikidata
pass never rewrites what another source said, and a statement keeps its
source's terms. A record a reader sees is those statements joined on the
catalog id.

- One pure function, `resolveRecord`, folds a record's statements into
  single values, so the order sources were imported in cannot change the
  result and every reader (the Worker's answers, the embedding texts, a
  node) agrees. What libraries contribute about an edition leads, once it has
  [vested](#edition-claims): two of them agree on it, and it is kept up
  between dumps. Of the imports, Wikidata leads for what it curates per book: genres, series and their
  order, the first publication date, and an edition's format. Open
  Library's subjects follow Wikidata's genres, and its series statements
  and dates are used where Wikidata has none. Each resolved value names
  its source, and the answer still carries every source's statement
  (`data`, `wikidata`, `contributed`, `plot`), so a node's own claim resolver can rank
  them its own way.
- A work's audio editions are listed twice: as links like every edition,
  and as entries of their own under the work with the edition's
  identifiers (kind 30, at most 16 a work), returned as the work's
  `audio`. A node that knows a print edition learns which recordings the
  book has from the work's record alone. Reading each linked edition to
  find the audio ones would take a request or more for every book, and
  the runs of cover multiply that. Only audio editions carry the entry,
  so it adds next to nothing to the files. Wikidata's format corrects the
  list as it corrects an edition's own: its import files the format of
  each edition it describes under the work too (kind 36), an edition it
  calls print or ebook leaves `audio`, and one only it calls audio joins.
  A format two libraries agree on decides over both.
  LibriVox's recordings of the work (kind 33) follow them, and the whole
  list is cut to 16.
- A series is a record of its own (`{"name", "qid"}`), under an id
  derived from its Wikidata id (`wd:Q…`) as imported records derive theirs
  from Open Library keys. It lists its works through link entries, capped
  like a work's editions, and a work's Wikidata facts name each series'
  catalog id.

- An edition record holds its title and subtitle, publishers, date,
  print, ebook or audio, pages, its work's and authors' catalog ids,
  series statements as written and split into series name and place
  (`inSeries`: `Sun eater -- Book one` is `Sun eater`, place `1`),
  languages, cover ids and identifiers, and for a translation the
  languages it was translated from (`translatedFrom`, Open Library's
  `translated_from`). A work record holds its title,
  authors and subjects (from the works dump, which is optional), a
  person record its name and other names.
- A work's or edition's description is an entry of its own under the
  same key, `{"text", "source"}`, kept apart from the record so
  descriptions can follow their own terms and the description rules
  (see [Data and licensing](#data-and-licensing)). Open Library's
  descriptions (often a library catalog's copy of the publisher's blurb)
  are the first source; a description is kept whole, up to 8,000
  characters, or not at all. The records route returns it as the
  answer's `description`.
- Open Library sometimes splits one book across several works. Work
  identity comes from strong identifiers, never from titles, so these
  are not merged on their title. Works with the same authors and the same
  normalized title meet under one key in the import, and in a group of
  two to four each work's answer lists the others as `maybeSame`. A
  shared identifier or a node's contribution (a store item that names
  both works' ISBNs) confirms a merge later. A larger group (an author's
  many works titled "Poems") is left alone.
- Texts are cut to 500 characters and lists to 16 items (32
  identifiers). The whole JSON must also fit in 32 KB; a record whose text
  escapes or encodes longer has its lists halved until it does.
- A link entry's name is `~`, which sorts after any JSON object, so a
  work's record comes before its links. The import keeps at most 64 links
  per work, so a work with thousands of editions cannot crowd the rest of
  its prefix out of a bounded read.
- A node reads records with `POST /catalog/v1/records` and a lookup body
  whose prefixes are the first 20 bits of catalog ids. The Worker answers
  with every record under each prefix, links folded into their works'
  `editions` (and descriptions and look-alike links into theirs), so like a lookup it learns a hundred or so records a node
  may want, not which one. It reads the same prefix from Wikidata's
  record files when that import has published any, joins their entries
  onto the records (`wikidata`, `plot`, a series' `works`) and adds
  `resolved`. LibriVox's and the contributed record files are read the
  same way. The answer's
  `sources` names the Wikidata, LibriVox and contributed sets read, and a
  record whose `data` is not Open Library's names its `source`.
  Works and editions with genre or series statements also have
  `display.genres` and `display.series`. Each series has a `name` and
  optionally a `place`. The original statements, their sources and the
  labels used for search stay intact.
  Each prefix reads at most two row groups of each source's files, a
  budget of its own, so its answer does not depend on the other prefixes
  in the batch. The answer's `truncated` lists any prefix whose read
  stopped at that budget with records possibly left unread.
- Record files use row groups of 250 rows (about 37 KB) and keep only
  the first 64 bytes of each text column in their footers (a max rounded
  up), so a footer carries the whole id keys but not the JSON.

JSON in one column is larger than typed columns: about 280 bytes an
edition with its link (about 12 GB for the full editions dump, a few
cents a month), against about 115 for typed columns. In return the
records reuse the autocomplete files' writer, merge and reader.

### Vectors

Embeddings of works are computed outside Cloudflare (bulk runs on a
maintainer's GPU) and uploaded as Parquet files, one set per model, laid
out like the record files: sorted by work id as 32 hex digits, row groups
of 256 rows, each row the key, the vector quantized to int8 (one byte a
dimension) and a 32-bit scale that turns the bytes back into floats.

- `scripts/export-texts.ts` writes each work's text in id order from a
  generation's record files joined with the other sources' record files
  (Wikidata's). The text is built as a library builds the text of its own
  works (`embed_text` in `bookclerk-discover`, which `embedText` in
  `work-texts.ts` must equal and whose test cases it replays): the title,
  a genre line (the first eight resolved genres, Wikidata's before Open
  Library's subjects), and the description in pieces of up to 1,600
  characters, with the genre line again as the book's kind; authors and
  series stand in only when a work has neither genres nor a description.
  A work with no description takes its Wikipedia plot in that place. The
  vectors are computed with the model nodes run (`bookclerk-a8m-1`, see
  [Bookclerk's own embedding model](own-embedding-model.md)) from
  these texts, so a catalog vector sits where a library's own vector of
  the same book would and a library can use it instead of computing one.
  The embedding job embeds each piece and the genre line, combines them
  as `KindPlan` does and writes `{"id", "vector"}` lines in the
  same order, and `scripts/pack-vectors.ts` packs them into files of up
  to 60,000 rows and prints the model's manifest entry.
- The vector set has its own manifest, `vectors/manifest.json` (each
  model's dimensions, `text_format`, `revision` and files), because work ids are stable: a
  re-import does not invalidate vectors, so they are packed on their own
  schedule rather than with each import generation.
- A node reads vectors with `POST /catalog/v1/vectors`, naming one model
  and up to eight 20-bit work id prefixes. The answer holds every vector
  under each prefix (the work's id, the bytes in base64 and the scale),
  so as with records the Worker learns a bucket of works, not which one.
  Each prefix reads at most two row groups of its own; `truncated` lists
  any prefix cut short.
- The answer also gives the model's `text_format` and `revision`, each
  null when the manifest does not state it. A library may use a vector
  when the model's id and the text format are its own: an id names one
  vector space for good, and `EMBED_TEXT_FORMAT` says how the text was put
  together. The revision says which build of the model made the vectors. It
  is not compared with the library's own, which also changes with the
  languages the library has loaded.
- A bge-m3 vector is 1,024 bytes, so about 30 million works take about
  31 GB, around $0.15 a month in B2 beyond its free 10 GB; the node models (bekko, Harrier)
  are smaller.

Records do not hold a row number into a vector file, as first planned:
the prefix layout needs no join between the import and the embedding
run, and a node fetches vectors for many works in one request. Search by
meaning uses files of its own in the same bucket ([Search](#search)) rather
than a hosted vector database.

### MCP

The same files answer agents through MCP at `POST /catalog/mcp`, on the
stateless Streamable HTTP transport of MCP revision 2026-07-28: one
JSON-RPC request per POST, a plain JSON reply, no session, no stream and
no initialize handshake. It serves `server/discover`, `tools/list` and
`tools/call` with five read-only tools:

- `lookup_identifier`: the editions an ISBN, OCLC number, LCCN, Open
  Library id or ASIN belongs to, with their records.
- `search_names`: titles, people and series whose name starts with some
  text, by spelling or by sound (the autocomplete files).
- `search_books`: works that fit a theme in any words ([Search](#search)).
- `get_records`: records for up to 20 catalog ids.
- `identify_audio`: the audiobook files a clip of audio is from
  ([Matching](#matching)). The agent sends the clip's Chromaprint hashes
  as `fpcalc -raw -json` prints them, 60 to 600 of them (8 to 74
  seconds), and gets each match's edition identifiers, which file of the
  edition it is, how far into the file the clip starts and how closely it
  agrees.

Both record tools read whole 20-bit prefixes under the REST route's read
budget and list under `incomplete` the ids whose prefix the budget cut
short, so an agent can tell a missing record from one never read.

The endpoint takes the same bearer tokens and rate limits as the REST
routes, checks the `Mcp-Method`, `Mcp-Name` and `MCP-Protocol-Version`
headers against the body, and refuses any request with an `Origin`
header, so a web page cannot drive it with a visitor's token. Unlike the
REST routes, an agent sends the identifier, text or fingerprint itself, so the Worker
sees it; it is used for the one request and never logged or stored. A
node keeps using the k-anonymous REST routes.

### Reads by our own Workers

Another of the project's Workers does not go through the public routes.
It binds the catalog Worker as a service and names the `CatalogBooks`
entrypoint (`book-reads.ts`). No address leads there, so it takes no token.
The [Discord bot](discord-bot.md) is the first caller. It answers books the
way a person names them, in four methods:

- `suggest(text, limit)`: works whose title starts with the typed text, with
  their authors. Works that read the same are offered once. If the authors
  take more than 100 ms to read or that optional lookup fails, the title
  index still supplies choices. This leaves more time for a cold title lookup.
  The bot caps the complete autocomplete operation at 1.8 seconds.
- `find(text)`: the books a pasted ISBN, ASIN or catalog id names.
- `search(text, limit)`: up to 50 works matching a title, author, series or theme
  ([Search](#search)), title and authors each, with a score.
- `books(ids, list)`: up to 25 works by id. The optional `list` flag lets a
  ranked list skip author reads when it already has the credits.

A book carries its title, authors, description, genres, series, first
publication date, whether an audio edition is known, and an ASIN and an ISBN
of one when it is: of the same edition where one has both. An audio edition's
language is not kept, so they can name a translation. For display, `books`
checks a sample of confirmed editions for the cover ID, recording length,
narrators, imprint and separate identifiers by format. It takes one
edition per work per round, up to 12 per work and 30 in one call. A
ranked list has at most 25 works, so the first edition of each can
start as the work arrives. The batch reuses those reads and issues
the rest in rounds. Closing the work list prevents further launches
from late records. A slow optional read leaves the facts already
collected available to the caller. For a recommendation with at least
11 seconds left, the bot can request a seven-second edition window
instead of 3.2 seconds. The work phase still has three seconds and
both phases finish as soon as their reads complete.
The work's own series and description take precedence. To fill gaps,
prefer editions matching its title and original language, using the
languages of matching untranslated editions when the original language
is unknown. A conflicting translation can establish a format without
supplying its cover, series number or store identifiers. A publisher subtitle
can fill in a position when it names the series and number together.
Only a matching series name fills a position missing on a work. An
unrelated publisher collection keeps its own number. Audio
imprints omit placeholder page counts. With no typed editions, a confirmed
ISBN can accompany the imprint in `unspecified` for a manual search. It
stays separate from the identifiers of recordings. A missing work
yields an empty list. The caller can also receive `not_loaded` or `invalid`.

`books` and `find` include the same `display` fields as the records route.
`books` derives them after filling gaps from confirmed editions. Series
labels lose edition markers and a redundant trailing “Series”. Equivalent
spellings share the most common spelling, keeping the first on a tie.
“Red Rising Saga” and “Red Rising Trilogy” share one line when their
positions agree. This grouping never moves a number between series.

Genre labels come from the [library vocabulary](genre-vocabulary.md).
The Worker recognizes exact aliases, combined categories, names that
need context (“Epic” under “Fantasy”) and explicitly listed Thema codes.
It keeps the most specific matching labels once, leaving unmatched subjects
in the raw fields. The library handles fuzzy matches, the full EDItEUR
tables and local overrides. After editing `vocabulary.toml`, run
`UPDATE_BOOK_LABELS=1 npm test -- genre-data.test.ts` in `tools/catalog`
to refresh the display table. The same test checks it in CI.

The same binding exposes `searchPodcasts(text, kind, limit)` for one
collection at a time and `podcast(show, episode, after)` for the public
show, episode or page of episodes. The first three hits can include
previews. Read each distinct show once, allowing up to 1.5 seconds
within the search deadline. A missing preview leaves the hit in place.
Optional display metadata is pinned to the same paired release. A show
may include an HTTPS image from a known host and static path, with
query and fragment removed. These calls never return a feed credential,
transcript or raw enclosure.

It reads each record by its whole id: its callers are our own, so there is
nothing to hide from the Worker, and other records under the same prefix do
not use up the read's budget. A read that still stops short is an exception,
never a missing book.

The entrypoint counts against no rate limit, which keeps one busy bot from
sharing a single token's allowance among all its users. The caller limits
its own users instead, and bounds what it costs the catalog in a day. As
with MCP, the Worker sees the typed text; it is used for the one call and
never logged or stored.

### Search words to a vector

Search by meaning compares the vector of the words someone typed with the
works' vectors, so the words must go through the model that made those. A
library does that in its `embedder` plugin. For callers without a library,
such as the Discord bot in a book club's server, a Worker of its own does it:
`bookclerk-search-words` (`tools/search-words`), reached only through a
service binding to its `SearchWords` entrypoint.

- It runs the plugin's own code. `bookclerk-text-model` (tokenizer, graph and
  scaling) is compiled to Wasm by `bookclerk-search-words`, so both sides give
  the same vector. An answer names the model and revision, and a caller
  compares it only with vectors of that revision.
- The model stays out of the Worker's bundle, in a private R2 bucket under
  the digest of its `model.json`, which the Worker pins. A new model is an
  upload and a changed setting. An isolate loads the tokenizer and the graph
  (19 MB) on its first call and reads the 101 MB token table 4 KB at a time,
  only where the words need it. Every file and block is checked against its
  SHA-256.
- Measured in the local Workers runtime with bookclerk-a8m-1: 10 to 25 ms for
  a phrase, about 0.3 s for an isolate's first call and for the longest search
  it takes (1,600 characters). Nothing has run on Cloudflare yet.
- It is apart from the catalog Worker because of its memory: about 60 of the
  128 MB an isolate gets.
- The words are used for the one call and never logged or stored.

The same Worker has a second entrypoint, `TextVectors`, for the texts of books
and episodes that changed. It takes up to 64 texts a call and makes each vector
as a library makes its own (`KindPlan`: the pieces averaged, then the genre
line added). Search words and texts to be found get the prefix the model was
trained with for each.

We did not use a hosted embedding service: the vector must come from the
same model and revision as the works' vectors, and the words would leave our
own Workers.

### Search

The authenticated `POST /catalog/v1/search` route, MCP's `search_books`
and `CatalogBooks.search` share one planner (`unified-search.ts`). The
REST body holds `text`, an optional `limit` from 1 to 50, and optional
public metadata `fields`. Keep the private prefix lookup separate. A
library keeps searching its own texts, audio and transcripts locally.

```json
{
  "text": "political intrigue on another planet",
  "fields": { "language": "English", "media": "audio", "genre": "science fiction" },
  "limit": 20
}
```

Only the private `CatalogBooks.search` binding accepts an optional
third argument `{ recommend: true }`. For a few complete requests, such
as `cult classic sci-fi`, the planner uses a short description of the
story for semantic retrieval. Other text, field syntax, quotes and
exclusions pass through. The ordinary search, REST and MCP contracts
do not expose this switch. The binding receives no Discord identity.

**Interpretation** follows [library search](../internals/library-search.md).
A reader can ask for `author:herbert`, `narrator:"Michael Kramer"`,
`series:"Wheel of Time" position:1`, `"small gods"`, `tolkien OR herbert`
or `fantasy -abridged`. The catalog also accepts public fields such as
`translator:`, `award:`, `plot:` and `year:`. Only free text is sent
to the embedding model. Alternatives, identifiers and field-only queries
need no vector. For pasted descriptions over 32 words, the two parsers
reserve space for explicit fields and exclusions before selecting free
words. Even a trailing `-author:herbert` applies to every semantic hit.
Ordinary quotations in the description remain prose.

Tantivy, the library store and Tokio sit behind the library matcher. The
catalog Worker bundles TypeScript without a separate Wasm compilation.
Both implementations replay the same queries and expected books from
`tools/catalog/corpus/book_query/shared.tsv`. This checks their common
behavior while each uses its own index and retrieval budget.

**Hard constraints** apply after candidate retrieval, including to
meaning-only matches. A public work projection provides the title,
aliases and confirmed edition facts for verification. Phrases stay inside
one value. Required edition facts must hold on the same edition, together
with any work-wide facts. Exclusions check all editions. An exceptionally
large work keeps a bounded prefix of complete editions and cannot prove a
negative condition. A missing or corrupt required projection fails closed.
For exhaustive, cursor-based lookups across individual record types use
the [field endpoint](../../tools/catalog/README.md#public-metadata-filters).

When an exact structured filter requires a missing posting, the base
directory can prove an empty answer before ranking. A release with changes
skips this optimization. Otherwise the field and ranked lookups share six
storage slots. The query can combine consecutive posting blocks needed by
the same intersection and group adjacent evidence for the last check.
Each slice retains its original bounds and identity checks. These choices
change how we read the existing files without changing the ranking.

**Ranking** prioritizes exact identifiers and whole titles. Author, series,
narrator and alternate-title matches add decreasing weight. Names can match
by a stem, prefix or a likely typing error. A strong name match gets 60%
of the score and the hybrid ranking supplies the rest. On descriptive
queries the hybrid score leads and names contribute a smaller bonus.
A work can also be found by metadata alone when its vector is missing.

**The hybrid score** combines words and meaning.

- Words: what the search's words count for in the work's title, authors,
  series, genres and description, as a share of the most any text could
  reach. New builds use BM25F to give the title, author and series extra
  weight. A word more than a tenth of the works hold is left out, and
  only the 32 rarest words count. When a vector is unavailable, an
  exact author match among the leading candidates takes precedence over
  incidental mentions even in older builds.
- Meaning: how many standard deviations the work's vector is closer to the
  search's than an unrelated work's, where 8 is full marks and under 1
  counts as nothing. The mean and the deviation come from a fixed random
  sample of 1,024 vectors, since a search never sees all of them.
- Up to three distinct books with matching names lead the list. Their
  postings share the four MiB allowance with ordinary terms. Exact
  matches reserve space first. The builder counts how often
  editions carry each title and series, including translated titles. It
  indexes titles with common forms of the first two authors' names and
  drops isolated aliases on works with many editions. A series counts
  half as much as a title with the same number of editions. Older sets
  without name postings still answer by words and meaning.

Copies of one book (same title and first author) are answered once. A row may
cut a long title, so it also holds a hash of the whole one to compare.

**The files** are a set of their own under `search/<generation>/`, with
`search/manifest.json` naming the live one. When the deploy pins
`BOOK_SEARCH` to a manifest SHA-256, the Worker reads both paths under
`book-search/v1/<digest>/`, checks the manifest digest, and keeps that
generation's centers and cached ranges separate. A missing or invalid
pinned release fails closed.

| File | Holds |
| --- | --- |
| `works.bin` | A fixed-size row a work: id, int8 vector, title, authors, and a hash of the whole title and first author. Rows are grouped into clusters of about 512 works near in meaning |
| `centers.bin` | Where each cluster starts, its center, and the sample. About 2 MB, kept in memory |
| `terms.bin` | A hash table of 4 KB pages from a word's stem to its posting list |
| `postings.bin` | For each stem, the works that hold it and how much each counts, one byte a weight |

- A search reads the clusters nearest its vector until they hold 8,192
  works, one page and one list for each word, and the rows of the 32 works
  with the best words outside those clusters. At 2 million works that is
  about 55 reads and 6 MB, each range cached at the edge as one answer.
- A row carries the title and authors, so a list of results needs no record
  reads.
- `scripts/export-texts.ts --search` writes the works' fields next to their
  embedding texts, and `scripts/build-search.ts` builds the set from those
  and the embedding job's vectors, outside Cloudflare like the vectors.
- A set names its model's revision. When the search's vector comes from
  another revision, fails or misses its deadline, the words alone decide
  and the answer says `"meaning": false`. The single-set deadline is
  1.5 seconds. Routed book search allows 2.5 seconds because concurrent
  calls sometimes need a cold model isolate even with every range cached.
  The extra second can delay the lexical fallback when the service stalls.
- Words are cut to English stems whatever the language. The public work
  projection also indexes overlapping pairs in unspaced text, including
  Chinese and Japanese.

**Measured** on 22,402 Open Library works with 40 themes and
bookclerk-a8m-1, leaving the subjects out of the text and counting a result
as right when its subjects name the theme. Of the first ten results 60% were
right by words alone, 74% by meaning alone and 72% by both; the last two are
too close for 40 themes to tell apart, and words also find what someone
quotes exactly. With bekko-a8m, the model before it, it was 65% by meaning
and 68% by both. Reading only the nearest 128 works by meaning (0.6% of them,
more than the 0.4% that 8,192 are of 2 million) still gave 69%. With made-up files the size of 2 million works a search took about
30 ms of computing, and 0.9 s when every read waited 80 ms and six ran at a
time. Nothing has run on Cloudflare or on the whole catalog yet.

We did not use a hosted search or vector database: it would hold a second
copy of the catalog at a monthly price, where these files cost cents. How
many people rated a book (Open Library publishes the counts) could break
ties later.

**Sharded book search** extends the same ranking path to works with
only titles, credits or other limited metadata. A deploy can select
`SEARCH_ROUTING`, a manifest digest and byte count under
`search/routed/v1/`. The Worker verifies the selection before any
directory reads. The manifest and coarse centers can remain in the
isolate. Shared range cache keys contain only immutable object ids
and byte windows. Search text, users and responses stay out of them.

- Stable work id partitions hold up to 65,536 rows each. The global
  word directory resolves a stem or title to ordered shard-local
  postings. Each search shares 4 MiB of postings across all layers.
  It accumulates scores one physical shard at a time.
- Short titles can score very highly for repeated words even when
  a synopsis matches more clues. For a query of at least five distinct
  stems without a matching indexed title, credit each matching stem
  with three quarters of its inverse-frequency weight for presence
  and use the stored BM25 weight for the remaining quarter. This
  uses the same postings and candidate budget. Indexed title, series
  and title-with-author hits keep the original ranking.
- A coarse centroid directory chooses up to 16 groups of fine centers
  across the generation. Their addresses point to work clusters.
  At most 2 MiB of fine centers and 8,192 candidate rows in 24 clusters
  enter semantic ranking. For pages of up to ten books, a matching
  indexed name and ordinary postings for at least half the distinct
  stems reduce this to two groups and two clusters. The decision uses
  the term directory while the posting bodies load. Searches without
  ordinary postings and generations with removals or replacements
  keep the full budget. Lexical hits outside the clusters share the same
  reranker. Six reads can run together, within a request ceiling
  of 24 MiB and 900 ranges.
- The offline builder reads public, vested records and reuses signed
  int8 vectors. Private dependency links track affected works, people,
  series and editions, including previous ownership. Direct edition
  links survive the absence of a work even during compaction. A restored
  work can use an edition only after checking its current owner. Replacements
  and removals mask older rows in both retrieval paths. New or changed
  embedding texts can be queued while the works answer by words.
  For the edition claim fold, the builder identifies changed public
  ids from successive record shards and emits the matching work and
  edition metadata updates, including resolved credits and linked
  series. An unlinked edition still advances the source checkpoint
  under a new pin, so a later withdrawal produces a deletion without
  consuming a work overlay. Unchanged rows in rewritten shards are
  skipped. These builds have no access to unvested intake statements.
- A base plus at most two small overlays share one manifest. The next
  compaction walks the current snapshot and reuses completed shards
  by input digest. Publication verifies each content object before the
  manifest. A deploy selects one verified pin atomically. The previous
  pin remains a rollback option. See the
  [build and replay instructions](../../tools/catalog/README.md#building-and-selecting-sharded-book-search).

### Keeping the catalog current

The catalog must stay current whether or not libraries contribute, for a
few dollars a month. The first generation is built on a workstation; after
that everything runs on Cloudflare on a schedule. Each source has two kinds
of run:

- **Small runs** look for what is new, skip every record that has not
  changed, and publish the rest as a layer over the published files.
- **Full runs**, every few months, read the whole dump, build new files
  without the layer and delete the old ones.

| Source | Small runs | Full runs |
| --- | --- | --- |
| Open Library | When a monthly dump appears | About every three months |
| Wikidata | None: a day's changes are about 3 GB compressed, nearly all of it about other things than books | Every four months, and the join again after each Open Library run ([Joining Wikidata again](#joining-wikidata-again)) |
| LibriVox | None: its whole feed is small | Weekly, joined to the live files ([LibriVox import](#librivox-import)) |
| Podcasts | Hourly, from the shows' own feeds ([Feed checks](#feed-checks)) | Weekly, when Podcast Index publishes its export ([The weekly run](#the-weekly-run)) |

Only a work whose text changed is embedded again. That runs in a Worker,
with the model compiled to Wasm. The model takes 9 ms for a title
or a genre line and about 160 ms for a description (measured in Node on one
core), and about one work in twenty has a description. So 2 million changed
texts a month would take about $1 of Workers CPU time (estimated; nothing has
run on Cloudflare). Embedding all 42 million works, which a new model needs,
stays a job for a GPU.

> [!NOTE]
> All of these runs are built. The embedding of what Open Library changed
> waits for the model's Worker to be deployed and bound.

#### Embedding changes

After an import of Open Library's changes, a Workflow
(`embed-workflow.ts`, `embed-changes.ts`) makes vectors for the works whose
text changed. The daily cron starts it when `SCHEDULED_IMPORTS` names
`vectors` and the live changes have no vectors yet.

1. It goes through the changed records in 256 ranges of ids, one step each,
   and joins the other sources' statements to them as the records route does.
2. It builds each changed work's text and hashes it. A work whose text hashes
   to what its last vector was made from is skipped.
3. The rest go to the model's Worker (`TextVectors`,
   [Search words to a vector](#search-words-to-a-vector)), 64 texts a call.
4. The new vectors, and those kept from the run before, become one file a
   range. The manifest names them as the model's `changes`, in place of the
   run's before. The files of the first bulk run are not touched. Each run
   writes a folder of its own, since readers cache a file by its path.

A reader takes a work's vector from the changes when it is there. A vector
file of changes has one more column than the others: the text's hash.

- The first run after a base embeds every work in the changes, since the bulk
  run's files hold no hashes. At most 3.2% of the works changed in a month we
  measured, about 1.3 million.
- Works with neither genres nor a description are skipped. Their text would be
  a title and authors' names, and finding the names costs more than the
  vector is worth. Such a work keeps the bulk run's
  vector, if it has one. One that lost its description after a later run is
  embedded again without it.
- A new base replaces the changes. So while `vectors` is on, the dump that
  would become the new base is first imported as changes. The new base is
  built from the same dump once those have their vectors.
- A work only Wikidata, LibriVox or a contribution changed keeps its vector
  until Open Library changes it too.
- The files of [Search](#search) still hold the bulk run's vectors. They are
  built from its output and are not updated here.

#### Turning scheduled imports on

The Worker's variable `SCHEDULED_IMPORTS` names the sources whose schedule
may start an import, separated by commas (`import-switch.ts`). It is empty
in `wrangler.toml`, so a deploy starts none; a cron that fires for a source
not named only logs that it did not start. A name that is no source is an
error in the Worker's log rather than an import left off unnoticed. The
deploy sets it from the Actions variable `CATALOG_SCHEDULED_IMPORTS`, so
turning a source on or off is a changed variable and a run of
`catalog-deploy.yml`, not a commit. It does not stop a run already going.
`podcast-transcripts` is a part of `podcast-feeds` and does nothing without
it. A [pinned podcast release](#pinning-podcast-search-to-its-source)
overrides all three podcast switches.

#### Cleanup

Every generation writes a folder of its own, and publishing one only
changes a manifest. The folder it replaces, or that a failed import left,
stays in the bucket and is paid for. A daily job (`cleanup.ts`) finds these
folders:

1. It lists the folders of `index/`, `names/`, `records/`, `import/`,
   `wikidata/`, `entities/`, `librivox/`, `search/` and `vectors/`, and reads
   the manifest that says which generation of each is in use. A set whose
   manifest is missing or malformed is left alone.
2. It notes in `maintenance/cleanup.json` since when each folder no
   manifest names has been unused. B2 listings, as the Worker reads them,
   give no dates.
3. Once a folder has been unused for 30 days it may be deleted. That leaves
   time to go back to the generation before, and is longer than any import
   or upload takes. The manifest is read again before every 200 files, and
   a run deletes at most 2,000.

By default the job only logs what it finds. It deletes once the Actions
variable `CATALOG_CLEANUP` is `delete`.

What libraries contribute is outside the job: `inbox/`, `fingerprints/`,
`postings/` and `contributed/` hold files their own folds merge and delete.
Open Library's replaced generations
of changes are deleted by its import, two weeks after they were replaced;
the job leaves them alone for as long as the manifest lists them.

### Open Library import

A monthly Workflow imports the dumps. One step cannot decode a whole dump
within its CPU limit, and the runtime's `DecompressionStream` cannot stop
and resume, so the import uses its own resumable gzip decoder
(`inflate.ts`). It decodes a byte range at a time and stops only at DEFLATE
block boundaries, returning a checkpoint (the next block's bit offset, the
last 32 KiB of output, the running CRC-32 and size) that the next step
resumes from.

Dump lines go through a sans-IO parser (`ol-dump.ts`) that keeps only
the fields the catalog uses, caps every string at 2,000 characters and
every list at 64 items, validates every key and identifier, and maps
Open Library's free-text `physical_format` to print, ebook or audio. Print
editions are kept in full.

Measured on a 40 MB slice of a real editions dump (184,569 editions):

| Step        | Result                                                                                                                  |
| ----------- | ----------------------------------------------------------------------------------------------------------------------- |
| Decoding    | about 70 MB of text a second                                                                                            |
| Identifiers | 2.26 per edition                                                                                                        |
| Index size  | 36.9 bytes a row (about 4.8 GB for the full dump's identifiers)                                                         |
| Title keys  | 2.8 rows an edition on the sample, against 2.3 identifier rows; the index roughly doubles before titles fold into works |
| Series keys | 16% of editions carry a series; 0.39 rows an edition after folding into works                                           |
| Records     | about 280 bytes an edition with its work link, as JSON (about 12 GB); about 115 with typed columns                      |
| Index write | 2 s per 416,000 rows with hyparquet-writer                                                                              |
| Lookup      | 55 KB read after the footer, about 5 ms to decode                                                                       |

DuckDB writes the same files about twelve times faster, but needs a job
outside Workers; the Workflow writes them itself.

The Workflow (`import-workflow.ts`, steps in `ol-import.ts`) is started
by the schedule (see [Open Library updates](#open-library-updates)) or by
hand, with a generation name, the URL of one dated editions dump and,
optionally, the authors and works dumps of the same date; never a
`latest` link, so every range it reads comes from the same file. The
authors and then the works dump are decoded after the editions dump,
their steps numbered on from theirs, and their runs merge with the
editions' runs. It runs in these phases:

1. **Decode.** Each step fetches 8 MB of the gzip dump from the previous
   step's checkpoint, decodes about 16 MB of text, parses the lines, and
   writes the index rows as one sorted run (33-byte rows) and its state
   (the checkpoint and the unfinished last line) under
   `import/<generation>/`. A retried step reads the same state and writes
   the same objects. The editions dump takes about 3,500 steps, within
   the Workflow limit of 10,000. Data after the gzip trailer is refused,
   so a dump with a second gzip member cannot be half imported.
2. **Merge.** Each step merges up to 16 runs into one, and at most 32 MB
   of them. The runs are already sorted, so a k-way merge holds only its
   inputs and its output, well inside a Worker's 128 MB. The next phase
   then reads a few hundred objects per partition rather than 3,500.
3. **Partition.** Each of 256 steps reads its slice (the keys' first 8
   bits) of every merged run, merges the sorted slices the same way, caps
   very common name keys, and writes its 16 index files under
   `index/<generation>/`.
4. **Names and records.** The name and record runs become the
   autocomplete and record files (see [Name index](#name-index) and
   [Records](#records)). Before the records, the works keyed by authors
   and normalized title are merged and split into 16 parts; each part's
   step writes the `maybeSame` links for the look-alike works it finds
   as record runs of at most 20,000 links (so a step's memory stays a few
   tens of MB), which the records' merge then reads with the decoding
   steps' runs.
5. **Publish.** The manifest is rewritten to name the new generation and
   list its files, then the scratch objects are deleted, and with them the
   files of generations replaced two weeks ago or more.

The first generation is built on a workstation instead, to seed the
bucket: `scripts/import-local.ts` runs the same steps over downloaded
dumps and a folder laid out like the bucket, whose files are then
uploaded, the manifest last.

A first step claims the generation for its Workflow instance through
the `CatalogClaims` Durable Object, which records a claim only if none
exists (`claims/<generation>.json`, kept after the import, with a copy in
the bucket), so two imports started with the same name cannot
both build it. Before claiming, on every attempt, it refuses a generation
that is live or already has index files, because the Worker caches a
generation's files as immutable by path. With title keys the whole
import makes about 100,000 bucket and fetch requests, and with the
authors dump and the autocomplete files about 140,000, within the
Worker's raised subrequest limit of 200,000; it stays near 4,700 steps.
While decoding, the import counts the steps every later phase will need
(merge groups as runs arrive, partitions, plans, publication and cleanup)
and fails as soon as the total would pass the Workflow limit of 10,000,
rather than after hours of decoding.

A full pass is about 2 CPU-hours, mostly hashing identifiers and parsing
JSON: cents at Workers' CPU pricing.

#### Open Library updates

Between full imports, one generation of changes sits over the base and
holds every record that changed since the base's dump. It has the base's
layout and is listed in the same manifest, under `changes`.

A cron (`ol-schedule.ts`) asks Open Library every day which dump is the
latest. When it is newer than what is live and all its files are up, it
starts the Workflow, if `SCHEDULED_IMPORTS` names `openlibrary`:

- **An import of changes** while the base is less than 85 days old. It
  reads the dumps of editions, authors and works, and the small dumps of
  deleted and merged records. A line whose `last_modified` is more than two
  days before the base's dump is skipped before its JSON is parsed.
- **A full import** after that, so an old base never has more than about
  three months of changes over it. While changed works are embedded, one more
  import of changes goes before it ([Embedding changes](#embedding-changes)).

Each import of changes starts again from the base's date and replaces the
one before it. That costs no more than reading one month, because the whole
dump is read either way, and a reader never joins more than two sets of
files. Counted on the first part of the 2026-11-30 dumps (7.7 million
authors, 5.3 million works and 1 million editions), a month changed 0.2% to
1.1% of authors, 0.2% to 3.2% of works and 0.3% to 6.7% of editions.

A reader puts the two together (`changes.ts`, `storage.ts`):

- A changed record replaces the base's, its description included.
- A deleted or merged record is left out, with what other sources said
  about it.
- Links from a work to its editions, identifiers and names are added to the
  base's, never taken away. The dump does not say what a record held
  before, so three things stay until the next full import: an edition that
  was deleted or moved is still listed under its old work, an identifier
  taken off an edition still leads to it, and an old name still finds it.
  The record itself is always right.
- An identifier of a deleted or merged record still leads to it too, and
  that record is not there. A reader follows every row of the identifier (the
  plugin the first three) and takes the first with a record.
- `maybeSame` links are found only among the changed works.

Answers name both generations, as `ol-2026-11-30+ol-2026-12-31-changes`.

The Workflow instance is named after its generation, so a dump is imported
once. A failed import is tried again the next day under a new name, three
times in all, and is then left to a person, with an error in the Worker's
log. An import of changes refuses to publish when its base is no longer
live, and every import refuses when what is live comes from a later dump, so
a delayed one never takes the catalog back. Failed attempts are counted by
their Workflow instances, which are kept for 30 days, the longest Workflows
allows. A dump that failed three times is therefore tried again only when no
newer one has come out within that time.

The manifest lists replaced generations with the time they were replaced.
The first import that ends two weeks later deletes their files and those of
failed attempts. Until then, going back is a matter of writing the old
manifest again. Only listed generations are deleted, and a manifest that
lists a live one is refused.

B2 has no conditional writes, so an import holds a lease in the
`CatalogClaims` object while it reads and rewrites the manifest. Two
imports that end together therefore never undo each other's publication.

### Wikidata import

A second import reads Wikidata's weekly JSON dump (CC0, about 130
to 150 GB gzip) through the same resumable decoder and keeps only
book-related items: those with an Open Library ID (P648), an ISBN (P212,
P957) or a Project Gutenberg number (P2034), and the people and series
they link to. It adds what Open Library
is weak on: series and their order (P179, P1545), Wikipedia articles,
authority ids for people (VIAF P214, ISNI P213), their pen names
(P742), awards (P166), genres
(P136) and original publication dates (P577).

`wikidata-dump.ts` reads the dump's lines. A book is an item with an
ISBN, an Open Library edition or work id or a Project Gutenberg number;
an author's Open Library id makes a person, not a book. Each entity keeps its English (or multilingual)
label, English Wikipedia title, instance-of classes, identifiers,
authors, series with their ordinals, genres, awards, the earliest
publication date at the precision given, VIAF ids, ISNIs and pen
names, and for an
edition item its format (print, ebook or audio, from P437, when every
format it names agrees) and page count (P1104); deprecated statements
are dropped. For an ISBN that both imports describe, a reader takes
Wikidata's format over the Open Library edition's `media`: Open Library
sometimes lists an ebook's ISBN on a print edition. The first pass keeps books, the second
the people, series, genres, awards, languages and original works they
link to, which `entityIdHint` finds without parsing the line, and every
person LibriVox numbers, whether or not a book links to them.

Two more groups of facts tie the catalog to other sites and to a book's
other languages:

- **Other sites' ids** (`external`, at most eight of a kind). A book's
  are its Project Gutenberg (P2034), Goodreads (P2969) and Goodreads
  work (P8383) and LibraryThing (P1085) numbers; a person's are their
  Project Gutenberg (P1938), Goodreads (P2963), LibraryThing (P7400)
  and LibriVox author (P1899) and reader (P14217) ids. Each kind has a
  name of its own because a site numbers editions, works and people
  apart.
- **Translations** (see [Translations](#translations)). An item's languages (P407; a work's own is its
  original language), its translators (P655) and the work it is an
  edition or translation of (P629, only when it names one; one that names several is marked, and
  makes no translation link).

`wikidata-facts.ts` files each entity twice. Imported records derive
their catalog ids from Open Library keys, so an entity that names an Open
Library id joins the catalog without a lookup: `recordEntries` files a
book's facts under the catalog id of each Open Library work and edition
it names (and, when the pack is given a catalog generation, of
each edition the identifier index holds for one of its ISBNs), a person's under each author id, the book's plot as an entry of
its own, and a record and work links for each series the second pass
labelled (see [Records](#records)). These record files sit under
`wikidata/<generation>/records/` and the manifest lists them as
`records`. Without a catalog generation to join, an entity known only by
ISBN is not filed there, since its catalog id is only in the identifier
index.

Wikidata often describes a book on an item that carries an ISBN or an
edition id, while what it says (genres, series, authors, awards) holds
for the work. So the pack also files those facts under each such
edition's work, read from the edition's record, as a kind of their own:
without what is the edition's own (its date, format, page count,
languages, translators, Gutenberg and Goodreads numbers), and naming the
edition. A reader takes them only when the work has no facts stated
about itself, and of several the one with the smallest Wikidata id. The
plot of such an item's article is carried to the work the same way,
marked as coming from an edition, and a reader shows it only when the
work's own article gave none; of several plots of the same standing it
shows the first by article title. An
ISBN the index lists on more than eight editions is joined to the first
eight.

`factEntries` also files each book's facts under the index key of every ISBN and Open
Library edition and work id it carries, and each person's under their
Open Library author ids, with the labels of a book's authors, series,
genres and awards written into its facts. The facts files use the record
layout (hex key, facts JSON of at most 32 KB, 250-row groups) under
`wikidata/<generation>/`, with their own manifest,
`wikidata/manifest.json`, because the full pass runs on its own schedule.
A book's facts also carry the plot section of its English Wikipedia
article, which the Wikidata dump only names. After the filter,
`scripts/fetch-plots.ts` asks Wikipedia's action API for each distinct
article's plain text, one request at a time with `maxlag` and a
`User-Agent` naming the project, waiting whenever Wikipedia asks, and
`wikipedia-plot.ts` keeps the body under the first level-2 heading
named Plot, Plot summary, Synopsis, Summary, Plot overview, Story or
Storyline, subsections included and headings dropped: the same rules as
the `wikipedia` metadata plugin. A plot under 200 characters is dropped,
and so is one over 24,000 bytes, whole rather than cut, so the facts fit
their record. The plot keeps its article's title, the revision it was
read from and its licence (`CC-BY-SA-4.0`), so a reader can link the
exact revision (`https://en.wikipedia.org/w/index.php?title=…&oldid=…`)
and credit it. A plot fetch that fails partway leaves the plots read so
far; the facts are packed with those.

The same script in its `bios` mode reads the introduction of each linked
person's article, the text before its first heading, and the pack files
it as the person's bio: an entry of its own under the person's catalog
id, with the same title, revision and licence. An introduction under 200
characters is dropped, and a long one keeps as many whole leading
paragraphs as fit in 8,000 bytes. The records route answers it as the
person's `bio`.

Since the keys are index keys, the facts share the identifier index's
20-bit prefixes: `POST /catalog/v1/facts` takes the same body as the
lookup and answers every identifier's facts under each prefix, so a node
that knows an identifier reads its facts with one more request and the
Worker still learns only the prefix. As with records, each prefix reads
at most two row groups and 500 entries of its own, and `truncated` lists
any prefix cut short. A node that holds only an ISBN reads facts this
way; the records route carries the same facts for a record with an Open
Library id.

The dump inflates to about 1.5 TB of JSON lines, about 94,000 decoding
steps of 16 MB, far past one Workflow instance's 10,000 steps, so the
pass runs as one job in a Container (standard-2: 1 vCPU, 6 GiB, 12 GB
disk) instead. `scripts/filter-wikidata.ts` streams the dump twice and
writes `books.jsonl` and `linked.jsonl`, then `scripts/pack-wikidata.ts`
sorts the entries in spilled runs, merges them into facts files and
writes the manifest last. The same scripts run on a workstation.

The pack joins the facts to the live catalog generation: ISBNs through the
identifier index, and works, titles and languages through the records.
Those files are tens of gigabytes, more than the Container's disk, so the pack
reads them one at a time and keeps none. It asks for them at
`http://catalog.internal/`, a name that exists only inside the Container:
the Worker answers it (`catalog-outbound.ts`) from the bucket, so the
Container still holds no bucket credentials. The job processes untrusted
bytes, so only whole reads of the manifest, index files and record files
are answered. A file that fails is asked for again, up to six times. A pack
that cannot read the catalog, or that finds none of the books' ISBNs in it,
fails the run: facts packed without the join would replace better ones.

Once `SCHEDULED_IMPORTS` names `wikidata`, the Worker's cron starts a run
at 04:00 UTC on the 2nd of January, May and September. The `WikidataImport` Durable Object (`wikidata-import.ts`)
starts the Container from `tools/catalog/Dockerfile` and posts the dump URL
and generation to the job (`scripts/wikidata-job.ts`), which runs the
filter, the plot and bio fetches and the pack on the Container's own disk. The object polls the job every ten
minutes; once it is done, the object reads the manifest and each facts
file from the job and writes them to the B2 bucket with the Worker's
bucket key, sixteen files per step and the manifest last, so readers never
see a manifest whose files are missing. The Container holds no bucket
credentials, and dumps are only taken from `dumps.wikimedia.org`. The
object treats the job's replies as untrusted, since the job processes
untrusted dump bytes: it parses each status, checks the manifest, and
copies only the files the manifest lists, at their listed sizes. A job
that fails, restarts or stops leaves the previous facts generation live.

To keep it cheap:

- The job streams the dump from Wikimedia's servers, once for each of
  the two filter passes, and nothing of the dump is stored in the bucket; only
  the facts files are.
- A plain text check for the identifier properties skips every entity
  that cannot be a book before its JSON is parsed; only a few million of
  more than 110 million items survive.
- The full pass runs every four months, and nothing runs between passes.

A full pass is about 6 to 10 CPU-hours (estimated from the decoder's
measured speed). That is more than one month's included Container
allowance, so a pass costs about one to two dollars at Containers'
CPU and memory rates, well under a dollar a month averaged over four
months.

The plot fetch adds several hours of mostly idle Container time to a
pass: some tens of thousands of articles at about two requests a second.
That is under a dollar of Container memory time per pass (estimated, not
measured), and Wikipedia's API charges nothing.

#### Joining Wikidata again

A monthly Open Library run adds editions and works that Wikidata may already
describe. The facts reach them only once they are joined to the new files,
and that needs no new dump. So a full pass also leaves what it kept in the
bucket: the filter's `books.jsonl` and `linked.jsonl`, and the plots and bios
it read. `scripts/kept-entities.ts` cuts them into gzip files under
`entities/<generation>/`, and `entities/manifest.json` lists them
(`entity-files.ts`).

The facts manifest says which catalog files its facts were joined to
(`joined`). At 07:11 UTC every day, while `SCHEDULED_IMPORTS` names
`wikidata`, the `WikidataImport` object compares that with the live catalog.
When they differ, it starts the same job without a dump URL. The job reads
the kept entities through the Worker, packs them against the live files and
publishes a new facts generation, named after the full pass and the day.

- A run started less than a week ago, even one that failed, is not followed
  by another. A fault then costs one run a week and not one a day.
- Without kept entities nothing starts. For facts made on a workstation, run
  `scripts/kept-entities.ts` on the filter's output and upload the result.
- A run reads the catalog's index once and its records twice, all of it
  inside Cloudflare and from B2. How long that takes in the Container has not
  been measured.

### Translations

Open Library often files a translation as a work of its own, with nothing
but title text to say what it translates. The catalog keeps both works
and links them: a translated work's answer holds `translationOf` (the
original's catalog id, with the Wikidata item and property that state
it), and the original's holds `translations`.

Wikidata names the work an edition is of (P629). When the edition sits in
one Open Library work and the named work is another, the pack
(`translations.ts`) links the two, but only when all of this holds:

- Wikidata classes the item as nothing but an edition, version or
  translation, so an omnibus, a volume or a guide makes no link;
- it names one original, which has exactly one Open Library work, and the
  catalog has that work's record;
- both languages are known and differ (British and American English are
  one language here);
- every item about the translated work names the same original, items that
  make no link themselves included;
- the language of every edition of the translated work is known, from its
  record or else from Wikidata, and none is the original's, which would
  make the work a second copy of the original or a mix of both.

An original is never itself a translation: a translation made from a
translation is linked to the first text. Claims that run in a circle make
no link, and neither do claims that lead to a work which may be a
translation but gets no link itself. So a reader joins works in one step, in any order.

A title never makes a link, and Open Library's `translation_of` field,
which is title text, is not read. An edition's `translatedFrom` is a fact
about it and links nothing.

### LibriVox import

LibriVox publishes its finished recordings, more than twenty thousand
public-domain audiobooks read by volunteers, through a
[public JSON feed](https://librivox.org/api/info). It is the one open
source of audio editions with narrators and timed chapters, so each
recording becomes an audio edition of the catalog.

`scripts/fetch-librivox.ts` downloads the feed in pages of 500 books, ten
seconds apart as LibriVox asks callers to go easy, and goes on where it
stopped when run again. `scripts/pack-librivox.ts` then parses the pages
(`librivox-feed.ts`) and writes record files and a manifest of LibriVox's
own (`librivox-records.ts`) under `librivox/`. The first set is made with
them on a workstation.

After that a job in a Container runs both once a week
(`librivox-import.ts`, `scripts/librivox-job.ts`), while `SCHEDULED_IMPORTS`
names `librivox`. The cron that looks at 07:11 UTC every day starts it a week
after the last start. LibriVox finishes a few recordings a day, and its whole
feed is about fifty requests, so there is no second kind of run for what is
new. Reading everything also matches older recordings to works that Open
Library or Wikidata added since, and drops recordings LibriVox withdrew.

The job joins the live catalog, read through the Worker as Wikidata's job
reads it, and [the kept Wikidata entities](#joining-wikidata-again). Without
those nothing starts, since a set matched without them would replace a better
one. The `LibrivoxImport` object copies the files and puts the manifest last.
It publishes nothing when the new files hold less than nine tenths of the
live ones' bytes, which means the feed ended early.

A recording's edition record holds the fields every edition's does and:

- `recording`: its length in seconds, its narrators (those who read
  longest first, each with a catalog id and the name credited), which
  recording of the text it is when LibriVox has several (`version`),
  whether a cast reads it (`dramatic`) and the Internet Archive item that
  holds its files (`archive`);
- `translators` and `genres` as LibriVox lists them;
- `textYear`, the year the text was published, kept apart from
  `published` because it is not the recording's;
- `readFrom`, the Project Gutenberg text it was read from. It is not one
  of the edition's `identifiers`, since the number names the ebook.

A recording's id is derived from its LibriVox number
(`bookclerk-catalog:librivox:47`), as imported records derive theirs, so
the pack writes no index rows. `lookup_identifier` adds that id when asked
for a `librivox` number, and a REST client derives it and asks for the
record.

Its chapters are an entry of their own, `{"chapters": [[start, title],
…], "seconds"}`, with each start the sum of the lengths before it. When a
section has no length, or the lengths together differ from the
recording's by more than 2%, some start would be wrong, so the recording
gets no chapters.

**Which work a recording is of** follows the rule for all works: an
identifier decides, never a title alone.

1. The catalog editions listed under the recording's LibriVox number or
   its text's Gutenberg number, and the Wikidata items with that
   Gutenberg number, lead to works.
2. Only those whose title agrees with the recording's (as the name index
   spells it, without a subtitle) count; for a Wikidata item that is an
   edition of a work, either's title may agree. A Gutenberg number often names a
   collection the recording took one piece from, and spam editions in
   Open Library copy other books' numbers.
3. When exactly one work is left, the recording's `work` is that work and
   the work lists the recording among its `editions`.
4. Otherwise the recording names no work. Up to four works that remain,
   or that share its author and title, are listed as `maybeWorks`, and
   each of them lists the recording as `maybeEditions`. A later import, a
   contributed identifier or an audio fingerprint can settle those.

**Who a person is** follows it too. An author, translator or reader is
the Open Library author Wikidata ties their LibriVox number to; anyone
else gets a record of their own holding the name (and an author's years),
and is not merged with an Open Library author of the same name.

The feed drops the leading article from titles, which the address of the
book's page keeps, so the parser puts it back; it reads `(version 2)` and
`(dramatic reading)` at the end of a title as facts rather than words.

### Podcast Index import

Podcast Index publishes every feed it knows once a week, as one SQLite
file (4.8 million rows and 5.2 GB unpacked in December 2026). The import
decides from it which shows the catalog lists, and writes only the files
that changed. `scripts/import-podcasts.ts` runs it on a downloaded export.
The first list is made that way; after it, [the weekly run](#the-weekly-run)
does the same by itself.

**Which shows are listed.** A show needs a feed that answered, a
description, at least three episodes and one of these. About 221,000 shows
pass.

- Podcast Index's popularity score is 9 (a setting), its highest.
- The score is 7 or 8, there are at least ten episodes, and the newest came
  out in the last 90 days. That adds about 16,600 shows, such as those of
  public radio stations. Once listed, such a show may go a year without an
  episode, so that one with a season a year does not come and go.

These rules apply to the list as a whole:

- Of several feeds with the same title and author, one is listed: one
  that passes the checks, then the one listed before, then the one with
  the higher score, more episodes and the newer episode. Feeds that name no
  author are never taken for copies, since many are called "News" or
  "Sermons".
- A feed the export calls a duplicate is left out when the show it names is
  listed. Most name a show the export no longer has, and are then the only
  copy: 1,040 shows in December 2026.
- A feed address that looks like one person's is never listed: one that
  holds a name or password, a parameter named like a key, a `private`
  folder, or the host of a service that sells member feeds. Such an
  address opens what its owner paid for.
- A listed show that stops passing keeps its place for 90 days, because
  feeds fail for a while and scores move. One that is dead, a duplicate of
  a listed show or no longer in the export leaves at once.
- A run that would change the number of listed shows by more than a tenth
  stops before it writes the manifest, so an export cut short or a score
  that changes meaning cannot empty the list. A person looks and may
  accept it.

**What a show is in the catalog.** A show is a work, with an id derived
from `podcastindex:<number>`. Its record holds the title, the categories
as subjects, and under `podcast` its feed, author, GUID, Apple number,
website, cover address, language, whether it is explicit or meant to be
heard in order, and whether it is `silent` (over a year without a new
episode) or `abandoned` (over two). The author is a name, not a person of
the catalog. The description is an entry of its own. Episode counts, the
newest episode and the score change every week, so records leave them out.

Shows are looked up as works, by four labels:

| Label | Value |
| --- | --- |
| `podcast-index` | its Podcast Index number |
| `podcast-guid` | its podcast GUID in lower case |
| `apple-podcasts` | its Apple Podcasts number |
| `podcast-feed` | its feed's address without the scheme, the fragment and slashes at the end of the path; `sha256:` and the hash in hex when that is over 128 bytes |

The address a feed had before leads to the show too. A feed can claim any
GUID, so a GUID is a way to find shows and no proof of which one is meant;
one that more than four listed shows claim leads to none of them (a host
gave one GUID to 455 shows). A title never joins a show to another
source's record.

Podcast titles have autocomplete files of their own. `POST
/catalog/v1/names` returns them only for kind `podcast`, so a search for a
book is not filled with shows. The book search other Workers call leaves
podcasts out.

**Files.** Everything is under `podcasts/`: 4,096 files of records and
256 of index rows, cut by key, about 85 files of titles for each of
spelling and sound, and one text file with what the next run must know of
each show. A file is named by the hash of its content, so a run that makes
the same file again finds it published and skips it. Titles are cut where
an entry's id says so rather than every so many rows, so a new title
changes one file and not all that follow. `podcasts/manifest.json` is
replaced last. Files it no longer names stay for an hour, since a Worker
may hold the old manifest, and are then listed for deletion.

**Embedding.** The state file keeps a hash of the text each show is
embedded from and of its author's name. A run writes the texts that are new or changed, and the ids
of shows taken off, so nothing current is embedded again.

The December 2026 export lists 220,933 shows in 208 MB of files. It
decided two things:

- With 256 record files, a week in which only `silent` and `abandoned`
  labels move rewrites nearly all of them (120 MB). With 4,096 it
  rewrites 782 of 4,522 files (25 MB, measured on a list of 203,256).
- The import reads the export with Node's own SQLite and takes about two
  minutes, so it needs no DuckDB and no separate delta files.

The export decides which shows are listed. Their episodes come from their
feeds, which are checked on schedules of their own
([Feed checks](#feed-checks)); the manifest names 64 files with the listed
shows' numbers and feed addresses for that.

#### The weekly run

A cron looks for a new export at 03:20 UTC every day, once
`SCHEDULED_IMPORTS` names `podcast-index`. The `PodcastImport` Durable
Object (`podcast-import.ts`) asks Podcast Index only for the export's date.
It starts a Container for one at least six days newer than the live list. The other
days cost two requests. A run that failed is tried again the next day.

The job (`scripts/podcast-job.ts`) reads the live manifest and the state
through the Worker, downloads the export (1.9 GB, unpacked on the way to
5.2 GB on disk) and runs the import. It holds no bucket credentials. The
object then finishes the run and shares its code with the Wikidata import's
(`import-object.ts`). It does not take the job's word for anything, because
the job reads a file made elsewhere:

- It compares the job's manifest with the live one itself, and copies only
  files the live one does not name.
- A file is copied only when its content has the hash its name states.
- It deletes only files that the live manifest had already given up.
- New and changed texts go to `podcasts/show-changes/<day>/`, in files of
  about 4 MB of which an hourly run embeds at most ten, before the
  manifest is replaced, because the new state says they are known.
- It never makes the first list, and stops when a newer list was published
  by hand meanwhile.

A run that would change the list by more than a tenth fails, and the live
list stays as it is.

The Container has 1 vCPU, 4 GiB and 12 GB of disk. On a
workstation the download took 53 seconds and the import 135. A first list of
220,933 shows took 2.7 GB of memory. The same export again wrote no file. A
run of half an hour is about 2 GiB-hours, so a month's four or five fit in the 25
GiB-hours that the Workers plan includes (estimated; no run has been made on
Cloudflare).

#### Apple numbers

Podcast Index has no Apple Podcasts number for about one listed show in nine
(25,022 of 220,933 in December 2026). Libraries look shows up on Apple, so
they can fill the gap. `POST /catalog/v1/podcasts/apple` takes up to 100 shows
in a body of at most 256 KiB, signed with the key, headers and rate limit of a
library's [fingerprints](#fingerprint-intake):

```json
{ "v": 1, "shows": [{ "apple": 1200361736, "feed": "https://feeds.example/daily" }] }
```

- `apple` and `feed` are the number and the feed address Apple gave, and
  nothing else is taken: no title, no search, and not whether anyone follows
  the show. An address that looks like one person's is refused.
- The answer is `{"answers": [...]}`, one per show: `accepted`, `known`
  (16 other keys, none younger, have stated the number), `later` (this key
  has 50,000 numbers) or `refused`.

A pair vests as an [edition claim](#edition-claims) does: two keys state the
same feed for a number and their weights add up to one. The daily check that
looks for a new export weighs the claims first (`apple-claim.ts`), whether or
not the import is turned on. The import's Container asks the Worker for the vested
numbers, and a listed show without a number gets the one of its feed or
its former feed. A number Podcast Index has is never replaced. A claim
nobody has stated for 400 days is deleted; the vested numbers name no library
and stay.

A contributed show is never put on the list. The filter is strict on purpose,
and a search on Apple brings up many shows nobody chose.

### Feed checks

A Workflow checks the listed shows' feeds for new, changed and removed
episodes (`feed-runs.ts`). It is off until `SCHEDULED_IMPORTS` names
`podcast-feeds` ([Turning scheduled imports on](#turning-scheduled-imports-on)).

**When a feed is checked.** A run starts every hour and reads only the feeds
whose time has come. The first of these that applies decides when that is:

1. An announcement that the feed changed. There are three sources: the
   feed's own [hub](#hubs), which calls the catalog; Podping, a stream of
   notices that hosting services write to the Hive blockchain; and the files
   Podcast Index publishes every three minutes with the feeds it found
   changed, of which only the start is read. Anyone can write a notice, so
   one can only cause a check of a listed show, no sooner than its feed
   allows.
2. The schedule the feed states (`podcast:updateFrequency`). A show that
   says it has ended is checked once a month.
3. The usual gap between its last ten episodes. A check comes shortly
   before the next episode is expected, then every one or two hours, then
   less and less often, down to once a month. A show that is not due is
   checked once a day.

While announcements work for a show, its schedule is only there in case one
gets lost: it is then checked every one to three days, by how often it
publishes. They work when its newest episode came with one, or got one within
six hours of a check that had found it, and that is less than 90 days ago. The
first episode that comes without one puts the show back on its full
schedule. A feed's own `ttl` (up to a week)
and a site's `Retry-After` are always kept to, and a check that fails is
tried again after an hour, then two, four and so on.

**How a feed is read.** A request names Bookclerk, asks only for a feed
that changed since the last one (`ETag`, `Last-Modified`), and waits 20
seconds at most. Feeds on one host are read one after another, two seconds
apart in each part. A host that answers 429 or 503 is left alone for as
long as it asks. Up to five redirects are followed, each to a named host
on the open internet only, and at most 8 MB is read. Audio addresses are
used to tell an episode from a blog post and are not kept.

**How changes are found.** The 64 parts of about 3,450 shows are cut by
Podcast Index number. A part keeps one file under `podcasts/feeds/` with
what its next check needs: the times, what the server said, and 20 bytes
for each of a show's 50 newest episodes (a hash of the feed's id for it
and two hashes of what it says).

- An episode is new when a remembered one is listed after it. In a feed of
  at most 50 episodes every unknown one is new. An old episode added far
  back in a longer feed is therefore missed.
- One of the 50 that is missing was removed when an older one is still
  listed. A document cut short at 8 MB removes nothing, also when it ends
  before the first remembered one, and the episode it ends in is not read.
- Some feeds give their episodes new ids. An episode that says exactly
  what a missing one said keeps that one's id.
- A line of text in more than three episodes and more than a tenth of them,
  such as a sponsor's, is left out of the episodes' notes. An episode
  counts as changed only when its text changed both with and without those
  lines, so a new sponsor does not change every episode.

**An hour's run.** The cron starts one instance at 5 past. It gathers the
announcements, starts an instance for each part, 35 seconds apart so that
one host is not asked by all of them at once, and 50 minutes later
publishes which shows changed. A part checks at most 300 feeds a round and
takes up to three rounds. Announced feeds come first, and one that is not
reached stays due for the next hour. It writes the changes it found under
`podcasts/changes/<hour>/`, and the changed shows' episodes, before what it
remembers, so a round that stops
halfway is done again and loses nothing. One that is done again after it
had ended writes under the next free number. A lease keeps two hours from
checking one part at the same time.

**What libraries read.** A show's episodes are a file of its own
([Episode files](#episode-files)). `POST /catalog/v1/podcasts/changed` with
`{"after": <hour>}` (whole hours since 1970) answers the first list after
that hour: its `hour`, the `latest` hour there is, `complete` (false when
older lists were deleted in between; they are kept for 14 days) and
`shows`, the Podcast Index numbers of the shows that changed. Every
library gets the same list, so asking says nothing of which shows it
follows. A list holds everything since the one before it, so an hour whose
run failed is told in the next.

**The first run.** The hourly checks run only the parts whose file is in
the bucket. `scripts/seed-feeds.ts` makes those files on a workstation: it
reads every listed show's feed once, with the same code. Seeding 16 parts
makes a trial with about 55,000 shows.

Tried on 70 listed shows in December 2026: 68 feeds were read, with 18,294
episodes, about 590 characters of notes each. Asking 30 of them again a
minute later, 27 answered that nothing had changed and three sent the same
document. The waits planned for the 70 come to about 72 checks a show in a
month, or 16 million for the whole list, a first estimate from a small
sample. An hour's announcements took four seconds to read.

#### Hubs

About half of the feeds name a hub in the way of
[WebSub](https://www.w3.org/TR/websub/) (once PubSubHubbub), in a `Link`
header or an `atom:link` (`podcast-hubs.ts`). The run asks a hub to call the
catalog when the feed changes:

- A hub calls `/catalog/v1/podcasts/notices/<show>/<topic>/<signature>` on
  the host in `CATALOG_HOST`, which the deploy workflow sets. Without that
  host no hub is asked. The signature is an HMAC under `TOKEN_SECRET`, so
  only an address the catalog made is answered, and nothing is stored to know
  it by. The content a hub sends is never read: a call only says that the
  feed changed, as the other two sources do. That is why a hub gets no
  `hub.secret` to sign with.
- Calls wait in a Durable Object (`podcast-notices.ts`), at most two rows a
  show, until the next run takes them. A show is let through as often as any
  other caller ([Access](#access-one-batching-worker)), and while
  `podcast-feeds` is off the address answers 410.
- A lease is asked for ten days and renewed when a fifth of it is left. A hub
  that does not confirm is asked again after a day, then two, four, up to 32.
  One that refuses, or that kept quiet about three new episodes in a row, is
  left alone for 180 days: many feeds name a hub that their host never tells
  of anything.
- A round asks at most 100 hubs, four at a time, each over https and on the
  open internet only. A hub that has no time is not asked again in that
  round. The first leases of a full list therefore take a few hours.
- Replacing `TOKEN_SECRET` ends the calls until each lease is renewed, ten
  days at most. The schedule covers that time.

#### Podcasting 2.0 tags

A feed can say in [tags of the podcast namespace](https://podcasting2.org/docs/podcast-namespace)
what its notes only mention. `podcast-tags.ts` keeps every one that says
something of the content:

| Of | Kept |
| --- | --- |
| A show | GUID; medium (such as `audiobook`), and whether it is a list; the shows it recommends (`podroll`); its publisher's feed; its trailers' titles, dates and seasons; its live broadcasts, on now or announced, with their title and times |
| An episode | Its season's name and the name for its number; transcripts and chapters (addresses and types); soundbites |
| Both | People with their role and page; places with coordinates, OpenStreetMap id and country; license; funding; whether generated content was used (`txt` with the purpose `ai-content`) |

- A tag that makes no sense is left out and the others stay. An address
  that looks like one person's is not kept.
- An episode's people replace the show's, as the namespace says. The files
  hold both as written.
- What a show's tags say is written with its changes when it differs from
  the last read, of which the part keeps a hash. Addresses are compared
  without their query, because some hosts sign them anew at every read.
- An episode is marked when it can be watched: its media, or an alternate
  enclosure, is video.
- Which medium a feed names never keeps it out of the catalog; a feed of music
  is listed like any other. The label is there for a library to show and to
  tell an audiobook by.
- The catalog's checks are too far apart to tell that a broadcast began. A
  library that wants to alert its patrons reads the feed itself around the
  announced time.
- Not kept: audio addresses (trailers, alternate enclosures, live items),
  payment addresses (`value`), the owner's email and `locked`, which speaks
  to hosting services, pictures, and comment threads.

In the 68 feeds above, 23 state a GUID, 10 funding, 3 people and 1 the shows
it recommends. Of the 18,294 episodes 24% have a transcript, 5% say whether
generated content was used, 1% name a place and 0.6% have chapters.

#### Episode files

Each show has one file, `podcasts/episodes/<part>/<number>.jsonl.gz`: what
its title and tags say, then a line of JSON an episode, newest first. A check that
finds changes rewrites that show's file and nothing else.

- Nothing is merged later and no layer is laid over another, so the hourly
  runs are all the upkeep there is. The files of the other sources are
  sorted across works, where one new episode would rewrite a whole shard.
- The part remembers only a show's newest 50, so an old episode that is
  given a new date looks new to it. The file tells that it was known, and the
  search leaves out its older row.
- Making the same changes twice gives the same file, so a round that is
  done again does no harm.
- An episode that the feed no longer lists because the feed only shows its
  newest stays. One the feed removed goes, and so does the file of a show
  that is no longer listed.
- A show keeps its newest 20,000 episodes, up to 16 million characters.
- A file that cannot be read stops its part's round instead of being
  written over, because it holds episodes the feed may no longer list.

`POST /catalog/v1/podcasts/episodes` with `{"show": <number>}` answers the
newest 50: `show`, the `hour` of the last change, its `title`, `tags`, `total`,
`episodes` and `more`. `limit` takes 1 to 200, and `after` the id of the last
episode of the page before. An episode's id is 16 hex digits and stays the same when its feed
gives it another. A library reads the feeds of the shows its patrons follow
itself; this answers for the shows they only look at.

The 68 shows above take 4.9 MB, 270 bytes an episode, or about 10 GB for 36
million. A change costs one read and one write of about 70 KB, neither of which
the bucket charges for ([price list](https://www.backblaze.com/cloud-storage/transaction-pricing),
December 2026).

#### Episode vectors

The hourly run ends by naming each file of changes its checks left in a
message on a queue (`embed-queue.ts`), and the queue's consumers embed the
files side by side (`episode-embed.ts`). The texts go to the same model that
embeds a search, in [a Container of its own](#the-embedding-container), and
never through the parts themselves.

- An episode is embedded from its title, its show's title and the first 500
  characters of its notes. An episode says first what it is about, and links
  and sponsors follow. Up to 4,000 characters of the notes can still be found by their
  words.
- The people, the places, the season and the highlights its
  [tags](#podcasting-20-tags) name come before the notes among those words, so
  that a guest is found also when the notes leave them out. They do not change
  the vector.
- The first piece of a file also keeps whom each changed show's tags name as
  its hosts and which shows they recommend, for the
  [search over shows](#podcast-search).
- What was embedded is kept as files of rows under
  `podcasts/found/<month>/`: each episode's words and vector, and the ids of
  episodes that went or changed. The source hour sets the month even on
  retries. A file that finishes after midnight or spans two months therefore
  keeps its place before newer changes. Only then is the file of changes deleted, so
  what failed, or came while no model was bound, waits for the next hour.
- A message is one piece of a file, at most 512 episodes. Its consumer sends
  the next piece as a message of its own, so different files do not wait for
  each other. At most eight run at once (`max_concurrency` in
  `wrangler.toml`).
- The files in the bucket say what is left, not the queue. A piece that fails
  four times is given up, and the next hour names its file again, so there is
  no dead-letter queue. A message that comes twice does the same work again.
- The switch of the feed checks turns the consumers off too: they then drop
  their messages, and the files wait.
- An hour names at most 256 files of changes; more wait.

The 54,372 shows of a trial published 289,000 episodes in 30 days, so all of
them may publish about 1.2 million a month (estimated).

#### The embedding Container

`TextEmbedder` (`text-embedder.ts`) is a Durable Object whose Container runs
the model as native code. The server in it is `bookclerk-text-vectors`, which
wraps the crate the search Worker runs as Wasm. `embed.Dockerfile` puts the
model that the `embedder` plugin offers by default into the image, each file
checked against its SHA-256.

Workers and Containers cost the same for a second of a core
([Workers](https://developers.cloudflare.com/workers/platform/pricing/) and
[Containers](https://developers.cloudflare.com/containers/pricing/) prices,
December 2026), but native code needs far fewer. On one core of a Xeon at
2.1 GHz, with AVX-512:

| Characters | As Wasm, in Node | Native |
| --- | --- | --- |
| 40 | 16 ms | 3 ms |
| 560 | 118 ms | 15 to 22 ms |
| 1,000 | 220 to 250 ms | 25 to 28 ms |

A search is still embedded as Wasm in a Worker: it is a few words that
someone waits for, and a Container would have to start first.

- **The vectors are comparable.** For 64 texts, those of the image and of the
  Wasm module had a cosine similarity of 0.9997 on average and 0.9976 at
  least.
- **One call** takes at most 64 texts, together at most 400,000 UTF-16 units.
  The model reads the first 512 tokens of each.
- **One instance** with one core serves all callers, a call at a time, so
  callers take turns after each batch. It is ready about a second after its
  start and used 144 MB of memory. Cloudflare gives a core at least 3 GiB.
- **It stops** after a minute without a call. One core all month would cost
  about $70, which is therefore the most a mistake can cost.
- **It has no network** and no credentials, and what it answers is checked
  like any other input (`embed-answer.ts`).
- When it cannot start, the queue tries the piece again.

New episodes and [their transcripts](#transcripts) need about 63 hours of a
core a month by these times. With the memory, that is about $6 (estimated, not
yet measured on Cloudflare). As Wasm it would be about $40.

#### Transcripts

About 18% of new episodes name a transcript (`podcast:transcript`), which says
far more than their notes. An episode can be searched for by its title and
notes within the hour, and what is said in it is added to its vector later
(`transcript-embed.ts`).

1. Embedding a piece leaves its episodes that have a transcript in files that
   wait, `podcasts/transcripts/<hour due>/`, at most 16 in each. Their
   first due hour is the hour after embedding completes, even when the
   current run has yet to list the waiting files.
2. The next hour names the files that are due, at most 600, in messages on a
   second queue. At most four of its consumers run at once, because five
   hosts serve 78% of the transcripts we counted. A consumer waits a second
   between two requests.
3. The transcript is read, all of it is embedded in passages, and the
   episode's row is written again with the new vector. The row is filed right
   after the first one, so an episode that changed or went since stays so.
4. A site that does not answer is asked again an hour and then six hours
   later. The other transcripts of a site that asks for fewer requests wait
   with it.

Deliveries may overlap or fail after saving the new vectors. The key
includes the SHA-256 of the rows before compression, so a different
subset of successes has its own file and a repeat of the same rows uses
the same key. The daily build reads every batch in source order, breaking
ties by digest and keeping the last row for each episode. A retry with no
successful reads still checks for earlier output when the month is closed,
so it can finish writing a missed build marker.

**The vector** is half the episode's own and half the middle of its passages'.
The passages are 700 to 1,000 characters long. In a trial of 64 searches,
things said in an episode were found among the first ten for 48% of searches
instead of 27%, and for 47% with only 16 passages of each transcript. A vector
for each passage needed far more space.

**The text is not kept**, and its words cannot be searched for. Counting them
found what was said more often still (88%), but it pushed episodes without a
transcript down.

**What a transcript is** is told from its content, since the type a feed or a
server states is often wrong (`transcript.ts`). WebVTT, SubRip, the podcast
namespace's JSON, plain text and pieces of HTML are read, up to 4 MB, without
times, speakers' markup and repeated captions. These are left out, about 2% in
a sample of 1,293:

- PDF and Word files, and web pages with scripts, menus or forms;
- texts that are damaged, under 400 characters, or mostly no letters;
- words of no language, for shows in eleven languages of which we know the
  commonest words;
- the same few words again and again;
- a transcript in another language than the show's that is not about the
  episode either, such as speech recognized as the wrong language.

If an episode or transcript arrives after its source month's closing build began, the
consumer marks the missed build day under `podcasts/late-transcripts/`
before deleting the waiting file. Retries share a marker per source month
and build day. A later daily build revisits the closed month and both shows'
sets. Only a published generation strictly newer than the marker clears it,
so a failed build or an arrival during copying remains due.

All shows may publish about 211,000 transcripts a month with 7.8 million
passages (estimated), which is most of what
[the Container](#the-embedding-container) has to do. The transcripts of the
episodes there are already, about four million, are embedded on a
workstation, not here.

Transcripts are read only while `SCHEDULED_IMPORTS` also names
`podcast-transcripts`. Should they cost more than they are worth, they can be
turned off alone. Libraries could then contribute the vectors of the
transcripts they read for their patrons; embedding a transcript only once
someone asks for the episode would come too late for the search that should
have found it.

#### Podcast passage search

An episode vector averages several subjects together. A query about a
short exchange may miss the episode entirely. The optional passage search
ranks the passages directly and returns the highest scoring positive match
per episode. It can find an episode without first finding its title or notes.

`POST /catalog/v1/podcasts/moments/search` takes the authenticated
`text` and optional `limit` of episode search. It answers `meaning: true`
and `moments` with the public show number, episode id and cosine score.
The optional `startMs` is the start of the WebVTT or SubRip cue or podcast
JSON segment containing the passage's first word. Missing, malformed or
backward times are omitted. Text is never returned. The endpoint returns
503 without an approved snapshot and compatible query vector.

The [offline builder](../../tools/catalog/README.md#searching-within-podcast-episodes)
requires an independent release for every episode. Playback positions
require separate approval. A feed link, an existing episode embedding and a
library's contribution settings do not confer those permissions. The builder
checks each source row and all newer removals. Each request checks the
release manifest and exact episode generations afresh, so withdrawing the
manifest or changing the episode sets disables the snapshot. The daily
build leaves this feature off.

One immutable snapshot holds up to four million passages in at most 8,192
groups. Each row holds the 16-byte episode key, four bytes for an optional
cue start and one signed byte per model dimension. At 384 dimensions, the
reader takes at most 8,273,920 bytes of rows per search, plus the centers.
It probes the nearest 40 nonempty groups, stops at 20,480 rows and reads
four ranges at a time. It retains only the requested number of results.

**Local evaluation.** We retained the original split of 124 development and
147 held-out searches. Each names one known passage in different words.
Adding 4,905 distinct episodes with 166,325 passages to the original 1,265
episodes gave 212,262 passages from 6,170 episodes. We also tested with
2,306,541 title-and-notes vectors as additional competitors. They stand
in for episodes without transcripts. Counts below are out of 147. A
matching passage means the labeled one or either adjacent passage.

| Search | Episode first | Episode in first ten | First ten and matching passage |
| --- | ---: | ---: | ---: |
| Expanded passages, full scan | 83 | 113 | 86 |
| Expanded passages, bounded search | 81 | 111 | 83 |
| Expanded passages and additional competitors, full scan | 80 | 109 | 82 |
| Expanded passages and additional competitors, bounded search | 67 | 97 | 67 |

The expanded passage index had 420 groups. The larger trial had 4,970.
The new sample supplied real starts for 149,001 passages in 4,305 episodes.
For five earlier episodes the current reader produced different passages,
so we omitted their times. New vectors used the original model's floating
point graph on a local GPU. Its mean cosine against the native quantized
runner on 128 prior passages was 0.9955. These are retrieval measurements
on a partial sample. They do not measure network latency or establish
accuracy over the full catalog. No trial data was released.

#### Podcast search

`POST /catalog/v1/podcasts/episodes/search` with `{"text", "limit"}` answers
`episodes`, best first, each with its `show` (the Podcast Index number), `id`,
`title`, `podcast` (the show's title), `at` and `score`, and `meaning` as the
search over books does. The code is that of [Search](#search), and a search
over books is one over a single set, but podcasts are
[weighed differently](#what-counts-in-a-podcast-search).
`POST /catalog/v1/podcasts/search` does the same for the shows themselves and
answers `podcasts`, each with `show`, `title` and `score`. The search over
books leaves both out.

**Several sets.** One set holds at most 4 million works, because a search
keeps four bytes for each, and there are about 36 million episodes. So the
episodes have several sets, named in `podcasts/search/manifest.json`: about
ten of the first run, then one for each month.

- A search for up to ten results takes the nearest 12 groups across
  all sets, up to 6,144 episodes, plus 24 lexical candidates. Larger
  pages allow 40 groups, 20,480 episodes and 40 lexical candidates. More sets therefore
  cost a page and a list for each word, and no more rows. A word counts by
  how many episodes of all sets hold it.
- Only one set's four bytes an episode are held at a time.
- A set lists the keys of episodes that were removed or changed while it was
  the newest. A row of an older set that a newer one lists is not answered, so
  nothing in an old set is ever rewritten. A show that is no longer listed
  goes the same way. A month whose episodes all went stays as a set without
  search files, because its list still counts. That a row is gone shows only
  once it is read, so a search reads up to 512 further matches by words in
  place of such rows.
- At most 40 sets are live. Before that, after about two years, the sets are
  folded into new ones on a workstation.

**Short pages.** Show searches for up to ten results take up to ten
groups, 2,048 rows and 20 lexical candidates. Similar-show recommendations
and larger pages retain the wider budget. This tuning applies equally to
all API tiers and leaves the passage reader unchanged.

We repeated the short-page comparison on four recovered episode sets
and their matching show set. The previous budgets used 16 groups
and 8,192 rows for episodes and ten groups and 4,096 rows for shows.
Both versions read the same number of lexical candidates.
The table shows medians for held-out queries with saved vectors
and center files already in memory. Hits count a labeled result in
the first ten. The first result stayed the same on all 1,238 queries.
Other positions can change. Counting the center files on every
request, total bytes fell by 12.2% across the two collections.
These figures measure local range reads. Network delays vary.

| Search | Queries | Previous hits | Selected hits | Median reads | Median MiB |
| --- | ---: | ---: | ---: | --- | --- |
| Episodes | 606 | 514 | 516 | 106 to 102 | 6.3 to 5.1 |
| Shows | 632 | 632 | 632 | 37 to 34 | 2.5 to 1.3 |

**The shows** have a set of their own, `shows`: there are more than a hundred
episodes for each, which would crowd them out. The weekly run leaves the texts
of new and changed shows and the numbers of those taken off. The hourly run
embeds them into rows under `podcasts/found/shows/`. For older exports still
in the queue, the embedding text supplies the words of the description.
The export day, source
file number and piece determine their order, so retrying an older export
cannot supersede a newer change. A second set, `alike`, has the same shows with other
vectors, for [similar podcasts](#similar-podcasts).

The weekly list does not know who hosts a show, which shows it recommends or
what its episodes are about. The build of each episodes' set reads all of that
anyway, so it writes a line a show into a file of the set's own, `about`
(`show-about.ts`). The shows' sets are built from those few files too. What a
feed says of its show therefore counts in the same build as its episodes.

For each show, `about` stores the sum of its unit episode vectors in
`middle` and marks it with `summed: true`. The `alike` build adds these
sums and normalizes once. Normalizing each set separately would give
episodes in a set with diverse topics more weight. Earlier version 2
summaries kept only the direction. The offline build recovers a missing
sum from the set's original `works` rows when it represents more than
one episode and another set contributes to the same show. A single
episode already has unit length. A show confined to one set needs only
its direction. In the four recovered seed sets, all 51,910 shows with
episodes were confined to a single set, so none needed this correction.

An `about` summary alone cannot identify the episodes that a later month
removed or replaced. To build `alike`, the offline job checks every older
set against the `gone` files of all later months, even a month left empty
or embedded with another model. If any such file has entries, the job
streams the older set's `works` in 16 MiB pieces and recomputes its
summary from the surviving vectors. A replacement still counts in its
own month. This can read all older rows once per build. It needs no new
embedding, change to the version 2 seed, or additional interactive reads.
In a local trial over four version 2 seed sets, withholding the first
ten rows of each left exactly 9,563,270 of 9,563,310 episodes. Recounting
from local disk took 50 seconds and peaked at 362 MiB of process memory.
This measures the recount alone, excluding bucket reads and index builds.

A show is mostly looked for by its name, so unlike a book a show
whose title is the search comes first, with a score of 1. Case, accents and
punctuation make no difference, and a leading "the", "a" or "an" only decides
between two such shows. Words are compared whole: "Politically" does not lead a
search for politics. At most three shows lead this way, since dozens share a
title such as "Conversations"; the others are weighed as usual. The set holds
each whole title as one more term, so this costs one page and one short list,
and it finds titles such as "The Business", whose every word is too common to
have a list. An episode titled as the search leads the same way, but its title is
no term: 39 million of them would add much to the files and to the memory a
build needs. Only the titles of the 256 best matches are compared, which come
with their rows.

#### What counts in a podcast search

People look for podcasts by a host's name, by half of a title, in every
language and by a description of what they would like to hear. About 1,500
searches over the trial's shows and a quarter of its episodes said what to
change. Half of them were kept aside while choosing, and the numbers here are
from that half, measured with a prototype of this code.

- **Text without spaces.** Chinese, Japanese, Thai, Lao, Khmer and Burmese
  put no space between words, so a whole phrase was one word that no search
  matched. Such text is now cut into every two characters that follow each
  other. A search for a topic in Chinese found shows in Chinese for 16% of its
  results before and 85% after, in Japanese 42% and 88%.
- **Pairs of words.** Two words in a row are a term of their own, so "Ann Lee"
  is told from a text that has an Ann and a Lee. Titles and names give all
  their pairs, and other text only those between words with capitals. A pair
  adds to a score and takes nothing from a text without it. A middle initial
  may be left out. When an episode query contains several pairs and its
  language is recognizable, pairs with common words in that language do
  not earn this bonus. A two-word query and a search for a show keep every pair.
- **Names.** A word in a title, an author's or a host's name counts as
  four more in the description or notes, and each part is measured against
  its own usual length (BM25F).
- **Hosts.** A show is found by the hosts its feed's tags name. For a host
  named there, the show was the first result in 14% of searches before and in
  90% after, together with the changes above.
- **Words or meaning.** In a search of up to five words, the words are 65% of
  the score and meaning is the rest. In a longer one they are 40%.
- **Language.** A result in the search's own language is 0.1 ahead. The
  language is guessed from the script or the commonest short words. When
  neither tells, it is that of the texts its words are found in, if at least
  80% of what they count is in one language. Nothing is left out for its
  language.
- **Recommendations.** A show that other listed shows recommend is up to 0.05
  ahead, in full from 28 of them.

A show's commonly said title now finds it first in 89% of searches instead of
74%. The price is that results for a topic are on topic a little less often,
97.6% instead of 99.6%, because a pair of common words in a title counts too.
An episode described in other words than its notes use is still rarely found:
18% are among the first ten.

We tried and left out: putting shows ahead that still publish or that have
many episodes, which made topic searches worse, and a word list for each
language.

The language and the recommendations are two bytes of a row that were unused.
The pairs make the files about a fifth larger. The sets' manifest has a version
of its own, which changes when their words or rows do, so a Worker never
searches sets built for another one. The
[offline upgrade](../../tools/catalog/README.md#upgrading-podcast-search-from-version-1)
reads the old inventory and rebuilds every live set from its source rows
before publishing version 2. The search over books is as it was.

**The running month.** Every day at 04:40 UTC an object starts a Container
(`episode-import.ts`, `scripts/episode-job.ts`) that builds the running
month's set again from its rows, and that of the month before on the first.
Should that last build fail, the next two days' builds make it up.
Otherwise up to one closed month with late rows joins a run, oldest
missed build first. A first row arriving for a previously empty month
creates a set before the newer months, so their removals still apply.
The object verifies the marker before accepting a month
outside the calendar window from the Container.
It rebuilds both show sets whenever a month's set is due or new files of
shows arrive. The show files accumulate, so comparing their count with
the count recorded by each build detects even late arrivals.
The Container holds no bucket credentials: it can read those sets' rows and
what the live sets say of the shows through the Worker, and the object copies only the files that the set's own
counts call for, each of exactly the size they say. The set it replaces stays
until the next build, for searches under way. New episodes are therefore
found by search a day later at most; their show's file has them within the
hour. The build is on when `SCHEDULED_IMPORTS` names `podcast-feeds`.

We did not add the new episodes to a live set hour by hour: the rows are
grouped by meaning, so each hour would touch most of the files.

**The first run** is embedded on a workstation. `scripts/seed-episodes.ts`
writes the texts of the episodes `scripts/seed-feeds.ts` found and turns the
vectors back into rows, and `scripts/build-episodes.ts` builds a set of about
six of the 64 parts. The shows go the same way, and their rows into the
bucket. The files under `podcasts/changes/` stay there, since the hourly run
would embed them again.

**Measured** on a workstation with made-up episodes of 150 words of notes;
nothing has run on Cloudflare yet:

| Episodes | Build | Memory |
| --- | --- | --- |
| 300,000 | 2.5 minutes | 1.6 GB |
| 1,300,000 (a full month) | about 17 minutes | 6.8 GB |

The Container therefore has 12 GiB. The builds in the table were made before the
[changes above](#what-counts-in-a-podcast-search). The build now holds the
words as numbers and keeps no text of the rows it has read: 300,000 made-up
episodes take about 1 GB. A real month is still to be measured. A month of builds comes to less than $1
(estimated). A search over two sets with 1.6 million episodes made 49 reads
and took 34 ms of computing; one over ten sets made 80 reads and took 57 ms.
In 20 searches of the 300,000, the groups read held 99% of the ten nearest
episodes. That share will be lower with 36 million, and has to be measured on
real vectors. The 18,294 real episodes above were built and searched by words.

#### Similar podcasts

`POST /catalog/v1/podcasts/similar` answers the shows most like one, for a
show's page. The body names the show by its Podcast Index number,
`{"show": 920666}`, or by the [index key](#identifier-index) of its GUID, its
feed's address or its Apple number, `{"key": "<32 hex digits>"}`. `limit` takes
1 to 50 and is 10 when left out.

The answer is `podcasts`, best first, each with its `title`, a `score` from 0
to 1, and `podcast`: what its [record](#podcast-index-import) says of it, its
feed's address among them, so that a library can offer to follow it without
asking again. A show the catalog does not list is answered 404.

Shows are compared by a vector of their own (`podcast-similar.ts`), which is
70% the middle of all their episodes' vectors and 30% that of the show's text:
a description says little of what a show is like. Of the shows that podcasters
recommend themselves, 9% were among the ten nearest by text alone and 24% by
this vector.

These vectors are the set `alike`, whose only words are the shows' numbers. One
of those leads to a show's row and its vector, so a request embeds nothing and
does not need the model's Worker. The set takes about 140 MB for all shows. A
show listed since the set was built is answered 503 until the next build.

The same show is often published several times, as audio, as video and as an
archive. Titles that differ only by such a word, or by what is in round
brackets, are answered once, and never beside the show asked about.
The reader considers up to twice the requested number of candidates plus
one slot for the show itself. It checks six records at a time, and only
listed shows count toward the limit. Their current titles determine which
feeds are editions of the same show, so a removed feed cannot hide an
edition that is still available.

What a feed recommends itself is in its tags as `recommends`
([Podcasting 2.0 tags](#podcasting-20-tags)). The two are kept apart, since one
is what the show's makers say and the other what we computed.

### Contributions, trust and access

Nodes send signed batches of typed claims (allowlisted fields, from stores
read through a published package). A claim becomes a published value once independent
accounts corroborate it, and a node's weight ramps up over 30 days and is
cut when its claims are contradicted. A claim of one source's own id
(`librivox:47`) also names the plugin's public package, because the label
says what a plugin claims and not who it is. An id leads to an edition once
two libraries state it, whichever package they read it through, and never
joins two editions by itself. A plugin installed from a
path or a private registry sends no such claim. Access tiers follow vested facts
over 90 days, with no penalty for taking more than giving: the Open
Library base and a baseline allowance are free to every install, and
credit raises limits. A plugin that contributes has its own lasting
Ed25519 key, not the node's identity, sealed in the library and used only
to contribute; reads keep the passing keys of [Sign-in](#sign-in). No IP
addresses are stored.

### Fingerprint intake

The first contributions the Worker takes are audio fingerprints
([Audio fingerprints](audio-fingerprints.md)). Three routes take them,
and none publishes anything: they fill the intake database and an inbox in
the bucket, which the fold reads ([Fingerprint files](#fingerprint-files)).

**A lasting key.** `POST /catalog/v1/keys` registers a contributor key. Its
body has the sign-in's shape, signed over
`bookclerk-catalog-register:v1:<route address>:<key>:<at>:<nonce>`, and that
text's SHA-256 must start with 24 zero bits: about 17 million tries, a
minute of work where a sign-in takes a second. The answer is the key's id,
`{"key": "<SHA-256 of the public key>"}`; registering twice changes
nothing. The database keeps the key and the day it registered.

**Signed requests.** Every contribution carries three headers:
`x-catalog-key` (the public key), `x-catalog-at` (seconds since the Unix
epoch, within five minutes of the Worker's clock) and `x-catalog-signature`,
an Ed25519 signature over
`bookclerk-catalog-signed:v1:<route address>:<key>:<at>:<SHA-256 of the body>`.
The Worker looks the key up before it reads the body, so a sender that
never registered has no bytes buffered, and counts the request against the
key's rate limit only once the signature holds, so naming a key cannot use
up its allowance. A request sent twice inside the five minutes is taken as
a second request: it counts against the rate limit again, a repeated offer
is answered as it stands now and renews its ask's hour, and a repeated
upload whose ask the first one closed answers 409. A plugin that lost the
answer to an upload offers the print again and is told `counted`.

**Offers.** A plugin does not upload first. It posts up to 50 offers to
`POST /catalog/v1/fingerprints/offer`, one per audio file of an edition:

```json
{
  "v": 1,
  "offers": [
    {
      "ids": [["isbn", "9780261102217"]],
      "part": 0,
      "parts": 1,
      "algorithm": "chromaprint-1",
      "digest": "<SHA-256 of the print>",
      "hashes": 291000,
      "duration_ms": 36028000
    }
  ]
}
```

- `ids` are the edition's strong identifiers, at most eight, in the
  schemes of the [identifier index](#identifier-index); a title is never
  one. Each is normalized. An offer with an identifier that is not valid
  for its scheme, or with any other field out of bounds, is answered
  `refused` by itself, so one bad store ISBN does not cost a plugin the
  rest of its batch; only a body that is malformed as a whole answers 400.
- `part` and `parts` place the file in its copy. A print is filed under a
  subject, `<scheme>:<value>#<part>/<parts>`, so a single-file copy and
  the same book in forty chapter files are never compared file against
  file. Linking them is the work of the later comparison job.
- The answer is `{"answers": [...]}`, one per offer: `send` (upload it
  within the hour), `counted` (the catalog holds that print and now has
  this key as a witness, without an upload), `full` (the file has the
  prints the catalog keeps, and none gives up its place to this key), `later` (the key has 400 uploads
  outstanding) or `refused`.

**Uploads.** `POST /catalog/v1/fingerprints` takes one print as
`application/octet-stream`: a byte with Chromaprint's algorithm number,
then every 32-bit hash, big-endian, at most 3 million hashes (about 103
hours). Those are the bytes a node hashes into the print's digest, so the
SHA-256 the signature already covers is the digest the offer named. The
Worker accepts the upload only against an open ask of the same key with
that digest and hash count, and answers 409 otherwise: the catalog never
stores a print it did not ask for. A key has one ask for a print however
many offers name it, and the ask collects every subject the print was
offered for, so one upload witnesses them all. An upload closes the ask
for the subjects it found there; a subject offered while the print was
being stored keeps the ask open for the upload that offer was told to
send. The bytes go to
`inbox/fingerprints/<digest>` in the bucket.

**Bounds.** A subject keeps at most four different prints over all keys,
and one key may witness two of them, so junk prints for one book fill four
slots and stop. Both bounds are conditions of the statement that records
a witness, not only of the answer to the offer, so two uploads that arrive
together cannot both take the last place. A print is one object however
many keys or subjects name it.

Four slots that belonged to whoever came first would let four keys made
for the purpose keep every honest print of a book out. So a key that finds
a subject full takes the place of one print: the one whose first witness
registered last, if that was on a later day than the key itself, the
weights of the print's keys do not yet add up to one, and the print is not
published. That print's witnesses for the subject are removed in the batch
that records the new one, and the choice is made again inside that
statement.

A print whose keys' weights add up to one keeps its place. That covers the
print of a library at full weight, so an old key cannot clear out what
established libraries hold, and every print that can vest, so the fold
never publishes a print whose witnesses were removed while it worked. The
weights are counted before any cut, which only protects more. A print an
older key also witnessed keeps its place too.

Holding a place against a library therefore takes keys older than the
library's or thirty key-days a print, four times; that much is not
prevented, and it is what vesting a junk print costs as well. A new library
that loses its place this way is not told; its print counts again when it
next offers it and finds room.

**Same recording.** When a print arrives, or a print the catalog holds is
offered for a subject it was not filed under, the Worker compares it with
the other prints of its subjects and records each verdict once. A verdict
that cannot be reached, because the other print could not be read, does
not fail the upload; it is tried again when either print is next offered. Two prints are
the same recording when their lengths agree within one percent and fewer
than 20 percent of their bits differ at the best of nine alignments (up to
four hashes either way). Measured over 993 books, re-encoded copies differ
in at most 9 percent of their bits and the closest different book in 34
percent.

**Vesting.** A print is vested for a subject once at least two keys have
witnessed it, or prints that are the same recording as it, and their
weights add up to one. A key's weight grows evenly from nothing on the day
it registers to one after 30 days, so two keys minted today vest nothing,
and a new library's print vests beside an established one's. A subject
whose prints are not all one recording is in conflict; each group of its
prints vests or not by itself. Until a print is vested it
is in no published file.

**Cutting weights.** A key that is often contradicted counts for less.
When the fold weighs a subject it marks each of its keys
(`fingerprint_key_marks`, `tools/catalog/migrations/0003_marks.sql`):

- **upheld**, when a print the key witnessed for the subject vested;
- **contradicted**, when no print it witnessed vested, while a recording
  did vest that at least three keys witnessed and more keys than any
  recording of its own. Two keys can vest a print, but two keys are not
  enough to mark a third as wrong, and two recordings that both vest are
  two editions under one number, which contradicts nobody.

A key's marks follow the subject: they are replaced each time the fold
weighs it, so a key is upheld again once a verdict or more witnesses
settle the conflict its way. The fold writes the new marks over the old
ones and only then removes those of keys it no longer marks, so a run
that dies halfway never leaves a subject without the marks it had.

A key keeps a share of its weight: one, less four times the share of its
editions it is contradicted on, counted among the editions it is marked
for. An edition counts once however many files it has, and as
contradicted when the key is contradicted on any of them. A library with
one wrong edition in a hundred keeps 96 percent; a key
contradicted on a quarter of its editions keeps nothing. The share, not
the count, because honest libraries are contradicted now and then: a
file tagged as the wrong book, an edition sold under another's number.

A key that keeps nothing is no longer one of the two a recording needs.
That is where the cut bites hardest, because any key beside an
established one otherwise adds up to one: a cut short of that only
matters between two keys that are both new or both cut. What such a key
witnessed can still vest through others, which marks it upheld and gives
it weight back.

A cut changes what vests from then on. Prints already published stay
published; withdrawing them is not built. The numbers (three keys, four
times the share) are a first setting, not measured against real
contributions, of which there are none yet.

**What the database keeps.** Keys, asks, which key witnessed which print
for which subject, the comparison verdicts
(`tools/catalog/migrations/0001_intake.sql`) and each key's marks. Times are kept as whole
days, with one exception: an ask's expiry is kept in seconds, because it
bounds an hour, and so says when its key last offered that print. The
upload removes the ask. An ask that lapses instead stays until its key
next offers anything, or until the fold removes it an hour after it
lapsed. No IP address is stored, and a print is never published with its
witnesses. The first deploy creates the database, and every deploy applies
the migrations it lacks. Without the binding the three routes answer 503.

### Edition claims

Open Library describes few audiobooks: narrators, runtimes and store numbers
are mostly missing. The stores a library's accounts buy from know them, so a
library may tell the catalog what each of its stores says about an edition.
It signs the claims with the same key, headers and rate limit as its
[fingerprints](#fingerprint-intake).

`POST /catalog/v1/claims` takes up to 100 claims in a body of at most 1 MiB:

```json
{
  "v": 1,
  "claims": [
    {
      "kind": "edition",
      "source": "bookclerk/bookclerk-plugin-source-audible",
      "ids": [["asin", "B0036I54I6"], ["isbn", "9780261102217"]],
      "data": {
        "title": "The Hobbit",
        "authors": ["J. R. R. Tolkien"],
        "narrators": ["Rob Inglis"],
        "publisher": "Recorded Books",
        "published": "2012-10-02",
        "minutes": 683,
        "language": "en",
        "abridged": false,
        "media": "audio",
        "series": [{ "name": "Middle-earth", "position": "0.5" }]
      }
    }
  ]
}
```

- `source` is the public name of the package the store was read through:
  `bookclerk/<package>` for a plugin Bookclerk ships, else
  `npm/<package>`, `cargo/<package>` or `pypi/<package>`. It is taken by its
  form, not from a table, so a new store plugin needs no change here. A
  plugin installed from a folder or another registry has no public name and
  sends nothing: its name could say whose library it is.
- `ids` are one to eight ASINs, ISBNs and ids of the store's own
  (`["librivox", "47"]`). OCLC, LCCN and Open Library numbers are refused,
  because no store gives them: a library can only have looked them up, and
  a catalog that took them back would confirm its own guesses. LibraryThing
  numbers are refused because they name works. LibriVox numbers are taken
  only from the plugin that reads LibriVox, because the facts join the
  record of the catalog's own import; `source` is the sender's word, so this
  stops mistakes, not lies. Every other label is open to every package.
- `data` holds a title and any of the fields above and `subtitle`. A field
  the store does not give is absent. There is no price, description,
  cover, account or patron, and a field the catalog does not know is
  refused. Texts are composed (NFC) with their white space collapsed, so
  that two libraries can state the same.
- The answer is `{"answers": [...]}`, one per claim: `accepted`, `known`
  (16 other keys, none younger, have stated the edition, which is enough;
  an older key replaces the youngest, so sixteen new keys cannot shut out
  the rest), `later` (this
  key has 50,000 claims, or four stores' word about this edition) or
  `refused`. A claim that breaks a rule is refused by itself, and only a
  body malformed as a whole answers 400.

**One edition, one leading identifier.** A claim is filed under its first
ASIN, else its first ISBN, else its first store id, and never under several:
an abridged and an unabridged edition can share an ISBN, and their facts must
not mix. The database keeps one claim for each edition, key and package, and a
later one replaces it, so there is no time in the body: the day it arrived is
kept. The plugin sends a claim when it differs from the last one it sent for
the edition and store, but nothing it said in the last week: two listings of
one edition that disagree would otherwise replace each other every day.

**Vesting, fact by fact.** Each fact, and each identifier, vests by itself
under the fingerprints' rule: at least two keys state the same value and their
weights add up to one. The two may have read different stores. A key counts
once however many stores it read. Of two values that vest, the one most keys
state is published. An edition is published once its title has vested. A fact
stays published until two libraries say otherwise, and what one library alone
said is in no file. A key whose prints were contradicted keeps as much of its
weight here as there, and one that lost all of it is not heard. Claims do not
change the weight of a key themselves yet.

**The fold.** An hourly cron of its own, at 47 past, weighs the editions whose
claims changed, under a lease of its own (`leases/claim-fold`). It reads at
most 4 million characters of claims at once. An edition whose leading identifier
Open Library already has keeps that id, and the facts join its record. Any
other gets an id derived from its leading identifier: a LibriVox recording
the one its import gives it, the rest one of their own (`claim:asin:…`). It is
linked to a work when an edition with one of its identifiers _and_ the same
title belongs to exactly one, so an ISBN printed on two books links nothing.
The link goes again when a corrected title or a new base undoes that match.
An identifier the base has goes on leading to the base's edition.

When a new Open Library base goes live, the fold places the published
editions again with what time is left after the changed ones: the base may
now have an identifier or the work. An edition keeps its id. If the base got
its leading identifier meanwhile, the facts are published under both ids,
because libraries may already hold the first.

The rows of the published files are kept in D1 with the version of the file
each belongs to. The set has 256 shards of records and 256 of identifiers
under `contributed/`. A shard whose rows changed is written whole under a new
name, at most 128 a run, and `contributed/manifest.json` is replaced last, so
a run that stops anywhere is finished by the next. The shards that have waited
longest are written first, records before identifiers, so shards that change
every hour hold up no other. A replaced file is deleted
once no reader can still hold the old manifest.

Lookups read the contributed index after the base's, and a record's answer
carries what the stores say as `contributed`: the facts, the identifiers and
the packages behind them. An edition only stores describe answers with
`"source": "contributed"`. In `resolved` a contributed value goes before Open
Library's, LibriVox's and Wikidata's, field by field, and what no library
states stays theirs. It also holds the contributed `title`, `subtitle`,
`authors` (as names), `publisher`, `language` and `abridged`, for which `data`
keeps the import's own statement. A LibriVox length in seconds stays when it
rounds to the minutes stated, since it says the same more exactly. Works and
people have no claims yet, so there the imports lead.

A claim nobody has stated for 400 days is deleted from the database; what it
helped publish stays.

### Fingerprint files

Vested prints are published as a set of their own, under `fingerprints/`
and `postings/`, with the manifest `fingerprints/manifest.json`. The set
grows in layers: a run of the fold that finds newly vested prints writes
one layer and never changes an older one, so every file but the manifest
is written once and cached for good. Layers are few because they are
[merged](#merging-layers).

A layer has three kinds of file:

- `fingerprints/<layer>/prints.parquet` lists the layer's prints, sorted
  by digest in row groups of 256: the digest, the number of hashes, and
  the subjects the print vested for. A print's row number is its number
  in the layer's postings.
- `postings/<layer>/<shard>.parquet` is the index from hashes to prints:
  one row for each hash of each print the layer indexed, with the print's
  number and the hash's position in it, sorted by hash in row groups of
  4,096. A layer cuts the hash space into shards by a hash's leading bits
  (as many bits as leave about 260,000 rows a shard, from 1 to 12) and
  stores the bits below them, delta packed.
- `fingerprints/prints/<digest>` is the print itself, the bytes that were
  uploaded. It is not under a layer, because a print is indexed once.

Readers treat these files as downloads, not as their own output. Row
counts and page sizes are checked before anything is sized by them, and
pages are unpacked by the Worker's own Snappy decoder (`snappy.ts`),
which checks every length in a stream: the Parquet library's decoder
does not, and a damaged page of a few hundred bytes kept it busy for
seconds.
Every other Parquet file the Worker reads back (the identifier
index, name and record files, vectors) has its pages unpacked the same
way, and a page that claims more than 16 MiB is refused.

Silence is left out of the postings. Chromaprint gives it one hash
(627964279), which was 0.13 percent of all postings over 993 measured
books and says nothing about which book a clip is from.

**The fold.** A cron runs the fold every hour. A run:

1. Takes a lease from the `CatalogClaims` object, for 15 minutes. B2
   cannot refuse a second writer of the manifest, so only the run that
   holds the lease may replace it. Unlike a claim, a lease ends, so a run
   that died does not block the next. A run gives the lease up when it is
   done. Before it replaces the manifest it renews the lease, which the
   object refuses when another run has taken it since: the run then
   leaves the manifest alone, even if that other run has finished.
2. Removes asks that lapsed more than an hour ago.
3. Reads the queue of subjects that are due, 900 at a time, and applies
   the vesting rule to each. The intake queues a subject in the same
   write as each witness, and as each verdict on two of its prints, so a
   run reads what changed and never the whole witness table. The migration
   that adds the queue fills it with the subjects witnessed before it.
4. Reads each newly vested print from the inbox, checks its digest and
   copies it to `fingerprints/prints/`. A print it cannot read is left
   out and tried again the next day, so that it does not take its place
   in every run's bounds ahead of the prints that can be published.
5. Writes the layer's postings and its prints file, takes the lease
   again, and then adds the layer to the manifest.
6. Records each published pair of print and subject in the database
   (`fingerprint_folded`, `tools/catalog/migrations/0002_fold.sql`),
   replaces the marks of the keys of each subject it weighed and
   settles the queue: a subject where nothing more can vest leaves it, one
   whose print waits on its keys' weights or on a verdict, or could not
   be read, is due again the next day, and one whose print did not fit the run stays due.

The pairs are recorded last, so a run that dies after the manifest is
written publishes them again in the next layer rather than losing them. A
print listed twice is one print to a reader.

A queued subject carries a version that rises each time it is queued, and
a run changes a subject's place only at the version it read, so a witness
or a verdict recorded while a run worked keeps the subject due. A subject
with a print that has not vested 60 days after it was last queued leaves
the queue, so prints that will never be corroborated are not examined for
ever; another witness queues it again, and so does a verdict reached late
because a print could not be read when its witness was recorded.

A print that vests for a second subject after it was indexed gets a row
in a later layer with the new subject and no postings. Readers join a
print's rows across layers.

A run indexes at most 3 million hashes, about 100 hours of audio, because
the postings are sorted in the Worker's memory; the rest wait an hour. A
row lists at most 256 subjects, and a print with more gets further rows
in later layers. The intake keeps its rows: witnesses still bound what a
subject and a key may add, and still answer `counted`.

Every read looks in each layer, so the manifest names at most 16, and the
fold stops adding layers there.

### Merging layers

Layers are merged so that they stay few (`fingerprint-merge.ts`). The
merge runs after each fold and every ten minutes between folds, under the
fold's lease.

**Which layers.** A layer's tier is set by its postings: below about 4
million is tier 0, and each tier above holds four times more. When a tier
has four layers that no merge names, its oldest layers (up to eight) are
merged into one. Small layers so become one layer of the same tier or the
next, and a posting is rewritten once for each tier it rises through, not
once for each fold. The manifest records each layer's postings for this.

**How.** A merge is more work than one run may do, so the manifest
records it and each run takes it further:

1. Starting a merge writes the new layer's prints file from its sources'
   prints files. A print that several sources list becomes one row with
   the subjects of all of them. The new layer is named `m` and the
   manifest's sequence, which then rises, so no two layers share a name.
2. Each run writes the next postings files of the new layer, one shard at
   a time: it reads the source shards that cover the shard, changes print
   numbers to rows of the new prints file, sorts, drops a posting two
   sources both hold and writes the file. The new layer has as many shard
   bits as its postings call for and never fewer than a source has, so
   one shard of the output reads one shard of each source. A run stops
   after about 4 million postings and records which shards are written.
   The smallest merge goes first, and up to four are recorded at once.
3. When every shard is written, the run puts the new layer in the
   manifest where its oldest source stood and moves the sources to a
   list of retired layers. A reader sees the sources or the new layer,
   never both.
4. A retired layer's files are deleted an hour later, at most 500 files a
   run. Readers hold a manifest for five minutes, so none still reads
   them.

A run that dies loses only what it had not recorded: the next run writes
the same files again, with the same bytes, because a merge's name fixes
its sources. Source files are read whole and checked as they are read
(rising digests, hashes inside the shard, print numbers the layer has),
and a merge whose sources are missing or do not match the manifest stops
with an error rather than publish a layer that answers less.

A merged row keeps at most 256 subjects, the first in order. A print
with more keeps them all in the intake's record of what was published;
answers list at most 64 and say when there are more.

**What this does not reach.** The merge runs in the Worker, so it is
bounded by what a run can hold and do:

- A merged shard is sorted in memory, so a merge is planned only while
  its layer would average at most about a million postings a shard, 4.3
  billion postings in all (about 15,000 ten-hour editions). Layers past
  that are left as they are, and once they fill the manifest the fold
  stops. A set that large needs its top layers rebuilt outside the
  Worker, by a job like the imports, which is not built.
- The average does not bound one shard. Hashes need not spread evenly (a
  print may repeat one hash, or keep to one corner of the hash space), and
  a layer has at most 12 shard bits to cut them with. A run therefore
  sorts a shard in buffers of about a million postings, reads its sources
  one file at a time and keeps only small ones between shards, so its
  memory is the same whatever the files hold. When the sources hold more
  for one shard than the buffers do, the merge is given up: what it wrote
  is deleted, and its sources are marked `apart` in the manifest and left
  out of later merges, where they count against the 16 layers for good.
- A prints file is read whole, which the bucket reader allows up to 64
  MB.
- A run's time for 4 million postings is not measured on Workers, only
  in tests with small layers. The bound is one constant.

The fold publishes at most 3 million hashes an hour and the merge keeps
pace with that.

Alternatives considered:

- **One generation, rewritten each fold.** No layers to merge on read,
  but each fold would rewrite files that grow with the whole set: at a
  million editions a shard of the postings is hundreds of megabytes.
- **Postings in D1.** A million editions are about 290 billion postings,
  far past any D1 database.
- **A print's hashes inside the prints file.** One file fewer to read
  when a clip is checked, but a ten-hour print is over a megabyte, and
  the check needs only the 700 bytes around where the clip lies.

### Matching

Two routes read the fingerprint set. Both take the bearer tokens and rate
limits of the other read routes, and both answer 503 until a manifest
exists.

**By digest.** `POST /catalog/v1/fingerprints/lookup` takes the body of a
[lookup](#access-one-batching-worker), up to 50 prefixes, each the first
20 bits of a print's digest:

```json
{ "prefixes": ["1a2b3"] }
```

The answer lists every published print under each prefix as
`[digest, hashes, subjects, more]`, joined across layers, with the
manifest's `sequence`. A node hashes its own file, asks for the prefix and
keeps the row that is its own, so the Worker learns a group of prints and
not the file. `subjects` holds at most 64 and `more` says when there are
others; `truncated` lists any prefix whose read was cut short (two row
groups a layer).

This is the cheap question, and the common one: a library that holds the
same file as another gets its answer from two cached blocks a layer.

**By clip.** `POST /catalog/v1/fingerprints/match` takes a clip as
`application/octet-stream` in the bytes of a print: the algorithm byte,
then 60 to 1,000 hashes (about 7 seconds to 2 minutes). The index
proposes and the print decides:

1. Up to 64 of the clip's hashes, spread evenly over it, are looked up in
   every layer's postings. Silence and repeated hashes are skipped. Each
   place a hash occurs votes for a print and for where in it the clip
   would start.
2. The clip is compared with the stretch of each of the eight
   best-supported prints, read from the print by range, at nine
   alignments. A print is a match when fewer than 20 percent of the bits
   differ over at least 60 hashes, the same bound as the intake's.
3. If nothing matched, the rest of the clip's hashes are looked up, to
   128 in all, and the best-supported prints not yet compared are.

The answer lists each match's digest, `offset_ms` (where in the file the
clip starts), `error` (the share of differing bits), its subjects from
every layer, and `truncated` when the lookups hit their bound of 128 row
groups a layer.

The numbers come from the measurement over 993 books: 64 exact lookups
found 99 percent or more of 20-second clips re-encoded three ways and 96
found all of them, re-encoded clips differed from their print in 3 to 9
percent of their bits, and the closest wrong book in 34 percent.

A clip is sent whole, so the Worker sees it, as it sees what an agent
sends over MCP. It is used for the one request and never logged or
stored.

Not measured yet, and so not promised: clips recorded through a
microphone, and copies of one title from two stores.

### Contributed taste

None of this is built. It is designed for about 2,000 users, of whom only
some opt in, and its cost must not climb if there are many more.

Each opted-in patron's library sends a set of up to 50 works the patron
liked (finished, or rated four stars or more), by catalog id. The library
drops some at random and adds some decoys before it sends. It never sends
a taste vector: with 10,080 candidate books, a simple search recovered 98
percent of the books behind a five-book interest from its vector, and
noise strong enough to hide them made the vector useless.

These rules keep a set from pointing back to a person:

1. **One period counts at a time.** Sets are sent again each month under a
   new token, so tokens from different months are not different people. A
   new period's sets replace the last period's.
2. **One library sends for a person.** A person's likes follow them to
   every [linked library](library-catalog-network.md), so only one of
   those libraries sends the set.
3. **Tokens are blind-signed.** The issuer checks the account and its
   allowance, and cannot tell later which set used the token
   ([RFC 9578](https://www.rfc-editor.org/rfc/rfc9578)).
4. **Ratings are never joined into taste.** A rating row carries an id that
   stays the same for a patron, so a patron's rows together are a liked
   list with no noise.
5. **Noise is kept, not drawn again.** The library remembers what it
   dropped and which decoys it added, because the average of several fresh
   copies shows the real list.

#### Taste layer

The sets train one 384 by 384 matrix, the size of the book vectors.
Multiplying a vector by it moves books closer that the same people liked.
Only Discover's ranking uses it, beside the plain vectors. Search, similar
books and stored vectors do not change, so a new layer rebuilds nothing.
A layer belongs to one embedding model and revision, and is trained again
from the same sets when the model changes.

Measured on public reader ratings of 7,755 popular books, as the share of
a reader's hidden liked books found in the top 20 (average of three
splits):

| Ranking | All books | Authors new to the reader |
| --- | --- | --- |
| Vectors alone | 0.18 | 0.03 |
| With a layer from 200 patrons | 0.21 | 0.09 |
| With a layer from 500 patrons | 0.22 | 0.10 |
| With a layer from 2,000 patrons | 0.23 | 0.12 |
| 500 patrons, with Open Library rating counts | 0.23 | 0.13 |

Real libraries hold less popular books and shorter lists, so expect less:
with 15 likes per patron, 200 patrons added almost nothing.

- **A layer is published when it helps.** Each one must beat no layer on
  held-out sets. There is no minimum number of sets: in the test a layer
  from 100 patrons already helped, with 50 likes each.
- **Knowing who took part is an accepted risk.** Someone who already knows
  most of a reader's likes can test whether that reader's set trained a
  small layer. In practice that is another patron of the same library, who
  can see those books anyway, and the test shows only that the reader took
  part.
- **It trains on a schedule in a Container,** as the Wikidata import does.
  Training took about 40 seconds on one CPU core. A plain JavaScript
  version took 504 CPU seconds, gave a weaker layer and used about as much
  memory as a Worker may have. Training takes a fixed number of steps over
  a sample of the sets, so its cost stays nearly flat as they grow.

Neighbour lists ("readers who liked this also liked") are not built for
now. A pair may be published only when at least 20 patrons share it, and
at 10,000 patrons only 9 percent of books had ten such neighbours. The
same sets can feed them later.

#### Rating counts

How many people rated a book helped the ranking above; the average rating
did not. The two are kept apart: counts are a small popularity signal in
Discover's ranking, and averages show quality.

- **Open Library's counts are published.** Its monthly ratings dump is
  about 10 MB, and held 1.08 million ratings of 714,327 works in November
  2026, 19,658 of them with five or more. Only the count and the average
  per work are kept.
- **Store counts stay on the node.** A library may rank with the ratings
  its own plugins fetched. They are not a contributed claim: some sources'
  terms restrict collecting or sharing them.

### Data and licensing

- The catalog's own dataset (merged, corrected and contributed facts) is
  offered under the project's terms of service, not CC0. Open Library's
  and Wikidata's dumps stay CC0 at their source; the project may sell
  access to its dataset to support itself. Descriptions and reviews keep
  their own terms.
- Patron reviews and ratings are opt-in per patron, under a pen name,
  CC BY 4.0. They land on the edition and roll up to the expression and
  work; aggregates show only with at least five raters.
- Taste signals are opt-in per patron, asked in Discover, and leave the
  node only noised and under one-time tokens. The question says that they
  also train the project's models. See [Contributed taste](#contributed-taste).
- Store descriptions are chosen by fixed rules: language, level,
  corroborated publisher copy, untruncated, then store rank. Open
  Library's description is the fallback where no store description is
  corroborated; it is CC0 at its source but is served as a description
  entry like the others.
- LibriVox's recordings are in the public domain. The feed states no
  licence for its text, so the import keeps the facts (titles, credits,
  lengths, genres) and leaves out the descriptions, which volunteers
  write or copy from elsewhere.
- Wikipedia plot summaries and people's bios (their articles'
  introductions) are stored with the Wikidata rows under
  CC BY-SA 4.0, Wikipedia's own licence, with the article title and
  revision for attribution. They are carved out of the terms of service
  like the other descriptions: anyone serving one must credit the
  article and keep the licence.
- Transcripts are never shared; they stay on the node. Embeddings and
  fingerprints may be shared later.
- Covers and samples are links to public media that the node fetches,
  never hotlinked.
- Podcast Index's weekly export decides which podcasts are listed (see
  [Podcast Index import](#podcast-index-import)). Its API is not copied or
  offered again. Episodes are not in the published files yet.
- v1 looks up identifiers only. Search by meaning over embeddings may come
  later; there is no text search on titles.
- Catalog packs (bulk downloads) are not part of v1: nodes look books
  up in batches instead.

### Node side

Nodes reach the catalog through a first-party `catalog` plugin: a
metadata provider that looks identifiers up and contributes what the node
knows about its store copies. Its ABI additions land
in the plugin contract and all three SDKs together.

The read side is built
(`crates/bookclerk-plugins/optional/metadata-catalog`): `lookup` by ISBN,
ASIN, Open Library id, Hardcover number and any other source's own id,
`passages` from the plots and `person` from the
bios. `editions` places up to 50 identifiers under their works in one
lookup and as many record reads as their runs need, and lists each work's
audio editions from the work's own record. The host asks for 20 at a time,
at most seven requests, so the plugin's spacing fits the call's time limit.
A book whose records the service cut short is left out of the answer, and
the host keeps the placement it had. A record found by an identifier
names itself with the `catalogEdition` and `catalogWork` schemes of the
plugin contract; the host keeps the work's id as a work identifier, so two
editions the catalog puts under one work join, as they do by an Open
Library work id. A translated work's record also names the original's id,
so the library joins the two works. A LibriVox recording in a work's audio
editions carries its number as a `sourceEdition` identifier, and the LibriVox
storefront reports the same one, so a book added from the store meets its
catalog record. Vectors taken from the catalog
come next. `search` answers a title and author through the title's exact key in the
lookup route, not the names route, which would see the title: the plugin
reads the works of a run of at least four titles, compares the author
itself, and returns records without identifiers or person ids, so a match fills
gaps and never decides that two works, or two people, are one. The plugin ships its own copy of the
normalization, id and sign-in rules, and
`tools/catalog/plugin-contract.test.ts` holds the two sides together.

With `X-Catalog-View: titles`, one lookup prefix can answer the search in
one round trip. The header reveals that this is a title search. The only
query value sent is the same five hex digits as before. The Worker returns
all exact title rows under that prefix and the work and author summaries
they reference, including aliases. The plugin applies the same run,
candidate limits, ranking and author comparison locally. It sends no
follow-up for a miss or a matching author. Access tokens and tier limits
apply before either lookup path.

The [offline title build](../../tools/catalog/README.md#title-index)
keeps a snapshot map and immutable shards in B2. A shard depends on its
exact title rows, work summaries and the first six credited people of each
work, including missing references. A change of alias rewrites every shard
using that person. Reads take two cacheable ranges and one extra range
when an isolate first reads a map. A page larger than 1 MiB, an invalid
page or a mismatched snapshot falls back for the whole prefix.

The snapshot tracks Open Library, Wikidata and LibriVox. The current
edition fold publishes edition identifiers, editions and work-to-edition
links. None enter the title projection. Podcast names use their own scheme.
Advancing either source therefore leaves the title snapshot usable.
If the fold begins publishing title rows, work descriptions or person
names, include that layer in the builder and snapshot identity before
enabling those changes. Full records continue to read the live layers.

The plugin also contributes the fingerprints of store copies
([Contributing audio fingerprints](fingerprint-contribution.md)), which
`tools/catalog/plugin-contribution.test.ts` checks against the intake
routes. It offers them only under the ISBN or ASIN that is the copy's own
store's number for the edition, since the library does not record who gave
an edition its other identifiers. In the same hourly run it states what the library's stores say about
their editions ([Edition claims](#edition-claims)). It reads them from
`env.LIBRARY.listings`, which leaves out every identifier the store itself
may not have given: the library keeps one set of identifiers for an edition,
and a lookup may have added an ASIN it found by the title. The same test
reads what the plugin states of thousands of altered listings with the
Worker's own parser.

`lookup` answers a recording's narrators, its length and whether it is
abridged, from LibriVox or from what stores say.

## Consequences

- Running costs stay near the Workers Paid plan's included usage: about
  $5 to $10 a month with storage and imports, and every read is counted
  against a key.
- Updates to the base wait for the next import; node contributions
  appear within an hour of vesting through the delta files; ratings and reviews at once through D1.
- Every untrusted boundary here (dump lines, gzip data, identifiers, and
  contribution bodies and headers, and later the plugin's reads) ships with fuzz
  tests in the Worker's own language, checked against an independent
  oracle: `inflate.ts` against `node:zlib`, `ol-dump.ts`,
  `librivox-feed.ts`, `podcast-export.ts`, `identifiers.ts` and `names.ts` against independent
  checks of their output.
- A node's lookup is one Worker request per batch of up to 50; the Worker
  takes a cached footer and one or two cached range reads per lookup.
- The licensing questions (terms of service for the dataset, database
  rights, the contributor terms, descriptions, reviews and
  the reuse of Open Library and Podcast Index data) go to legal review
  with the contributor agreement.

The title rollout uses the [temporary Cloudflare benchmark](../../tools/catalog/README.md#cloudflare-title-verification).
It exercises the production lookup code with isolated sign-in credentials
before selecting a snapshot for the public hostname.

### Public metadata filters and semantic reads

Explicit metadata queries use the authenticated JSON route
`POST /catalog/v1/fields`. They disclose the submitted terms to the Worker.
The client must keep private title and identifier queries on their original
prefix paths. No query text is logged. Only allowlisted public values feed
the index, including contributions after agreement. A transcript flag
reports link availability. Raw transcripts and intake rows stay out.

[Build and rollout](../../tools/catalog/README.md#public-metadata-filters)
use independent immutable collections with bounded replacement files.
A query pins its cursor to the selected generation. Publication and
selection are separate. Missing selected files fail closed to avoid
resurrecting superseded hits.

Search reads cluster centers only for compatible query vectors. Requests
share parsed centers and deletion sets within an isolate. Pending I/O stays
with its originating request. Adjacent word hits use one range and are
scored in the original order.

### Pinning podcast search to its source

A recovered search set and its show catalog have one deployment pin.
Even a search needing only the episode files first verifies both manifests.
The show state named by the catalog is checked against the build inputs
during staging. A different state would make unchanged shows look changed.
Show pages read only the pinned namespace. A missing page returns 404.
The hourly change list is unavailable while pinned, so a library keeps
its live cursor. Show and episode metadata filters verify the pair and
use their separately selected public projections. Book filters need no
podcast reads.

Any configured pin suspends new podcast imports, feed workflows, hub
callbacks, embedding and transcript consumers. A pending import or search
build stops at its next tick. The live files stay in place. Contributions
can still vest in D1. The [operator guide](../../tools/catalog/README.md#paired-podcast-release)
covers verification, release and rollback.
