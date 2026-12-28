//! Joining a library with a sign-in (the OAuth code + PKCE flow of
//! `bookclerk_node_proto::BRANCH_CLIENT_ID`), and telling a library this
//! install is leaving.
//!
//! The joining side is used by the daemon (the SPA's Join wizard, which
//! keeps the verifier and keys in a pending-join row) and by `bookclerk
//! libraries join --url` (which keeps them in memory and listens on a
//! loopback callback):
//!
//! 1. [`inspect_library`] reads `GET /api/node/v1/info` under the transport
//!    policy. A self-signed library's certificate is recorded on first use
//!    and must match the fingerprint the library reports; the operator
//!    confirms it before anything else is sent.
//! 2. [`authorize_branch`] makes the verifier, `state` and node keys and
//!    the authorize URL the browser goes to.
//! 3. [`redeem_branch_code`] sends the code, the verifier and the public
//!    keys to `POST /api/node/v1/enroll/oauth`, then seals the keys and
//!    records the link exactly as [`crate::join_library`] does.

use std::time::Duration;

use base64::Engine as _;
use bookclerk_control_plane::{
    branch_person, import_carried_accounts, record_library_link, set_library_link_person,
    CarriedImport, LibraryLink, LibraryLinkKeys, NewLibraryLink,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{
    canonical_origin, is_branch_name, is_branch_redirect_uri, is_library_name, open_account_bundle,
    pkce_challenge, AccountBundle, Body, ConnectionType, EnrollAnswerContext, LibraryKey,
    OAuthEnrollAnswer, OAuthEnrollRequest, OwnerInfo, AUTHORIZE_PATH, BRANCH_CLIENT_ID,
    BRANCH_SCOPE, ENROLL_OAUTH_PATH, INFO_PATH, MAX_ACCOUNT_BUNDLE_BYTES,
    SHARED_BRANCH_OFFER_PARAM,
};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::client::{ClientTiming, HeartbeatSource, HostClient, HostClientConfig};
use crate::endpoint::{DialError, OwnerEndpoint};
use crate::enroll::JoinError;
use crate::jobs::{HostJobCtx, HostJobError, HostJobRunner};

/// A library as [`inspect_library`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedLibrary {
    /// What the library said about itself.
    pub info: OwnerInfo,
    /// Its canonical origin.
    pub origin: String,
    /// The SPKI pin to trust from now on: set for a self-signed library
    /// (the operator must confirm it), `None` when the certificate chains
    /// to the public roots or the library is on loopback.
    pub spki_pin: Option<String>,
}

/// Normalizes what an operator typed (`owner.example:8443`,
/// `https://owner.example/`) to a canonical origin. A bare `host[:port]`
/// means `https`.
///
/// # Errors
///
/// Returns [`JoinError::Link`] when it is not an http(s) origin.
pub fn library_origin(address: &str) -> Result<String, JoinError> {
    let address = address.trim();
    if address.is_empty() || address.chars().any(char::is_whitespace) {
        return Err(JoinError::Link("enter the library's address".into()));
    }
    let with_scheme = if address.contains("://") {
        address.to_string()
    } else {
        format!("https://{address}")
    };
    canonical_origin(&with_scheme)
        .ok_or_else(|| JoinError::Link("the library address must be an http(s) origin".into()))
}

