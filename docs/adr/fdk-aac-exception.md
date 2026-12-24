# ADR: FDK AAC and the license exception

- **Status:** Accepted. The library is now `fdk-aac-rs`, its Rust port,
  instead of the C source ([Audio decoders in Rust](rust-audio-decoders.md)).
  The port keeps Fraunhofer's license, so the decisions here stand.
- **Date:** 2026-12-24
- **Related:** [Project licensing](licensing.md),
  [Licensing and the CLA](../contributing/licensing.md),
  [Media worker](../server/media.md)

## Context

Bookclerk encodes and decodes AAC with Fraunhofer's FDK AAC library. The
Rust crates that wrap it, `fdk-aac` and `fdk-aac-sys`, are MIT, but the C
code they compile has Fraunhofer's own license. That license is free of
charge and open source, and it adds conditions the GPL and AGPL don't allow
on top of theirs: no charge for the software or for modified versions of
it, a required new name for modified versions, and use only for purposes
that patent licenses authorize. The Free Software Foundation lists it as
free and incompatible with the GPL for these reasons.

So a program that links FDK AAC with AGPL code can't be given to anyone
unless the owners of the AGPL code allow that combination. They can:
section 7 of the AGPL lets copyright holders add permissions to their own
code. They can't add one to someone else's code, and Bookclerk holds code
ported from Libation and audiobookshelf under the GPL alone
(`bookclerk-naming`, and parts of `bookclerk-enrich` and
`bookclerk-resolve`).

The codecs used to be a library that every host linked. The daemon and the
command line therefore held both FDK AAC and the ported code, although only
the media worker is meant to decode or encode.

The other free AAC encoders, FFmpeg's own and FAAC, are generally rated
below FDK AAC in listening tests. A Rust translation of the same library
keeps Fraunhofer's license, so it changes nothing here.

## Decision

1. Bookclerk keeps FDK AAC.
2. The project adds an **additional permission under section 7** of the
   AGPL to its own code: it may be combined with FDK AAC, and the result
   may be passed on. The text is in the README's License section and in
   `packaging/notices/texts/fdk-aac-exception.txt`, and every package
   carries it at the top of `THIRD-PARTY-NOTICES.txt`. `LICENSE` stays the
   verbatim AGPL.
3. The codecs live in **`bookclerk-codecs`**, which only
   `bookclerk-media-worker` links. The hosts link `bookclerk-media`, which
   describes jobs and starts workers. Code under the GPL alone stays out of
   the worker, and FDK AAC stays out of every program that holds such code.
   `cargo package-notices --check` fails when a program links both.
4. No setting runs a codec in a host. `media.isolation = "off"` starts the
   worker without confining it; it used to run jobs inside the host.

## Consequences

- A fork can pass on Bookclerk with FDK AAC under the same permission, or
  remove the permission from its copy, as section 7 allows.
- Contributions are covered through the [CLA](../../CLA.md). Ported code is
  not: a port the media worker needs must come from a project whose license
  allows this, or be written anew.
- `media.isolation = "off"` needs the media worker beside the host, like
  the other modes. In return the desktop player and book samples work in
  that mode, which they didn't before.
- The codecs and their C libraries are never in the process that holds the
  keys, whatever the configuration says.
- The permission is about copyright. FDK AAC's license grants no patent
  rights, and neither does this permission. Whether publishing builds with
  an AAC encoder needs a patent license is a separate question for a
  lawyer, who should confirm the wording of the permission too.
