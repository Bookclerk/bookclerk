# ADR: Audio decoders in Rust

- **Status:** Accepted
- **Date:** 2026-12-24
- **Related:** [Media worker](../server/media.md),
  [Every untrusted-input boundary is fuzzed](untrusted-input-fuzzing.md),
  [FDK AAC and the license exception](fdk-aac-exception.md)

## Context

The media worker decodes audio that comes from stores, uploads and storage.
WMA, AC-3, E-AC-3 and AMR went through FFmpeg, because no Rust decoder
covered them. That had costs:

- A parser written in C read untrusted files. The worker's confinement
  limits what a bug there can reach, but not the bug.
- Release builds compiled FFmpeg from source: a download from its site or a
  mirror, a POSIX shell and `make`, and on Windows MSYS2. Plain builds left
  the formats out, so what the worker read depended on how it was built.
- The fuzzer did not instrument FFmpeg.

The `karbon-audio` crate now decodes all of them in Rust, without `unsafe`
in the decoders. Against FFmpeg, on FFmpeg's own sample files and on
generated tones, WMA Lossless is identical to the bit, WMA 1, 2 and Pro
differ by rounding (a signal-to-noise ratio near 135 dB), and AC-3 and
E-AC-3 differ by 80 dB or more on tones and otherwise in the quiet noise the
format leaves to each decoder. AMR differs more (17 to 33 dB on the test
files), because the crate ports the standard's fixed-point decoder and
FFmpeg's works in floating point.

AAC went through Fraunhofer's FDK AAC library, compiled from C++. The
`fdk-aac-rs` crate is a port of its version 2.0.3 to Rust. Its encoder and
decoder gave the same bytes and samples as version 2.0.3 in C++ in all 1,274
comparisons made: 37 sample files with every AAC profile the worker reads,
444 damaged copies of them, and 756 encoder settings, refused ones included.
It took half the time. The C crate used before held an older version,
without the fixes that fuzzing led to in 2.0.2.

Both crates are young and have few authors.

## Decision

1. Decoders for formats the worker reads are **Rust crates where one matches
   the C library** it would replace. `karbon-audio` replaces FFmpeg for WMA,
   AC-3, E-AC-3 and AMR in every build, without a Cargo feature, and
   `fdk-aac-rs` replaces the C++ library for AAC, encoding included.
2. Their versions are **pinned exactly**, so an update is a change someone
   looks at, and the `media_decode` fuzz target covers them with coverage
   instrumentation.
3. FFmpeg and the C++ library stay as **test references**: `bookclerk-libav`
   and `fdk-aac` are dev-dependencies on Linux, and tests compare the
   outputs. No package holds them.
4. Symphonia still reads every container it knows and picks the track.
   `karbon-audio` reads the containers Symphonia doesn't.

## Consequences

- Every build reads the same formats, and building needs no FFmpeg source,
  `make` or MSYS2.
- Dolby's dynamic range compression is not applied. FFmpeg applied the
  stream's own gain words by default, which made loud passages quieter.
- The WMA decoders are a port of FFmpeg's and keep the LGPL
  (`karbon-audio-lgpl`), which the AGPL can be combined with.
- `fdk-aac-rs` uses `unsafe` for vector instructions and buffers it checks
  itself, so the worker's confinement matters as much as before.
- If a crate is abandoned, its source can be taken over, or
  `bookclerk-libav` or `fdk-aac` put back in its place.
