//! Signing in to a library as a clerk: the OAuth code + PKCE flow of
//! `bookclerk_node_proto::CLERK_CLIENT_ID`, which gives this install a
//! library card for its person instead of making it a node.
//!
//! 1. [`crate::inspect_library`] reads `GET /api/node/v1/info` under the
//!    transport policy, as a branch join does; the person confirms a
//!    self-signed library's fingerprint.
//! 2. [`authorize_clerk`] makes the verifier, `state` and the authorize URL
//!    the browser goes to.
//! 3. [`exchange_clerk_code`] sends the code and the verifier to `POST
//!    /api/clerk/v1/token` and checks the answer
//!    ([`bookclerk_node_proto::parse_clerk_token_answer`]) is for the
//!    library that was inspected.
//! 4. [`ExchangedCard::record`] seals the card into a clerk link
//!    (`bookclerk_control_plane::record_clerk_link`). A sign-in
//!    that replaces a branch leaves the branch between the two steps.
//!
//! A branch patron links their own account the same way
//! ([`authorize_patron_link`], [`ExchangedCard::record_patron`]), with the
//! scope [`bookclerk_node_proto::PERSON_SYNC_SCOPE`]: the library then
//! takes the token only to keep that patron's own state in step.
//!
//! The daemon then dials the library's clerk socket with the card
//! ([`crate::OwnerEndpoint::connect_clerk_socket`]).

use bookclerk_control_plane::{
    record_clerk_link, record_patron_link, ClerkLink, LibraryCard, NewClerkLink, NewPatronLink,
    PatronLink,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{
    is_branch_redirect_uri, is_clerk_name, parse_clerk_token_answer, pkce_challenge, ClerkScope,
    ClerkTokenRequest, AUTHORIZE_PATH, CLERK_CLIENT_ID, CLERK_TOKEN_PATH,
};
use zeroize::Zeroizing;

use crate::branch::{http_error, random_token, InspectedLibrary};
use crate::endpoint::OwnerEndpoint;
use crate::enroll::JoinError;

/// One clerk sign-in about to start. `Debug` prints no secret.
pub struct ClerkAuthorization {
    /// Where to send the browser.
    pub authorize_url: String,
    /// The OAuth `state` (also in the URL).
    pub state: Zeroizing<String>,
    /// The PKCE verifier; never leaves this install.
    pub verifier: Zeroizing<String>,
    /// The redirect URI in the URL.
    pub redirect_uri: String,
    /// The name this install signs in as, trimmed.
    pub clerk_name: String,
}

impl std::fmt::Debug for ClerkAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClerkAuthorization")
            .field("redirect_uri", &self.redirect_uri)
            .field("clerk_name", &self.clerk_name)
            .finish_non_exhaustive()
    }
}

/// Starts a clerk sign-in at `library` for this install as `clerk_name`,
/// coming back to `redirect_uri` (a loopback or https URL).
///
/// # Errors
///
/// Returns [`JoinError::Link`] for a redirect URI the library would refuse
/// or a malformed clerk name.
pub fn authorize_clerk(
    library: &InspectedLibrary,
    redirect_uri: &str,
    clerk_name: &str,
) -> Result<ClerkAuthorization, JoinError> {
    authorize(library, redirect_uri, clerk_name, ClerkScope::Member)
}

/// Starts a patron's link to their own account at `library`, for this
/// branch named `branch_name`, coming back to `redirect_uri` (a loopback or
/// https URL): the scope is [`bookclerk_node_proto::PERSON_SYNC_SCOPE`].
///
/// # Errors
///
/// Returns [`JoinError::Link`] for a redirect URI the library would refuse
/// or a malformed name.
pub fn authorize_patron_link(
    library: &InspectedLibrary,
    redirect_uri: &str,
    branch_name: &str,
) -> Result<ClerkAuthorization, JoinError> {
    authorize(library, redirect_uri, branch_name, ClerkScope::PersonSync)
}

