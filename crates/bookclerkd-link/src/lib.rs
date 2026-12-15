//! `bookclerkd-link`: the daemon's links between libraries.
//!
//! What belongs here: library links and clerk links, branch requests and download requests. The modules arrive from `bookclerkd` in
//! later steps of the daemon crate split; until then this crate is empty.
//!
//! It may depend on `bookclerkd-core`, `bookclerkd-auth`, `bookclerkd-works`, `bookclerkd-media` and `bookclerkd-node` (the daemon crates before it in the order
//! `docs/internals/architecture.md` gives under *Daemon crates*), never on
//! a crate after it.
