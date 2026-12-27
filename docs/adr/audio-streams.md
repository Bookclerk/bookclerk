# ADR: Every audio stream of a file is kept

- **Status:** Accepted (decisions made with the maintainer on 2026-12-17).
  Building in five steps; steps 1 and 2 are built: the tag reader reads
  every audio stream of an MP4 or Ogg file, each stored file's streams are
  recorded in `edition_file_streams`, the quality-upgrade check judges a
  file by one stream, the MP4 remux keeps every audio track, MP3 and Opus
  copies are written once per language (`output.languages`), and an
  acquire keeps a delivery with several streams as its `original` copy
  where a destination's filter takes that copy. Step 3 is built: a
  delivered or uploaded book's own chapters and cover are recorded as
  claims and checked against the edition, and every processed cover has
  a perceptual hash ([cover fingerprints](cover-fingerprints.md)). The
  embedded cover is not shown yet. Step 4 is built: each reading stream
  links to the expression it reads, a book's page and search list the
  languages the library holds it in, chapters are kept per language, and
  a player plays one language at a time through a single-stream view
  with a language picker. Step 5's first half is built: the tag reader
  reads every audio track of a Matroska or WebM file, with its chapters,
  tags and attached cover, and the media worker decodes Matroska and
  WebM. Step 5 is built: branch offers and the copies a library grants
  carry a summary of every audio stream, and a branch names its
  languages when it asks for a copy. Since 2026-12-25 playback also offers
  the languages of a copy written once per language, and a bookmark keeps
  the language it was measured in, as a position does
- **Date:** 2026-12-17
- **Related:** [Library data model](library-data-model.md),
  [Edition chapters](edition-chapters.md),
  [Metadata claims and file sync](metadata-claims-and-file-sync.md),
  [Playback](playback.md)

## Context

An audiobook file can carry more than one audio stream. MP4 holds any
number of audio tracks, with a language per track (`mdhd`, `elng`), an
alternate group that marks tracks as alternatives of each other, an
enabled flag for the default, and a role (`udta/kind`, such as a dub or a
commentary). Ogg multiplexes several Opus or Vorbis streams, each with its
own `LANGUAGE` comment. Matroska does the same with a language and a
default flag per track. MP3 and FLAC hold one.

Until this record every layer took the first audio stream and dropped the
rest: the tag reader described one codec per file, the MP4 remux kept one
track, and the decoders, the chapter reader and the player opened the
first. A file with a second language, a commentary or a second quality
lost it at the first acquire, and the library could not say it had ever
been there. The design follows what the formats can carry, not what any
store sells today.

## Decision

1. **One row per stream.** Each audio stream a probe finds in a stored
   file is a row of `edition_file_streams`, keyed by the file and the
   stream's position (`stream_index`, 0 to 31), with the container's own
   id (`track_ref`: the MP4 track id, the Ogg serial), the normalized
   language, its name, its role (`main`, `dub`, `commentary`,
   `description`, `other`), whether it is the default, its alternate
   group, codec, AAC profile, channels, sample rate, its own bitrate and
   its running time. The stream columns leave `edition_files`, which keeps
   what describes the file (media type, average bitrate, lossless, store).
   The probe and its streams are written in one batch, and each stream row
   carries the probe's `probed_at`: a reader pairs a file only with the
   streams of its current probe, so a new claim of the key, which clears
   the probe, retires the old file's streams with it.
2. **Each stream reads its own expression.** A stream links to the
   expression (the language and reading) it carries; the edition keeps
   the default stream's expression as its primary. (Step 4.)
   The link is `edition_file_streams.expression_id`, written with the
   probe. A reading (`main` or `dub`) in the edition's language, or in
   none, reads the edition's expression; when that expression's language
   is unknown, the default stream's language (the first marked default,
   else the first stream) counts as its language. A
   reading in another language reads the work's only expression of the
   right kind in that language (a narration, or a dramatisation or
   podcast like the edition), else the only one of those with the
   edition's abridgement; titles never decide. When none fits, or several
   fit equally, the library creates one with no credits, whose id is a
   version 5 UUID over the work, kind, abridgement and language, so every
   node and every probe names the same row. Commentaries, descriptions
   and other extras read no expression. Streams probed before links were
   recorded are linked by the daily `file_probe` job. A book's page lists
   each edition's languages (`languages` on
   `GET /api/library/works/{id}`), and a search hit for a held book names
   the languages the library holds it in (`library_languages`).
