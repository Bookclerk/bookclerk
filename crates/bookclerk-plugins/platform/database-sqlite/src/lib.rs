//! Platform SQLite library database plugin.
//!
//! Default `[database]` backend for Bookclerk: opens `library.db` under
//! `$BOOKCLERK_FILES_DIR` and exposes a SeaORM proxy. The host applies schema
//! after connect. Tests open a library store through
//! `bookclerk-db-testkit-store`; guests speak the DB ABI through
//! `bookclerk-plugin-sdk`.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::expect_used
)]

/// Plugin id advertised in describe and `plugin.toml`.
pub const ID: &str = "sqlite";

pub mod plugin;
pub mod sqlite;
mod vfs;

pub use sqlite::{checkpoint_open_databases, drop_unit_files, open, open_memory_unmigrated};
#[cfg(feature = "host-helpers")]
pub use sqlite::{open_memory, open_memory_unchecked, open_migrated};
