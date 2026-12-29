# ADR: Copy sources

- **Status:** Accepted
- **Date:** 2026-11-30
- **Related:** [Library catalog network](library-catalog-network.md),
  [Control plane](control-plane.md),
  [Library data model](library-data-model.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

A book reaches a node's storage in four ways, and today they work in three
different ways:

| Path | How it works |
| --- | --- |
| Store to node | The storefront streams role-tagged files and the node's acquire packages them. |
| Library to branch or clerk | The branch's acquire asks the library for its copy and runs it through its own pipeline. |
| Branch to library | The branch packages the book and uploads finished files under the library's keys (`upload.grant`). |
| Destination to destination on one node | The acquire copies the primary audio key between backends. |

Only the first two let the receiver decide how its files are named,
recorded, compared and converted. The upload path names files on the
branch and makes the library check those names, which is where the
name, extension and truncation checks of #314 come from. The copy between
a node's own destinations moves one file, so an edition in parts, an
extra copy or a store record needs a store fetch, and a destination added
after a branch acquired a book never gets it (#689).

The library-to-branch path took only a copy held as one audio file,
because the files were listed by storage key and the key order of parts
need not be their playing order.

## Decision

### 1. Every copy into storage goes through the receiver's acquire

A **copy source** stands beside the storefront as a place the acquire
pipeline takes files from. A store, the library, a branch and the node's
own destinations all reach storage the same way:

1. **Copy offer.** The holder describes one edition's copy: each file with
   its role, its place in playing order for audio, its size and the probe
   of audio it has probed.
2. **Copy stream.** The receiver pulls each file, resumable by byte
   offset.
3. **Receiver's pipeline.** The receiver runs its normal acquire with the
   offer as its fetched files: it converts only what its outputs need,
   names every key itself, records the files and keeps the better copy by
   probe.

The source order is the node's own stored copy, then a library or branch
copy from the same store, then the store.

### 2. An offer carries the whole edition, in playing order

A copy offer lists every file of the copy the holder's main output made:
the primary audio, every part, the cover, the companion PDF and the
store's catalog record. The holder numbers the primary audio 1 and its
parts 2 to n (`track`), in the order its own player plays them, so the
receiver never infers order from names. A copy with parts that are not
numbered 1 to n is malformed, and the receiver fetches from the store.

### 3. Store records: the catalog record yes, clips never

A copy carries the store's catalog record (`.metadata.json`) when the
holder has it and the copy is from the receiver's own store. The account's
clips and bookmarks are never carried: they belong to the store account
that downloaded them, and a receiver that wants them asks its own store.

A storefront that declares `catalog.storeRecords` hands those records back
without the audio. The receiver takes the copy, stores it, and then asks
the store for what it lacks: the clips, and the catalog record when the
copy had none (#1510). That is one store call and counts against the
account's pace. A failure is logged and leaves the title stored without
the records. A storefront that doesn't declare it isn't asked after a
library's copy, so the title has no clips there.

### 4. A branch sends packaged files by default

When the library takes a branch's copy, the branch offers files already
packaged in the library's main format, so the library only names and
records them. A library can opt in to raw store files instead and package
them itself. The library may ask a branch to fetch a book only to take its
copy, as branch acquire jobs do now.

### 5. Format requests follow one set of rules

A receiver can ask for a format the holder does not store. The holder
answers with a stored copy in that format, offers to convert in its
confined media worker within its capacity share, or says it can't. Lossy
is never offered as lossless, and a converted copy carries its real probe.
The same rules apply between libraries, with conversion for another
library counted against the holder's own capacity share.

### 6. The offer is an untrusted boundary

An offer is untrusted bytes, like a store fetch, however trusted its
sender: it goes through the same scratch budget (its staged files hold
room in it from the grant on), the confined probe and
the fuzzed frame checks (`copy_granted_problem`, `copy_offer_problem`, the
`node_frame` and `clerk_socket_frame` fuzz targets). An audio file's
probe can list its streams (track, language, role, codec, bitrate and
running time, at most 32; see [audio streams](audio-streams.md)): they
are the sender's word too, checked with the frame and used only to
choose between copies, and the receiver probes what it stores.

None of this proves that the audio is the book it is offered as. The
library therefore records which branch, and whose, each stored copy came
from, carries that to every copy made from it, and shows it to Owners and
Administrators. An offered copy fills a gap only: a title the library
already acquired is refused, so a branch cannot replace audio the library
downloaded.

## Consequences

- The library-to-branch path takes editions held in parts and the store's
  catalog record now; a copy listing chapter files beside a whole-book
  file still comes from the store.
- Playing order is recorded, not read from names: an acquire notes each
  audio file's place among the title's files on a destination
  (`edition_files.play_order`), and the player, copy offers, copies within
  the node, a convert and chapter alignment all use it. A row without a
  place (a file from before the column, or one Bookclerk didn't write)
  orders its copy by name, with numbers in names compared as numbers, so
  `Part 2` plays before `Part 10`.
- A same-store copy with no catalog record is not taken when a destination
  the acquire writes keeps the record (`save_metadata_json`) and the store
  can be asked, since the record then has no other way in. A node's own
  stored copy and an offered copy are taken as they are: the plan of the
  first already weighed the record, and the second's acquire asks no
  store.
- A title is downloaded from its store at most once per acquire. When a
  copy from another store beats the download, the download stays in
  scratch until the copy is stored, and is used if the copy fails to
  package. Without the room for that, the download is kept instead of the
  copy.
- A copy's single MP3 or Opus file bound for the same format is never
  encoded again to place a provider's chapters: they are written as tags.
- An offer carries the chapters the store listed for the title beside the
  files (`chapters` on the primary audio). A branch whose own destination
  keeps the store's files untouched may offer audio that embeds none, and
  the library then has them all the same. It uses them only for such
  audio. The branch does not tag its own `original` copy to carry them,
  since that copy keeps the store's bytes.
- Copies within a node use the same path: with `sync_missing`, a
  destination that lacks a title stored in parts, or that takes another
  copy or the catalog record, is filled through the acquire from another
  destination's stored copy, not from the store (#689). Clips, and a
  record no stored copy has, are then asked of the store alone
  (decision 3); only when the storefront can't answer that is the title
  downloaded again for them. A run that cannot ask the store fills
  the audio with whatever record and cover the copy has. A destination
  still owed a safety-net copy ([audio streams](audio-streams.md)) waits
  for a run that can, unless the store ended the account's access.
- A branch is a copy source for its library: it offers the copy it made
  for the library's primary destination (`copy.offer`), streams the files
  to the library's upload endpoint, where the receiving node keeps them
  aside, and the commit runs the library's own acquire on them, answering
  `taking` until it ends. A library that predates offers answers
  `unsupported`, and the branch's title fails until the library is
  updated.
- Format requests between a branch and its library come down to the
  source: the branch offers the best one it has, its packaged primary
  copy when it is an M4B remuxed from the store's audio (and, when the
  primary does not fix up tags, no destination keeps a CUE sheet or flat
  chapter list, which the library rebuilds from the audio's chapters),
  else the store's audio as delivered (tags fixed up) with the packaged
  copy's companion files, and
  the library's acquire makes every destination's format and copy from
  it. That acquire never encodes audio again when it is already the
  copy's encoding at or under the copy's bitrate, which also keeps files
  dropped in an upload folder as they are.
- A branch delivers every title it acquires as a copy offer: no title
  falls back to an upload. A cover, PDF or catalog record only a
  secondary destination keeps is offered too, and the library's acquire
  stores it for every destination that keeps it; clips and a nested
  chapter tree are never offered, so a library destination that keeps
  them gets them only from the library's own acquire. A library that
  predates offers fails the branch's titles until it is updated: no
  release shipped with uploads alone, so the window of one release that
  kept them is not needed.
- A branch's acquire job ends with `complete`, which the library accepts
  only once it finds every title of the job acquired itself; no upload
  closes a job, so `upload.grant` is gone.
- A branch's own books go to its library as offers too (`catalog.offer`),
  taken through the library's acquire, so `catalog.upload` and its name,
  extension and truncation checks (#314) are gone, and no file reaches a
  library under a name a branch chose. A branch passing on a title its
  own branch shared offers the files its own acquire stored for it.
