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
sender: it goes through the same scratch budget, the confined probe and
the fuzzed frame checks (`copy_granted_problem`, `copy_offer_problem`, the
`node_frame` and `clerk_socket_frame` fuzz targets).

## Consequences

- The library-to-branch path takes editions held in parts and the store's
  catalog record now; a copy listing chapter files beside a whole-book
  file still comes from the store.
- Playing order is the holder's key order, the order its player already
  uses. A naming template that does not sort parts by number orders both
  the player and copies wrongly, and a later recorded track number fixes
  both at once.
- Copies within a node use the same path: with `sync_missing`, a
  destination that lacks a title stored in parts, or that takes another
  copy or the catalog record, is filled through the acquire from another
  destination's stored copy, not from the store (#689). Only one that
  keeps clips is downloaded again.
- A branch is a copy source for its library: it offers the copy it made
  for the library's primary destination (`copy.offer`), streams the files
  to the library's upload endpoint, where the receiving node keeps them
  aside, and the commit runs the library's own acquire on them, answering
  `taking` until it ends. A library that predates offers answers
  `unsupported` and the branch uploads instead.
- Format requests between a branch and its library are part of the offer:
  the branch offers the primary destination's main copy, and adds a
  destination's own copy when it keeps the same copy plus a cover, PDF or
  catalog record the primary doesn't. No packaged copy stands in for
  another format, since an M4B of an MP3 download is already transcoded,
  and the library would package a destination's own copy of another
  format again, so a title for a destination keeping another format than
  the primary, or more than one copy, is uploaded. The library takes each
  destination's copy into that destination only.
- `upload.grant` and its key checks are removed in a later change; until
  then a branch still writes every destination's copy into its outbox, so
  it can fall back.
- Uploaded multi-part books carry no recorded order beyond key order until
  uploads are replaced.