/// [`authorize_clerk`] for either scope.
fn authorize(
    library: &InspectedLibrary,
    redirect_uri: &str,
    clerk_name: &str,
    scope: ClerkScope,
) -> Result<ClerkAuthorization, JoinError> {
    if !is_branch_redirect_uri(redirect_uri) {
        return Err(JoinError::Link(
            "this install's address must be loopback or https to sign in".into(),
        ));
    }
    let clerk_name = clerk_name.trim();
    if !is_clerk_name(clerk_name) {
        return Err(JoinError::Link(
            "this computer's name must be 1 to 64 characters".into(),
        ));
    }
    let verifier = random_token();
    let state = random_token();
    let mut url = url::Url::parse(&format!("{}{AUTHORIZE_PATH}", library.origin))
        .map_err(|_| JoinError::Link("the library address does not parse".into()))?;
    url.query_pairs_mut()
        .append_pair("client_id", CLERK_CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", scope.as_str())
        .append_pair("code_challenge", &pkce_challenge(&verifier))
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .append_pair("clerk_name", clerk_name);
    Ok(ClerkAuthorization {
        authorize_url: url.into(),
        state,
        verifier,
        redirect_uri: redirect_uri.to_string(),
        clerk_name: clerk_name.to_string(),
    })
}

/// What [`exchange_clerk_code`] needs: the inspected library and the pending
/// sign-in.
pub struct ClerkRedeem<'a> {
    /// The library's canonical origin.
    pub origin: &'a str,
    /// The pin confirmed for a self-signed library.
    pub spki_pin: Option<&'a str>,
    /// The library id the library's info reported; the answer must match.
    pub library_id: &'a str,
    /// The library's name from its info.
    pub library_name: &'a str,
    /// The code from the redirect.
    pub code: &'a str,
    /// The sign-in's PKCE verifier.
    pub verifier: &'a str,
    /// The redirect URI the authorize request named.
    pub redirect_uri: &'a str,
    /// The name this install signed in as.
    pub clerk_name: &'a str,
}

/// A library card the library handed over for a clerk sign-in, not yet
/// recorded here. `Debug` prints no secret.
pub struct ExchangedCard {
    /// The card; registered for redaction.
    card: LibraryCard,
    /// The clerk link to record it under.
    link: NewClerkLink,
}

impl std::fmt::Debug for ExchangedCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExchangedCard")
            .field("library_id", &self.link.library_id)
            .field("origin", &self.link.origin)
            .finish_non_exhaustive()
    }
}

impl ExchangedCard {
    /// The token itself, for ending its session at the library when it
    /// cannot be recorded here.
    #[must_use]
    pub fn card(&self) -> &LibraryCard {
        &self.card
    }

    /// The library the card is for.
    #[must_use]
    pub fn library_id(&self) -> &str {
        &self.link.library_id
    }

    /// Seals the card into a clerk link
    /// (`bookclerk_control_plane::record_clerk_link`).
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::Unsaved`] when the card could not be recorded
    /// here, among others while this install is still an active branch of
    /// the library (the library then holds a session this install cannot
    /// use; the person ends it from the library's session list).
    pub async fn record(self, store: &LibraryStore) -> Result<ClerkLink, JoinError> {
        let link = record_clerk_link(store, &self.link, &self.card)
            .await
            .map_err(|err| JoinError::Unsaved {
                node_id: None,
                reason: err.to_string(),
            })?;
        tracing::info!(
            library_id = %link.library_id,
            origin = %link.origin,
            pinned = link.spki_pin.is_some(),
            "signed in to the library with a library card"
        );
        Ok(link)
    }

    /// Seals the token into `user_id`'s patron link
    /// (`bookclerk_control_plane::record_patron_link`).
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::Unsaved`] when the link could not be recorded
    /// here, among others when this branch no longer has an active link to
    /// the library or that link binds `user_id` already.
    pub async fn record_patron(
        &self,
        store: &LibraryStore,
        user_id: i64,
    ) -> Result<PatronLink, JoinError> {
        let link = record_patron_link(
            store,
            &NewPatronLink {
                library_id: self.link.library_id.clone(),
                user_id,
                remote_user_id: self.link.remote_user_id,
                display_name: self.link.display_name.clone(),
            },
            &self.card,
        )
        .await
        .map_err(|err| JoinError::Unsaved {
            node_id: None,
            reason: err.to_string(),
        })?;
        tracing::info!(
            library_id = %link.library_id,
            user_id,
            "a patron linked their account on the library"
        );
        Ok(link)
    }
}

