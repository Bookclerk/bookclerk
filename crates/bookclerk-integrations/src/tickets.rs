//! Claim ticket minting and hashing.

use bookclerk_config::IntegrationsConfig;
use bookclerk_library::{ClaimTicketRecord, LibraryStore, PortalIdentity};
use chrono::{Duration, Utc};

use crate::error::{IntegrationError, Result};
use crate::types::ExternalUser;

pub use bookclerk_library::hash_token;

/// Generate a URL-safe random token.
#[must_use]
pub fn generate_token() -> String {
    let bytes: [u8; 32] = std::array::from_fn(|_| rand::random::<u8>());
    hex::encode(bytes)
}

/// Freshly minted claim ticket (includes plaintext once).
#[derive(Debug, Clone)]
pub struct MintedClaimTicket {
    /// Persisted claim-ticket row (hash only; no plaintext token).
    pub record: ClaimTicketRecord,
    /// Plaintext secret shown once at mint time; only a hash is persisted.
    pub token: String,
    /// Portal identity bound to this ticket.
    pub identity: PortalIdentity,
    /// Shareable SPA claim URL when `public_origin` is configured.
    pub portal_url: Option<String>,
}

/// Ensure identity exists and mint a claim ticket.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `integrations` - Integrations config (TTL, public origin, …).
/// * `user` - External user identity from an integration login/watcher.
/// * `created_by` - Actor string recorded on the claim ticket (`daemon`, CLI user, …).
///
/// # Returns
///
/// On success, the inner `MintedClaimTicket` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn mint_claim_ticket(
    library: &LibraryStore,
    integrations: &IntegrationsConfig,
    user: &ExternalUser,
    created_by: &str,
) -> Result<MintedClaimTicket> {
    let identity = library
        .upsert_portal_identity(
            &user.provider,
            &user.external_user_id,
            user.display_name.as_deref(),
        )
        .await?;
    let token = generate_token();
    let token_hash = hash_token(&token);
    let expires = Utc::now() + Duration::hours(integrations.claim_ticket_ttl_hours as i64);
    let record = library
        .insert_claim_ticket(&token_hash, Some(identity.id), expires, created_by)
        .await?;
    let portal_url = ticket_portal_url(integrations, &token);
    Ok(MintedClaimTicket {
        record,
        token,
        identity,
        portal_url,
    })
}

/// Build a shareable SPA claim URL when `public_origin` is configured.
///
/// Opens the Bookclerk GUI invite page (`/invite?ticket=`).
///
/// # Arguments
///
/// * `integrations` - Integrations config (TTL, public origin, …).
/// * `token` - Plaintext claim or session token.
///
/// # Returns
///
/// `Some(...)` when found / applicable; otherwise `None`.
#[must_use]
pub fn ticket_portal_url(integrations: &IntegrationsConfig, token: &str) -> Option<String> {
    let origin = integrations
        .effective_public_origin()?
        .trim_end_matches('/');
    Some(format!("{origin}/invite?ticket={token}"))
}

/// Redeem a claim ticket into a portal session cookie value (plaintext).
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `integrations` - Integrations config (TTL, public origin, …).
/// * `raw_ticket` - Plaintext claim ticket from the SPA / share URL.
///
/// # Returns
///
/// The successful result value for this operation.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn redeem_ticket_to_session(
    library: &LibraryStore,
    integrations: &IntegrationsConfig,
    raw_ticket: &str,
    nonce: &str,
) -> Result<(String, PortalIdentity)> {
    redeem_ticket_to_session_with_client(library, integrations, raw_ticket, nonce, None, None, None)
        .await
}

/// Peek a claim ticket's identity without consuming it.
///
/// Unredeemed expired tickets fail. Already-redeemed tickets succeed so a
/// browser retry can submit the stable atomic operation id after a lost
/// reply. Credential mutation happens only inside
/// [`redeem_ticket_to_session_with_client`].
pub struct InspectedClaimTicket {
    /// Portal identity bound to the ticket.
    pub identity: PortalIdentity,
    /// Whether `redeemed_at` is already set.
    pub redeemed: bool,
}

