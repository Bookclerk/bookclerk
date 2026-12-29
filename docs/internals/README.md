# How it works

This shelf is for contributors who want to know how Bookclerk is built:
the crates, the job queue, the storage limits, and how every plugin is
confined. It assumes you can read Rust.

## Pages on this shelf

- [Architecture](architecture.md): how the pieces fit.
- [Discovery design](discovery.md): how suggestions are found and ranked.
- [Library search](library-search.md): how one search box finds books by
  their names and by what they are about.
- [Embedding model benchmarks](embedding-benchmarks.md): how candidate
  models match taste across languages, and what they cost to run.
- [Taste evaluation](taste-evaluation.md): how the taste profile's
  scoring is measured on real vectors, and what the measurements say.
- [Embedding model packs](model-packs.md): how a model is stored on
  disk, how the `embedder` plugin runs it, and how it was checked.
- [Training the embedding model](embedding-training.md): how the
  embedder's own model was trained and judged, and how a maintainer
  trains its successor.
- [Speech model packs](speech-model-packs.md): how a speech-to-text
  model is stored on disk, how the optional `transcriber` plugin runs
  it, and how it was checked.
- [Durable job queue](jobs.md): admission, leases and crash recovery.
- [Bounded storage](storage-bounds.md): size caps, streams, paged scans
  and checkpoints.
- [The guest jail](guest-jail.md): why plugins run as jailed processes,
  and how each platform confines them.
- [workerd bridge](workerd-bridge.md): the wire between the launcher and
  a plugin isolate.
- [Node API and the live socket](node-api.md): how hosts of one library
  talk, and how the web app hears about changes.
- [One TLS backend](tls.md): the one crypto provider every TLS connection
  uses, and where it is set.
- [Windows AppContainer](windows-appcontainer.md): confinement notes for
  Windows.
- [Rust crates](crates/README.md): the reference for every workspace
  crate, from its doc comments (generated).

## Next steps

- [Contribute](../contributing/README.md): build, test and send a change.
- [Design decisions](../adr/README.md): why things are the way they are.
