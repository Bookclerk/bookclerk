//! Typed configuration documents the store reads.
//!
//! [`documents`] stores versioned, audited configuration documents by
//! scope and namespace. [`collections`] and [`patron_scope`] are the two
//! library documents the store itself reads while it assembles rows
//! (collection membership, the default patron scope), so they live here
//! rather than in `bookclerk-control-plane`, which owns every other
//! document domain and re-exports these.

pub mod collections;
pub mod documents;
pub mod patron_scope;

pub use collections::*;
pub use documents::*;
pub use patron_scope::*;

use crate::store_support::json::cut as cut_text;
use crate::store_support::json::from_object;
use crate::store_support::{batch, bump_if_any, chunk_bytes, node_queue, LiveTopic};
