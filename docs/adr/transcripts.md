# ADR: Transcripts come from an optional plugin through a speech-to-text task

- **Status:** Accepted; the `speechToText` task, the words of a
  transcript in the Library's search ([Words](#words)), the `transcriber`
  plugin with its Parakeet and Whisper packs
  ([Speech model packs](../internals/speech-model-packs.md)) and the
  `transcribe` job ([Transcripts](../server/media.md#transcripts)), which
  also makes the transcript's vectors, and captions and ebooks
  ([Captions and an ebook](../server/playback.md#captions-and-an-ebook))
  are built; the GPU path, the read-along ebook and sending vectors to
  the catalog are not yet
- **Date:** 2026-12-25
- **Related:** [Models run in plugins](ai-models.md), which this adds a
  task to, [The embedder in Rust](rust-embedder.md),
  [Library data model](library-data-model.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

An audiobook's words are the best description of it, and the library
cannot read them. A transcript would give:

- **Text to read along with.** Captions (WebVTT) beside the audio, and an
  ebook built from an audiobook that has none.
- **Vectors of what a book says.** Today a book's vector comes from its
  description, a few sentences a publisher wrote. Vectors of the narrated
  text place a book by its content, for Discover and for semantic search.
- **Evidence for the catalog.** Vectors of a recording, contributed to the
  shared catalog, let libraries that hold the same book agree on it and
  give a later embedding model something to be tested against.

Speech recognition is model work. The
[model plugins decision](ai-models.md) already says where that runs: in a
jailed plugin behind the `ai` entrypoint, never in the host. It named
transcription as the next task after text embeddings.

Two open models were measured on three hours of public-domain recordings
in English, German, French and Spanish, against the books' own text:

| Model | Word errors (EN / DE / FR / ES) | Speed on 4 CPU cores |
| --- | --- | --- |
| Parakeet TDT 0.6b v3, 8-bit | 3.0 / 6.6 / 3.7 / 2.8 % | 72 times real time |
| Whisper large-v3-turbo, 8-bit, with hints | 2.2 / 5.9 / 3.7 / 2.0 % | 11 times real time |

Parakeet reads 25 European languages and writes punctuation and a time
for every word. Whisper reads about a hundred languages and takes a
prompt, which fixes names: with the book's title, authors and narrators
as a prompt it got 98 % of those names right, against about 90 % without
and 87 % for Parakeet.

Both make mistakes a job must catch. Parakeet lost 12 words in three
hours when the audio was cut into 25-second pieces and 109 when cut into
60-second pieces. Whisper writes text for silence unless silence is cut
out first, and with a prompt about one stretch in a hundred skips a
passage or repeats the prompt; running that stretch again without the
prompt fixes most of them.

The 8-bit Parakeet files load unchanged in the Rust runtime the embedder
already uses, close to the speed of the C++ runtime they were made for,
in 1.8 GB of memory, and so does Whisper once its weights are made 8-bit
the way the embedder's are. On a GPU both models run through a Rust GPU
runtime (`burn`) from the same 8-bit files, with the weights expanded to
full precision as they load and no loss of accuracy; there a ten-hour
book takes Whisper about 15 minutes instead of an hour. So the
[embedder's rule](rust-embedder.md), no C or C++ in a model plugin, can
hold for speech too.

## Decision

### Speech to text is a task of the `ai` entrypoint

`AiTask` gains **`speechToText`**. Nothing else about the entrypoint or
the `AI` binding changes: a plugin lists the task under `[ai].serves` or
`[ai].calls`, the operator grants `ai:speechToText`, and
`@library/speech-to-text` names the model the library chose.

One run carries **one stretch of audio**, not a file:

- The audio is one channel of 16-bit samples at 16,000 a second, at most
  60 seconds. A caller cuts a book into stretches; the model plugin never
  opens a media file and never parses a container or codec. Decoding
  stays in the [media worker](../server/media.md).
- The caller may say the language spoken and give up to 64 **hints**:
  names and unusual words likely to be said. A model uses what it can
  (a prompt, phrase boosting) and may ignore the rest.
- The answer is the text as one line, the model's revision and, when the
  model lists `wordTimes`, each word with its start and end in
  milliseconds. A model may also state the language it wrote and how sure
  it is, from 1 to 100. Audio with no speech is an empty text, not an
  error.

A listed speech model states `maxAudioMs`, the longest stretch it takes,
and `wordTimes`. The host refuses a run whose audio is longer than the
model's limit before the model sees it.

The host treats every reply as untrusted, as it does vectors. It refuses
a reply with another revision, a line break or control character in the
text, a word outside the audio or before the word ahead of it, words from
a model that listed none, or output for another task beside the text.

A run of audio counts as one item of the caller's 240 a minute. That is
enough for a plugin to transcribe a short clip; a whole book is the
host's job, below.

### An optional first-party plugin serves the models

A new optional plugin, `transcriber`, will serve speech models. It is a
native guest with no network, like the embedder, and it uses the same
Rust runtime, so it brings no C or C++ and needs no GPU.

**Parakeet TDT 0.6b v3 is the default**, because it is the model a
CPU-only library can afford and it gives word times: about eight minutes
for a ten-hour book on four cores. **Whisper large-v3-turbo is an
optional pack** for languages Parakeet does not read and for books where
names matter; it takes about an hour for the same book on four cores.
Models arrive as [packs](../internals/model-packs.md), so adding one is
not a host change.

A GPU is not required. The CPU is the platform every library has, so the
8-bit models on the Rust runtime are the baseline. Where a node has a
GPU, the plugin will prefer it, through a Rust GPU runtime (`burn`). A
model is still one pack: the plugin expands the 8-bit weights to full
precision as it loads them for the GPU. How a jailed guest is given a GPU
is its own decision, with [its own record](plugin-gpu-access.md), because
it widens what the guest can reach.

### The host transcribes in a background job

A `transcribe` job reads a stored copy through the media worker, cuts it
into stretches of about 25 seconds at pauses, and runs each through the
`speechToText` model with the edition's title, series, authors and
narrators as hints. It checkpoints, so a restart resumes where it
stopped.

- **Sampling is the default.** The job transcribes 16 two-minute windows
  spread over each book, enough for vectors. A full transcript is made
  when someone asks for one.
- **It runs when the machine is idle** and stops when other use picks
  up, unless an operator started it by hand.
- **It checks each stretch.** A stretch with clear speech and little
  text, or with text that repeats itself or the hints, is transcribed
  again, in shorter pieces or without hints.

### What a transcript is and where it may go

A transcript is a file beside the audio copy it was made from, with a row
that records the model and revision that wrote it. Captions and ebooks
are rendered from it; a read-along ebook that embeds the audio is an
option, off by default.

Captions (WebVTT, one file a track) and the ebook (EPUB 3, text alone)
are written from the transcript files each time they are asked for and
stored nowhere, so they can never disagree with the transcript or
outlive the copy. Only a transcript of the whole recording is rendered:
a sampled one would read as captions that stop and a book with holes.
Captions are served behind the checks of the play session whose track
they belong to. The ebook is a copy to keep, so it also needs the
Download member control, as a saved audio file does. The rules that cut
text into cues and paragraphs are pure code in `bookclerk-transcript`
(`captions`, `ebook`), each with a format number that is part of the
answer's `ETag`.

A model without word times still gives captions: the time of a stretch
is shared among its words by their length, which is close enough to read
along and not to highlight a word.

**A transcript travels only with its audio.** A linked library that may
acquire a copy may take the transcript with it, because it could make the
same text from the audio. A transcript never goes to the catalog or to
any hosted service.

**Vectors may leave.** A library that contributes to the catalog sends,
for books acquired from a store, one vector for the book, keyed by the
audio fingerprints of its files
([Content vectors](global-catalog.md#content-vectors)). The vectors of its
two-minute windows stay until something reads them: a
ten-hour book has about 300.

### Vectors

The `transcribe` job makes the vectors of every transcript that stands,
on a node that serves the library's text-embedding model and holds the
transcript files.

- **The library's text-embedding model makes them**, whichever speech
  model wrote the text, so they compare with each other and with every
  other vector of the library. In the measurement the same passage
  transcribed by both speech models gave vectors with a cosine of 0.91
  to 0.93 and matched each other first 99.6 % of the time or more.
- **A window is two minutes of what was listened to.** Each span the
  transcript covers is cut into windows from its start, so a sampled
  book has a window for each of its samples and a book heard whole has
  one for every two minutes. An end shorter than 30 seconds joins the
  window before it. A window in which nothing was said has no vector. A
  file heard whole in which nothing was said has no transcript file and
  still counts as listened to, so the windows after it start where
  they would if it held speech.
- **A window's text is read whole.** A model reads only so many tokens
  of a text, and two minutes of speech can be more, so the text is cut
  between stretches into pieces: three characters for each token the
  model says it reads, and never more than 1,600 (1,536 for a model
  that reads 512 tokens). The window's vector is its pieces' vectors,
  each at length 1, added and made length 1. Three characters a token
  holds for languages written in an alphabet; a script that takes a
  token for every character needs its own count before a speech model
  that writes it is shipped.
- **The book's vector is its windows' vectors as one**, made the same
  way, so every window counts the same. The number of windows that went
  into it is the number of window vectors stored.
- **The text stays.** The vectors are made from the transcript files, so
  they are made again from the same text when the library changes its
  embedding model, and nothing is listened to twice.

Both are rows of `embeddings` stamped with the transcript's write, so a
transcript made again (a full one after a sample) is embedded again and
the earlier vectors are removed: at the end of a walk, and once an hour
by every node's heartbeat, so the vectors of a book that left go even
when no walk is due. A window's row is also keyed by the
write, so two nodes at work on two writes of one edition never mix
their windows. Windows are stored a run of the model at a time, and the
job gives way between runs as it does between stretches of audio; when
it continues, it makes only the windows that are missing. How they are made has a version number
(`VECTOR_FORMAT` in `bookclerk-transcript`), which the catalog
contribution sends with them.

### Words

A search by word needs the words of a transcript on every node, since each
keeps a search index of its own, and the transcript files are only where the
audio is. Three ways were weighed:

- Each node reads the transcript files. A node that cannot reach the
  destination finds nothing, and one that can reads every file again
  whenever it builds its index.
- The text goes into the library's database. That keeps a second copy of
  the whole text, several hundred kilobytes for a book heard whole, and
  the text would no longer stay beside its audio.
- **The words go into the database, each once with how often it is said.**
  That is what a search index is made of, it takes a tenth of the space,
  and the text cannot be made from it. This is what is built
  (`edition_transcript_words`).

The words carry the transcript's write, as its vectors do, and leave with
it. They are stored as written, not as the index looks them up, so an index
that reads words another way is built from the same rows. They stay in the
library: no plugin is given them, and the `edition_updated` event that tells
the indexes about them says only that the transcript changed.

What a search by phrase, the passage a word was said in or a link to its
place would need is the text itself with its times, which is not decided
here.

## Consequences

- A plugin can transcribe a clip today by calling `AI` with
  `speechToText` once a plugin serves it. No first-party plugin serves it
  until the `transcriber` plugin lands.
- A speech model cannot be handed a file to parse, so a hostile audiobook
  reaches only the media worker's decoders, never a model plugin's code.
- A caller owns the cutting. A plugin that sends long stretches gets a
  refusal naming the model's limit rather than a slow or truncated
  answer.
- Sixty seconds of audio is 1.92 MB, more than a batch of texts. The
  bridge a workerd plugin calls `AI` through accepts bodies up to 3 MiB
  for it.
- Word times are optional per model. Captions from a model without them
  are timed to the stretch, not the word; highlighting a word as it is
  said needs a model that lists them.
- A full transcript costs CPU time the operator must choose to spend;
  sampling keeps the default cost under a minute a book.
- The names in a book are right only as often as the hints and the model
  allow. Parakeet gains little from hints, so a library that cares about
  names will want Whisper for those books.
- Whisper writes no word times itself. They are worked out from its
  attention, which its pack must expose, by an alignment step in the
  plugin; measured, nine in ten of its word starts fall within 0.2
  seconds of Parakeet's.