/// Sends a clerk sign-in's code and verifier to the library and checks
/// the card it answers is for the library that was inspected, without
/// recording it here ([`ExchangedCard::record`] does).
///
/// The code, the verifier and the card are registered for redaction before
/// they could reach a log; the code and verifier go once in the request
/// body.
///
/// # Errors
///
/// Returns [`JoinError::Refused`] when the library refuses the code (spent,
/// expired, or not this sign-in's), [`JoinError`] when it is unreachable
/// or answers another status, and [`JoinError::Record`] when its answer is
/// malformed or names another library.
pub async fn exchange_clerk_code(redeem: &ClerkRedeem<'_>) -> Result<ExchangedCard, JoinError> {
    let endpoint = OwnerEndpoint::new(redeem.origin, redeem.spki_pin)?;
    bookclerk_config::register_temporary_secret(redeem.code);
    bookclerk_config::register_temporary_secret(redeem.verifier);
    let body = Zeroizing::new(
        serde_json::to_vec(&ClerkTokenRequest {
            code: redeem.code.to_string(),
            code_verifier: redeem.verifier.to_string(),
            redirect_uri: redeem.redirect_uri.to_string(),
        })
        .map_err(|err| JoinError::Record(err.to_string()))?,
    );
    let (status, answer) = endpoint.post_json(CLERK_TOKEN_PATH, &body).await?;
    drop(body);
    let answer = Zeroizing::new(answer);
    if status == 403
        && serde_json::from_slice::<serde_json::Value>(&answer)
            .ok()
            .and_then(|value| value.get("error")?.as_str().map(str::to_string))
            .as_deref()
            == Some("sign_in_refused")
    {
        // A code the library will not redeem: unknown, spent, expired, or
        // sent with another verifier or redirect.
        return Err(JoinError::Refused);
    }
    if status != 200 {
        return Err(http_error(status, &answer));
    }
    let parsed = parse_clerk_token_answer(&answer)
        .ok_or_else(|| JoinError::Record("malformed library card answer".into()))?;
    bookclerk_config::register_temporary_secret(&parsed.token);
    let card = LibraryCard::new(parsed.token).map_err(|err| JoinError::Record(err.to_string()))?;
    if parsed.library_id != redeem.library_id {
        return Err(JoinError::Record(
            "the library answered for another library".into(),
        ));
    }
    Ok(ExchangedCard {
        card,
        link: NewClerkLink {
            library_id: parsed.library_id,
            origin: endpoint.origin().to_string(),
            spki_pin: redeem.spki_pin.map(str::to_string),
            library_name: redeem.library_name.to_string(),
            remote_user_id: parsed.user.id,
            display_name: parsed.user.display_name,
            clerk_name: redeem.clerk_name.to_string(),
        },
    })
}