/// Resolve a claim ticket's identity without consuming the ticket.
///
/// # Errors
///
/// Returns an error when the ticket is missing, unbound, or unredeemed-and-expired.
pub async fn inspect_claim_ticket(
    library: &LibraryStore,
    raw_ticket: &str,
) -> Result<InspectedClaimTicket> {
    let hash = hash_token(raw_ticket);
    let ticket = library
        .get_claim_ticket_by_hash(&hash)
        .await?
        .ok_or_else(|| {
            IntegrationError::message("claim ticket invalid, expired, or already redeemed")
        })?;
    let redeemed = ticket.redeemed_at.is_some();
    if !redeemed && ticket.expires_at <= Utc::now() {
        return Err(IntegrationError::message(
            "claim ticket invalid, expired, or already redeemed",
        ));
    }
    let identity_id = ticket
        .identity_id
        .ok_or_else(|| IntegrationError::message("claim ticket is not bound to an identity"))?;
    let identity = library
        .get_portal_identity_by_id(identity_id)
        .await?
        .ok_or_else(|| IntegrationError::message("portal identity missing for claim ticket"))?;
    Ok(InspectedClaimTicket { identity, redeemed })
}

/// Redeem a claim ticket and mint a portal session with optional client metadata.
///
/// `password_hash` is applied in the same transaction as ticket consume and
/// session insert, and only while the ticket-bound local user has no password.
/// `password_fingerprint` is hashed into the atomic request so a retry with
/// a freshly salted Argon2id encoding still matches the receipt.
///
/// The raw session token is derived from the claim ticket, browser nonce, and
/// process DEK so a lost atomic reply plus a new HTTP request reuse the
/// same operation id. Possession of the used magic link without the nonce
/// cannot recover the session.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn redeem_ticket_to_session_with_client(
    library: &LibraryStore,
    integrations: &IntegrationsConfig,
    raw_ticket: &str,
    nonce: &str,
    client: Option<&bookclerk_library::SessionClientInfo>,
    password_hash: Option<&str>,
    password_fingerprint: Option<&str>,
) -> Result<(String, PortalIdentity)> {
    let nonce = bookclerk_library::parse_claim_redeem_nonce(nonce)?;
    let hash = hash_token(raw_ticket);
    let dek = bookclerk_library::require_master_key(None)?;
    let session = bookclerk_library::derive_claim_session_token(&dek, raw_ticket, nonce);
    let session_hash = hash_token(&session);
    let expires = Utc::now() + Duration::hours(integrations.portal_session_ttl_hours as i64);
    // An invite mailed to an address proves the address once it is used.
    let emailed_to = library
        .get_claim_ticket_by_hash(&hash)
        .await?
        .and_then(|ticket| ticket.emailed_to);
    let identity = library
        .redeem_claim_ticket_to_session(
            &hash,
            &session_hash,
            expires,
            client,
            password_hash,
            password_fingerprint,
        )
        .await?;
    // Signing in to the web app cancels a pending recovery for the account;
    // the session is committed but its cookie is not handed out until the
    // recovery is gone, and a retry with the same ticket and nonce replays
    // the session and cancels again.
    if let Some(user_id) = identity.user_id {
        cancel_recovery_for_sign_in(library, user_id).await?;
    }
    if let (Some(email), Some(user_id)) = (emailed_to.as_deref(), identity.user_id) {
        // The sign-in already succeeded; a failed mark leaves the address
        // unverified, and the patron can verify it from their profile.
        if let Err(err) = library.verify_user_email_if(user_id, email).await {
            tracing::warn!(error = %err, user_id, "could not mark an invited address verified");
        }
    }
    Ok((session, identity))
}

/// Cancels `user_id`'s pending recovery because the user signed in to the
/// web app, logging a failure before returning it.
///
/// # Arguments
///
/// * `library` - Open library store holding the recovery.
/// * `user_id` - The user who signed in.
///
/// # Errors
///
/// Returns the library error when the read or the cancel fails; the caller
/// fails the sign-in.
async fn cancel_recovery_for_sign_in(library: &LibraryStore, user_id: i64) -> Result<()> {
    library
        .cancel_recovery_on_sign_in(user_id)
        .await
        .inspect_err(|err| {
            tracing::warn!(user_id, error = %err, "a sign-in could not cancel a pending recovery");
        })?;
    Ok(())
}

/// Create a portal session for an already-resolved identity (credential login).
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `integrations` - Integrations config (TTL, public origin, …).
/// * `identity` - Already-resolved portal identity.
///
/// # Returns
///
/// On success, the inner `String` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn session_for_identity(
    library: &LibraryStore,
    integrations: &IntegrationsConfig,
    identity: &PortalIdentity,
) -> Result<String> {
    session_for_identity_with_client(library, integrations, identity, None).await
}

