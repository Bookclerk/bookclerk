//! The daemon's sign-in throttle as the portal routes see it.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::http::request::Parts;
use bookclerk_integrations::{AttemptOutcome, CountedAttempt, PortalAttempt, SignInGate};
use bookclerkd_core::account_throttle::{AccountAttempt, SignInAccount, SignInStep};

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

#[async_trait]
impl SignInGate for PortalSignInGate {
    async fn begin(
        &self,
        request: &Parts,
        attempt: PortalAttempt<'_>,
    ) -> Result<Box<dyn CountedAttempt>, Duration> {
        let auth = self.state.auth_snapshot().await;
        let ClientIp(client) = ClientIp::of(request, &self.state).await;
        let (client_attempt, account) = match attempt {
            PortalAttempt::Claim => {
                let key = claim_throttle_key(&client);
                (auth.begin_login_attempt(&key).await?, None)
            }
            PortalAttempt::Integration { provider, username } => {
                let client_attempt = auth.begin_login_attempt(&client).await?;
                let account = SignInAccount::Integration { provider, username };
                let counted = auth
                    .begin_account_attempt(account, SignInStep::Password, &client)
                    .await?;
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
                    self.auth.withdraw_account_attempt(&account.counted).await;
                }
            }
            AttemptOutcome::Succeeded => {
                if let Some(account) = &self.account {
                    self.auth.account_attempt_succeeded(&account.counted).await;
                    let named = SignInAccount::Integration {
                        provider: &account.provider,
                        username: &account.username,
                    };
                    self.auth.remember_sign_in_client(named, &self.client).await;
                }
            }
        }
        self.auth.withdraw_login_attempt(&self.client_attempt).await;
    }
}