/// Reads what the library at `address` says about itself, under the
/// transport policy (plain HTTP only on loopback).
///
/// - A `self_signed` library must present the certificate whose pin it
///   reports; the pin is answered for the operator to confirm.
/// - Any other TLS library must present a certificate that chains to the
///   public roots.
/// - The library must name the origin it was reached at as its own (the
///   origin its node handshake signs), so the link is recorded with an
///   origin that works.
///
/// # Errors
///
/// Returns [`JoinError`] when the address is malformed, the library is
/// unreachable or untrusted, or its answer is malformed or names another
/// origin.
pub async fn inspect_library(address: &str) -> Result<InspectedLibrary, JoinError> {
    let origin = library_origin(address)?;
    let endpoint = OwnerEndpoint::new(&origin, None)?;
    let (status, body, probe) = endpoint.probe_json(INFO_PATH).await?;
    if status != 200 {
        return Err(http_error(status, &body));
    }
    let info: OwnerInfo = serde_json::from_slice(&body)
        .map_err(|_| JoinError::Record("malformed library info".into()))?;
    let spki_pin = match (&probe, info.transport.as_str()) {
        (None, _) => None,
        (Some(probe), "self_signed") => {
            if info.spki_fingerprint.as_deref() != Some(probe.spki_pin.as_str()) {
                return Err(JoinError::Dial(DialError::Tls(
                    "the library's certificate is not the one it reports".into(),
                )));
            }
            Some(probe.spki_pin.clone())
        }
        (Some(probe), _) if probe.webpki_trusted => None,
        (Some(_), _) => {
            return Err(JoinError::Dial(DialError::Tls(
                "the library's certificate is not trusted".into(),
            )))
        }
    };
    let named = canonical_origin(&info.origin).unwrap_or_default();
    if named != origin {
        return Err(JoinError::OriginMismatch { origin: named });
    }
    // The library is named by its public host: a DNS name, longer than a
    // branch name may be.
    if !is_library_name(&info.library_name) || info.library_id.trim().is_empty() {
        return Err(JoinError::Record("malformed library info".into()));
    }
    Ok(InspectedLibrary {
        info,
        origin,
        spki_pin,
    })
}

/// One sign-in about to start. `Debug` prints no secret.
pub struct BranchAuthorization {
    /// Where to send the browser.
    pub authorize_url: String,
    /// The OAuth `state` (also in the URL).
    pub state: Zeroizing<String>,
    /// The PKCE verifier; never leaves this install.
    pub verifier: Zeroizing<String>,
    /// The node keys the branch will enroll.
    pub keys: LibraryLinkKeys,
    /// The redirect URI in the URL.
    pub redirect_uri: String,
}

impl std::fmt::Debug for BranchAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BranchAuthorization")
            .field("redirect_uri", &self.redirect_uri)
            .field("keys", &self.keys)
            .finish_non_exhaustive()
    }
}

/// 32 random bytes as base64url without padding (43 characters).
pub(crate) fn random_token() -> Zeroizing<String> {
    let mut raw = Zeroizing::new([0u8; 32]);
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        raw.as_mut_slice(),
    );
    Zeroizing::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_slice()))
}

/// Starts a sign-in at `library` for this install as `branch_name`, coming
/// back to `redirect_uri` (a loopback or https URL).
///
/// # Errors
///
/// Returns [`JoinError::Link`] for a redirect URI the library would refuse
/// or a malformed branch name.
pub fn authorize_branch(
    library: &InspectedLibrary,
    redirect_uri: &str,
    branch_name: &str,
) -> Result<BranchAuthorization, JoinError> {
    authorize_join(library, redirect_uri, branch_name, false)
}

