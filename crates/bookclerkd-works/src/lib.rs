//! `bookclerkd-works`: the daemon's the library's works, Discover and taste.
//!
//! What belongs here: library pages, works, entity pages, follows, collections and tags, the search index, edition lookup, Discover jobs and events, the taste radar, My Taste, embeddings and search reranking. The modules arrive from `bookclerkd` in
//! later steps of the daemon crate split; until then this crate is empty.
//!
//! It may depend on `bookclerkd-core` and `bookclerkd-auth` (the daemon crates before it in the order
//! `docs/internals/architecture.md` gives under *Daemon crates*), never on
//! a crate after it.
