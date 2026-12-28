# ADR: Audio fingerprints of stored files

- **Status:** Accepted (design approved by the maintainer on 2026-12-25).
  Step 1 is built: a node fingerprints the audio files on its
  destinations and stores the prints in the library database. The catalog
  Worker takes contributed prints
  ([fingerprint intake](global-catalog.md#fingerprint-intake)) and the
  `catalog` plugin sends them
  ([Contributing audio fingerprints](fingerprint-contribution.md)). The
  catalog also matches a clip against published prints
  ([matching](global-catalog.md#matching));
  the plugin entrypoint that asks it is a later step
- **Date:** 2026-12-25
- **Related:** [Audio streams](audio-streams.md),
  [Cover fingerprints](cover-fingerprints.md),
  [Library data model](library-data-model.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

Bookclerk identifies a book by its store identifiers and by evidence in
its metadata. Neither says whether two files hold the same recording: a
store may sell one narration under several identifiers, a file with no
tags has none, and stores that watermark a download per buyer make every
copy's bytes differ, so a digest of the file does not help either.

An acoustic fingerprint does. It is computed from what the audio sounds
like, so the same recording gives nearly the same fingerprint after
re-encoding, a change of bitrate or a different container. Measured on
321 public-domain audiobooks (1,653 hours), a twenty-second clip that was
re-encoded and cut at an arbitrary point differed from its source in 3 to
10 percent of fingerprint bits, and from the closest wrong book in at
least 32 percent.

The uses planned for it are finding the same recording under different
identifiers, placing an untagged or partial file, recognizing a clip, and
finding segments that recur across books (a publisher's opening and
closing marks). All of them need a print of every stored file first.

## Decision

1. **Chromaprint, through a library written in Rust.** The fingerprint
   is Chromaprint's default algorithm (`TEST2`, stored as
   `chromaprint-1`): one 32-bit hash every 1,365 samples of the audio
   mixed to mono at 11,025 Hz, about eight hashes a second. It is an open
   format with a public reference service, and `rusty-chromaprint` (MIT)
   computes it without C code. A stored print names its algorithm, so a
   later one can replace it file by file.

2. **The host hashes samples; only the media worker parses audio.**
   The `file_fingerprint` job opens the confined worker's PCM stream over
   the destination's ranged reads, the same stream a player gets, and
   feeds the decoded samples to the recorder in the host. Samples are
   plain numbers, so the host gains no parser of untrusted bytes and
   links no codec. Without a worker the job reads nothing: there is no
   in-process fallback.

3. **A print belongs to a stored file, not to an edition.** It is keyed
   by destination, storage key and stream, and stamped with the
   `written_at` of the file row it was made from. A print is stored only
   while the row still carries that stamp, and a row whose stamp has
   moved on counts as having no print, so a replaced file is read again.
   This step prints the first audio stream the decoder opens; a file's
   other streams get their own rows when each can be decoded on its own.

4. **Stored in the library database, in segments.** Each print is cut
   into runs of at most 2,048 hashes, each in Chromaprint's compressed
   form (about 3 bytes a hash, so about 0.9 MB for ten hours). A segment
   is at most 25,348 bytes, which stays inside the smallest cell limit a
   database plugin may declare once the bytes are encoded. The segments
   are written in batches and the print's row last, in a batch that
   counts them, so a reader never sees a print with segments missing.
   The decoder accepts only the canonical form and is fuzzed against the
   library's compressor.

5. **A digest names the recording as heard.** `digest` is the SHA-256 of
   the algorithm number and the hashes. Two files with the same decoded
   audio share it; it is the key later steps use for "this exact print"
   and is indexed. Near matches are found by comparing hashes, not
   digests.

6. **A background walk, in short slices, behind everything else.** A
   fingerprint needs the whole file decoded, so no acquire waits for it.
   Every other heartbeat a node looks for a probed audio file on its
   destinations with no current print and queues one `file_fingerprint`
   job pinned to itself, at a priority below every other job's. The job
   starts no further file after two minutes of work and ends when the
   file it is reading is done; the next beat queues the next
   slice after whatever else was waiting, and that slice continues after
   the last file this one handled, so files that keep failing at the
   front of the order cannot hold the rest back. It does not hold the node's
   acquire lock: the `written_at` stamp covers a file replaced under it.
   Audio the worker cannot decode is recorded as `unreadable` and not
   read again until the file is rewritten. A file that could not be
   fetched, whose read stalls for two minutes or that takes more than
   half an hour is left for a later pass, and a cancelled job stops
   within seconds even in the middle of a file. After a whole pass over
   the files that got nothing done the node waits a day.

7. **On by default, and local.** `media.fingerprints` turns the walk
   off. Prints stay in the library database in this step; a later step
   contributes them with the catalog contribution setting, and that step
   records its own decision. What a node will send is fixed already: a
   print's digest is the SHA-256 of the algorithm number and its hashes,
   big-endian, and the catalog takes exactly those bytes
   ([fingerprint intake](global-catalog.md#fingerprint-intake)).

## Consequences

- A library's first walk decodes every stored audio file once. Decoding
  dominates: fingerprinting itself runs at well over a thousand times
  real time on one core. On a destination billed for downloads the walk
  reads every file once, which `media.fingerprints = false` avoids.
- The walk shares the `network` job class, which runs one job at a time
  across the library by default. Another job queued during a slice waits
  for the file being decoded to finish: usually seconds, a few minutes
  for a very long file, and never more than the half hour one file is
  allowed. When the reserved `media` class gets a worker, the walk
  moves there.
- The database grows by about 0.9 MB for each ten hours of audio.
- A change of algorithm, or of the stream a print is taken from, makes
  every stored print stale at once, and the walk replaces them over time.
- A fingerprint identifies a recording, not a buyer: per-buyer watermarks
  are inaudible by design and do not survive into the hashes. It does say
  which recordings a library holds, which is why contribution is a
  separate, later decision.