/// [`authorize_branch`], optionally offering to join as a shared branch
/// (`offer_shared_branch`, [`SHARED_BRANCH_OFFER_PARAM`]): the consent page then lets an
/// Owner of the library choose a shared branch instead of a branch. Offer it only
/// for an install that holds no library data of its own.
///
/// # Errors
///
/// As [`authorize_branch`].
pub fn authorize_join(
    library: &InspectedLibrary,
    redirect_uri: &str,
    branch_name: &str,
    offer_shared_branch: bool,
) -> Result<BranchAuthorization, JoinError> {
    if !is_branch_redirect_uri(redirect_uri) {
        return Err(JoinError::Link(
            "this install's address must be loopback or https to sign in".into(),
        ));
    }
    let branch_name = branch_name.trim();
    if !is_branch_name(branch_name) {
        return Err(JoinError::Link(
            "the branch name must be 1 to 64 characters".into(),
        ));
    }
    let verifier = random_token();
    let state = random_token();
    let mut url = url::Url::parse(&format!("{}{AUTHORIZE_PATH}", library.origin))
        .map_err(|_| JoinError::Link("the library address does not parse".into()))?;
    url.query_pairs_mut()
        .append_pair("client_id", BRANCH_CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", BRANCH_SCOPE)
        .append_pair("code_challenge", &pkce_challenge(&verifier))
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .append_pair("branch_name", branch_name);
    if offer_shared_branch {
        url.query_pairs_mut()
            .append_pair(SHARED_BRANCH_OFFER_PARAM, "1");
    }
    Ok(BranchAuthorization {
        authorize_url: url.into(),
        state,
        verifier,
        keys: LibraryLinkKeys::generate(),
        redirect_uri: redirect_uri.to_string(),
    })
}

/// What [`redeem_branch_code`] needs besides the keys.
pub struct BranchRedeem<'a> {
    /// The library's canonical origin.
    pub origin: &'a str,
    /// The pin confirmed for a self-signed library.
    pub spki_pin: Option<&'a str>,
    /// The library id the library reported before sign-in.
    pub library_id: &'a str,
    /// The library's identity key as it reported it before sign-in, which
    /// must sign the answer.
    pub library_key: LibraryKey,
    /// The code from the callback.
    pub code: &'a str,
    /// The PKCE verifier.
    pub verifier: &'a str,
    /// The redirect URI of the authorization.
    pub redirect_uri: &'a str,
    /// The branch name.
    pub branch_name: &'a str,
    /// This install's version.
    pub software_version: &'a str,
    /// The node the library enrolled on an earlier attempt of this same
    /// exchange that could not be saved here ([`JoinError::SaveFailed`]),
    /// when this is a retry of it. The code is already spent then, so an
    /// ancestry check that now fails for good answers
    /// [`JoinError::Unsaved`] naming that node, for its owner to revoke.
    pub enrolled_node_id: Option<&'a str>,
}

/// The answer's `error` code, as a [`JoinError`].
pub(crate) fn http_error(status: u16, body: &[u8]) -> JoinError {
    let error = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("error")?.as_str().map(str::to_string))
        .unwrap_or_default();
    if status == 403 && error == "enrollment_refused" {
        return JoinError::Refused;
    }
    JoinError::Http { status, error }
}

/// The error a redeem answers when its ancestry check fails with `err`.
/// On a retry of an exchange the library already redeemed (`enrolled`
/// names the node it enrolled), a failure a repeat gets again (a cycle, a
/// refusal) becomes [`JoinError::Unsaved`] naming that node, so the
/// operator knows what to have revoked; a retryable one stays as it is,
/// for the next retry.
fn ancestry_error(err: JoinError, enrolled: Option<&str>) -> JoinError {
    match enrolled {
        Some(node_id) if !err.is_retryable() => JoinError::Unsaved {
            node_id: Some(node_id.to_string()),
            reason: err.to_string(),
        },
        _ => err,
    }
}

/// A branch sign-in the library redeemed and this install recorded.
#[derive(Debug)]
pub struct RedeemedBranch {
    /// The recorded link, as stored after this enrollment (another join
    /// may have replaced it since).
    pub link: LibraryLink,
    /// The node id this enrollment was minted: what the join binds its
    /// person to, whatever the stored link names by then.
    pub node_id: String,
    /// The store accounts the library's user chose to bring to this
    /// branch, opened with the link's box key; `None` when the user did not
    /// choose it, had none to bring, or the box did not open (logged).
    pub accounts: Option<AccountBundle>,
}

/// What became of the store connections a library sent with its person
/// ([`keep_brought_connections`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BroughtConnections {
    /// They were imported for the person (see [`CarriedImport`]).
    Kept(CarriedImport),
    /// No one on this install could be named as their person (no Owner
    /// yet, or several); nothing was stored. Holds how many came.
    NoPerson(usize),
}

