//! Counting sign-in attempts at the portal's public routes.
//!
//! The daemon keeps one sign-in throttle for all of its routes. The portal
//! routes live below it, so they reach the throttle through [`SignInGate`].

use std::time::Duration;

use async_trait::async_trait;
use axum::http::request::Parts;

/// What an attempt at a public portal route tries to prove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalAttempt<'a> {
    /// Redeeming a claim ticket. Tickets are random, so only the client is
    /// counted, apart from its other sign-ins.
    Claim,
    /// A username and password an integration checks with its own system;
    /// counted for the client and for the account.
    Integration {
        /// The integration that checks them: its instance id, or its id
        /// without one. Never the spelling the caller typed, which would
        /// give each spelling a count of its own.
        provider: &'a str,
        /// The username as typed.
        username: &'a str,
    },
}

/// How a counted attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptOutcome {
    /// What it presented was right.
    Succeeded,
    /// What it presented was refused.
    Refused,
    /// A fault kept it from being checked, so it does not count.
    NotChecked,
}

/// Why a [`SignInGate`] did not let an attempt through, or did not check a
/// password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateRefusal {
    /// There were too many refusals, or too many passwords to check; how long
    /// to wait.
    TooMany(Duration),
    /// The attempt could not be counted, or a fault kept the password from
    /// being checked.
    Unavailable,
}

/// Holds back repeated attempts to sign in; the daemon's sign-in throttle.
#[async_trait]
pub trait SignInGate: Send + Sync {
    /// Counts an attempt as refused before it is checked, so attempts made
    /// at once cannot all pass.
    ///
    /// # Arguments
    ///
    /// * `request` - The request's head, which tells the client's address.
    /// * `attempt` - What the attempt tries to prove.
    ///
    /// # Returns
    ///
    /// The counted attempt, to settle once it was checked.
    ///
    /// # Errors
    ///
    /// Returns why the attempt must not be checked.
    async fn begin(
        &self,
        request: &Parts,
        attempt: PortalAttempt<'_>,
    ) -> Result<Box<dyn CountedAttempt>, GateRefusal>;

    /// Whether a password typed into a store's sign-in form is one of the
    /// library's own: a browser may have filled in the login it saved for
    /// the library's address, which no plugin may get.
    ///
    /// Every call is counted for the person, so the answer cannot be used to
    /// guess someone's password.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - The portal identity whose store sign-in it is.
    /// * `username` - The username sent with it, if any.
    /// * `password` - The password; never logged or stored.
    ///
    /// # Errors
    ///
    /// [`GateRefusal`] when it was not checked; the password must not
    /// be handed on then.
    async fn is_library_login(
        &self,
        identity_id: i64,
        username: Option<&str>,
        password: &str,
    ) -> Result<bool, GateRefusal>;
}

/// An attempt [`SignInGate::begin`] let through. Dropped unsettled, it stays
/// counted as refused.
#[async_trait]
pub trait CountedAttempt: Send + Sync {
    /// Settles the attempt's count.
    async fn settle(self: Box<Self>, outcome: AttemptOutcome);
}
