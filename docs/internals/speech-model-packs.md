# Speech model packs

This page describes how a speech-to-text model is stored on disk for the
optional first-party `transcriber` plugin, how the plugin runs it, and
how the plugin was checked against the published model. The decision
behind it is in [Transcripts](../adr/transcripts.md); the task the plugin
serves, `speechToText`, is described in the
[plugin ABI](../plugins/abi.md).

> [!NOTE]
> The host's `transcribe` job calls the model for the books a node
> stores: see [Transcripts](../server/media.md#transcripts).

## A model directory

Models live in the plugin's data directory, one directory per model id:

```text
models/
  parakeet-tdt-v3/
    model.json      the model description, with the vocabulary in it
    encoder.onnx    the published encoder, 8-bit weights
    decoder.onnx    the published decoder and joint network, 8-bit weights
  whisper-large-v3-turbo/
    model.json              the model description
    encoder.onnx            the encoder, 8-bit weights
    decoder.onnx            the decoder for the first step of a run
    decoder-with-past.onnx  the decoder for every later step
    tokens.bin              the text of every token
```

Parakeet's graphs are the published files, unchanged. Whisper's are made
by the pack builder from the published full-precision ones (see
[A Whisper pack](#a-whisper-pack)). Everything the plugin needs to drive
a model is in `model.json`, so a new model of a family the plugin knows
is a new pack and not a change to the plugin.

`model.json` (`SpeechManifest` in `bookclerk-model-pack`) holds:

- `format`, the layout version (`1`), and `kind`, always `speech`. A
  reader that does not know what a directory holds reads `kind` first: an
  [embedding pack](model-packs.md) has none.
- the model id, the language tags the model transcribes, the longest
  audio one run takes (at most 60 seconds) and whether it gives each word
  a time;
- `architecture`: the kind of model, `tdt` (a token-and-duration
  transducer such as Parakeet) or `whisper`, and what that kind needs.

For `tdt`:

- `features`: how samples become the model's input (mel bands, transform
  and window sizes, hop, pre-emphasis);
- in `architecture`, for the encoder and the decoder the file with its
  size and SHA-256, the names of its inputs and outputs, and its shape;
- `vocabulary`: the model's text pieces, by token id.

For `whisper`, all in `architecture`:

- the four files, each with its size and SHA-256;
- the model's sizes: mel bands, encoder width, decoder layers, tokens in
  the vocabulary, tokens of context and alignment heads;
- the control tokens a prompt is built from (end of text, start of
  transcript, transcribe, start of previous text, no time marks, the
  first time mark) and one token for each language, in the order of the
  language tags;
- the tokens the decoder may never write, and those it may not write
  first.

A Whisper description has no `features` and no `vocabulary`: its features
are the same for every Whisper model, and its 51,866 tokens are in
`tokens.bin` (`TokenTable`): a signature, the token count, then each
token as one length byte and its bytes. A token need not be whole
characters, because one character may be split over two tokens. A run
takes at most 30 seconds, the model's window.

A file name follows the same rule as in an embedding pack, so no name can
leave the directory. Unknown fields, unknown layout versions and numbers
outside the limits in `speech.rs` are refused.

The plugin reports a **revision** with every reply: the first 32
hexadecimal characters of a SHA-256 over the digest of `model.json`. That
digest fixes every graph and the vocabulary or token table, so two
transcripts with the same revision came from the same model.

## What the plugin does

- **`models`** lists the directories whose `model.json` is valid, with
  the task `speechToText`, the languages, the audio limit and whether
  words have times.
- **`run`** takes 16 kHz mono signed 16-bit audio and returns one line of
  text, a confidence from 1 to 100 and, when the model gives them, each
  word with its start and end in milliseconds.
- **`health`** reports how many models are installed, and any directory
  it skipped.

A run of Parakeet has four steps, all in the plugin's own Rust code:

1. **Features.** The samples become log-mel features: pre-emphasis, a
   Hann window, a power spectrum, Slaney mel bands, a logarithm, then
   each band scaled to zero mean and unit variance over the clip.
2. **Encoder.** The encoder graph turns the features into frames. For
   Parakeet one frame covers 80 ms.
3. **Decoder.** For each frame the decoder predicts a token and how many
   frames to skip (a token-and-duration transducer, decoded greedily). A
   frame may emit at most the number of tokens the description states.
4. **Words.** Pieces are joined into words; a piece that starts with `▁`
   starts a word. A word's start is the frame of its first piece and its
   end the frame after its last. The confidence is the mean probability
   of the emitted tokens.

A run of Whisper has five (see [How Whisper runs](#how-whisper-runs)).

The plugin loads a model on its first run: it checks every file against
`model.json` and prepares the graphs. One model is in memory at a time, until
the plugin sleeps. A run uses half the machine's processors, at most
four, because books are transcribed in the background.

- A language the model does not list is refused, by the tag's first part
  (`en-GB` is `en`). No language means "whatever the model hears".
- Parakeet takes no hints, so the plugin ignores them. Whisper reads
  them before it writes.
- Parakeet does not say which language it heard. Whisper does, and the
  reply carries it.
- Audio too short to fill one frame gives an empty transcript.
- More than 1,024 words or 16 KiB of text in one run is refused, the
  limits of the task's reply.

### How Whisper runs

1. **Loudness.** The plugin measures how loud each hundredth of a second
   is. Audio that is silent, shorter than half a second, or one level
   sound throughout (a tone, steady noise) is not passed to the model and
   gives an empty transcript. Whisper writes a word for such audio
   ("you" for silence), and its own score for "no speech" does not tell
   the two apart.
2. **Features and encoder.** The samples, padded to 30 seconds, become
   log-mel features as OpenAI's program computes them, and the encoder
   turns those into 1,500 frames of 20 ms.
3. **Language.** With no language given, the decoder reads the start
   mark once and the most likely language token is the language. The
   reply names the language the text was written in.
4. **Writing.** The decoder writes the text token by token, always the
   most likely one it may write. Hints are joined into one line and
   passed as the text said before, which makes the model spell the names
   in them the same way and write punctuation. They take at most half
   the model's context, less 24 tokens. Text in a hint that spells a
   control token is read as its letters, never as the token.
5. **A second writing without hints.** Hints can set off a loop or make
   the model skip speech. A run that wrote up to its limit, or fewer
   than 0.8 words a second, is written again without hints: a text that
   ended by itself beats one that ran to the limit, and of two alike the
   one with more words is kept.

**Word times.** Whisper writes no times in this mode. The builder gives
both decoder graphs one more output, `alignment_attention`: how much six
attention heads, the ones that follow the speech, listened to each
encoder frame while writing each token. The plugin smooths that over
seven frames, averages the heads and finds the path through tokens and
frames that gathers the most attention (dynamic time warping); a token
begins where the path enters its row. A word lasts from its first letter
or digit to its last, so punctuation does not stretch it. Then the
loudness from step 1 is used once more: a word that the path started
inside a pause of 0.2 seconds or more, or shortly after it, starts where
the pause ends, and a word that ran into the pause ends where it begins.

The confidence is the mean share of each token written among those the
decoder was allowed to write.

## The runtime

[`rten`](https://crates.io/crates/rten) runs the graphs, the same Rust
runtime as the embedder, pinned to one exact version. Parakeet's 8-bit
LSTM needs its `contrib` operators. Nothing is linked into a host
process: the runtime runs only inside the plugin's jail, which has no
network grant.

The audio a model hears is decoded by the media worker, never by the
plugin. A hostile audiobook file therefore reaches the decoders' jail and
not this one; the plugin sees only samples.

## How packs are built

`scripts/model_packs.py` builds a speech pack the same way it builds an
embedding pack (see [How packs are built](model-packs.md#how-packs-are-built)):
every upstream file is pinned by repository, commit, size and SHA-256 in
`scripts/model-packs/models.json`, under an entry with `"kind": "speech"`.

| Model id | Published model | License |
| --- | --- | --- |
| `parakeet-tdt-v3` | NVIDIA Parakeet TDT 0.6b v3, the 8-bit ONNX files of `istupakov/parakeet-tdt-0.6b-v3-onnx` | CC-BY-4.0 |
| `whisper-large-v3-turbo` | OpenAI Whisper large-v3-turbo, from the full-precision ONNX files of `onnx-community/whisper-large-v3-turbo` | MIT |

For Parakeet:

1. **`fetch`** downloads the pinned encoder, decoder and piece list, the
   published feature graph and four short recordings (German, English,
   Spanish, French). The last two kinds are for `check` only.
2. **`build`** copies the two graphs into the pack and writes
   `model.json` from the entry's numbers and the piece list. The
   published list ends with the blank piece; the pack leaves it out, and
   the blank token is the id after the last piece.
3. **`check`** transcribes every recording twice and requires equal
   text (below).
4. **`pin`** compares the SHA-256 of `model.json` and of the OCI manifest
   with the entry's `pack` digests. `pin --write` replaces those two
   digests and leaves the rest of the file as it is.

Packs are published and attested exactly as embedding packs are (see
[Where packs are published](model-packs.md#where-packs-are-published)).

### A Whisper pack

An entry with `"architecture": "whisper"` pins the published encoder
(a graph and its weights file), the two decoder graphs, `tokenizer.json`,
`generation_config.json` and the recordings. `build` makes the pack's
files from them:

1. **`tokens.bin`** from the tokenizer: every piece of its byte-level
   vocabulary turned back into the bytes it stands for, then the control
   tokens by name.
2. **The attention output.** Each decoder graph gets the output
   `alignment_attention`, gathered from the attention of the heads the
   entry lists (`alignment_heads`, as `[layer, head]`). A run that does
   not ask for the output pays nothing for it.
3. **8-bit weights.** The weights of every matrix product in the three
   graphs are rounded to 8 bits, one scale per output channel, kept to
   7 bits of range. The published 8-bit files use the full range, which
   saturates on a processor without the exact 8-bit multiply-add
   instruction: on such a machine they write rows of dots.
4. **`model.json`** from the entry's sizes and the published decoding
   settings: the control tokens, a token per language and the tokens
   never written.

The same pinned sources give the same bytes, so the pack's digests are
pinned like any other. The build needs about 8 GB of memory and a
minute; the upstream files are 3.9 GB.

> [!NOTE]
> The workflow keeps neither Whisper's upstream files nor its pack in
> the Actions cache: both are over 1 GiB, and a few entries that size
> would push the Rust build caches out of the repository's allowance.
> Every run fetches and builds them.

## How a node gets a model

The plugin has no network, so the host downloads its model, as it does
for the embedder (see [How a node gets a model](model-packs.md#how-a-node-gets-a-model)).
The plugin package carries a `models.json` that pins the description of
each model it offers, and its `model` setting names the one a library
uses:

```bash
bookclerk plugins config set transcriber model parakeet-tdt-v3
bookclerk plugins config set transcriber model whisper-large-v3-turbo
```

| Model | Reads | Speed on four cores | Download | Memory to allow |
| --- | --- | --- | --- | --- |
| `parakeet-tdt-v3` (default) | 25 European languages | about 27 times real time | 660 MB | 2,304 MiB |
| `whisper-large-v3-turbo` | about 100 languages; takes hints | about 6 times real time | 1.4 GB | 2,560 MiB |

Choose Whisper for a library in a language Parakeet does not read, or
where names matter more than speed: the host passes the book's title,
series, authors and narrators as hints, and Whisper spells names the way
they do.

The host downloads with its own network, to a registry the operator
never approved for this plugin. So it does this only for Bookclerk's own
model plugins:

- a platform plugin (the embedder), or
- a package in `FIRST_PARTY_MODEL_PLUGINS` (`bookclerk-plugin-catalog`),
  which holds `transcriber`. The package must be that exact package from
  the first-party source, verified against its receipt, under the id the
  table lists, and its `models.json` must name
  `ghcr.io/bookclerk/models`. A node's mirror setting still applies.

A `models.json` in any other package, a development tree of the same
name, or one that names another registry, is ignored and logged.

### Memory

Parakeet needs about 2.1 GiB while it runs, and the package lists
2,304 MiB. Whisper needs about 2.2 GiB and the package lists 2,560 MiB.
A plugin may use 512 MiB by default, so the model picker marks a model
as not fitting until an administrator raises **Memory MiB** to at least
the listed number in the plugin's permissions dialog (the most a plugin
may be given is 4,096).

## How it was checked

### Against the published model

`check` resamples each pinned recording to 16 kHz and transcribes it
twice:

- with ONNX Runtime: the **published feature graph**, then the pack's
  encoder and decoder, driven by a decoding loop written in the build
  script;
- with the plugin's `transcribe` example from the pack: the plugin's own
  features, `rten`, and the plugin's decoding and word assembly.

The two texts must agree: no recording may differ by more than one word,
and all recordings together by no more than one word in 25. So the
plugin's features, its runtime and its decoding agree with the published
ones on real speech in four languages. The workflow runs this on every
pull request that touches the builder, the pack layout or the plugin.

The allowance exists because an 8-bit model's sums depend on the
processor: a runtime on a processor without the exact 8-bit multiply-add
instruction (AVX-512 VNNI) saturates some sums, so a word the model is
unsure of can differ. Measured on the four recordings (63 words): on a
processor with the instruction the texts are equal; on the workflow's
runners, which lack it, ONNX Runtime hears one more word (`tú`) in the
Spanish recording than the plugin does. The plugin gave the same text on
both.

### Whisper against the published model

Whisper's pack is not the published files, so its `check` compares the
plugin with a second implementation in the build script, both on the
pack's graphs:

- **Tokens.** Every check text of the
  [embedding packs](model-packs.md#against-the-published-model) and the
  entry's hints are turned into tokens by the plugin's
  `hint_tokens` example and by the published tokenizer (the `tokenizers`
  library on the pinned `tokenizer.json`). The ids must be equal.
- **Transcripts.** Each recording is transcribed by ONNX Runtime, with
  the script's own features and its own decoding loop, and by the
  plugin's `transcribe` example. Both are given the entry's hints and no
  language. The language heard must be the same, and the texts must
  agree within the same allowance as Parakeet's.
- **Word times.** The plugin must give every word a time inside the
  recording, in order.

Measured on the four recordings (64 words) on a cloud machine: the same
language for each, and no word differs.

The [transcripts ADR](../adr/transcripts.md#context) has the measurement
behind the choice of model: the same 8-bit recipe on three hours of
public-domain readings in four languages, where hints took the names
they held from about 90 % right to 98 %, and nine in ten word starts
fell within 0.2 seconds of Parakeet's.

### Speed and memory

Thirty seconds of speech in one run of Whisper, on four cores of a cloud
machine: 4.4 to 4.9 seconds with the language heard first, about 6 times
real time. Loading takes about 3 seconds and peak memory is 2.2 GiB.

Parakeet, on three minutes of a LibriVox reading of *Pride and Prejudice*, cut into
25-second runs, on four cores of a cloud machine:

| | |
| --- | --- |
| Loading the model | 1.5 s |
| Transcribing 180 s of audio | 6.5 s, 27 times real time |
| Peak memory | 2.1 GiB |

The text was right apart from names (`Bennet`, `Netherfield`) at the
edges of a run, which is why the host's job will cut at pauses and pass
hints to models that take them.

### In the test suite

- `bookclerk-model-pack` holds the description to its rules one by one,
  and the `model_pack` [fuzz target](../contributing/fuzzing.md) checks
  them against an oracle written apart from the reader.
- The builder and the Rust reader write the same bytes for the same
  description and token table: `tests/fixtures/builder-speech-model.json`,
  `builder-whisper-model.json` and `builder-tokens.bin` are written by
  the builder's tests and read back by the crate's.
- The plugin's tests run a tiny model whose weights are a formula
  (`tests/fixtures/make_fixture.py`). The test works out the frames the
  encoder must give and the tokens the decoder must give with its own
  arithmetic, and requires the plugin's reply to match: text, word
  times and confidence.
- A second tiny model has the inputs and outputs of a Whisper pack. Its
  graphs follow a few rules the test restates (which token follows
  which, where the text ends, which frames each step listens to, which
  language a low or a high tone is), so the test works out the text, the
  word times, the language and the confidence, and what hints and a
  short context must change.
- The staged-plugin suite runs the tiny Parakeet-like model inside the
  plugin's jail.
- The host's delivery tests cover who gets a model: the published
  package verified, and not a tree, an unverified copy, another id or
  another registry.

## Next steps

- Running on a GPU where a node has one.
- Whisper's decoder still multiplies by its token table in full
  precision at every step. Rounding that product to 8 bits would make a
  run faster; it waits for a measurement of what it does to accuracy.