/// Binds the link a sign-in join recorded to the person on this install
/// ([`branch_person`]): only they may add store connections to the library,
/// or withdraw them from it, through that link. Every join path calls it
/// after [`redeem_branch_code`].
///
/// The binding names the node this join's own enrollment minted
/// ([`RedeemedBranch::node_id`]), so a join another one replaced meanwhile
/// binds nothing. A failure, or no person to name, leaves the link unbound
/// (as [`record_library_link`] stored it): nobody can use it until the
/// branch joins again.
///
/// # Arguments
///
/// * `store` - This install's library.
/// * `preferred` - The Owner who elevated into the operator session that
///   ran the join, when one did.
/// * `redeemed` - What the join recorded.
///
/// # Returns
///
/// The user the link is bound to, when one was.
pub async fn bind_join_person(
    store: &LibraryStore,
    preferred: Option<i64>,
    redeemed: &RedeemedBranch,
) -> Option<i64> {
    let person = match branch_person(store, preferred).await {
        Ok(person) => person?,
        Err(err) => {
            tracing::warn!(error = %err, "could not name who joined the library");
            return None;
        }
    };
    match set_library_link_person(
        store,
        &redeemed.link.parent_library_id,
        &redeemed.node_id,
        Some(person),
    )
    .await
    {
        Ok(true) => Some(person),
        Ok(false) => None,
        Err(err) => {
            tracing::warn!(error = %err, "could not record who joined the library");
            None
        }
    }
}

/// Keeps the store connections a library sent with its person
/// ([`RedeemedBranch::accounts`]) for the person on this install
/// ([`branch_person`]), recording that they came from the library.
///
/// # Arguments
///
/// * `store` - This install's library.
/// * `preferred` - The Owner who elevated into the operator session that
///   ran the join, when one did.
/// * `bundle` - The opened bundle.
///
/// # Errors
///
/// Returns a read or write error ([`import_carried_accounts`]).
pub async fn keep_brought_connections(
    store: &LibraryStore,
    preferred: Option<i64>,
    bundle: &AccountBundle,
) -> bookclerk_library::Result<BroughtConnections> {
    // The values are re-sealed here; keep them out of any log line too.
    for secret in bundle.accounts.iter().flat_map(|account| &account.secrets) {
        crate::client::register_value_for_redaction(secret.value.expose());
    }
    let Some(person) = branch_person(store, preferred).await? else {
        tracing::warn!(
            accounts = bundle.accounts.len(),
            "store connections came with the join, but no Owner here can keep them"
        );
        return Ok(BroughtConnections::NoPerson(bundle.accounts.len()));
    };
    let report =
        import_carried_accounts(store, person, &bundle.library_id, &bundle.accounts).await?;
    tracing::info!(
        imported = report.imported.len(),
        already_here = report.already_here.len(),
        unrecorded = report.unrecorded.len(),
        taken = report.taken.len(),
        refused_by_rule = report.refused_by_rule,
        "kept the store connections brought from the library"
    );
    Ok(BroughtConnections::Kept(report))
}

