# Speech model packs

This page describes how a speech-to-text model is stored on disk for the
optional first-party `transcriber` plugin, how the plugin runs it, and
how the plugin was checked against the published model. The decision
behind it is in [Transcripts](../adr/transcripts.md); the task the plugin
serves, `speechToText`, is described in the
[plugin ABI](../plugins/abi.md).

> [!NOTE]
> The plugin answers a `speechToText` call today. Nothing in the host
> calls it yet: the background job that transcribes a library's books is
> the next step.

## A model directory

Models live in the plugin's data directory, one directory per model id:

```text
models/
  parakeet-tdt-v3/
    model.json      the model description, with the vocabulary in it
    encoder.onnx    the published encoder, 8-bit weights
    decoder.onnx    the published decoder and joint network, 8-bit weights
```

The graphs are the published files, unchanged. Everything the plugin
needs to drive them is in `model.json`, so a new model of the same family
is a new pack and not a change to the plugin.

`model.json` (`SpeechManifest` in `bookclerk-model-pack`) holds:

- `format`, the layout version (`1`), and `kind`, always `speech`. A
  reader that does not know what a directory holds reads `kind` first: an
  [embedding pack](model-packs.md) has none.
- the model id, the language tags the model transcribes, the longest
  audio one run takes (at most 60 seconds) and whether it gives each word
  a time;
- `features`: how samples become the model's input (mel bands, transform
  and window sizes, hop, pre-emphasis);
- `architecture`: the kind of model (`tdt`), and for the encoder and the
  decoder the file with its size and SHA-256, the names of its inputs and
  outputs, and its shape;
- `vocabulary`: the model's text pieces, by token id.

A file name follows the same rule as in an embedding pack, so no name can
leave the directory. Unknown fields, unknown layout versions and numbers
outside the limits in `speech.rs` are refused.

The plugin reports a **revision** with every reply: the first 32
hexadecimal characters of a SHA-256 over the digest of `model.json`. That
digest fixes both graphs and the vocabulary, so two transcripts with the
same revision came from the same model.

## What the plugin does

- **`models`** lists the directories whose `model.json` is valid, with
  the task `speechToText`, the languages, the audio limit and whether
  words have times.
- **`run`** takes 16 kHz mono signed 16-bit audio and returns one line of
  text, a confidence from 1 to 100 and, when the model gives them, each
  word with its start and end in milliseconds.
- **`health`** reports how many models are installed, and any directory
  it skipped.

A run has four steps, all in the plugin's own Rust code:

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

The plugin loads a model on its first run: it checks both graphs against
`model.json` and prepares them. One model is in memory at a time, until
the plugin sleeps. A run uses half the machine's processors, at most
four, because books are transcribed in the background.

- A language the model does not list is refused, by the tag's first part
  (`en-GB` is `en`). No language means "whatever the model hears".
- Parakeet takes no hints, so the plugin ignores them.
- Audio too short to fill one frame gives an empty transcript.
- More than 1,024 words or 16 KiB of text in one run is refused, the
  limits of the task's reply.

## The runtime

[`rten`](https://crates.io/crates/rten) runs both graphs, the same Rust
runtime as the embedder, pinned to one exact version. The decoder's 8-bit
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

## How a node gets a model

The plugin has no network, so the host downloads its model, as it does
for the embedder (see [How a node gets a model](model-packs.md#how-a-node-gets-a-model)).
The plugin package carries a `models.json` that pins the description of
each model it offers, and its `model` setting names the one a library
uses:

```bash
bookclerk plugins config set transcriber model parakeet-tdt-v3
```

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
2,304 MiB. A plugin may use 512 MiB by default, so the model picker
marks the model as not fitting until an administrator raises **Memory
MiB** to at least 2,304 in the plugin's permissions dialog (the most a
plugin may be given is 4,096). The download is about 660 MB.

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

### Speed and memory

Three minutes of a LibriVox reading of *Pride and Prejudice*, cut into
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
  description: `tests/fixtures/builder-speech-model.json` is written by
  the builder's tests and read back by the crate's.
- The plugin's tests run a tiny model whose weights are a formula
  (`tests/fixtures/make_fixture.py`). The test works out the frames the
  encoder must give and the tokens the decoder must give with its own
  arithmetic, and requires the plugin's reply to match: text, word
  times and confidence.
- The staged-plugin suite runs the same tiny model inside the plugin's
  jail.
- The host's delivery tests cover who gets a model: the published
  package verified, and not a tree, an unverified copy, another id or
  another registry.

## Next steps

- The background job that transcribes a library: sampled by default,
  whole books on request, paused when the machine is in use.
- A Whisper pack for languages Parakeet does not read.
- Running on a GPU where a node has one.
