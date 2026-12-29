//! The daemon's sign-in throttle as the portal routes see it.

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::request::Parts;
use bookclerk_integrations::{
    AttemptOutcome, CountedAttempt, GateRefusal, PortalAttempt, SignInGate,
};
use bookclerk_library::LibraryStore;
use bookclerkd_core::account_throttle::{
    AccountAttempt, AccountRefusal, SignInAccount, SignInStep,
};

use crate::api::AppState;
use crate::auth::{ClientAttempt, ClientIp, OperatorAuthState};

/// Counts portal sign-ins with the daemon's other ones.
pub struct PortalSignInGate {
    /// Daemon state holding the throttle and the trusted proxies.
    pub state: Arc<AppState>,
}

/// An attempt counted for the client and, for an integration, the account.
struct Counted {
    /// The throttle it was counted in.
    auth: Arc<OperatorAuthState>,
    /// The library that keeps the account's count.
    library: LibraryStore,
    /// The client's throttle key.
    client: String,
    /// The client's counted attempt.
    client_attempt: ClientAttempt,
    /// The integration account it named, with its count.
    account: Option<IntegrationAttempt>,
}

/// The account half of a counted integration sign-in.
struct IntegrationAttempt {
    /// The integration's id.
    provider: String,
    /// The username as typed.
    username: String,
    /// The account's counted attempt.
    counted: AccountAttempt,
}

/// The client's throttle key for claim tickets. It is separate from its
/// sign-ins, so a link that no longer works cannot lock the person behind it
/// out of signing in.
#[doc(hidden)]
pub fn claim_throttle_key(client: &str) -> String {
    format!("claim:{client}")
}

/// Counts an attempt for the client under `key`.
///
/// # Errors
///
/// Returns [`GateRefusal::TooMany`] while the client is locked.
async fn begin_client(auth: &OperatorAuthState, key: &str) -> Result<ClientAttempt, GateRefusal> {
    auth.begin_login_attempt(key)
        .await
        .map_err(GateRefusal::TooMany)
}

#[async_trait]
impl SignInGate for PortalSignInGate {
    async fn begin(
        &self,
        request: &Parts,
        attempt: PortalAttempt<'_>,
    ) -> Result<Box<dyn CountedAttempt>, GateRefusal> {
        let auth = self.state.auth_snapshot().await;
        let library = self.state.library_snapshot().await;
        let ClientIp(client) = ClientIp::of(request, &self.state).await;
        let (client_attempt, account) = match attempt {
            PortalAttempt::Claim => {
                let key = claim_throttle_key(&client);
                (begin_client(&auth, &key).await?, None)
            }
            PortalAttempt::Integration { provider, username } => {
                let client_attempt = begin_client(&auth, &client).await?;
                let account = SignInAccount::Integration { provider, username };
                let counted = match auth
                    .begin_account_attempt(&library, account, SignInStep::Password, &client)
                    .await
                {
                    Ok(counted) => counted,
                    Err(AccountRefusal::Locked(retry_after)) => {
                        return Err(GateRefusal::TooMany(retry_after))
                    }
                    Err(AccountRefusal::Unavailable) => {
                        auth.withdraw_login_attempt(&client_attempt).await;
                        return Err(GateRefusal::Unavailable);
                    }
                };
                let account = IntegrationAttempt {
                    provider: provider.to_string(),
                    username: username.to_string(),
                    counted,
                };
                (client_attempt, Some(account))
            }
        };
        Ok(Box::new(Counted {
            auth,
            library,
            client,
            client_attempt,
            account,
        }))
    }
}

#[async_trait]
impl CountedAttempt for Counted {
    async fn settle(self: Box<Self>, outcome: AttemptOutcome) {
        match outcome {
            AttemptOutcome::Refused => return,
            AttemptOutcome::NotChecked => {
                if let Some(account) = &self.account {
                    self.auth
                        .withdraw_account_attempt(&self.library, &account.counted)
                        .await;
                }
            }
            AttemptOutcome::Succeeded => {
                if let Some(account) = &self.account {
                    self.auth
                        .account_attempt_succeeded(&self.library, &account.counted)
                        .await;
                    let named = SignInAccount::Integration {
                        provider: &account.provider,
                        username: &account.username,
                    };
                    self.auth
                        .remember_sign_in_client(&self.library, named, &self.client)
                        .await;
                }
            }
        }
        self.auth.withdraw_login_attempt(&self.client_attempt).await;
    }
}
