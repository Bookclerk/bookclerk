//! `bookclerkd-auth`: the daemon's sign-in, sessions and accounts.
//!
//! What belongs here: who signs in and how: operator and portal login, passkeys and TOTP, OIDC (as provider and relying party), recovery, password reset, profiles, account mail, unsubscribe, master-key recovery, admin controls and notification settings. The modules arrive from `bookclerkd` in
//! later steps of the daemon crate split; until then this crate is empty.
//!
//! It may depend on `bookclerkd-core` (the daemon crates before it in the order
//! `docs/internals/architecture.md` gives under *Daemon crates*), never on
//! a crate after it.