/// Create a portal session for an identity with optional client metadata.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn session_for_identity_with_client(
    library: &LibraryStore,
    integrations: &IntegrationsConfig,
    identity: &PortalIdentity,
    client: Option<&bookclerk_library::SessionClientInfo>,
) -> Result<String> {
    let expires = Utc::now() + Duration::hours(integrations.portal_session_ttl_hours as i64);
    session_for_identity_until(library, identity, expires, client).await
}

/// Creates a portal session for an identity that ends at a given time,
/// whatever the configured session lifetime.
///
/// # Arguments
///
/// * `library` - Library that stores the session.
/// * `identity` - Already-resolved portal identity.
/// * `expires` - When the session stops working.
/// * `client` - What the user's session list says about the device, if known.
///
/// # Returns
///
/// The raw session token, for the cookie.
///
/// # Errors
///
/// Returns an error when a pending recovery cannot be cancelled or the
/// session cannot be stored.
pub async fn session_for_identity_until(
    library: &LibraryStore,
    identity: &PortalIdentity,
    expires: chrono::DateTime<Utc>,
    client: Option<&bookclerk_library::SessionClientInfo>,
) -> Result<String> {
    // Signing in to the web app cancels a pending recovery for the account,
    // before the session exists: a sign-in that cannot cancel it fails.
    if let Some(user_id) = identity.user_id {
        cancel_recovery_for_sign_in(library, user_id).await?;
    }
    let session = generate_token();
    let session_hash = hash_token(&session);
    library
        .insert_portal_session_with_client(&session_hash, identity.id, expires, client)
        .await?;
    Ok(session)
}

