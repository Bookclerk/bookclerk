//! Joining a library with an enrollment link (H-4 design, section 2).

use base64::Engine as _;
use bookclerk_control_plane::{
    join_cycle, join_overflows_ancestry, load_library_link, parse_enrollment_token,
    record_library_link, set_library_link_ancestry, LibraryLink, LibraryLinkKeys, NewLibraryLink,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{
    sign_invite, ConnectionType, EnrollAnswerContext, InviteContext, InviteEnrollAnswer,
    InviteEnrollRequest, LibraryKey,
};
use zeroize::Zeroizing;

use crate::endpoint::{DialError, OwnerEndpoint, ENROLL_PATH};

/// Why joining failed.
#[derive(Debug, thiserror::Error)]
pub enum JoinError {
    /// The text is not a whole `https://<owner>/enroll#bcn1...` link.
    #[error("not an enrollment link: {0}")]
    Link(String),
    /// The owner could not be reached under the transport policy.
    #[error(transparent)]
    Dial(#[from] DialError),
    /// The owner refused the link (spent, expired, revoked, or unknown), or
    /// the sign-in's code.
    #[error("the owner refused the enrollment")]
    Refused,
    /// The library names another origin as its own; join at that one.
    #[error("this library's address is {origin}; join with that address")]
    OriginMismatch {
        /// The origin the library names.
        origin: String,
    },
    /// The owner answered with another status.
    #[error("enrollment failed with HTTP {status}: {error}")]
    Http {
        /// HTTP status.
        status: u16,
        /// The answer's `error` code.
        error: String,
    },
    /// The enroll request could not be built, or the library's `info`
    /// (its ancestry) could not be read.
    #[error("enrollment could not be recorded: {0}")]
    Record(String),
    /// The library answers with another identity key than the one the
    /// invite names, or than the one this install knows it by. Nothing was
    /// sent yet.
    #[error(
        "the library answers with another key ({found}) than the one known for it ({known}); \
         something between here and the library may be answering for it"
    )]
    LibraryKeyChanged {
        /// The key the invite or the earlier join named.
        known: Box<LibraryKey>,
        /// The key the library's `info` names now.
        found: Box<LibraryKey>,
    },
    /// The library is this one, or one of its own branches (its ancestry
    /// names this library): joining it would make a cycle.
    #[error("that library is this library or one of its branches; joining it would make a loop")]
    Cycle,
    /// Joining the library would give this one more ancestors than an
    /// ancestry can name, so a later join under it could not be checked
    /// for a loop.
    #[error("that library sits too deep in its tree of libraries to join under")]
    AncestryTooDeep,
    /// The library accepted the join (an invite link or a sign-in code),
    /// but its answer did not parse or the local write failed. The one-use
    /// credential is spent and the node keys are gone, so this install
    /// cannot use the node the library minted: its owner removes that node
    /// (named when the answer said which) and this install joins again.
    #[error(
        "the library enrolled this host{} but it could not be saved here ({reason}); \
         ask the library's owner to remove that node, then join again",
        node_id.as_deref().map(|id| format!(" as node {id}")).unwrap_or_default()
    )]
    Unsaved {
        /// The node id the owner minted, when its answer named one.
        node_id: Option<String>,
        /// What failed.
        reason: String,
    },
    /// A sign-in's code was redeemed and the library enrolled this host,
    /// but the local write failed. The library answers a repeat of the
    /// same exchange (code, verifier, keys) with the same node, so a retry
    /// with the sign-in still pending can finish the join.
    #[error(
        "the library enrolled this host as node {node_id} but it could not be saved here ({reason})"
    )]
    SaveFailed {
        /// The node id the library minted.
        node_id: String,
        /// What failed.
        reason: String,
    },
}

impl JoinError {
    /// True for a sign-in redeem failure that a repeat of the same exchange
    /// (code, verifier, keys) can fix: the library unreachable (its answer
    /// may have been lost after it enrolled the node, which a repeat gets
    /// again), busy, or the local write failed.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            // A bad address, an insecure transport, or a certificate that
            // does not match fails the same way on every try.
            Self::Dial(DialError::Insecure(_) | DialError::Invalid(_) | DialError::Tls(_)) => false,
            Self::Dial(DialError::Refused(status)) | Self::Http { status, .. } => {
                *status >= 500 || *status == 429
            }
            Self::Dial(_) | Self::SaveFailed { .. } => true,
            _ => false,
        }
    }
}

/// Largest `info` answer read.
const MAX_INFO_BYTES: usize = 64 * 1024;

