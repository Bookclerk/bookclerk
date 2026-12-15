//! `bookclerkd-node`: the daemon's the node API.
//!
//! What belongs here: the node API that branches, clerks and hosts reach (enrollment, the node socket, offers, copies, uploads) and the relay ingress. The modules arrive from `bookclerkd` in
//! later steps of the daemon crate split; until then this crate is empty.
//!
//! It may depend on `bookclerkd-core`, `bookclerkd-auth`, `bookclerkd-works` and `bookclerkd-media` (the daemon crates before it in the order
//! `docs/internals/architecture.md` gives under *Daemon crates*), never on
//! a crate after it.