/// Resolve identity from a portal session cookie value.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `raw_session` - Plaintext portal session cookie value.
///
/// # Returns
///
/// On success, the inner `Option<PortalIdentity>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn identity_from_session(
    library: &LibraryStore,
    raw_session: &str,
) -> Result<Option<PortalIdentity>> {
    let hash = hash_token(raw_session);
    Ok(library.get_portal_session_identity(&hash).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::UserRole;
    use chrono::Utc;

    fn invite_password() -> String {
        ["invite", "-", "password", "-", "ok"].concat()
    }

    async fn claim_library() -> (
        bookclerk_library::LibraryStore,
        tempfile::TempDir,
        tokio::sync::MutexGuard<'static, ()>,
        String,
    ) {
        let dek = crate::master_key_test_lock().await;
        let dir = tempfile::tempdir().unwrap();
        bookclerk_library::configure_master_key(dir.path()).unwrap();
        let store = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let user = store
            .create_user(UserRole::Member, Some("Invitee"), None)
            .await
            .unwrap();
        let password = bookclerk_library::hash_password(&invite_password()).unwrap();
        store
            .set_user_password_hash(user.id, Some(password.as_str()))
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, Some("Invitee"))
            .await
            .unwrap();
        let raw_ticket = generate_token();
        store
            .insert_claim_ticket(
                &hash_token(&raw_ticket),
                Some(identity.id),
                Utc::now() + chrono::Duration::hours(1),
                "test",
            )
            .await
            .unwrap();
        (store, dir, dek, raw_ticket)
    }

    #[tokio::test]
    async fn redeem_retries_as_new_request_return_the_same_session_token() {
        let (store, _dir, _dek, raw_ticket) = claim_library().await;
        let integrations = IntegrationsConfig::default();
        let nonce = hash_token(&["browser", "-", "nonce"].concat());
        let (first, identity) =
            redeem_ticket_to_session(&store, &integrations, &raw_ticket, &nonce)
                .await
                .unwrap();
        // Simulate a lost HTTP reply: the client never observed `first`, and
        // issues a new redeem of the same magic link with the persisted nonce.
        let (second, identity2) =
            redeem_ticket_to_session(&store, &integrations, &raw_ticket, &nonce)
                .await
                .unwrap();
        assert_eq!(first, second);
        assert_eq!(identity.id, identity2.id);
        assert_eq!(first.len(), 64);
        let resolved = identity_from_session(&store, &first).await.unwrap();
        assert_eq!(resolved.unwrap().id, identity.id);
        let other_nonce = hash_token(&["other", "-", "browser"].concat());
        let err = redeem_ticket_to_session(&store, &integrations, &raw_ticket, &other_nonce)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("already redeemed")
                || err.to_string().contains("invalid")
                || err.to_string().contains("claim"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn redeeming_a_mailed_invite_verifies_the_address_it_went_to() {
        let (store, _dir, _dek, _raw_ticket) = claim_library().await;
        let user = store
            .create_user_with_profile(
                UserRole::Member,
                Some("Mailed"),
                None,
                Some("mailed@example.com"),
                None,
            )
            .await
            .unwrap();
        let password = bookclerk_library::hash_password(&invite_password()).unwrap();
        store
            .set_user_password_hash(user.id, Some(password.as_str()))
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, Some("Mailed"))
            .await
            .unwrap();
        let ticket = store
            .mint_invite_ticket(user.id, identity.id, "mailed@example.com", "test", None)
            .await
            .unwrap()
            .expect("minted");
        let integrations = IntegrationsConfig::default();
        let nonce = hash_token(&["mailed", "-", "nonce"].concat());
        let (_session, redeemed) =
            redeem_ticket_to_session(&store, &integrations, ticket.expose(), &nonce)
                .await
                .unwrap();
        assert_eq!(redeemed.user_id, Some(user.id));
        assert!(
            store
                .get_user(user.id)
                .await
                .unwrap()
                .unwrap()
                .email_verified
        );
    }

    /// Starts a pending recovery for a member with a verified address and a
    /// passkey, as a patron who lost their second factor would.
    async fn start_pending_recovery(
        store: &bookclerk_library::LibraryStore,
        user_id: i64,
        email: &str,
    ) {
        assert!(store.verify_user_email_if(user_id, email).await.unwrap());
        // Recovery is for a patron who lost the second factor they have.
        store
            .insert_webauthn_credential(user_id, &format!("cred-{user_id}"), "{}", None)
            .await
            .unwrap();
        let reset = store
            .mint_password_reset(user_id, email, None)
            .await
            .unwrap()
            .expect("minted");
        let reset = bookclerk_library::notifications::parse_password_reset_link(
            format!(r#"{{"token":"{}"}}"#, reset.expose()).as_bytes(),
        )
        .unwrap();
        let now = Utc::now();
        assert!(store
            .start_recovery(
                &reset,
                user_id,
                UserRole::Member,
                "hash",
                Some(now + chrono::Duration::days(3)),
                now,
            )
            .await
            .unwrap());
        assert!(store.recovery_request(user_id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn redeeming_a_reset_ticket_cancels_a_pending_recovery() {
        let (store, _dir, _dek, _raw_ticket) = claim_library().await;
        let user = store
            .create_user_with_profile(
                UserRole::Member,
                Some("Recovering"),
                None,
                Some("recovering@example.com"),
                None,
            )
            .await
            .unwrap();
        let password = bookclerk_library::hash_password(&invite_password()).unwrap();
        store
            .set_user_password_hash(user.id, Some(password.as_str()))
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, Some("Recovering"))
            .await
            .unwrap();
        start_pending_recovery(&store, user.id, "recovering@example.com").await;
        let raw_ticket = generate_token();
        store
            .insert_claim_ticket(
                &hash_token(&raw_ticket),
                Some(identity.id),
                Utc::now() + chrono::Duration::hours(1),
                "test",
            )
            .await
            .unwrap();
        let nonce = hash_token(&["recovering", "-", "nonce"].concat());
        let (_session, redeemed) =
            redeem_ticket_to_session(&store, &IntegrationsConfig::default(), &raw_ticket, &nonce)
                .await
                .unwrap();
        assert_eq!(redeemed.user_id, Some(user.id));
        assert!(store.recovery_request(user.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_session_for_a_patron_identity_cancels_a_pending_recovery() {
        let (store, _dir, _dek, _raw_ticket) = claim_library().await;
        let user = store
            .create_user_with_profile(
                UserRole::Member,
                Some("Linked"),
                None,
                Some("linked@example.com"),
                None,
            )
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, Some("Linked"))
            .await
            .unwrap();
        start_pending_recovery(&store, user.id, "linked@example.com").await;
        let session = session_for_identity(&store, &IntegrationsConfig::default(), &identity)
            .await
            .unwrap();
        assert!(store.recovery_request(user.id).await.unwrap().is_none());
        let resolved = identity_from_session(&store, &session).await.unwrap();
        assert_eq!(resolved.unwrap().id, identity.id);
    }
}