/// Redeems an approved sign-in: the library runs the same redeem as for a
/// link (one node, a receipt, idempotent retries), then this install seals
/// `keys` and records the link. The code and verifier go once in the
/// request body and are never logged.
///
/// # Errors
///
/// Returns [`JoinError`] when the library is unreachable or refuses; once
/// the library has enrolled a node, a malformed answer or one for another
/// library gives [`JoinError::Unsaved`], which names that node so it can be
/// revoked there, as does a link this install refuses to record. A failed
/// database or disk write gives [`JoinError::SaveFailed`] (redeeming the
/// same code again with the same verifier and keys gets the same node, so
/// that one can be retried, naming that node in
/// [`BranchRedeem::enrolled_node_id`]).
pub async fn redeem_branch_code(
    store: &LibraryStore,
    redeem: &BranchRedeem<'_>,
    keys: &LibraryLinkKeys,
) -> Result<RedeemedBranch, JoinError> {
    // Checked before the code is spent: the library's ancestry may have
    // changed since the operator started. On a retry of an exchange the
    // library already redeemed, a check that fails for good (a cycle, or a
    // refusal a repeat gets again) leaves that node enrolled there: the
    // error names it.
    let endpoint = OwnerEndpoint::new(redeem.origin, redeem.spki_pin)?;
    let checked = async {
        crate::enroll::refuse_changed_library_key(store, redeem.library_id, &redeem.library_key)
            .await?;
        crate::enroll::check_join_ancestry(store, &endpoint, &redeem.library_key).await
    };
    let ancestry = checked
        .await
        .map_err(|err| ancestry_error(err, redeem.enrolled_node_id))?;
    let (endpoint, enrolled) = post_redeem(redeem, keys, ConnectionType::Branch).await?;
    let node_id = enrolled.node_id.clone();
    // A box that does not open loses only the connections, never the join.
    let accounts = enrolled.accounts.as_deref().and_then(|sealed| {
        open_account_bundle(keys.box_secret(), &enrolled.library_id, &node_id, sealed)
            .map_err(|err| {
                tracing::warn!(
                    error = %err,
                    "the store connections the library sent did not open; joining without them"
                );
            })
            .ok()
    });
    let enrolled_node_id = enrolled.node_id.clone();
    let mut recorded = record_library_link(
        store,
        &NewLibraryLink {
            parent_library_id: enrolled.library_id,
            owner_origin: endpoint.origin().to_string(),
            remote_node_id: enrolled.node_id,
            spki_pin: redeem.spki_pin.map(str::to_string),
            library_key: redeem.library_key,
        },
        keys,
    )
    .await
    .map_err(|err| match err {
        // A database or disk hiccup: the library answers a repeat of this
        // exchange with the same node, so a retry can finish the join.
        bookclerk_library::LibraryError::Orm(_) | bookclerk_library::LibraryError::Io(_) => {
            JoinError::SaveFailed {
                node_id,
                reason: err.to_string(),
            }
        }
        // Anything else (an answer this install refuses to record, no
        // master key) fails the same way every time.
        _ => JoinError::Unsaved {
            node_id: Some(node_id),
            reason: err.to_string(),
        },
    })?;
    crate::enroll::record_ancestry(store, &mut recorded, &ancestry).await;
    tracing::info!(
        library_id = %recorded.parent_library_id,
        node_id = %recorded.remote_node_id,
        origin = %recorded.owner_origin,
        pinned = recorded.spki_pin.is_some(),
        "joined the library as a branch"
    );
    Ok(RedeemedBranch {
        link: recorded,
        node_id: enrolled_node_id,
        accounts,
    })
}