3. **Copies keep every stream.** The `original` and M4B copies keep all
   audio streams; MP3, Opus and FLAC copies, which hold one, write one
   file per language from that language's best stream. A library chooses
   the languages it keeps (`output.languages`), and naming templates gain
   a `<language>` token. (Step 2: the progressive MP4 remux, in the host
   and in the Audible plugin, keeps every audio track it can read, each
   in one run of `mdat`; a fragmented Audible download still yields one
   track. See [the shared MP4 code](../server/media.md#the-shared-mp4-code).
   For each language, a copy of one stream is made from that stream
   copied out of its MP4 alone, so packaging sees a delivery of one
   stream; a file name that does not say the language gains it, each
   file's tags name its language, and the library records on each file's
   row the language it was written in (`edition_files.copy_language`).
   From that record, never from names or tags, the library reads a file
   in another language than the copy's primary file (the first language
   written) as that language's version rather than a further part of
   the copy. See
   [One file per language](../server/output.md#one-file-per-language).
   Streams in an Ogg file are not yet copied apart.)
   Until every copy keeps every stream, an acquire whose library
   keeps no `original` copy stores a delivery that has several streams as
   one anyway, on each destination whose filter takes that copy, since
   packaging keeps one stream and the others would be lost; a delivery
   with one stream is not stored twice. A destination whose filter
   refuses `original` keeps only the packaged stream.
4. **Browsers get one stream at a time.** Only Safari exposes
   `audioTracks`, so the host serves a single-stream MP4 view of a file
   for the stream a listener picked. Bookclerk writes each stream's
   samples contiguously so the view is a cheap range map. (Steps 2
   and 4.)
   The view is a header (the file's `ftyp`, its `moov` with every other
   track and the `iods` dropped and the kept track's `tref` removed, and
   an `mdat` header) followed by one byte range of the stored file, from
   the track's first chunk to the end of its last, with the chunk offsets
   shifted by a constant. The host walks the file's top-level box headers
   with ranged reads and hands its `ftyp` and `moov` (at most 64 MiB) to
   the confined media worker, which builds the header
   (`bookclerk_mp4::stream_view`); the host checks only that the range lies
   inside the file and the header is no larger than its input plus an
   `mdat` header, and keeps it under `cache/stream-views/`, keyed by the
   destination, key, size, the session's file digest and the track. A
   file whose tracks are interleaved still plays, at the cost of reading
   the other tracks' bytes inside the range.
   A play session records the language it plays, chosen from the
   listener's pick, then the language their position is in, then the
   player's preferred languages, then the edition's, then the default
   stream; each position records the language it was measured in, and a
   session in another language maps it by chapter (same chapter, same
   fraction) when both languages have lists of the same length, else
   starts at the beginning and says so. Player apps, which have no
   picker, hear the language the patron last listened in. See
   [Books in several languages](../server/playback.md#books-in-several-languages).
5. **A file's own chapters and cover are evidence.** Chapters and a cover
   embedded in a delivered file are claims, per language (each language's
   reading, as playback picks it, claims the chapter track it names in
   its language, the edition's own being the listing's language, else the
   default stream's; `edition_chapters` is
   keyed by edition and language, and each language resolves on its own,
   with pins and edits only in the edition's own); a file whose
   chapters or cover disagree with the matched edition flags the edition
   for review and never fails the acquire. (Step 3, with the cover's
   64-bit perceptual hash.)
   An acquire reads the files a store delivered before packaging
   rewrites them; an upload reads the files a patron sent. The files'
   chapters become a `file` chapter claim named after the delivery
   (`delivery-` and a digest of the store and its product id), and each
   check compares the files with what was expected:

   | Check | Disagrees when |
   | --- | --- |
   | Running time | The default stream's running time is more than 2% and more than 60 s from the listed one and from the provider's |
   | Chapter layout | Fewer than half the files' chapter starts are within 2 s of one in the store's chapters (not track markers) or the provider's, and the counts differ by more than 2 |
   | Chapter titles | Under half the titles match in order, where both lists have real titles (not "Chapter 1" and the like) |
   | Language | No stream is in the listed language, while every stream that states a language states one the library knows |
   | Cover | The embedded cover is more than 20 bits from the store's cover |

   A check agrees when any expected source agrees, and a list of one
   chapter is not compared. Together they give a verdict, kept per
   edition and source in `edition_evidence_checks`: `consistent`,
   `inconclusive` (nothing to compare) or `mismatch` with its reasons. A
   mismatch flags the edition until an Administrator marks it reviewed
   (`GET /api/library/evidence/review`,
   `POST /api/library/editions/{id}/evidence/reviewed`); a later check
   that finds something else flags it again. An upload is checked against
   the edition's stored running time, language and cover.
6. **An embedded cover ranks below the store's and the provider's.**
   The cover a file carries is fingerprinted in the confined cover
   worker and recorded as a `cover` claim from source `file`, which
   names the picture by its SHA-256. (Step 3 records it; showing it when
   no other cover exists comes later.)
7. **Matroska is read now, ASF later.** (Step 5.)

The quality-upgrade check judges a file by the stream in the title's
language (the default stream when none is named), at the stream's own
bitrate. A file with several streams is never judged by its average
bitrate, which counts all of them.

No plugin ABI change is needed: storefronts already deliver whole files,
and a stream's language and role travel inside the file.

## Consequences

- A created expression has no credits, so a store listing never joins
  it (the resolver gives a listing only an expression whose credits match
  its own); it stays a separate row until a merge folds it into the
  store's. Splitting a work moves the edition's expression, not the ones
  its streams created, so those keep the old work until the file is
  probed again.
- A file's quality, language and running time are per stream; callers
  read the default stream (`ProbedAudioFile::default_stream`) or the one
  in a language (`ProbedAudioFile::stream_in`).
- A probe of a file stored before streams were recorded reads as having
  no streams until the daily `file_probe` job or the next acquire probes
  it again.
- An acquire that meets several streams before step 2 writes an extra
  `original` copy in a folder of its own, on each destination whose
  filter takes it, and logs that it did. A retry that still owes that
  copy downloads from the store again, since a stored copy may keep
  fewer streams.
- The tag reader's record changes shape (`streams` replaces the file's
  single `codec` and `format`), so the worker and the host ship together,
  as they always do.
