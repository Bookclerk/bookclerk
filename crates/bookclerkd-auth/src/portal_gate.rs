//! The daemon's sign-in throttle as the portal routes see it.

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::request::Parts;
use bookclerk_integrations::{
    AttemptOutcome, CountedAttempt, GateRefusal, PortalAttempt, SignInGate,
};
use bookclerk_library::{check_password, LibraryStore};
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

    async fn is_library_login(
        &self,
        identity_id: i64,
        username: Option<&str>,
        password: &str,
    ) -> Result<bool, GateRefusal> {
        let auth = self.state.auth_snapshot().await;
        // Left counted whatever the answer: a store refuses wrong passwords
        // itself, so the count only has to bound the guesses made here.
        let _counted = auth
            .begin_login_attempt(&store_form_throttle_key(identity_id))
            .await
            .map_err(GateRefusal::TooMany)?;
        if auth.token_matches(password) {
            return Ok(true);
        }
        let library = self.state.library_snapshot().await;
        matches_a_user(&library, identity_id, username, password)
            .await
            .map_err(|err| {
                tracing::warn!(error = %err, "a store sign-in's password could not be compared");
                GateRefusal::Unavailable
            })
    }
}

/// The throttle key of the passwords one person sends to stores. It is
/// separate from their sign-ins to the library, so a mistyped store password
/// never locks them out of it.
fn store_form_throttle_key(identity_id: i64) -> String {
    format!("store-form:{identity_id}")
}

/// Whether `password` is that of the person signing in to the store, or of
/// the user `username` names: a shared browser may have saved another
/// person's login.
///
/// # Errors
///
/// Returns the library's error, or one of the password check.
async fn matches_a_user(
    library: &LibraryStore,
    identity_id: i64,
    username: Option<&str>,
    password: &str,
) -> bookclerk_library::Result<bool> {
    let mut users: Vec<i64> = library
        .get_portal_identity_by_id(identity_id)
        .await?
        .and_then(|identity| identity.user_id)
        .into_iter()
        .collect();
    if let Some(name) = username {
        let named = match library.get_user_by_login_name(name).await? {
            Some(user) => Some(user),
            None => library.get_user_by_email(name).await?,
        };
        users.extend(named.map(|user| user.id).filter(|id| !users.contains(id)));
    }
    for id in users {
        let Some(hash) = library.get_user_password_hash(id).await? else {
            continue;
        };
        if check_password(password, Some(&hash)).await? {
            return Ok(true);
        }
    }
    Ok(false)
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // a failed fixture is the test failing
mod tests {
    use bookclerk_library::{hash_new_password, UserRole};

    use super::*;

    /// A password of the library is known by the person signing in, by the
    /// user it was sent with, and as the operator token; others are not, and
    /// too many are held back without touching the library's own sign-in.
    #[tokio::test]
    async fn a_store_form_never_gets_a_login_of_the_library() {
        let [operator_token, riley_password, sam_password, guess] =
            std::array::from_fn(|_| uuid::Uuid::new_v4().to_string());
        let (state, library) = crate::test_support::phase2_state_unseeded(&operator_token).await;
        let mut identities = Vec::new();
        for (name, password) in [("riley", &riley_password), ("sam", &sam_password)] {
            let user = library
                .create_user(UserRole::Member, Some(name), None)
                .await
                .unwrap();
            library
                .set_user_login_name(user.id, Some(name))
                .await
                .unwrap();
            let hash = hash_new_password(password).await.unwrap();
            library
                .set_user_password_hash(user.id, Some(&hash))
                .await
                .unwrap();
            let identity = library
                .ensure_local_portal_identity(user.id, None)
                .await
                .unwrap();
            identities.push(identity.id);
        }
        let gate = PortalSignInGate { state };
        let riley = identities[0];
        for (username, password, own) in [
            (None, &riley_password, true),
            (Some("a@example.com"), &riley_password, true),
            (Some("sam"), &sam_password, true),
            (Some("a@example.com"), &sam_password, false),
        ] {
            assert_eq!(
                gate.is_library_login(riley, username, password).await,
                Ok(own)
            );
        }
        let sam = identities[1];
        assert_eq!(
            gate.is_library_login(sam, None, &operator_token).await,
            Ok(true)
        );
        let mut held = false;
        for _ in 0..100 {
            if matches!(
                gate.is_library_login(riley, None, &guess).await,
                Err(GateRefusal::TooMany(_))
            ) {
                held = true;
                break;
            }
        }
        assert!(held, "guesses are never held back");
        assert_eq!(
            gate.is_library_login(sam, None, &guess).await,
            Ok(false),
            "each person has a count of their own"
        );
    }
}