/// Reads the library's `info` over `endpoint` and refuses a library that
/// names another identity key than `library_key`, or whose ancestry names
/// this install's own library id (A ← B ← A). Answers its ancestry, to
/// record on the link.
///
/// # Errors
///
/// Returns [`JoinError::LibraryKeyChanged`] for another key,
/// [`JoinError::Cycle`] for a cycle, and [`JoinError`] when the
/// library cannot be read (fail closed: no join without the check).
pub async fn check_join_ancestry(
    store: &LibraryStore,
    endpoint: &OwnerEndpoint,
    library_key: &LibraryKey,
) -> Result<Vec<String>, JoinError> {
    let (status, body) = endpoint
        .get_json(bookclerk_node_proto::INFO_PATH, MAX_INFO_BYTES)
        .await?;
    if status != 200 {
        return Err(JoinError::Http {
            status,
            error: "info_unavailable".into(),
        });
    }
    let info: bookclerk_node_proto::OwnerInfo = serde_json::from_slice(&body)
        .map_err(|_| JoinError::Record("malformed library info".into()))?;
    same_library_key(library_key, &info.library_key)?;
    refuse_cycle(store, &info.ancestry).await?;
    Ok(info.ancestry)
}

/// Refuses `found` unless it is the key `known`.
fn same_library_key(known: &LibraryKey, found: &LibraryKey) -> Result<(), JoinError> {
    if known == found {
        return Ok(());
    }
    tracing::warn!(%known, %found, "the library answers with another key than the one known for it");
    Err(JoinError::LibraryKeyChanged {
        known: Box::new(*known),
        found: Box::new(*found),
    })
}

/// Refuses a sign-in join of library `library_id` when this install joined
/// it before and knows it by another key than `found`. Only an invite, which
/// names the library's key itself, may replace the key of a known library.
///
/// # Errors
///
/// Returns [`JoinError::LibraryKeyChanged`], or [`JoinError::Record`] when
/// the links cannot be read.
pub async fn refuse_changed_library_key(
    store: &LibraryStore,
    library_id: &str,
    found: &LibraryKey,
) -> Result<(), JoinError> {
    let link = load_library_link(store, library_id)
        .await
        .map_err(|err| JoinError::Record(err.to_string()))?;
    match link.and_then(|link| link.library_key) {
        Some(known) => same_library_key(&known, found),
        None => Ok(()),
    }
}

/// Refuses `ancestry` when it names this install's own library id, is
/// malformed, or would take this library's ancestry past what one can name
/// ([`join_overflows_ancestry`]).
///
/// # Errors
///
/// Returns [`JoinError::Cycle`], [`JoinError::AncestryTooDeep`] or
/// [`JoinError::Record`].
pub async fn refuse_cycle(store: &LibraryStore, ancestry: &[String]) -> Result<(), JoinError> {
    refuse_loop(store, ancestry).await?;
    match join_overflows_ancestry(store, ancestry).await {
        Ok(false) => Ok(()),
        Ok(true) => {
            tracing::warn!(
                depth = ancestry.len(),
                "refused to join a library too deep to check for a loop"
            );
            Err(JoinError::AncestryTooDeep)
        }
        Err(err) => Err(JoinError::Record(err.to_string())),
    }
}

/// Refuses `ancestry` when it names this install's own library id or is
/// malformed, without the depth check of [`refuse_cycle`].
///
/// For the join steps that come before the operator's choice between a
/// branch and a shared branch, and for a shared branch join: a shared
/// branch shares its library's database and ancestry, so it adds no depth
/// to the tree, and a branch join is checked in full when its code is
/// redeemed ([`crate::redeem_branch_code`]).
///
/// # Errors
///
/// Returns [`JoinError::Cycle`] or [`JoinError::Record`].
pub async fn refuse_loop(store: &LibraryStore, ancestry: &[String]) -> Result<(), JoinError> {
    if !bookclerk_node_proto::is_ancestry(ancestry) {
        return Err(JoinError::Record("malformed library ancestry".into()));
    }
    match join_cycle(store, ancestry).await {
        Ok(None) => Ok(()),
        Ok(Some(own)) => {
            tracing::warn!(library_id = %own, "refused to join a library whose ancestry names this one");
            Err(JoinError::Cycle)
        }
        Err(err) => Err(JoinError::Record(err.to_string())),
    }
}

/// Records the owner's ancestry on `link`, just joined, and on the value
/// returned. A failure is logged; the next catalog session records it
/// again.
pub(crate) async fn record_ancestry(
    store: &LibraryStore,
    link: &mut LibraryLink,
    ancestry: &[String],
) {
    match set_library_link_ancestry(store, &link.parent_library_id, ancestry).await {
        Ok(true) => link.ancestry = ancestry.to_vec(),
        Ok(false) => {}
        Err(err) => tracing::warn!(
            library_id = %link.parent_library_id,
            error = %err,
            "could not record the library's ancestry"
        ),
    }
}