/// Sends the code, the verifier and the public keys to `POST
/// /api/node/v1/enroll/oauth` for `connection`, and checks the answer is
/// for the library the library reported and that connection type.
///
/// The code and verifier are registered for redaction first, so an answer
/// (or an error string from the library) that echoes either is redacted
/// wherever it is logged; the caller unregisters them once it is done.
///
/// # Errors
///
/// Returns [`JoinError`] when the library is unreachable or refuses. Once
/// the library has enrolled a node, a malformed answer, one its key did not
/// sign for this install's keys, or one for another library or connection
/// type, gives [`JoinError::Unsaved`] naming that node.
pub(crate) async fn post_redeem(
    redeem: &BranchRedeem<'_>,
    keys: &LibraryLinkKeys,
    connection: ConnectionType,
) -> Result<(OwnerEndpoint, OAuthEnrollAnswer), JoinError> {
    let endpoint = OwnerEndpoint::new(redeem.origin, redeem.spki_pin)?;
    bookclerk_config::register_temporary_secret(redeem.code);
    bookclerk_config::register_temporary_secret(redeem.verifier);
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let (sign_public_key, box_public_key) = (keys.sign_public_key(), keys.box_public_key());
    let body = Zeroizing::new(
        serde_json::to_vec(&OAuthEnrollRequest {
            code: redeem.code.to_string(),
            code_verifier: redeem.verifier.to_string(),
            redirect_uri: redeem.redirect_uri.to_string(),
            sign_pk: b64(&sign_public_key),
            box_pk: b64(&box_public_key),
            branch_name: redeem.branch_name.to_string(),
            software_version: redeem.software_version.to_string(),
            connection,
        })
        .map_err(|err| JoinError::Record(err.to_string()))?,
    );
    // A branch's answer may carry sealed store connections: the bundle's
    // JSON limit, base64url of the sealed box (4/3), and room for its tag.
    let extra = match connection {
        ConnectionType::Branch => MAX_ACCOUNT_BUNDLE_BYTES.saturating_mul(2),
        ConnectionType::SharedBranch => 0,
    };
    let (status, answer) = endpoint
        .post_json_within(ENROLL_OAUTH_PATH, &body, extra)
        .await?;
    drop(body);
    if status != 200 {
        return Err(http_error(status, &answer));
    }
    // From here the library has enrolled a node: a failure names it, so the
    // operator knows which node to have removed there.
    let enrolled: OAuthEnrollAnswer =
        serde_json::from_slice(&answer).map_err(|_| JoinError::Unsaved {
            node_id: serde_json::from_slice::<serde_json::Value>(&answer)
                .ok()
                .and_then(|value| value.get("node_id")?.as_str().map(str::to_string)),
            reason: "malformed enroll answer".into(),
        })?;
    crate::enroll::check_answer(
        &redeem.library_key,
        &EnrollAnswerContext {
            library_id: &enrolled.library_id,
            node_id: &enrolled.node_id,
            sign_public_key: &sign_public_key,
            box_public_key: &box_public_key,
            connection: enrolled.connection,
            bootstrap: enrolled.bootstrap.as_deref(),
            accounts: enrolled.accounts.as_deref(),
        },
        &enrolled.sig,
    )?;
    if enrolled.library_id != redeem.library_id {
        return Err(JoinError::Unsaved {
            node_id: Some(enrolled.node_id),
            reason: "the library answered for another library".into(),
        });
    }
    if enrolled.connection != connection {
        return Err(JoinError::Unsaved {
            reason: format!(
                "the library recorded this install as a {}, not a {}",
                enrolled.connection.as_str(),
                connection.as_str()
            ),
            node_id: Some(enrolled.node_id),
        });
    }
    Ok((endpoint, enrolled))
}

/// A runner that claims nothing (the leaving connection runs no job).
struct NoJobs;

impl HostJobRunner for NoJobs {
    async fn run(&self, _ctx: HostJobCtx) -> Result<String, HostJobError> {
        Err(HostJobError::new("leaving", "this connection runs no job"))
    }
}

/// Tells the library of `link` that this install is leaving: connects with
/// the link's keys (claiming nothing; `sampler` answers the connection's
/// first heartbeat), sends `node.leaving`, and waits for the answer for up
/// to `timeout`. Answers true when the library accepted it. Call it before
/// the keys are deleted.
///
/// A running client for the same link is superseded by this connection;
/// the library then revokes the node, so that client stops too.
pub async fn announce_leaving(
    link: LibraryLink,
    keys: LibraryLinkKeys,
    software_version: &str,
    sampler: Box<dyn HeartbeatSource>,
    timeout: Duration,
) -> bool {
    let library_id = link.parent_library_id.clone();
    let config = HostClientConfig {
        link,
        keys,
        software_version: software_version.to_string(),
        incarnation: uuid_like(),
        max_jobs: 0,
        claim_kinds: Vec::new(),
        // It claims nothing, so nothing waits for a deployments re-read.
        claims_after_refresh: false,
        timing: ClientTiming {
            request_timeout: timeout,
            ..ClientTiming::default()
        },
        share: None,
    };
    let Ok((client, handle)) = HostClient::new(config, NoJobs, sampler) else {
        return false;
    };
    let (stop, shutdown) = watch::channel(false);
    let running = bookclerk_config::task::spawn(client.run(shutdown));
    let accepted = matches!(
        tokio::time::timeout(timeout, handle.request(Body::NodeLeaving {})).await,
        Ok(Some(frame)) if matches!(frame.body, Body::Accepted {})
    );
    let _ = stop.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
    if accepted {
        tracing::info!(%library_id, "told the library this install is leaving");
    } else {
        tracing::warn!(%library_id, "the library did not answer node.leaving");
    }
    accepted
}

