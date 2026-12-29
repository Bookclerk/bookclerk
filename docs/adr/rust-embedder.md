# ADR: The embedder runs one 8-bit model in Rust

- **Status:** Accepted. Its choice of model (Bekko as published) is
  superseded by [Bookclerk's own embedding model](own-embedding-model.md);
  the runtime, tokenizer and pack layout stand.
- **Date:** 2026-12-25
- **Related:** [Models run in plugins](ai-models.md), whose runtime,
  tokenizer and choice of models this replaces,
  [Embedding model packs](../internals/model-packs.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

The first-party `embedder` plugin turns texts into vectors for Discover and
search. It ran ONNX Runtime and the SentencePiece Lite tokenizer, both C++,
and offered two models: Bekko (31 million bytes of layers, in 32-bit floats)
and Harrier, more accurate and about ten times slower.

How the plugin is used decides what matters:

- A store search embeds the query and a page of about 25 short texts, and
  has 3 seconds before the page keeps the store's order.
- The plugin sleeps when idle, so a search often loads the model first, and
  loading counts against the 3 seconds.
- Discover also embeds a few books with descriptions at a time.
- A small server may give the plugin a quarter of a CPU and little memory.

So the time to load, the time for short texts and the memory held matter
most. Long batches matter least.

A page took more than a quarter of a second after a sleep, most of it spent
hashing the whole 100 MB of token rows and loading the runtime. ONNX Runtime also added a
35 MB library to every package and has no build for Intel macOS.

Vectors of different models are never compared, so changing the model later
makes every library embed its books again. The first release is the cheapest
time to choose.

## Decision

**The plugin runs graphs with [`rten`](https://crates.io/crates/rten)**, a
Rust crate, pinned to one exact version. ONNX Runtime and the commands that
fetched it are gone.

**The tokenizer is our own**, in safe Rust: `bookclerk-sentencepiece` is a
port of the parts of SentencePiece Lite that the model needs, and reads the
same file. It refuses a tokenizer of a kind it does not read.

**Bekko's layers are stored in 8 bits.** The pack builder rounds every
matrix product's weights but one, which lost too much accuracy when rounded.
Weights use 7 of the 8 bits, so processors without a dedicated instruction
cannot overflow.

**Rows are checked when they are read.** A row pack starts with a digest of
every 4 KiB block of rows, and the model description pins that head. The
plugin checks the head when it loads the model and a block when it reads one,
instead of the whole file.

**Bekko is the only model offered.** Harrier is dropped. A model trained on
Bookclerk's own catalog may replace Bekko later; the `model` setting stays
for that.

## Alternatives

- **ONNX Runtime with the 8-bit model** embeds a loaded page faster (31 ms
  against 39 ms), but loads more slowly, holds more memory and stays C++.
- **`tract`**, another Rust runtime, did not load Bekko's published graph.
- **The `kitoken` crate** gives the same tokens, but took about 90 ms to
  load and 70 MB more memory.

## Consequences

Median of 15 runs on one thread, on GitHub's hosted machines:

| | x86-64, before | x86-64, after | ARM, before | ARM, after |
| --- | --- | --- | --- | --- |
| First page after a sleep | 264 ms | 69 ms | 377 ms | 82 ms |
| Page, model loaded | 49 ms | 30 ms | 142 ms | 42 ms |
| Four books with descriptions | 68 ms | 38 ms | 243 ms | 85 ms |
| Peak memory, one page | 128 MB | 45 MB | 113 MB | 44 MB |

The model to download shrinks from 141 MB to 120 MB, and packages no longer
carry a 35 MB runtime library.

- Matching is as good: of the 10 nearest books by vector, 36% share a genre
  with either version (765 Open Library books, 4,000 trials). The rounded
  model's vectors have a cosine similarity of 0.998 on average to the
  published model's.
- The plugin works on Intel macOS too, and holds no C or C++ code of its own.
- Rounded arithmetic is not equal to the last bit in every runtime, so the
  build now compares the plugin with ONNX Runtime to a tolerance, and with
  the published model by similarity.
- `rten` has one main author. If it is abandoned, the graph stays a standard
  ONNX file that another runtime can load.
- The tokenizer is code of ours that parses a downloaded file, so it has a
  fuzz target and an encoder written apart from it to compare with.