/// Checks that the library `library_key` names signed an enroll answer, for
/// the keys this install sent.
///
/// # Errors
///
/// Returns [`JoinError::Unsaved`] naming the node of the answer: the real
/// library may have enrolled one, with these keys or with someone else's.
pub(crate) fn check_answer(
    library_key: &LibraryKey,
    answer: &EnrollAnswerContext<'_>,
    sig: &str,
) -> Result<(), JoinError> {
    library_key
        .verify_enroll_answer(answer, sig)
        .map_err(|err| {
            tracing::error!(
                %library_key,
                error = %err,
                "the enroll answer is not signed with the library's key for this host's keys"
            );
            JoinError::Unsaved {
                node_id: Some(answer.node_id.to_string()),
                reason:
                    "its answer is not signed with the library's key; something between here and \
                     the library may have changed it"
                        .into(),
            }
        })
}

/// Enrolls this install into the library named by `link`.
///
/// Generates fresh node keys, signs them with the key the link's secret
/// derives and redeems the link at the owner (under the transport policy and
/// the link's SPKI pin). The secret itself is never sent or logged. The
/// owner's answer must be signed with the library key the link names and
/// cover those same node keys; then the keys are sealed into this install's
/// `encrypted_secrets` and the `library_links` row is recorded.
///
/// `link` is the whole link as minted (`https://owner/enroll#bcn1...`):
/// the origin it names is the one this host dials and signs from then on.
///
/// # Errors
///
/// Returns [`JoinError`] when the link is malformed, the owner is
/// unreachable or refuses, its answer is not signed by the library the link
/// names ([`JoinError::Unsaved`]), or the local write fails.
pub async fn join_library(
    store: &LibraryStore,
    link: &str,
    software_version: &str,
) -> Result<LibraryLink, JoinError> {
    let link = link.trim();
    let token = parse_enrollment_token(link).map_err(|err| JoinError::Link(err.to_string()))?;
    let origin = link.rsplit_once('#').map(|(url, _)| url).ok_or_else(|| {
        JoinError::Link("the whole link, with the owner origin, is needed".into())
    })?;
    let endpoint = OwnerEndpoint::new(origin, token.spki_pin.as_deref())?;
    // Before the link is spent: never join this library or one below it.
    let ancestry = check_join_ancestry(store, &endpoint, &token.library_key).await?;
    let keys = LibraryLinkKeys::generate();
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let (sign_public_key, box_public_key) = (keys.sign_public_key(), keys.box_public_key());
    let sig = sign_invite(
        token.secret.expose(),
        &InviteContext {
            library_key: &token.library_key,
            link_id: &token.link_id,
            sign_public_key: &sign_public_key,
            box_public_key: &box_public_key,
            software_version,
        },
    );
    let body = Zeroizing::new(
        serde_json::to_vec(&InviteEnrollRequest {
            link_id: token.link_id.clone(),
            sig,
            sign_pk: b64(&sign_public_key),
            box_pk: b64(&box_public_key),
            software_version: software_version.to_string(),
        })
        .map_err(|err| JoinError::Record(err.to_string()))?,
    );
    let (status, answer) = endpoint.post_json(ENROLL_PATH, &body).await?;
    drop(body);
    if status != 200 {
        let error = serde_json::from_slice::<serde_json::Value>(&answer)
            .ok()
            .and_then(|value| value.get("error")?.as_str().map(str::to_string))
            .unwrap_or_default();
        if status == 403 && error == "enrollment_refused" {
            return Err(JoinError::Refused);
        }
        return Err(JoinError::Http { status, error });
    }
    let enrolled: InviteEnrollAnswer =
        serde_json::from_slice(&answer).map_err(|_| JoinError::Unsaved {
            node_id: serde_json::from_slice::<serde_json::Value>(&answer)
                .ok()
                .and_then(|value| value.get("node_id")?.as_str().map(str::to_string)),
            reason: "malformed enroll answer".into(),
        })?;
    check_answer(
        &token.library_key,
        &EnrollAnswerContext {
            library_id: &enrolled.library_id,
            node_id: &enrolled.node_id,
            sign_public_key: &sign_public_key,
            box_public_key: &box_public_key,
            connection: ConnectionType::Branch,
            bootstrap: None,
            accounts: None,
        },
        &enrolled.sig,
    )?;
    let node_id = enrolled.node_id.clone();
    let mut recorded = record_library_link(
        store,
        &NewLibraryLink {
            parent_library_id: enrolled.library_id,
            owner_origin: endpoint.origin().to_string(),
            remote_node_id: enrolled.node_id,
            spki_pin: token.spki_pin.clone(),
            library_key: token.library_key,
        },
        &keys,
    )
    .await
    .map_err(|err| JoinError::Unsaved {
        node_id: Some(node_id),
        reason: err.to_string(),
    })?;
    record_ancestry(store, &mut recorded, &ancestry).await;
    tracing::info!(
        library_id = %recorded.parent_library_id,
        node_id = %recorded.remote_node_id,
        origin = %recorded.owner_origin,
        pinned = recorded.spki_pin.is_some(),
        "enrolled into the library"
    );
    Ok(recorded)
}
