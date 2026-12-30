# Media worker pool

This page explains the media worker: the confined helper process that
decodes, encodes and packages audio, re-encodes cover images, and reads
the tags embedded in media files. It covers how to install and configure
it, and what to check when media work fails.

## What it does

Every decode, encode and packaging step runs in a short-lived
`bookclerk-media-worker` process, confined to the paths its job declared.
On Linux and macOS the worker confines itself; on Windows `bookclerk-jail`
confines it at spawn.

Acquire feeds audio from outside sources through decoders in Rust, and
what they decode through LAME (`mp3lame-sys`), a C library, for MP3.
Before the pool, those parsers ran on tokio's blocking threads, inside the process that holds the master encryption key and an
open `library.db`. A parser bug there would have disclosed the key, not
just failed a book.

Moving the work out gives three properties:

- **The codecs can't reach key material.** The jail allows the job's
  declared inputs and one output folder. `master.key`, `library.db` and
  the rest of `$HOME` are not allowed.
- **A crash costs one book.** A decoder segfault becomes a failed job,
  not a dead daemon. The LAME bug fixed in `mp3.rs` (writing past its
  output buffer) used to take the daemon down with it.
- **You choose the concurrency.** `media.workers` caps how many codec jobs
  run at once, instead of however many threads tokio's blocking pool
  grows under load.

### Uploaded archives

An uploaded ZIP or tar archive is expanded by the `extract_archive` job
into an empty folder the host made. The walk refuses links, devices,
encrypted entries, nested archives and names that would leave the
folder, and counts the bytes it writes against caps on entries, total
size, entry size and compression ratio. The host checks the worker's
report against the same caps, moves only the entries it lists out of the
worker's reach, and checks each one on disk, folders included, before it
uses anything. The total an archive may write is what the uploader's quota
and the node's free-disk floor leave. See [Uploads](uploads.md).

### What audio it reads

The worker recognises a file's container and codec from its bytes, never
from its name, so a file named `.mp3` that holds an MP4 is read as an MP4.
It reads these files:

| Container | Codecs |
| --- | --- |
| MP4 (`.m4a`, `.m4b`) | AAC, ALAC, FLAC, Opus, E-AC-3, AC-3 |
| MPEG audio (`.mp3`, `.mp2`) | MP3, MP2, MP1 |
| ADTS (`.aac`) | AAC |
| FLAC | FLAC |
| Ogg (`.opus`, `.ogg`, `.oga`) | Opus, Vorbis |
| Matroska (`.mka`, `.mkv`), WebM (`.webm`) | AAC, AC-3, ALAC, E-AC-3, FLAC, MP3, Opus, Vorbis |
| WAV, AIFF, CAF | PCM, IMA ADPCM |
| ASF (`.wma`) | WMA 1, WMA 2, WMA 9 Pro, WMA 9 Lossless |
| Raw Dolby (`.ac3`, `.eac3`) | AC-3, E-AC-3 |
| AMR (`.amr`, `.awb`, `.3gp`) | AMR-NB, AMR-WB |

