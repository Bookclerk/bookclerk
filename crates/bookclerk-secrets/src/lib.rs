//! Bookclerk's keys and sealing, without the database.
//!
//! This crate holds the code that reads, writes and uses the library's
//! data-encryption key (DEK) and seals secrets with it, for every caller
//! that has no store open: the CLI, the node client, integrations and the
//! library itself.
//!
//! - [`master_key`]: `master.key` (`BCK1` to `BCK4`), the process DEK,
//!   password wrapping, recovery copies and the key-store moves. The OS
//!   keychain and `systemd-creds` backends it calls are in
//!   `bookclerk-keystore`.
//! - [`key_purpose`]: the key each use derives from the DEK, so sealing,
//!   claim sessions and unsubscribe links never share one.
//! - [`local_access`]: who counts as being on this computer, and who may
//!   take a recovery copy of the DEK.
//! - [`master_key_recovery`]: the recorded answer about a recovery copy.
//! - [`sealed_for`]: the one place a sealed value belongs, authenticated
//!   with it so a copy elsewhere does not open.
//! - [`secrets`]: the `sealed-v2` format, sealing and unsealing, and the
//!   process-wide unseal cache. The
//!   `encrypted_secrets` table itself is read and written by
//!   `bookclerk_library::secrets`, which re-exports this module.
//! - [`database_credential`]: the database plugin's own credential, sealed
//!   and kept where the master key is.
//! - [`password`], [`recovery_code`], [`token_hash`]: Argon2id password
//!   hashes, recovery codes and DEK-keyed token hashes.
//!
//! What belongs here: key and sealing code that needs no database. What may
//! be used: `bookclerk-config` and `bookclerk-keystore`, never the store,
//! SeaORM or the plugin ABI. `bookclerk-library` re-exports every module
//! under its old path, so `bookclerk_library::master_key::*` and the rest
//! still resolve.
//!
//! This is security surface (see `AGENTS.md`): redaction registration,
//! zeroizing and the on-disk formats are covered by the tests beside each
//! module and must not change shape when code moves.

// Unit tests build fixed test keys from small loop indices (`i as u8`);
// carried over from `bookclerk-library`, test code only.
#![cfg_attr(test, allow(clippy::cast_possible_truncation))]

pub mod database_credential;
pub mod error;
pub mod key_purpose;
pub mod local_access;
pub mod local_identity;
pub mod master_key;
pub mod master_key_recovery;
pub mod password;
pub mod recovery_code;
pub mod sealed_for;
pub mod secrets;
pub mod token_hash;

pub use error::{KeyError, Result};
pub use key_purpose::KeyPurpose;
pub use master_key::{export_master_key, require_master_key, MasterKey};
