# ADR: Cover fingerprints

- **Status:** Accepted (decided with the maintainer on 2026-12-17 as part of
  the [audio streams](audio-streams.md) plan, step 3). Fingerprints are
  computed, stored and backfilled, and an acquire or upload compares a
  book's embedded cover with the store's or the edition's cover
- **Date:** 2026-12-20
- **Related:** [Audio streams](audio-streams.md),
  [Metadata claims and file sync](metadata-claims-and-file-sync.md),
  [Library data model](library-data-model.md)

## Context

Two covers that show the same artwork rarely have the same bytes: stores
resize, re-encode and crop the same image, and a file's embedded cover is
another copy again. A cover is still one of the strongest signals that a
file, a listing and a provider's record describe the same edition, and a
cheap one, if two images can be compared without decoding both every time.

The comparison has to stay cheap enough to run on every cover Bookclerk
processes, on a one-core node, and to find near matches in the database
without engine-specific SQL (the [SQL contract](sql-database-contract.md)
has no bit operations or functions over columns).

## Decision

1. **A 64-bit perceptual hash per image.** The cover process
   (`bookclerk-cover`, in the confined `bookclerk-media-worker covers`
   process) hashes each decoded image before it resizes it: the image is
   averaged to a 32×32 luma grid, an 8×8 block of the grid's discrete
   cosine transform is taken from its lowest frequencies, and each bit
   says whether one coefficient is above the block's median. The
   arithmetic is integer only, with a fixed basis table, so every
   platform computes the same bits; a test pins the hash of a fixed image.
   The worker's reply carries the hash and the decoded image's own size
   beside the size of the full-size JPEG it made.
2. **Distance is the count of differing bits.** Up to 8 bits apart is the
   same artwork, 9 to 20 is unsure, more than 20 is different
   (`bookclerk_cover::Likeness`). Resizing and recompressing move a hash by
   a few bits; a different cover or a mirrored one moves it by about half.
3. **Stored once per image.** `cover_fingerprints` keys the hash by the
   SHA-256 of the image bytes it came from, with the decoded size. An
   image's hash never changes, so a second record of the same image keeps
   the first. `cover_sources` maps each cover address (by the SHA-256 of
   the URL, the cover cache's own key) to the image it served when last
   processed, so a cover link finds its hash without being fetched again.
4. **Near matches through four bands.** The hash is also stored as four
   16-bit bands, each indexed. Two hashes at most three bits apart share a
   band exactly, so a lookup by band equality finds every such image with
   portable SQL; the store then measures the real distance and drops the
   farther candidates. Each band is read in pages of 200 rows; a lookup
   reads at most 2,000 rows in all, and one cut short says so rather than
   passing a prefix off as the whole answer.
5. **Recorded as a side effect of caching.** Every cover the daemon
   processes for its cover cache is recorded in the background, also
   when the image host says not to keep the image, and a failed record
   only logs a warning. Covers cached before this change are backfilled by
   the node's `cache_sweep` job: after the eviction sweep it fingerprints
   up to 32 cached covers that have no record, from the cached full-size
   JPEG. That copy is recorded under its own SHA-256; it hashes within a
   few bits of the original, and the next download of the address records
   the original image and moves the address to it. A backfill links an
   address only when it has no image yet, so it never replaces what a
   fresher download recorded meanwhile, and it stops when the job is
   cancelled.

6. **Book files' covers too.** An acquire fingerprints the cover embedded
   in the delivered files and the cover the store sent beside them; an
   upload fingerprints the embedded cover and compares it with the
   edition's cover, when the cover cache already fingerprinted that
   address. The embedded picture is read from its span in the file, so
   the file is never loaded whole, and goes through the same confined
   worker. More than 20 bits apart is a cover mismatch
   ([audio streams](audio-streams.md), decision 5).

## Consequences

- Comparing two covers is a lookup and a bit count; no image is decoded
  again once it has been processed.
- The hash is computed in the confined worker like the rest of the image
  pipeline: no image is decoded in the daemon for it.
- Covers that differ by more than three bits are only found when they
  happen to share a band. Matching starts from a known pair of images
  (the edition's cover and a file's), which needs no search, so this
  limits only the "find similar covers" lookup.
- The tables grow with the covers a library has processed: one row per
  distinct image and one per address. Neither holds image bytes.