/// How long [`end_clerk_session`] waits for the library.
const CLERK_SIGN_OUT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Ends the session of `card` (a library card or a patron link) at the
/// library at `origin` (`POST /api/clerk/v1/sign-out` with it), waiting at
/// most ten seconds.
///
/// # Returns
///
/// Whether the library confirmed the session is gone; a failure is logged.
pub async fn end_clerk_session(
    library_id: &str,
    origin: &str,
    spki_pin: Option<&str>,
    card: &LibraryCard,
) -> bool {
    bookclerk_config::register_temporary_secret(card.expose());
    let endpoint = match OwnerEndpoint::new(origin, spki_pin) {
        Ok(endpoint) => endpoint,
        Err(err) => {
            tracing::warn!(library_id, error = %err, "could not reach the library to end the session");
            return false;
        }
    };
    let authorization = Zeroizing::new(format!(
        "{} {}",
        bookclerk_node_proto::CLERK_AUTH_SCHEME,
        card.expose()
    ));
    let ended = tokio::time::timeout(
        CLERK_SIGN_OUT_TIMEOUT,
        endpoint.post_json_authorized(
            bookclerk_node_proto::CLERK_SIGN_OUT_PATH,
            &authorization,
            b"{}",
        ),
    )
    .await;
    match ended {
        Ok(Ok((status, _))) if (200..300).contains(&status) => true,
        Ok(Ok((status, _))) => {
            tracing::warn!(library_id, status, "the library did not end the session");
            false
        }
        Ok(Err(err)) => {
            tracing::warn!(library_id, error = %err, "could not reach the library to end the session");
            false
        }
        Err(_) => {
            tracing::warn!(
                library_id,
                "the library did not answer in time to end the session"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_node_proto::{parse_clerk_query, OwnerInfo};

    fn library() -> InspectedLibrary {
        InspectedLibrary {
            info: serde_json::from_value::<OwnerInfo>(serde_json::json!({
                "library_id": "lib-1",
                "library_name": "library.example",
                "origin": "https://library.example",
                "transport": "tls",
                "enrollment": false,
                "library_key": bookclerk_node_proto::LibraryKey::of_seed(&[7; 32]),
                "software_version": "1.0.0",
            }))
            .expect("info"),
            origin: "https://library.example".into(),
            spki_pin: None,
        }
    }

    #[test]
    fn an_exchanged_card_names_its_library_and_prints_no_card() {
        let token = "c".repeat(bookclerk_node_proto::CLERK_TOKEN_LEN);
        let exchanged = ExchangedCard {
            card: LibraryCard::new(token.clone()).expect("card"),
            link: NewClerkLink {
                library_id: "lib-1".into(),
                origin: "https://library.example".into(),
                spki_pin: None,
                library_name: "library.example".into(),
                remote_user_id: 7,
                display_name: Some("Reader".into()),
                clerk_name: "Laptop".into(),
            },
        };
        assert_eq!(exchanged.library_id(), "lib-1");
        let debug = format!("{exchanged:?}");
        assert!(debug.contains("lib-1"));
        assert!(debug.contains("https://library.example"));
        assert!(!debug.contains(&token));
    }

    #[test]
    fn the_authorize_url_is_a_request_the_library_accepts() {
        let auth = authorize_clerk(
            &library(),
            "http://127.0.0.1:8787/clerk/callback",
            " Laptop ",
        )
        .unwrap();
        assert_eq!(auth.clerk_name, "Laptop");
        let url = url::Url::parse(&auth.authorize_url).unwrap();
        assert_eq!(url.path(), AUTHORIZE_PATH);
        let params = parse_clerk_query(url.query().unwrap()).expect("parses");
        assert_eq!(bookclerk_node_proto::clerk_request_problem(&params), None);
        assert_eq!(params.state.as_deref(), Some(auth.state.as_str()));
        assert_eq!(params.code_challenge, pkce_challenge(&auth.verifier));
        assert_eq!(params.clerk_name.as_deref(), Some("Laptop"));
        let debug = format!("{auth:?}");
        assert!(!debug.contains(auth.verifier.as_str()));
        assert!(!debug.contains(auth.state.as_str()));
    }

    #[test]
    fn a_patron_link_asks_for_person_sync_only() {
        let auth = authorize_patron_link(
            &library(),
            "https://branch.example/linked-libraries/callback",
            "Riley's branch",
        )
        .unwrap();
        let url = url::Url::parse(&auth.authorize_url).unwrap();
        let params = parse_clerk_query(url.query().unwrap()).expect("parses");
        assert_eq!(bookclerk_node_proto::clerk_request_problem(&params), None);
        assert_eq!(params.requested_scope(), Some(ClerkScope::PersonSync));
    }

    #[test]
    fn a_bad_redirect_or_name_is_refused() {
        assert!(matches!(
            authorize_clerk(&library(), "http://example.com/cb", "Laptop"),
            Err(JoinError::Link(_))
        ));
        assert!(matches!(
            authorize_clerk(&library(), "https://me.example/cb", "  "),
            Err(JoinError::Link(_))
        ));
        assert!(matches!(
            authorize_clerk(&library(), "https://me.example/cb", &"x".repeat(65)),
            Err(JoinError::Link(_))
        ));
    }
}