Every AAC profile decodes through FDK AAC: AAC-LC, HE-AAC, HE-AAC v2 and
xHE-AAC (USAC). The library is `fdk-aac-rs`, a port of Fraunhofer's to Rust. An HE-AAC book is reported and converted at the rate it
plays at, not the half rate an MP4 header states for it. Opus decodes
through [`kodecs-opus`](https://crates.io/crates/kodecs-opus), a port of
libopus to Rust, at 48 kHz, mono or stereo; a surround Opus stream (more
than one stream in the file) fails to open. AC-4 isn't read by any build.
A Matroska or WebM file with several audio tracks decodes its default
track, as a player without a track picker would.

WMA, AC-3, E-AC-3 and AMR decode through the `karbon-audio` crate (see
[WMA, Dolby and AMR decoders](#wma-dolby-and-amr-decoders)).

Surround is folded to stereo by speaker position: left speakers go left,
right speakers go right, centre and rear-centre speakers go to both sides
at -3 dB, and the LFE channel is left out. Channels with no position go to
both sides equally. A file whose sample rate changes partway through fails
to convert rather than losing the audio after the change.

The worker writes AAC-LC M4B, MP3 and Ogg Opus. With
`output.keep_codec_in_m4b` on, an M4B also carries Opus (`Opus` with
`dOps`), FLAC (`fLaC` with `dfLa`), ALAC, E-AC-3 or AC-4 audio copied
unchanged from the source, with the Opus pre-skip as an edit list (see
[Keeping unusual audio in M4B](output.md#keeping-unusual-audio-in-m4b)).
It reads Matroska and WebM but doesn't write tags into them: a delivery
in one is stored with the tags it came with. It writes tags, covers
and chapters into MP4 and MP3 files, and into FLAC, Ogg Opus and Ogg
Vorbis files as Vorbis comments: `TITLE`, `ALBUM`, `ARTIST`,
`ALBUMARTIST`, `COMPOSER` (the narrator), `DATE`, `GENRE`, `PUBLISHER`,
`DESCRIPTION`, `LANGUAGE`, `SERIES`, `SERIES-PART`, `ASIN`, `ISBN`,
chapters as `CHAPTERnnn` and `CHAPTERnnnNAME` (up to 999), and the cover
as a front-cover picture. Opus output is encoded at 48 kHz: audio at
another rate is converted with a windowed-sinc resampler first. Every
M4B it writes is faststart: the
sample table comes before the audio, so a player can start the book from
its first bytes. The sample table keeps 1 MiB of room for tags, a
cover and chapters, so adding them later never moves the audio.

A damaged book isn't tagged. An Ogg file with a broken page, or an empty one
in the middle, would lose the audio after it, and an MP4 with no timescale
can't be tagged at all, so the worker refuses both and leaves the file
unchanged.

When an output re-encodes or repackages audio, the acquire takes another
store's copy from a library only if the worker reads its kind of file and
the tag reader names its codec. That means AAC or ALAC in MP4, MP3,
FLAC, Opus or Vorbis in Ogg, those codecs in Matroska or WebM, and E-AC-3
in MP4. WAV,
AIFF, CAF, ADTS, WMA, raw AC-3 and AMR files decode, but a copy in one of
them isn't taken, because its codec isn't recorded.
The lists the acquire checks are in `bookclerk_media::capabilities`. The
daemon serves the same report at `GET /api/status/media`, and
`bookclerk media capabilities` prints it:

```sh
$ bookclerk media capabilities
decodes: aac, alac, flac, mp3, opus, vorbis
reads:   audio/mp4, audio/mpeg, audio/flac, audio/aac, audio/wav, audio/aiff, audio/x-caf, audio/ogg, audio/opus, audio/x-matroska, audio/webm
encodes: m4b, mp3, opus (advanced)
```

A release build on Linux or macOS also lists `eac3` under decodes, and
`audio/x-ms-wma`, `audio/ac3`, `audio/eac3`, `audio/amr`, `audio/amr-wb`
and `audio/3gpp` under reads.

An encoding marked advanced is one fewer players open than M4B and MP3,
so settings offer it under their advanced options.

Tagging any other container, such as WAV, fails with a message naming
it, and the acquire stores the file without the new tags. Files kept as
delivered (`output.format = "none"`) are not decoded at all, so any format
can be stored that way.

### Cover images

Cover art is downloaded from any public website, so Bookclerk never shows
or stores the downloaded bytes. One long-lived `bookclerk-media-worker
covers` process turns downloads into the JPEGs Bookclerk serves:

1. It checks the file signature and refuses anything but JPEG, PNG and
   WebP (no SVG, GIF or HTML).
2. It decodes with pure-Rust codecs under limits: at most 10 MiB in,
   5000 px a side and 128 MiB of decode memory.
3. It computes the image's 64-bit perceptual hash, which Bookclerk
   stores to tell whether two covers show the same artwork (see
   [Cover fingerprints](../adr/cover-fingerprints.md)).
4. It writes the full image, up to 2400 px, as a 4:4:4 progressive JPEG
   (quality 90), and the size the page asked for.

The sizes a page can ask for have a longest side of 128, 240, 360, 540, 720
or 1080 px (quality 85, resized with a Lanczos filter). Each is made once,
from the kept full image, when a page first asks for it, so a size nobody
draws costs no time and no disk space. A cover is never enlarged, and a size
it already fits is not written twice: the full image answers for it.

The web app measures each cover on the page and asks for the smallest size
that covers the pixels it is drawn on, so a cover is sharp on a
high-density screen and small in a list. A picture cropped to fill its frame,
such as a portrait in a square, is asked for again in a larger size once its
shape is known.

Unlike a media job, a cover needs no file, so this process is confined to
no path and no network before it reads its first image, and then serves
covers until the daemon stops. It decodes on `media.workers` threads,
covers don't wait for a job slot, and a cover that panics the decoder
fails alone. A cover that takes longer than 30 seconds is refused and the
process is stopped; when the process stops or dies, the next cover starts
a new one. With `media.isolation = "off"`
the process runs unconfined.

A page of covers fits a one-core node: the `budget` test in
`bookclerk-cover` processes a 20-cover page, one large cover among them,
one after another and fails when an optimized build takes longer than
2 seconds. Run it with
`cargo test --release -p bookclerk-cover --test budget -- --nocapture`
to see the time on your hardware.

### Embedded tags

Files already on storage carry their own metadata: MP4 `ilst` items and
chapter tracks, ID3 tags in MP3s, Vorbis comments in FLAC and Ogg
files, and Matroska and WebM tags, chapters and attachments.
Anyone who can put a file on storage controls those bytes, so they are
read by one long-lived `bookclerk-media-worker tags` process, never by the
daemon. For each file it reports:

- the text entries (title, album, artist, composer, genre, freeform items
  such as `com.pilabor.tone:AUDIBLE_ASIN` and `TXXX:ASIN`, and so on), as
  the file holds them;
- the chapters, from the QuickTime chapter track, Nero `chpl`, ID3 `CHAP`
  frames, Vorbis `CHAPTERnnn` comments or a Matroska chapter edition (the
  default one, skipping hidden and ordered editions, each chapter titled
  in the language of the stream that hears it);
- the running time, and whether the container states it or it was
  estimated;
- the audio encoding (AAC, ALAC, FLAC, MP3, Opus, Vorbis, E-AC-3 or
  AC-4), from the audio track's sample description in an MP4 file, the
  first packet of an Ogg stream or a Matroska track's codec id;
- where the cover picture lies in the file, its format and its SHA-256,
  without the picture itself;
- a SHA-256 digest of the metadata region (versioned), which changes when
  a tag is edited and not when the audio is.

The worker opens no file. It asks the daemon for the byte ranges it needs,
and the daemon fetches them from wherever the file lives, so a file on S3
is read with ranged `GET`s, just like a local one. Only box and frame
headers and the metadata region are fetched, never the audio: the sample
tables of a long book's audio track are skipped by size, and a Matroska
file's tags and cover after its audio are found through its seek index. Files are read in
pages, up to 16 at once, and don't wait for a job slot.

Like the cover process, the tag process is confined to no path and no
network before it reads its first frame, and serves files until the daemon
stops. The daemon treats it as compromised: it fetches only ranges inside
the file, caps each file at 128 rounds and 16 MiB, holds at most 64 MiB of
fetched bytes at once, stops the process when a round takes longer than
30 seconds or it asks for more than that, and checks every record against
the reader's limits before using it. A file the reader can't parse fails
alone. With `media.isolation = "off"` the process runs unconfined.

The reader lives in `bookclerk-tags` and is fuzzed by the `tags_read`,
`tags_matroska` and `tags_wire` targets (see [Fuzzing](../contributing/fuzzing.md)).

### Audio for the desktop player

The desktop window's player can't stream audio to its webview, so the
window decodes it natively instead (see
[Playback](playback.md#the-desktop-window)). The decoding happens in a
`bookclerk-media-worker pcm` process, one for each track being played,
never in the window's process. The worker:

1. Reads the track's size and the starting position from the host.
2. Asks for the byte ranges it needs, 256 KiB at a time. The host reads
   them through the play session's stream route, so every block passes
   the same checks a browser's request does.
3. Seeks to the start, reports the sample rate, channel count (mono or
   stereo), actual start and running time, then sends 16-bit samples
   until the track ends.

Like the tag process, it is confined to no path and no network before it
reads its first frame. The host treats it as compromised. It answers only
ranges inside the track, and stops the process when the format or a range
request takes longer than 30 seconds or the process asks for more than
the track's size plus 64 MiB in all. It checks every frame against the
wire's limits and the order the protocol allows. Seeking or closing the
track stops the process.

### Book samples

A book's details can play a short sample, which never counts as
listening (see [Book samples](../adr/book-samples.md)). The same `pcm`
worker cuts it: a `Sample` request names the file's size, a start, a
length (at most 10 minutes) and a format. The worker reads the ranges it
needs as above and encodes the sample itself, so it sends `Encoded`
frames of at most 128 KiB instead of samples, as it encodes them. The
host passes each frame on to the listener as it arrives, so playback
starts within a second rather than after the whole cut, and stops the
worker after 2 minutes or 32 MiB of encoded audio.

The listener chooses the format, as a picture's `srcset` lets the
browser choose: the title-sample answer lists the formats best first,
and the player asks for the first its audio element can play
(`?format=opus|aac|mp3`, MP3 when absent).

| Format | Container | Media type | Sample rates |
| --- | --- | --- | --- |
| `opus` | MP4 | `audio/mp4; codecs=opus` | 8, 12, 16, 24 or 48 kHz |
| `aac` | MP4 (AAC-LC) | `audio/mp4; codecs=mp4a.40.2` | 8 to 48 kHz, the nine common rates |
| `mp3` | MP3 | `audio/mpeg` | 8, 12, 16, 24, 32 or 48 kHz |

The sample keeps the source's channels (mono, or stereo for anything
wider) and about its bit rate, which the worker estimates from the file's
size over its running time, within each format's range: MP3 32 to 320
kbit/s, Opus 6 to 128 kbit/s per channel, AAC from about 1.25 bits per
sample up to 160 kbit/s per channel. The rate is the source's when the
format offers it, else the nearest one above (48 kHz at most).

Every format is encoded at a constant bit rate where each frame or packet
has the same length, so when the file states its duration the sample's
size is known before it is encoded. MP3 opens with an Info frame stating
the frame count. Opus and AAC are laid in an MP4 whose index comes before
the audio, so a browser knows the length from the first bytes: for an Ogg
or ADTS file it would ask for the last part before playing the first, and
wait for the whole cut. The index also skips the silence an encoder puts
in front. A file that states no duration has no such index to write, so
its sample is MP3 whichever format was asked for. The Opus encoder
writes packets of varying size, so the worker caps each at the fixed size
and pads the ones that come out shorter. From 64 kbit/s up none do; below
that, about a tenth of the sample is padding. The worker sends
exactly the frames its layout names: it pads a short end with silence and
drops what runs past. The host computes the same size from the worker's
format reply, refuses a worker that sends more or fewer bytes, and
answers the listener with `Content-Length` and byte ranges while the cut
is still running. Requests for that sample in that format meanwhile share
the cut, and a range is answered as soon as its bytes are encoded.

- **An edition's sample** is read from the destination that holds its
  first file. It starts at the second chapter when the first is shorter
  than 3 minutes (single-file editions only) and runs 5 minutes. An MP4
  with several audio streams is cut from the one a player would play: the
  language the listener's position is in, else the edition's own, else the
  default stream. The worker reads it through that stream's
  [single-stream view](#a-file-in-several-languages), and the sample starts by
  that language's chapters. Each stream's sample is kept apart. When the view
  cannot be built, the whole file is sampled instead, from its first
  stream. A Matroska or WebM file is always cut from its default track.
- **A store's sample** is downloaded through the `media_download` plugin
  (at most 32 MiB) and streamed into the worker as it arrives: the worker
  reads a range once its bytes are in, so the cut starts with the
  download rather than after it. The size the worker is told is the
  download's `Content-Length`, or the whole body's length when the store
  sends none.

Samples are cut the first time someone asks and kept in
`cache/samples/`, one per format, even when that listener stops before
the end. A sample whose source states no duration has no length and
ignores `Range` while it is cut; once kept, every sample is served whole
or by range. The least recently served are removed once the folder
passes 256 MiB.

Playback never decodes in the daemon: without a media worker the desktop
player refuses to play and no sample is cut. The frames are fuzzed by the
`media_pcm_wire` target (see [Fuzzing](../contributing/fuzzing.md)).

### What a stored file's row says

Every audio file an acquire writes is probed once it is on its
destination, through the same tag process, and the result is kept on the
file's row in the database (`edition_files`):

| Value | Meaning |
| --- | --- |
| Media type | `audio/mp4`, `audio/mpeg`, `audio/flac`, `audio/ogg`, `audio/x-matroska` or `audio/webm`, from the container the reader found, not from the file name |
| Bitrate | The file's size over its running time, in kbps: an average that includes the cover and tags. Empty when the running time is unknown |
| Lossless | Whether the audio track's encoding is lossless (FLAC, or ALAC in an MP4 file) |
| Source store | The store the copy was downloaded from, such as `audible` or `libro` |
| Copy | Which of the library's copies the file belongs to, by format and quality (`mp3` and `64k-mono`); see [Keeping several copies](output.md#keeping-several-copies) |

A file can hold more than one audio stream: an MP4 can carry a track per
language, a commentary or a second quality, an Ogg file can multiplex
several Opus or Vorbis streams, and a Matroska or WebM file can hold
any number of audio tracks. MP3 and FLAC hold one. Each stream gets a
row of its own (`edition_file_streams`), in the order the container lists
them (see the [audio streams ADR](../adr/audio-streams.md)):

| Value | Meaning |
| --- | --- |
| Track | The container's own id for the stream: the MP4 track id, the Ogg serial number, the Matroska track number, 0 for MP3 and FLAC |
| Language | The language the stream reads in, as a primary code such as `en` or `es` (from `mdhd` or `elng` in MP4, the `LANGUAGE` comment in Ogg, `LanguageBCP47` or `Language` in Matroska). Empty when the file says none or "undetermined" |
| Name | The stream's own title, when the MP4 track (`udta/name`) or the Matroska track (`Name`) names one |
| Role | `main` (a reading of the book), `dub`, `commentary`, `description` (audio description) or `other`, from the MP4 track's MPEG-DASH role (`udta/kind`) or the Matroska track's flags (commentary, visual impaired, and a track not flagged original beside one that is, a dub); `main` when the file names none |
| Default | The one stream a player without a track picker plays: the enabled MP4 track, the first enabled Matroska track flagged default, else the first stream |
| Alternate group | MP4 tracks in one group are alternatives of each other |
| Codec | The audio encoding: `aac`, `alac`, `flac`, `mp3`, `opus`, `vorbis`, `eac3` or `ac4` |
| AAC profile | For AAC, the profile the decoder configuration names: `lc`, `he`, `he_v2` or `xhe`. HE-AAC that is signalled only inside the audio frames reads as `lc` |
| Channels and sample rate | As the stream's headers state them; for HE-AAC, the rate after band replication |
| Bitrate | The stream's own average bitrate in kbps, when the MP4 track states one (`btrt` or the decoder configuration's average) or the Matroska track has a `BPS` statistics tag. Empty otherwise |
| Duration | The running time a player sees, in milliseconds: for a file's only stream, an MP4's movie duration (which edit lists shape), an Opus stream's samples past its pre-skip, an MP3's frame count; for each of several streams, its own (an MP4 track's duration after edits, an Ogg stream's last granule, a Matroska track's `DURATION` statistics tag). Empty when the stream states none, never 0 |
| Expression | The reading of the book the stream is (`expression_id`); see [A file in several languages](#a-file-in-several-languages). Empty for a commentary, a description or another extra |

Nothing is decoded to find these values. A node stores them for every
audio file it probes: an acquire on that node, a library upload, or the
daily `file_probe` job described next. The file's probe and its streams are written in one
batch; each stream row carries the probe's time, and a file is read back
only with the streams of its latest probe, so a file written again at the
same key has none until it is probed again.

When a delivered file has more than one audio stream and the library
keeps no `original` copy, the acquire stores the delivered file as an
`original` copy anyway, in a folder of its own, on each destination
whose filter takes that copy, and logs that it did: the
library's other copies are packaged from one stream, and this keeps the
others until copies keep every stream (see [Keeping several
copies](output.md#keeping-several-copies)).

A file stored before probes were recorded, or one whose probe failed (no
media worker, or a file the tag reader could not parse), has no probe.
Each node looks for such files on its own destinations once a day and,
when it finds one, queues a `file_probe` job pinned to itself. The job
reads each file's tags through the destination's ranged reads (the file
is not downloaded whole), stores the probe and the streams in one
write, and takes the source store from the edition's holdings when they
are all through one store and every audio file of the edition is a library
copy (an upload is not one, and says nothing about a store). It leaves a row written in the last hour for
a later job, since an acquire records a key before it writes the file and
probes the file itself. A file whose write was never marked finished is
taken as finished a day after it began, and probed then. It reads each file while no acquire is running on
the node (it waits for the one that is), and a file written again since
the job read its row keeps no probe from the old one. An acquire's own
probe, taken once its write is done, replaces whatever a job on another
node sharing the destination stored meanwhile; when that probe fails, the
acquire clears the row's probe instead and stamps the row as written
again, so a job that read the old file before the clear stores nothing
after it, and the next job reads the new file. If the database takes
neither the probe nor the clear, the write fails and the acquire's retry
records the file again, which drops any probe of the old one. A file it still cannot read is tried again by the
next day's job; until then, comparing copies treats it as unknown
quality. The same job links every reading stream probed before streams
named their expression (see [A file in several
languages](#a-file-in-several-languages)), and a node queues it for that
even when every file is probed.

The row answers "what copy do we hold?" without opening the file again,
so comparing two copies of one edition, or telling another install what
is on offer, is a database read.

A probe never decides whether a file is kept. When the tag process is
missing, or the reader cannot parse
the file, the file is stored as before and its row stays unprobed.

A branch that acquires a book probes it the same way before offering
its copy, and sends the bitrate, lossless flag and source store beside
each audio file's media type, with a summary of each audio stream:
its track, language, role, codec, bitrate and running time, and which
one is the default. The library checks them with the offer (a bitrate
up to 20,000 kbps, a plain store id, at most 32 streams with distinct
tracks and at most one default), and its own acquire takes
the copy and records what it stores. An offer that never reaches
that acquire's write describes nothing; a copy the acquire already wrote
stays held, whether the offer is aborted afterwards or its commit never
finishes. The values are the sender's word about its own file. They come
from a node the library already trusts with the title, and they are only
used to choose between two copies of the same edition, which are compared
by the file's average bitrate on both sides, as this install measures its
own download. The library sends the same summary with the files of a copy
it grants a branch, and a branch asks for its copy in the languages it
keeps (`output.languages`), so a copy written once per language comes in
the one it plays.

### Audio fingerprints

Each node also computes an acoustic fingerprint of the audio files on
its destinations: a compact record of what the audio sounds like, which
stays nearly the same when the file is re-encoded. It lets later features
tell that two files hold the same recording whatever their format, tags
or store. The [audio fingerprints ADR](../adr/audio-fingerprints.md) has
the reasons.

The fingerprint is [Chromaprint](https://acoustid.org/chromaprint)'s:
about eight 32-bit hashes for each second of audio. A `file_fingerprint`
job makes it:

1. Every other heartbeat, a node looks for a probed audio file on its
   destinations with no fingerprint of the bytes now stored, and queues a
   job pinned to itself. The job waits behind every other job.
2. The job opens the media worker's decoded stream over the
   destination's ranged reads, as a player does, and hashes the samples.
   The file is read once from start to end and is not kept on disk.
3. It stores the fingerprint with the file's row, unless the file was
   written again meanwhile.
4. After two minutes of work the job finishes the file it is reading and
   ends, and the next heartbeat queues another while files remain. That job continues after the last file
   this one handled.

Only the first audio stream of a file is fingerprinted. A file the
worker cannot decode is marked unreadable and is read again only after
it is rewritten. A file that could not be fetched, or whose read stalls
for two minutes or takes more than half an hour, is tried again on a
later pass, and does not hold back the files after it; when a whole pass
over the files gets nothing done, the node waits a day.

A fingerprint takes about 0.9 MB of the database for each ten hours of
audio. It stays in the library, unless you install the
[`catalog` plugin](integrations.md#what-the-plugin-contributes), which can
contribute the fingerprints of store audiobooks to the shared catalog.

> [!NOTE]
> A library's first walk downloads and decodes every stored audio file
> once. On a destination that bills for downloads, set
> `media.fingerprints = false` before the first walk if that is not
> wanted.

### Transcripts

A node that runs a speech-to-text model writes down what is said in the
books on its destinations. The Library's search finds books by
[the words said in them](#words-of-a-transcript) and by
[what they are about](#vectors-of-a-transcript). The text is also for
captions and ebooks made from audiobooks. The
[transcripts ADR](../adr/transcripts.md) has the reasons. Nothing is
transcribed until a plugin serves the model: install and deploy the
optional `transcriber` plugin and choose its model (see
[Speech model packs](../internals/speech-model-packs.md#how-a-node-gets-a-model)):
Parakeet, the default, for speed in 25 European languages, or Whisper
for about 100 languages and for names spelled as the book's details
spell them.

A `transcribe` job makes the transcript of one copy of an edition:

1. Every other heartbeat, a node looks for a book on its destinations
   with no transcript whose audio has stood for an hour, and queues a job
   pinned to itself. The job waits behind every other job.
2. The job plans what to listen to over the copy's whole running time:
   sixteen two-minute windows spread over the book, or all of it when a
   full transcript was asked for. A book of 32 minutes or less is heard
   whole.
3. It opens the media worker's decoded stream at each window, as a
   player does, brings the audio to 16 kHz mono and cuts it at pauses
   into stretches of about 25 seconds.
4. Each stretch goes to the model with the edition's title, series,
   authors and narrators as hints. A stretch whose text looks wrong
   (clear speech and little text, or text that repeats itself or the
   hints) is run again in shorter pieces without hints.
5. It writes one transcript file beside each audio file, named after it
   with `.transcript.jsonl` added, and records the copy's rows together,
   so a transcript the library shows is whole.

The transcript file is JSON lines: a header with the model, its
revision, the mode (`sample` or `full`), the audio's length and the
spans listened to, then one line for each stretch that held speech with
its start and end in milliseconds, the text and, when the model gives
them, a time for every word.

The walk gives way to everything else. It starts no further book after
two minutes of work, and the next heartbeat queues another while books
remain. With `media.transcripts = "idle"`, the default, a walk is queued
only while other work uses under 35 % of the node's processors, and a
running walk measures them every 20 seconds and stops in the middle of a
book when they are busy. What it heard is kept under the cache folder,
and the next walk continues from there. `always` leaves out the
processor checks; `off` queues no walk.

A copy the worker cannot decode is marked unreadable and is not read
again until one of its files is rewritten. A transcript made again
writes over the files of the one before; when it cannot be finished,
the book has no transcript until a later walk makes it. A book whose
audio could not be fetched is tried again on a later walk. When a walk
gets nothing done, the node waits a day.

One job at a time transcribes a book on a node. A walk leaves a book
that another job is transcribing to that job, and a job someone asked
for waits for the walk to finish the book first. A sample never takes
the place of a full transcript. A model that takes less than one second
of audio at a time is not used.

To transcribe a book now, or to ask for its full text:

```bash
bookclerk library transcribe <ID>          # sixteen samples, now
bookclerk library transcribe --full <ID>   # the whole book
bookclerk library transcribe               # every book with no transcript
```

The last form starts at the first book whatever the scheduled walk has
reached, and leaves out audio written within the last hour, which may
still be arriving.

`<ID>` is an edition id or a title id (uuid, ASIN, ISBN, product id).
The job runs on this install's node unless `--node` names the one that
holds the audio. An Administrator can do the same from the web API:
`POST /api/library/editions/{id}/transcript` queues the job on the node
that answers, `POST /api/library/editions/{id}/transcript/full` asks for
the whole book first, and `GET /api/library/editions/{id}/transcript`
says what the library has. A job someone asked for is not a walk: it
runs whatever `media.transcripts` says and however busy the node is, and
replaces the transcript the edition has. A request for the full text
stands, so a copy acquired later is heard whole by the walk.

The model sets the pace. On four processor cores the default model,
measured alone, hears about 27 seconds of audio a second: a little over
a minute for a book's samples and about 22 minutes for a ten-hour book
in full. Decoding the audio adds to that.

A transcript stays with its audio. It is deleted with the copy, and it
never goes to the catalog or to any hosted service.

A book transcribed in full can be read: its tracks play with captions,
and a patron who may download can take it as an EPUB. Both are made
from the transcript files on request; see
[Captions and an ebook](playback.md#captions-and-an-ebook).

#### Vectors of a transcript

On a node that also serves the library's text-embedding model, the same
job turns each transcript into vectors: one for every two minutes that
were listened to and one for the book. They are stored in the library's
database beside the vectors of its works, in the same vector space. A
search by meaning reads the book's beside the vector of its description
([Library search](../internals/library-search.md#meaning)). A library that
contributes to the shared catalog sends the book's vector of store
audiobooks, never the text (see
[What the plugin contributes](integrations.md#what-the-plugin-contributes)).
Nothing uses those of the two-minute windows yet.

- A transcript is embedded as soon as the job has stored it. A walk then
  looks for transcripts without vectors, which is how books transcribed
  before the embedding model was deployed, or by another node, get
  theirs.
- A node with the embedding model and no speech model makes vectors
  only. It needs a destination that holds the transcript files.
- The job gives way in the middle of a long book as it does while
  listening, and continues with the windows it had not reached.
- A transcript made again gets new vectors, and so does every transcript
  when the library changes its embedding model. The text is read from
  the transcript files; no audio is heard again.
- `media.transcripts = "off"` stops this with the rest of the scheduled
  walk. A transcript someone asks for is still embedded when it is
  stored, and a walk someone asks for still makes the vectors that are
  missing.
- A node that cannot decode audio (no media worker) still makes the
  vectors of the transcripts that stand.
- When a book's audio is removed, the vectors of its transcript are
  removed within the hour, with any setting.

Making them is quick next to listening: a sampled book is about twenty
short texts for the model.

> [!NOTE]
> A library's first walk downloads and decodes 32 minutes of every
> stored book. On a destination that bills for downloads, set
> `media.transcripts = "off"` before deploying a speech model if that is
> not wanted.

#### Words of a transcript

The transcript files lie on the destination that holds the audio, which
other nodes may not reach, and every node keeps a search index of its own.
So the job also stores a transcript's words in the library's database, each
once with how often it is said, and the indexes read them there (see
[Library search](../internals/library-search.md#descriptions-and-spoken-words)).
The order of the words is not kept, so the text cannot be read from them.

- The words are stored as soon as the transcript is. A walk looks for
  transcripts without them, so books transcribed by an earlier release get
  theirs. This needs no model.
- A sampled book takes about 10 KB of the database, a ten-hour book heard
  whole 40 to 75 KB.
- `media.transcripts = "off"` stops the walk that looks for them. The words
  that are stored still count in a search.
- When a book's audio is removed, the words of its transcript are removed
  within the hour, with any setting, and the search forgets them.

### A file in several languages

In the library's book model a reading in another language is another
expression of the work, so the library links each stream that reads the
book (role `main` or `dub`) to the expression it reads when it stores the
probe:

- A stream in the edition's own language, or one that states no
  language, reads the edition's expression. When the edition's language
  is unknown, a stream in the default stream's language (the first
  stream marked default, else the first stream) reads it too.
- A stream in another language reads the work's expression in that
  language: the only one of the right kind (a narration, or a
  dramatisation or podcast like the edition), else the only one of those
  with the edition's abridgement. Titles are never compared.
- When the work has none that fits, or several that fit equally, the
  library creates one: that kind and language, the edition's
  abridgement, no credits. Its id is derived from the work, kind,
  abridgement and language, so every node and every later probe finds
  the same one. A store listing never joins it, since a listing only
  joins an expression whose narrators match its own.

A book's page then lists every language its stored files read in
(`languages` on each edition of `GET /api/library/works/{id}`), and a
search hit for a book the library holds names the languages it holds it
in (see [Discover](../guide/discover.md)). Streams probed before links
were recorded are linked by the daily `file_probe` job.

A player plays one language of such a file at a time. For a session in
one language, the `stream_view` job builds the header of a file holding
that language's audio track alone: the host reads the stored file's
`ftyp` and `moov` boxes (at most 64 MiB, found by walking the top-level
box headers with ranged reads, never the audio) into a scratch file, and
the worker rebuilds the `moov` around the one track, enabled and with
the movie's duration set to the track's own. The host keeps the
header under `cache/stream-views/` and serves it followed by the byte
range of the stored file that holds the track's samples (see
[Books in several languages](playback.md#books-in-several-languages)).

A delivered or uploaded copy of one file whose streams each carry their
own chapter track gives the library a chapter list per language: each
language's reading (the default stream when it reads in that language,
else the first reading in it; commentary is left out) claims its own
track's list in its language. The list in the edition's language (the
listing's, else the default stream's) is the edition's own, whichever
track the file names first, and a reading that names its language goes
before one that names none. When the edition's language is unknown, every
list is the edition's own and the default reading's wins.

A copy in several files claims only the file-wide list, since each file
is its own timeline. An upload whose edition's language can't be read
records no chapters rather than guess which list is the edition's own.

The tag reader gives every stream of a multi-stream file the list it
names; a stream that names the file-wide list is marked as playing it, so
that list counts once toward the 4,096-chapter limit. A stream past the
32-stream limit is dropped, and its chapter track is not read.

### Chapters of a single packaged file

When an acquire packages one delivered file that is not an M4B (an M4A,
MP3, FLAC, Ogg, Matroska or WebM file) into an M4B and the store lists no
chapters, the M4B keeps the chapters embedded in that file. From a file of
several audio streams, it keeps those of the stream that is packaged. The
first chapter is made to start at 0, and a chapter that starts with another
or past the end of the audio is dropped, because an output split by chapter
is cut at these starts. The sidecars list them too. A
file with no chapters gets one chapter named after it, and chapters from a
metadata provider still replace either. Like every other tag, they are
embedded only when `fixup_metadata` is on.

### Chapters an acquire records

An acquire writes chapters into the files and also records, in the
database, every chapter list it computed for the edition: the markers the
store returned (or one chapter per delivered part when it returned none),
the layout a metadata provider answered, and the provider's chapters after
the worker's `align_chapters` job snapped them to the spoken titles. Each
is a claim from its own source, and the library chooses the list the
edition plays (see [Chapters](playback.md#chapters)). A failed record is
logged and never fails the acquire, because the files already hold their
chapters.

## Install the worker

Build the worker and ship it with the hosts, beside the plugin jail's
launcher (found the same way):

```sh
cargo build --release -p bookclerk-cli -p bookclerkd -p bookclerk-media-worker -p bookclerk-jail
```

The Docker image ships it in the read-only bundle under `/opt/bookclerk`,
next to `bookclerk` and `bookclerkd` (see
[Running Bookclerk → Docker](operations.md#docker)).

The pool looks for the worker in this order:

1. `media.worker_bin` in `config.toml`
2. `BOOKCLERK_MEDIA_WORKER`
3. `bookclerk-media-worker` beside the running executable

Each candidate must exist, so a stale configured path fails loudly.
The hosts have no codecs of their own: only the worker links
`bookclerk-codecs`, so without it media jobs are refused in every
isolation mode.

### WMA, Dolby and AMR decoders

WMA, AC-3, E-AC-3 and AMR decode through
[`karbon-audio`](https://crates.io/crates/karbon-audio), a Rust crate, in
every build ([ADR](../adr/rust-audio-decoders.md)):

- A file that starts like ASF, raw AMR or a raw AC-3 stream goes straight to
  it. Symphonia reads every other file and picks the track. An AC-3 or
  E-AC-3 track it picks is decoded from its packets. An MP4 it can't read or
  can't name the audio of, such as AMR in a 3GP file, with or without video,
  is opened again through `karbon-audio`.
- Seeking in a WMA file searches the packets' own times, so resuming a long
  book on remote storage reads a few packets instead of the whole file.
  A raw AMR file is read and decoded a minute at a time for the same reason.
- An AC-3 or E-AC-3 stream that changes its sample rate or channels partway
  fails with an error that says so, because its later audio would come out
  damaged. A single damaged frame doesn't fail it.
- Dolby's dynamic range compression isn't applied: the audio keeps the
  range it was mixed with.
- The version is pinned exactly, because the crate is young and reads
  untrusted files.

On Linux, a test compares the output with FFmpeg's. The `bookclerk-libav`
crate downloads one pinned FFmpeg release, checks its SHA-256 and builds
only those decoders, so the first test build takes about half a minute
longer and needs `curl`, `tar` with xz support, a POSIX shell and `make`. No
package contains it.

## Configure it

```toml
[media]
workers = 0             # 0 derives one per core, capped at 8; 1 when memory.max <= 1 GiB or cpu.max is one core
isolation = "required"  # required | best-effort | off
# worker_bin = "/usr/local/bin/bookclerk-media-worker"
fingerprints = true     # fingerprint stored audio in the background
transcripts = "idle"    # off | idle | always: when to transcribe stored books in the background
```

Environment variables win over TOML, as everywhere else:
`BOOKCLERK_MEDIA_WORKERS`, `BOOKCLERK_MEDIA_ISOLATION`,
`BOOKCLERK_MEDIA_WORKER`, `BOOKCLERK_MEDIA_FINGERPRINTS` and
`BOOKCLERK_MEDIA_TRANSCRIPTS`.

`fingerprints` turns the [audio fingerprint](#audio-fingerprints) walk on
or off. Prints already stored are kept when it is turned off.

`transcripts` says when the [transcript](#transcripts) walk runs: only
while the node has little else to do (`idle`), whenever a book lacks a
transcript (`always`) or never (`off`). It does nothing on a node with
neither a speech-to-text model nor a text-embedding model, and a
transcript someone asks for is made in every mode. Transcripts already stored are kept when it is turned off.

### Isolation modes

`isolation` decides what happens when a confinement layer doesn't
engage:

- **`required`** (default): refuse the job. A host that can't sandbox
  shouldn't decode untrusted audio next to the master key.
- **`best-effort`**: apply what the platform supports and log the rest.
  For kernels without Landlock, where you accept unconfined codecs.
- **`off`**: run the worker without any confinement. For development only.

> [!IMPORTANT]
> `best-effort` only covers layers the **platform** can't enforce. A
> worker binary that was never installed is a packaging error, and every
> mode refuses the job. Set `isolation = "off"` only if unconfined codecs are
> really what you want.

The pool decides at startup, not at the first acquire. A host that can't
honor its mode says so in the startup log, instead of failing every book
later.

### Changing settings while running

`[media]` reloads without a restart. A change builds a new pool, sends
new jobs to it, and lets the old one drain. Nothing is interrupted, and
nothing waits.

- Jobs already running keep the isolation they started with. A worker
  confines itself at spawn and can't change afterwards, so lowering
  `isolation` never loosens a running job, and raising it never confines
  one after the fact.
- While the old pool drains, total codec concurrency can briefly reach
  its in-flight jobs plus the new limit. That only shrinks, because the
  old pool admits no new jobs.

> [!NOTE]
> If you lower `media.workers` to relieve memory pressure, the new limit
> applies to new jobs at once, but jobs already encoding run to the end.

## Troubleshooting

### `refusing to run <job>: the media worker is missing or cannot be confined`

Either the worker binary wasn't found (a configured path doesn't exist,
or nothing sits beside the host) or the platform has no way to confine
itself. The startup log says which, naming the folder it searched or the
backend that fell short.

- **The worker is missing.** Install it beside the host binary, or point
  `media.worker_bin` at it. No isolation mode runs without the worker.
- **The platform can't confine.** If you accept unconfined codecs, drop to
  `best-effort`.

### `media worker (<job>) failed: worker exited with <status> before replying`

The worker died during the job. Its stderr goes to the host, so the
confinement summary and any codec output are in the daemon log just
above.

### `media worker (<job>) failed: worker reported success but exited with <status>`

The worker wrote a success reply and then died anyway, which it has no
legitimate way to do. It is usually the OOM killer, or a signal arriving
between the reply and the exit.

The job fails instead of being recorded, because a killed process can't
vouch for the file it just wrote. Check the host's memory pressure, and
lower `media.workers` if encoders are killed under load.

### A job can't find an input that is clearly on disk

The path wasn't in `read_paths()` for that kind of job, so the jail
denied it. A new input for a job must be added there too. The worker
checks declared inputs before it runs the codec, so the error names the
path instead of a bare `No such file` from inside a decoder.

### Everything is slow, with idle cores

`media.workers` is the cap. Acquire **batches** are also run one at a
time, by the job queue's `network` class (concurrency 1 by default) and
the daemon's `work_lock`. The pool limits codec work within one acquire,
not across acquires. See [Jobs](../internals/jobs.md).

## How the boundary works

One job is one process. Workers are never reused: confining a file system
can't be undone and applies to the whole process, so a long-lived worker
would need a jail wide enough for every job it might get. Media jobs take
seconds to minutes, so a few milliseconds to spawn a process is nothing
next to a tight per-job allowlist.

1. The host writes a JSON `MediaJob` to the worker's stdin, and closes it.
2. The worker builds its policy from the job and confines itself. On
   Windows, `bookclerk-jail` applied that policy at spawn instead.
3. It runs the codec and writes a JSON reply to stdout.

A confined worker can start threads but no other process, so when the host
stops one (at its deadline, or for a reply that is too large) nothing of it
keeps running. On Windows the Job Object ends everything inside it instead.

Nothing configures the jail apart from the request, so a job can never
get more than it declared.

### By platform

| Platform | Backend | File system | Syscalls | Network | Memory, CPU, processes |
| --- | --- | --- | --- | --- | --- |
| Linux | Landlock and seccomp-bpf | Allowlist | Deny list | No sockets | cgroup v2, only when the spec sets limits (the media spec doesn't) |
| macOS | Seatbelt (`sandbox_init`) | Deny-by-default SBPL profile | Not applicable | Denied in the profile | Not supported (file system and network only) |
| Windows | AppContainer | At spawn only | Not applicable | No network capabilities | Job Object (media defaults: 2 GiB, 64 processes, CPU uncapped) |

**macOS** has no seccomp. Seatbelt gates classes of operations, not
syscall numbers, so the syscall layer reports "not applicable" rather
than a gap. The `(deny default)` profile already refuses `exec` and
anything not listed.
[The macOS profile](../internals/guest-jail.md#the-macos-profile) says what
it lists.

**Windows can't confine a running process**; AppContainer isolation is
granted at `CreateProcess`. So on Windows the pool launches the worker
through `bookclerk-jail`, the launcher plugins use:

- The launcher applies a **per-job** AppContainer profile and an ACL
  allowlist built from the job's read and write paths. Bookclerk never
  changes DACLs under protected, OS-managed folders.
- The worker joins a kill-on-close Job Object before it runs, with higher
  memory and process limits than plugins get.
- The worker skips confining itself and relies on that outer jail.
- Missing allowlist paths fail closed in the launcher, before the worker
  starts.

> [!WARNING]
> Ship `bookclerk-jail` beside the worker. With the default
> `isolation = "required"`, a missing jail refuses media work instead of
> decoding unconfined.

### What each job may touch

| Job | Reads | Writes |
| --- | --- | --- |
| `encode_mp3`, `encode_opus` | The input file | The job's own folder |
| `remux_trimmed`, `keep_stream` | The input file | The job's own folder |
| `fixup` | The input file and cover art | The job's own folder |
| `package_m4b` | Every part | The job's own folder |
| `align_chapters` | The input file | Nothing |
| `stream_view` | The stored file's `ftyp` and `moov`, copied to a scratch file | The job's own folder |
| `covers` | Nothing (images arrive on stdin) | Nothing |
| `tags` | Nothing (file ranges arrive on stdin) | Nothing |
| `pcm` | Nothing (track ranges arrive on stdin) | Nothing |
| `extract_archive` | The uploaded archive | The job's own folder |

Write grants are folders, not single files, because codecs stage output
in temporary files beside the destination. Each job that writes gets a new
empty folder, `.media-job-*`, inside the one its output belongs in; the
host removes it when the job ends. When scratch space is too short for a
second copy of the audio, `fixup` tags the file itself: the host moves
the file into the job's folder first, so no copy is made, and puts it
back if the job fails. Packaging
can't know the final sample table until it has read every part, so it
first spills the joined AAC data to a scratch file. That file goes in
the job's folder, not `$TMPDIR` (which the jail doesn't grant), and is
deleted when the job ends.

### What the host takes back

A crafted file can take a worker over, so the host treats what a worker
leaves behind and what it says as untrusted:

- **The output is moved first and checked second.** The host renames the
  one file it asked for into a folder of its own, then requires a regular
  file: a symbolic link left in its place (to `master.key`, say) is
  removed and the job fails. Only a file that passes takes the output's
  name, so a file already there outlives a failed job. An archive's entries are checked folder by
  folder, and only the files its report names are kept. Anything else in
  the job's folder is deleted.
- **The reply names no paths.** The host knows where it asked for the
  output. The reply must be the kind the job answers with and stay within
  what the job allows: no more chapters than parts, an alignment's own
  titles, an archive's caps.
- **The reply is bounded.** The host stops reading, and stops the worker,
  at a size worked out from the job (64 KiB for most, at most 64 MiB). An
  error message is cut to 2,000 characters and a log line to 8 KiB.
- **A job has a deadline**: 30 minutes, plus a second for every 16 KiB of
  input. A worker still running then is killed and the job fails. It could
  start no other process, so nothing of it is left.

The host never parses a downloaded file itself, not even for its running
time: the `tags` worker reads that too. The reply reader is fuzzed by the
`media_job_reply` target (see [Fuzzing](../contributing/fuzzing.md)).

### A clean environment

The worker starts with a scrubbed environment. It gets its job over stdin
and needs nothing from Bookclerk's configuration, so `BOOKCLERK_*`
variables, operator tokens and cloud credentials are dropped at spawn.
It keeps only locale, time zone, `RUST_BACKTRACE`, and the Windows
variables the loader and AppContainer need (such as `SystemRoot`, `PATH`
and `LOCALAPPDATA`). Otherwise a compromised codec could read the host's settings
from its own environment.

### Symbolic links

A symbolic link is granted at its **resolved target**, because that is
the inode the kernel checks. Declaring a link grants whatever it points
at. The host builds every job path from its own cache and output roots,
so nothing untrusted chooses them. A destination plugin that builds
output paths from user input should canonicalize them first.

## What this jail doesn't cover

### DRM decryption stays in the store plugin

DRM decryption also parses ISO-BMFF from outside sources, but it doesn't
run in a media worker. Audible's Adrm and Widevine CENC decryption run on
a blocking thread inside whichever process hosts the store plugin.

Two reasons keep it there:

- **Keys.** Decryption needs each title's content key, and the host is
  built never to hold one: `fetch_title` decrypts inside the store plugin
  and streams plain files. Decrypting in the pool would mean writing
  content keys to a worker's stdin, trading a parser boundary for a
  key-handling one.
- **Distribution.** The decryption code lives in a plugin that can be left
  out of a build or package, which some regions may require of anyone
  shipping the core binaries. Moving it into `bookclerk-media` would
  remove that option.

### Brand trimming follows the same line

Where Audible's brand intro and outro sit is arithmetic on
`chapter_info`. `bookclerk_mp4::brand_trim_range` computes the window
(`bookclerk-mp4` holds it so the Audible guest need not link
`bookclerk-media`), and the plugin applies it during the decryption pass it
already makes. So the branding never reaches the disk, and no second copy
of the file is made. Chapter splitting works on clear media, so it is an ordinary
`remux_trimmed` job in the pool.

### The shared MP4 code

The ISO-BMFF code underneath is shared, without moving that line.
`bookclerk-mp4` owns the parser, the sample table and the progressive
remuxer for both callers. What differs is the `SampleTransform` each
passes in:

- `bookclerk-media` passes `CopySamples`, which passes data through
  untouched.
- The Audible plugin passes a decryptor that holds the content key and
  CENC metadata. The remuxer never sees either.

The remuxer keeps every audio track of a progressive input: a second
language or a second quality comes out beside the first. It reads at most
32 audio tracks, and leaves out a later track that does not parse, whose
samples lie outside the file, whose sample tables would take the file's
samples past the single-track limit, or whose boxes use the 64-bit or
to-end header form. A fragmented (DASH) Audible download still comes out
with its one track, and the Audible plugin refuses a track whose samples
use more than its first sample description. Each track's samples are
written in one run of `mdat`, the tracks one after another, so a reader
that wants one stream reads one range of bytes. A trim cuts every track at
the same moment, and a later track it leaves empty is dropped. The kept
tracks share an alternate group, with only the first enabled one left
enabled (a lone track left is always enabled), so a player plays one language at a time and lets the listener
switch. Each call to the `SampleTransform` names the track it is for, so
a decryptor holds one cipher per track: the Audible plugin decrypts each
CENC track under its own `tenc`, and refuses a file with a track under
another key rather than copy ciphertext out as clear.

A remux can also keep one audio track alone, named by its `tkhd` id. The
media worker's `keep_stream` job does that for each language of a
delivery whose MP3 or Opus copy is written once per language (see
[One file per language](output.md#one-file-per-language)); the track
comes out enabled, with the same checks as any kept track. An id no
audio track has, or one two tracks share, is refused.

The Audible plugin repackages a download in place: the samples are
decrypted and moved within the file they arrived in, and the new header is
written around them, so a title needs scratch room for its download and
its header, not for two copies. The result is byte for byte what the
two-file remux writes.

Any other track, such as a video or picture track, is left out. So is the
main stream's chapter `text` track (the enabled audio track's, else the
first's), along with every audio track's reference to it: those chapters go
back in afterwards, from the store's own chapter list. When several audio
tracks are kept and another one names a chapter track of its own (a dub on
another timeline), that track is kept with it. A trim cuts its chapters
with the audio, and its titles follow the audio in `mdat`. A chapter track
that does not parse is left out rather than fail the remux.

Writing chapters into an M4B follows the same line: the list replaces the
main stream's, for every stream that shares it, and another stream's own
chapter track stays as it is.

No cipher, key or license code links into the shared crate, so leaving
the plugin out of a build still leaves out every part of decryption. See
[shipping without a store](../internals/guest-jail.md#shipping-without-a-store),
a build both hosts support and CI checks.

Sharing also made both muxers faster:

- Both used to clone the whole sample table to trim it, once in the
  plugin and once in the host. The shared remuxer selects by index, so a
  trim no longer allocates a second table.
- Both used to copy samples one syscall at a time: a `seek`, a `read` and
  a `write` per AAC frame of a few hundred bytes, a couple of million
  times per book. `SampleReader` buffers reads and tracks position, so
  samples in track order hit the buffer instead of seeking, and the
  writers are buffered to match.

Measured with `cargo run --release -p bookclerk-mp4 --example bench_remux`,
a copy remux of a 3-hour book went from about 700 ms to 400 ms. The same
buffering covers the packaging muxer and the plugin's fragmented-DASH
path.

### The plugin jail covers decryption

Confining the store plugin's process covers the decryption parser, and
everything else a store does. First-party stores ship only as plugins
(native binaries, or workerd isolates like those of Chirp, Libro.fm and
GraphicAudio), so one jail reaches
Audible, Libro.fm, Chirp, GraphicAudio and LibriVox together. Hosts always run them as external plugin processes, never
inside `bookclerkd`, so decryption stays out of the host. With the default
`plugins.isolation = "required"`, a store whose jail cannot be applied is
not loaded at all. See [The guest jail](../internals/guest-jail.md#the-guest-jail).

## Next steps

- [Architecture](../internals/architecture.md): where the pool sits in
  the acquire pipeline.
- [The guest jail](../internals/guest-jail.md#the-guest-jail): the other
  confined tier, for plugin processes. It lives longer, grants more, and
  is applied by a launcher.
- [Configuration](configuration.md): every `config.toml` setting.
- [Running Bookclerk](operations.md): running `bookclerkd`.
