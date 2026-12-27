//! Router-driven tests of the sign-in throttle
//! ([`crate::auth::OperatorAuthState`]) across the password, authenticator,
//! passkey, identity provider and password reset routes: which failures
//! count together, and what clears them.

mod tests;