/// A fresh plain id for the leaving connection's incarnation.
fn uuid_like() -> String {
    let mut raw = [0u8; 16];
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        &mut raw,
    );
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A retry whose ancestry check now fails for good names the node the
    /// library enrolled on the attempt that could not be saved; a first
    /// attempt, or a failure a retry can fix, keeps its own error.
    #[test]
    fn a_retry_refused_by_its_ancestry_names_the_enrolled_node() {
        assert!(matches!(
            ancestry_error(JoinError::Cycle, Some("node-1")),
            JoinError::Unsaved { node_id: Some(ref id), .. } if id == "node-1"
        ));
        let forbidden = || JoinError::Http {
            status: 403,
            error: "info_unavailable".into(),
        };
        assert!(matches!(
            ancestry_error(forbidden(), Some("node-1")),
            JoinError::Unsaved { node_id: Some(ref id), .. } if id == "node-1"
        ));
        assert!(matches!(
            ancestry_error(JoinError::Cycle, None),
            JoinError::Cycle
        ));
        let busy = JoinError::Http {
            status: 503,
            error: "info_unavailable".into(),
        };
        assert!(matches!(
            ancestry_error(busy, Some("node-1")),
            JoinError::Http { status: 503, .. }
        ));
    }

    #[test]
    fn addresses_default_to_https() {
        assert_eq!(
            library_origin("Owner.Example:8443").unwrap(),
            "https://owner.example:8443"
        );
        assert_eq!(
            library_origin(" https://owner.example/ ").unwrap(),
            "https://owner.example"
        );
        assert_eq!(
            library_origin("http://127.0.0.1:8787").unwrap(),
            "http://127.0.0.1:8787"
        );
        for bad in ["", "ftp://x", "a b", "https://"] {
            assert!(library_origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_authorize_url_carries_the_challenge_not_the_verifier() {
        let library = InspectedLibrary {
            info: OwnerInfo {
                library_id: "c".into(),
                library_name: "owner.example".into(),
                origin: "https://owner.example".into(),
                transport: "acme".into(),
                enrollment: true,
                spki_fingerprint: None,
                library_key: bookclerk_node_proto::LibraryKey::of_seed(&[7; 32]),
                software_version: String::new(),
                ancestry: vec!["c".into()],
            },
            origin: "https://owner.example".into(),
            spki_pin: None,
        };
        let auth =
            authorize_branch(&library, "http://localhost:8787/join/callback", "den").unwrap();
        let url = url::Url::parse(&auth.authorize_url).unwrap();
        assert_eq!(url.path(), AUTHORIZE_PATH);
        let pairs: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs["client_id"], BRANCH_CLIENT_ID);
        assert_eq!(pairs["scope"], BRANCH_SCOPE);
        assert_eq!(pairs["state"], auth.state.as_str());
        assert_eq!(pairs["code_challenge"], pkce_challenge(&auth.verifier));
        assert!(!auth.authorize_url.contains(auth.verifier.as_str()));
        assert!(!format!("{auth:?}").contains(auth.verifier.as_str()));
        assert!(authorize_branch(&library, "http://192.168.1.2/join/callback", "den").is_err());
        assert!(authorize_branch(&library, "https://h.example/join/callback", "").is_err());
        assert!(!auth.authorize_url.contains(SHARED_BRANCH_OFFER_PARAM));
        let offered =
            authorize_join(&library, "http://localhost:8787/join/callback", "den", true).unwrap();
        let pairs: std::collections::BTreeMap<_, _> = url::Url::parse(&offered.authorize_url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(pairs[SHARED_BRANCH_OFFER_PARAM], "1");
    }
}
