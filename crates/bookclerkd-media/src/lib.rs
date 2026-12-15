//! `bookclerkd-media`: the daemon's playback, samples and uploads.
//!
//! What belongs here: the player and playback, book sample routes, uploads and intake, chapter alignment, file probes and library chapters. The modules arrive from `bookclerkd` in
//! later steps of the daemon crate split; until then this crate is empty.
//!
//! It may depend on `bookclerkd-core`, `bookclerkd-auth` and `bookclerkd-works` (the daemon crates before it in the order
//! `docs/internals/architecture.md` gives under *Daemon crates*), never on
//! a crate after it.
