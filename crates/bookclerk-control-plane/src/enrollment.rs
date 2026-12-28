//! Branch-node enrollment: single-use links, redeem, and revocation.
//!
//! A link enrolls one independent Bookclerk install (a *branch node*) into this
//! library. The secret travels in the URL fragment of
//! `https://<origin>/enroll#bcn1.<link_id>.<secret>.<library_key>`, which
//! proxies and access logs never see. It derives an Ed25519 key: the owner
//! keeps the public half, and the joining install signs its own node keys
//! with the private one, so the secret is never sent and nothing between
//! the two can put in its own keys. The library's own key
//! ([`super::LibraryIdentity`]) comes with the link for the install to pin.
//!
//! Who may mint (decision 5 of the H-4 design):
//!
//! - nobody, while the library's `core.branch_enrollment` switch is off;
//! - the operator, or an active Owner, for any active user;
//! - any other active user, for themselves only.
//!
//! Redeeming checks the signature, expiry, single use, revocation, the link
//! user's status, and the enrollment switch inside one canonical batch that
//! also inserts the `nodes` row (`kind = branch`, owned by the link's user),
//! the `node_credentials` row, and an idempotency receipt. Two redeems of one
//! link create at most one node on every backend.
//!
//! Owning a node does not make the node trusted: work still follows the
//! owner's role (see `docs/adr/control-plane.md`).

use crate::EntityKind;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::batch::{self, exec, int, query, request, text};
use super::documents::{
    import_if_absent, load_document, replace_document, ConfigActor, DocumentKey, ReplaceOutcome,
    StoredDocument, LIBRARY_SCOPE_ID, LIBRARY_SCOPE_TYPE,
};
use super::library_key::library_identity;
use super::node_queue::{notify_all_nodes, NodeMessage};
use super::{document, ConfigurationDocument};
use crate::entities::{bookclerk_receipts, node_credentials, node_enrollment_links};
use crate::error::{LibraryError, Result};
use crate::models::{UserRecord, UserRole, UserStatus};
use crate::store::LibraryStore;
use bookclerk_node_proto::{
    invite_public_key, is_link_id, parse_invite_token, verify_invite, InviteContext, InviteToken,
    LibraryKey,
};

pub use bookclerk_library::config_documents::documents::BRANCH_ENROLLMENT_NAMESPACE;

/// Schema version of [`BranchEnrollmentSettingsV1`].
pub const BRANCH_ENROLLMENT_SCHEMA_VERSION: i64 = 1;

/// Version tag that starts every enrollment token.
pub const ENROLLMENT_TOKEN_PREFIX: &str = bookclerk_node_proto::INVITE_TOKEN_PREFIX;

/// Default lifetime of a link.
pub const DEFAULT_LINK_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Longest lifetime a link may be minted with.
pub const MAX_LINK_TTL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// Shortest lifetime a link may be minted with.
pub const MIN_LINK_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Size of an Ed25519 or X25519 public key.
pub const NODE_PUBLIC_KEY_LEN: usize = 32;

/// Longest `label` stored on a link.
pub const MAX_LINK_LABEL_BYTES: usize = 64;

/// Longest `software_version` a redeem may report.
const MAX_SOFTWARE_VERSION_BYTES: usize = 64;

/// Random bytes in a link secret.
const SECRET_BYTES: usize = 32;

/// `bookclerk_receipts.operation_kind` of a redeem.
const REDEEM_KIND: &str = "enrollNode";

/// How long a redeem receipt answers a retry.
const REDEEM_RECEIPT_TTL_DAYS: i64 = 7;

/// Same refusal for every failed redeem, so a caller cannot tell an unknown
/// link from a used, expired, or revoked one.
fn redeem_refused() -> LibraryError {
    LibraryError::Forbidden("enrollment link is invalid, expired, revoked, or already used".into())
}

/// Refusal while the library's switch is off.
fn enrollment_disabled() -> LibraryError {
    LibraryError::Forbidden("branch enrollment is disabled for this library".into())
}

/// Fixed-width UTC timestamp, so stored times compare correctly as text.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Typed `core.branch_enrollment` document, schema version 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchEnrollmentSettingsV1 {
    /// When false, no link may be minted or redeemed.
    pub enabled: bool,
}

impl Default for BranchEnrollmentSettingsV1 {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// The branch-enrollment switch as stored, or its default when no document
/// was ever written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchEnrollmentSettings {
    /// Effective settings.
    pub body: BranchEnrollmentSettingsV1,
    /// Stored revision; `None` while the default applies.
    pub revision: Option<i64>,
}

/// Reads the library's branch-enrollment switch. A missing document means the
/// default: enabled.
///
/// # Errors
///
/// Returns an error when the read fails or the stored document has an
/// unsupported schema or an invalid body.
pub async fn load_branch_enrollment(store: &LibraryStore) -> Result<BranchEnrollmentSettings> {
    match load_document(store, &DocumentKey::library(BRANCH_ENROLLMENT_NAMESPACE)).await? {
        None => Ok(BranchEnrollmentSettings {
            body: BranchEnrollmentSettingsV1::default(),
            revision: None,
        }),
        Some(stored) => {
            let doc = parse_branch_enrollment(stored)?;
            Ok(BranchEnrollmentSettings {
                body: doc.body,
                revision: Some(doc.revision),
            })
        }
    }
}

/// Turns branch enrollment on or off for the library.
///
/// Only the operator or a verified Owner ([`verify_library_owner`]) may write
/// it. Retries a few times on a concurrent edit.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] for any other actor, and the write
/// error when the document cannot be stored.
pub async fn set_branch_enrollment_enabled(
    store: &LibraryStore,
    actor: &ConfigActor,
    enabled: bool,
) -> Result<ConfigurationDocument<BranchEnrollmentSettingsV1>> {
    if !matches!(
        actor,
        ConfigActor::Operator { .. } | ConfigActor::LibraryOwner(_)
    ) {
        return Err(LibraryError::Forbidden(
            "only the operator or an Owner may change branch enrollment".into(),
        ));
    }
    let key = DocumentKey::library(BRANCH_ENROLLMENT_NAMESPACE);
    let body = BranchEnrollmentSettingsV1 { enabled };
    let json = serde_json::to_string(&body)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    for attempt in 0..4 {
        let operation_id = format!(
            "branch-enrollment-{attempt}-{}",
            uuid::Uuid::new_v4().simple()
        );
        let Some(current) = load_document(store, &key).await? else {
            let stored = import_if_absent(
                store,
                actor,
                &key,
                BRANCH_ENROLLMENT_SCHEMA_VERSION,
                &json,
                &operation_id,
            )
            .await?;
            let doc = parse_branch_enrollment(stored)?;
            if doc.body == body {
                return Ok(doc);
            }
            // A concurrent writer created it first; replace on the next pass.
            continue;
        };
        let doc = parse_branch_enrollment(current)?;
        if doc.body == body {
            return Ok(doc);
        }
        match replace_document(
            store,
            actor,
            &key,
            BRANCH_ENROLLMENT_SCHEMA_VERSION,
            doc.revision,
            &json,
            &operation_id,
        )
        .await?
        {
            ReplaceOutcome::Applied(stored) => return parse_branch_enrollment(stored),
            ReplaceOutcome::Conflict { .. } | ReplaceOutcome::Replayed { .. } => {}
        }
    }
    Err(LibraryError::Conflict(
        "core.branch_enrollment kept changing; retry".into(),
    ))
}

/// Parses a stored `core.branch_enrollment` row, failing closed on an unknown
/// schema.
fn parse_branch_enrollment(
    stored: StoredDocument,
) -> Result<ConfigurationDocument<BranchEnrollmentSettingsV1>> {
    if stored.schema_version != BRANCH_ENROLLMENT_SCHEMA_VERSION {
        return Err(super::documents::unsupported(
            BRANCH_ENROLLMENT_NAMESPACE,
            stored.schema_version,
        ));
    }
    let body: BranchEnrollmentSettingsV1 = serde_json::from_str(&stored.document_json)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    Ok(document(stored, body))
}

pub use bookclerk_library::config_documents::documents::verify_library_owner;

/// Who is acting on enrollment links and node credentials.
///
/// A `User` is resolved from the database on every call: the role and
/// status the library reads, not what the caller claims, decide what it may
/// do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnrollmentActor {
    /// Control-plane operator (CLI or operator token).
    Operator {
        /// Stable audit id (`cli`, `operator`, …).
        id: String,
    },
    /// A signed-in portal user.
    User {
        /// Calling user.
        user_id: i64,
    },
}

/// What an [`EnrollmentActor`] resolved to.
enum Resolved {
    /// Operator, or an active Owner: acts on every link and node.
    Admin {
        /// Audit id.
        audit: String,
    },
    /// Any other active user: acts on their own links and nodes.
    SelfOnly {
        /// The user.
        user_id: i64,
    },
}

impl Resolved {
    /// Audit id recorded on a minted link.
    fn audit(&self) -> String {
        match self {
            Self::Admin { audit } => audit.clone(),
            Self::SelfOnly { user_id } => format!("user:{user_id}"),
        }
    }

    /// True when this actor may act for `user_id`.
    fn covers_user(&self, user_id: i64) -> bool {
        match self {
            Self::Admin { .. } => true,
            Self::SelfOnly { user_id: me } => *me == user_id,
        }
    }
}

/// Resolves `actor` against the stored user row; a disabled or unknown user
/// is refused.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when the user is unknown or
/// disabled, and the store error unchanged when the lookup itself fails, so
/// an outage is not reported as a denial.
async fn resolve(store: &LibraryStore, actor: &EnrollmentActor) -> Result<Resolved> {
    match actor {
        EnrollmentActor::Operator { id } => Ok(Resolved::Admin {
            audit: format!("operator:{id}"),
        }),
        EnrollmentActor::User { user_id } => {
            let user = active_user(store, *user_id)
                .await
                .map_err(|err| match err {
                    LibraryError::NotFound(_) | LibraryError::Invalid(_) => {
                        LibraryError::Forbidden(format!("user {user_id} is not an active user"))
                    }
                    other => other,
                })?;
            if user.role == UserRole::Owner {
                Ok(Resolved::Admin {
                    audit: format!("owner:{user_id}"),
                })
            } else {
                Ok(Resolved::SelfOnly { user_id: *user_id })
            }
        }
    }
}

/// The active user `user_id`.
async fn active_user(store: &LibraryStore, user_id: i64) -> Result<UserRecord> {
    let user = store
        .get_user(user_id)
        .await?
        .ok_or_else(|| LibraryError::not_found(EntityKind::User, user_id))?;
    if user.status != UserStatus::Active {
        return Err(LibraryError::Invalid(format!("user {user_id} is disabled")));
    }
    Ok(user)
}

/// A link's plaintext secret. Shown once at mint and never stored; `Debug`
/// does not print it.
#[derive(Clone, PartialEq, Eq)]
pub struct EnrollmentSecret(Zeroizing<String>);

impl EnrollmentSecret {
    /// Wraps a secret a host submitted.
    #[must_use]
    pub fn from_text(secret: String) -> Self {
        Self(Zeroizing::new(secret))
    }

    /// The secret text (base64url, no padding).
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for EnrollmentSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EnrollmentSecret(***)")
    }
}

/// One link as listings show it. The secret and its key are not included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnrollmentLink {
    /// Public link id.
    pub link_id: String,
    /// User the enrolled node will belong to.
    pub for_user_id: i64,
    /// Free-form label.
    pub label: String,
    /// Audit id of the minter.
    pub created_by: String,
    /// RFC 3339 mint time.
    pub created_at: String,
    /// RFC 3339 expiry.
    pub expires_at: String,
    /// RFC 3339 redeem time.
    pub redeemed_at: Option<String>,
    /// Node the redeem created.
    pub redeemed_node_id: Option<String>,
    /// RFC 3339 revoke time.
    pub revoked_at: Option<String>,
}

impl EnrollmentLink {
    /// `pending`, `redeemed`, `revoked`, or `expired` at `now`.
    #[must_use]
    pub fn state(&self, now: DateTime<Utc>) -> &'static str {
        if self.redeemed_at.is_some() {
            "redeemed"
        } else if self.revoked_at.is_some() {
            "revoked"
        } else if self.expires_at <= stamp(now) {
            "expired"
        } else {
            "pending"
        }
    }
}

impl From<node_enrollment_links::Model> for EnrollmentLink {
    fn from(row: node_enrollment_links::Model) -> Self {
        Self {
            link_id: row.link_id,
            for_user_id: row.for_user_id,
            label: row.label,
            created_by: row.created_by,
            created_at: row.created_at,
            expires_at: row.expires_at,
            redeemed_at: row.redeemed_at,
            redeemed_node_id: row.redeemed_node_id,
            revoked_at: row.revoked_at,
        }
    }
}

/// A freshly minted link and its secret, which is returned only here.
#[derive(Debug, Clone)]
pub struct MintedLink {
    /// Stored link.
    pub link: EnrollmentLink,
    /// Plaintext secret; put it in the URL fragment and drop it.
    pub secret: EnrollmentSecret,
    /// This library's public identity key, which the token carries.
    pub library_key: LibraryKey,
}

impl MintedLink {
    /// The `bcn1.<link_id>.<secret>.<library_key>[.<spki_pin>]` token.
    #[must_use]
    pub fn token(&self, spki_pin: Option<&str>) -> Zeroizing<String> {
        format_enrollment_token(
            &self.link.link_id,
            &self.secret,
            &self.library_key,
            spki_pin,
        )
    }

    /// `<origin>/enroll#<token>`: the secret stays in the fragment.
    #[must_use]
    pub fn url(&self, origin: &str, spki_pin: Option<&str>) -> Zeroizing<String> {
        let token = self.token(spki_pin);
        Zeroizing::new(format!(
            "{}/enroll#{}",
            origin.trim_end_matches('/'),
            token.as_str()
        ))
    }
}

/// Formats `bcn1.<link_id>.<secret>.<library_key>[.<spki_pin>]`.
#[must_use]
pub fn format_enrollment_token(
    link_id: &str,
    secret: &EnrollmentSecret,
    library_key: &LibraryKey,
    spki_pin: Option<&str>,
) -> Zeroizing<String> {
    InviteToken {
        link_id: link_id.to_string(),
        secret: secret.0.clone(),
        library_key: *library_key,
        spki_pin: spki_pin.filter(|pin| !pin.is_empty()).map(str::to_string),
    }
    .to_text()
}

/// A parsed enrollment token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentToken {
    /// Link id.
    pub link_id: String,
    /// Link secret.
    pub secret: EnrollmentSecret,
    /// The library's public identity key.
    pub library_key: LibraryKey,
    /// SPKI pin of the owner's self-signed certificate, when present.
    pub spki_pin: Option<String>,
}

/// Parses a token, or a whole link whose fragment is the token.
///
/// The secret is registered for redaction, so logs and diagnostics scrub
/// it in the process that parsed it.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] when the text is not a `bcn1` token.
pub fn parse_enrollment_token(raw: &str) -> Result<EnrollmentToken> {
    let token = parse_invite_token(raw)
        .ok_or_else(|| LibraryError::Invalid("not a bcn1 enrollment link".into()))?;
    let secret = token.secret.as_str();
    // A joining host learns the secret only here, so make it known to the
    // log and diagnostics scrubber before any caller can print it.
    bookclerk_config::register_temporary_secret(secret);
    Ok(EnrollmentToken {
        link_id: token.link_id,
        secret: EnrollmentSecret(token.secret),
        library_key: token.library_key,
        spki_pin: token.spki_pin,
    })
}

/// SQL predicate, and its binds after scope and namespace, that holds
/// while `core.branch_enrollment` is still the revision `seen` was read at.
fn switch_unchanged_predicate(
    seen: &BranchEnrollmentSettings,
) -> (&'static str, Vec<bookclerk_plugin_abi::DbValue>) {
    match seen.revision {
        None => (
            "NOT EXISTS (SELECT 1 FROM configuration_documents \
              WHERE scope_type = ? AND scope_id = ? AND namespace = ?)",
            Vec::new(),
        ),
        Some(revision) => (
            "EXISTS (SELECT 1 FROM configuration_documents \
              WHERE scope_type = ? AND scope_id = ? AND namespace = ? AND revision = ?)",
            vec![int(revision)],
        ),
    }
}

/// Columns of a new `node_enrollment_links` row.
pub(super) struct NewLink<'a> {
    /// Link id.
    pub(super) link_id: &'a str,
    /// Public key the link secret derives ([`invite_key_text`]).
    pub(super) invite_key: &'a str,
    /// User the link enrolls a host for.
    pub(super) for_user_id: i64,
    /// Operator-facing label.
    pub(super) label: &'a str,
    /// Audit id of the minting actor.
    pub(super) created_by: &'a str,
    /// RFC 3339 mint time.
    pub(super) created_at: &'a str,
    /// RFC 3339 expiry.
    pub(super) expires_at: &'a str,
    /// The link is for an Owner or Administrator, so making it was confirmed
    /// (`nodes.owner_confirmed`).
    pub(super) owner_confirmed: bool,
}

/// Inserts `row` only while `core.branch_enrollment` is still the enabled
/// revision `seen`, in one statement, so a disable that commits after the
/// switch was read mints nothing.
///
/// # Returns
///
/// `true` when the row was inserted, `false` when the switch changed.
///
/// # Errors
///
/// Returns the write error when the statement fails.
pub(super) async fn insert_link_while_switch_holds(
    store: &LibraryStore,
    seen: &BranchEnrollmentSettings,
    row: &NewLink<'_>,
) -> Result<bool> {
    let (switch_sql, mut switch_binds) = switch_unchanged_predicate(seen);
    let mut binds = vec![
        text(row.link_id),
        text(row.invite_key),
        int(row.for_user_id),
        text(row.label),
        text(row.created_by),
        text(row.created_at),
        text(row.expires_at),
        int(i64::from(row.owner_confirmed)),
        text(LIBRARY_SCOPE_TYPE),
        text(LIBRARY_SCOPE_ID),
        text(BRANCH_ENROLLMENT_NAMESPACE),
    ];
    binds.append(&mut switch_binds);
    let sql = format!(
        "INSERT INTO node_enrollment_links (
            link_id, invite_key, for_user_id, label, created_by, created_at, expires_at,
            owner_confirmed
         ) SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE {switch_sql}"
    );
    let operation_id = format!("enrollment.mint:{}", row.link_id);
    let reply =
        batch::execute_host_batch(store, request(&operation_id, vec![exec(&sql, binds)])).await?;
    Ok(batch::rows_affected(&reply, 0) == 1)
}

/// Mints a link that enrolls one branch node for `for_user_id`.
///
/// `ttl` defaults to 24 hours and must be 5 minutes to 7 days. The insert
/// is predicated on the enrollment switch revision read as enabled, so a
/// disable that commits while the link is minted wins.
///
/// A link for an Owner or Administrator enrolls a branch trusted with every
/// patron's work, so a caller that acts for a signed-in user must have
/// checked their second factor first. A link for a Member stays a Member's:
/// the branch it enrolls needs [`super::confirm_branch`] once they are
/// promoted.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when enrollment is disabled, the
/// actor is disabled, or a non-Owner mints for someone else;
/// [`LibraryError::NotFound`] / [`LibraryError::Invalid`] when the target
/// user is unknown or disabled or the ttl or label is out of range; and the
/// write error when the insert fails.
pub async fn mint_enrollment_link(
    store: &LibraryStore,
    actor: &EnrollmentActor,
    for_user_id: i64,
    label: &str,
    ttl: Option<std::time::Duration>,
) -> Result<MintedLink> {
    mint_enrollment_link_after(store, actor, for_user_id, label, ttl, MintCheck::Confirmed).await
}

/// What the caller of [`mint_enrollment_link_after`] checked before minting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MintCheck {
    /// The operator mints, or the minter just gave a second factor.
    Confirmed,
    /// The minter's role asked for no second factor when it was checked. The
    /// link never counts as confirmed, even if the role changed since.
    NotAsked,
}

/// [`mint_enrollment_link`], saying what was checked of the minter. A branch
/// that joins with a link made without a second factor is trusted only with
/// its owner's work until it is confirmed.
///
/// # Arguments
///
/// * `check` - What the caller checked; the rest is as for
///   [`mint_enrollment_link`].
///
/// # Errors
///
/// As [`mint_enrollment_link`].
pub async fn mint_enrollment_link_after(
    store: &LibraryStore,
    actor: &EnrollmentActor,
    for_user_id: i64,
    label: &str,
    ttl: Option<std::time::Duration>,
    check: MintCheck,
) -> Result<MintedLink> {
    let resolved = resolve(store, actor).await?;
    // Authorize before reading the target, so a member cannot probe user ids.
    if !resolved.covers_user(for_user_id) {
        return Err(LibraryError::Forbidden(
            "only the operator or an Owner may mint an enrollment link for another user".into(),
        ));
    }
    let enrollment = load_branch_enrollment(store).await?;
    if !enrollment.body.enabled {
        return Err(enrollment_disabled());
    }
    let ttl = ttl.unwrap_or(DEFAULT_LINK_TTL);
    if !(MIN_LINK_TTL..=MAX_LINK_TTL).contains(&ttl) {
        return Err(LibraryError::Invalid(
            "enrollment link ttl must be between 5 minutes and 7 days".into(),
        ));
    }
    let label = label.trim();
    if label.len() > MAX_LINK_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(LibraryError::Invalid(format!(
            "enrollment link label must be at most {MAX_LINK_LABEL_BYTES} bytes without control characters"
        )));
    }
    let for_user = active_user(store, for_user_id).await?;
    let library_key = library_identity(store).await?.key();

    let mut raw = Zeroizing::new([0u8; SECRET_BYTES]);
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        raw.as_mut(),
    );
    let secret = EnrollmentSecret(Zeroizing::new(base64_url(raw.as_ref())));
    // Known to the log and diagnostics scrubber before anything can print
    // the returned token or the enrollment URL that carries it.
    bookclerk_config::register_temporary_secret(secret.expose());
    let link_id = uuid::Uuid::new_v4().simple().to_string();
    let now = Utc::now();
    let ttl = Duration::from_std(ttl)
        .map_err(|_| LibraryError::Invalid("enrollment link ttl is out of range".into()))?;
    let row = NewLink {
        link_id: &link_id,
        invite_key: &invite_key_text(&secret),
        for_user_id,
        label,
        created_by: &resolved.audit(),
        created_at: &stamp(now),
        expires_at: &stamp(now + ttl),
        // The role is read again here, so it alone doesn't say that a
        // second factor was given: a Member may have been promoted since
        // the check asked them for none.
        owner_confirmed: check == MintCheck::Confirmed && for_user.role.is_privileged(),
    };
    if !insert_link_while_switch_holds(store, &enrollment, &row).await? {
        return Err(enrollment_disabled());
    }
    let link = load_link(store, &link_id)
        .await?
        .ok_or_else(|| LibraryError::not_found(EntityKind::EnrollmentLink, link_id))?;
    tracing::info!(
        link_id = %link.link_id,
        for_user_id,
        created_by = %link.created_by,
        expires_at = %link.expires_at,
        "minted branch enrollment link"
    );
    Ok(MintedLink {
        link,
        secret,
        library_key,
    })
}

/// The public key a link's secret derives, as `node_enrollment_links`
/// stores it.
fn invite_key_text(secret: &EnrollmentSecret) -> String {
    base64_url(&invite_public_key(secret.expose()))
}

/// base64url without padding.
pub(crate) fn base64_url(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// One stored link.
async fn load_link(store: &LibraryStore, link_id: &str) -> Result<Option<EnrollmentLink>> {
    Ok(
        node_enrollment_links::Entity::find_by_id(link_id.to_string())
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(EnrollmentLink::from),
    )
}

/// Links `actor` may see, newest first: every link for the operator or an
/// Owner, the caller's own links for anyone else.
///
/// # Errors
///
/// Returns an error when the actor is not an active user or the read fails.
pub async fn list_enrollment_links(
    store: &LibraryStore,
    actor: &EnrollmentActor,
) -> Result<Vec<EnrollmentLink>> {
    let resolved = resolve(store, actor).await?;
    let mut find = node_enrollment_links::Entity::find()
        .order_by_desc(node_enrollment_links::Column::CreatedAt)
        .order_by_asc(node_enrollment_links::Column::LinkId);
    if let Resolved::SelfOnly { user_id } = resolved {
        find = find.filter(node_enrollment_links::Column::ForUserId.eq(user_id));
    }
    Ok(find
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .into_iter()
        .map(EnrollmentLink::from)
        .collect())
}

/// Revokes an unredeemed link. Returns the link as stored afterwards.
///
/// # Errors
///
/// Returns [`LibraryError::NotFound`] when the link is unknown or not the
/// caller's (the two read the same), [`LibraryError::Conflict`] when it was
/// already redeemed, and the write error when the update fails.
pub async fn revoke_enrollment_link(
    store: &LibraryStore,
    actor: &EnrollmentActor,
    link_id: &str,
) -> Result<EnrollmentLink> {
    let resolved = resolve(store, actor).await?;
    let not_found = || LibraryError::not_found(EntityKind::EnrollmentLink, link_id);
    let link = load_link(store, link_id).await?.ok_or_else(not_found)?;
    if !resolved.covers_user(link.for_user_id) {
        return Err(not_found());
    }
    if link.redeemed_at.is_some() {
        return Err(LibraryError::Conflict(format!(
            "enrollment link {link_id} was already redeemed; revoke the node instead"
        )));
    }
    node_enrollment_links::Entity::update_many()
        .col_expr(
            node_enrollment_links::Column::RevokedAt,
            Expr::value(stamp(Utc::now())),
        )
        .filter(node_enrollment_links::Column::LinkId.eq(link_id))
        .filter(node_enrollment_links::Column::RevokedAt.is_null())
        .filter(node_enrollment_links::Column::RedeemedAt.is_null())
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let link = load_link(store, link_id).await?.ok_or_else(not_found)?;
    if link.redeemed_at.is_some() && link.revoked_at.is_none() {
        return Err(LibraryError::Conflict(format!(
            "enrollment link {link_id} was redeemed before it could be revoked"
        )));
    }
    tracing::info!(link_id, "revoked branch enrollment link");
    Ok(link)
}

/// Prefix of the `created_by` audit id of a link a sign-in created.
pub const AUTHORIZED_LINK_CREATED_BY: &str = "oauth:";

/// Lifetime of a link a sign-in created: it is redeemed in the same
/// request, so it only has to outlive a retry.
const AUTHORIZED_LINK_TTL: Duration = Duration::minutes(10);

/// The link a branch or shared branch sign-in redeems through: its id and secret are
/// derived from the authorization code and the PKCE verifier, so a retry of
/// the same exchange (same code, verifier and keys) finds the same link and
/// answers from its receipt, and a wrong verifier can never redeem it.
///
/// The secret also binds the node kind the code was approved for, so a link
/// recorded for one kind never redeems as the other, even when the first
/// redeem failed and left the link unredeemed.
///
/// The id is `hex(SHA-256("bookclerk-branch-link-v1\0" || code))[..32]`; the
/// secret is base64url `SHA-256("bookclerk-branch-secret-v1\0" || code ||
/// "\0" || verifier || "\0" || kind)`.
#[must_use]
pub fn authorized_enrollment_link(
    code: &str,
    verifier: &str,
    kind: super::NodeKind,
) -> (String, EnrollmentSecret) {
    let mut id = Sha256::new();
    id.update(b"bookclerk-branch-link-v1\0");
    id.update(code.as_bytes());
    let link_id = hex::encode(id.finalize())[..32].to_string();
    let mut secret = Sha256::new();
    secret.update(b"bookclerk-branch-secret-v1\0");
    secret.update(code.as_bytes());
    secret.update([0]);
    secret.update(verifier.as_bytes());
    secret.update([0]);
    secret.update(kind.as_str().as_bytes());
    let secret = Zeroizing::new(secret.finalize().to_vec());
    (
        link_id,
        EnrollmentSecret(Zeroizing::new(base64_url(secret.as_slice()))),
    )
}

/// Records the link an approved branch sign-in redeems through
/// ([`authorized_enrollment_link`]), for `for_user_id`, the user who signed
/// in and consented. Called only after the authorization code's client,
/// redirect and PKCE verifier were checked, before the code is consumed, so
/// a failed write leaves the code usable; the redeem itself is
/// [`redeem_enrollment_link`], the same canonical batch a minted link takes.
///
/// `bring_accounts` keeps the user's "Bring my store connections to this
/// branch" choice with the link, so a retried redeem of the same exchange
/// answers the same way ([`enrollment_link_brings_accounts`]): it gathers
/// the user's shareable accounts again, while the user is still active
/// and the branch is not revoked.
///
/// `owner_confirmed` is whether the user confirmed the sign-in with a
/// second factor as an Owner or Administrator; without it the branch runs
/// only its owner's work, whatever role they get later.
///
/// A second call for the same link id leaves the first row as it is.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] while branch enrollment is off or the
/// user is not active, [`LibraryError::Invalid`] for a malformed label, and
/// the write error.
pub async fn record_authorized_enrollment_link(
    store: &LibraryStore,
    link_id: &str,
    secret: &EnrollmentSecret,
    for_user_id: i64,
    label: &str,
    bring_accounts: bool,
    owner_confirmed: bool,
) -> Result<()> {
    if !is_link_id(link_id) {
        return Err(LibraryError::Invalid("malformed link id".into()));
    }
    if !load_branch_enrollment(store).await?.body.enabled {
        return Err(enrollment_disabled());
    }
    active_user(store, for_user_id)
        .await
        .map_err(|_| redeem_refused())?;
    let label = label.trim();
    if label.len() > MAX_LINK_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(LibraryError::Invalid(format!(
            "branch name must be at most {MAX_LINK_LABEL_BYTES} bytes without control characters"
        )));
    }
    let now = Utc::now();
    let model = node_enrollment_links::ActiveModel {
        link_id: Set(link_id.to_string()),
        invite_key: Set(invite_key_text(secret)),
        for_user_id: Set(for_user_id),
        label: Set(label.to_string()),
        created_by: Set(format!("{AUTHORIZED_LINK_CREATED_BY}user:{for_user_id}")),
        created_at: Set(stamp(now)),
        expires_at: Set(stamp(now + AUTHORIZED_LINK_TTL)),
        redeemed_at: Set(None),
        redeemed_node_id: Set(None),
        revoked_at: Set(None),
        bring_accounts: Set(i64::from(bring_accounts)),
        owner_confirmed: Set(i64::from(owner_confirmed)),
    };
    node_enrollment_links::Entity::insert(model)
        .on_conflict(
            sea_orm::sea_query::OnConflict::column(node_enrollment_links::Column::LinkId)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(())
}

/// Whether the user who approved the sign-in behind `link_id` chose to
/// bring their store connections to the branch ([`record_authorized_enrollment_link`]).
/// `false` for an unknown link and for every minted invite.
///
/// # Errors
///
/// Returns the read error.
pub async fn enrollment_link_brings_accounts(store: &LibraryStore, link_id: &str) -> Result<bool> {
    Ok(
        node_enrollment_links::Entity::find_by_id(link_id.to_string())
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_some_and(|link| link.bring_accounts != 0),
    )
}

/// A host announced it is leaving (`node.leaving`): revokes its credential
/// at once and drops its live status, so it stops counting as a node
/// without waiting for missed heartbeats, and tells every node so the
/// connection is closed wherever it is held. Answers false when the node
/// has no unrevoked credential; for one already revoked, the cleanup is
/// still finished, so a retried leave completes one that failed part way.
///
/// # Errors
///
/// Returns the write error.
pub async fn record_node_left(store: &LibraryStore, node_id: &str) -> Result<bool> {
    let updated = node_credentials::Entity::update_many()
        .col_expr(
            node_credentials::Column::RevokedAt,
            Expr::value(stamp(Utc::now())),
        )
        .filter(node_credentials::Column::NodeId.eq(node_id))
        .filter(node_credentials::Column::RevokedAt.is_null())
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let revoked_now = updated.rows_affected == 1;
    if !revoked_now {
        // Already revoked (a retried leave whose cleanup failed part way)
        // or never enrolled: only the first finishes the cleanup below.
        let known = node_credentials::Entity::find()
            .filter(node_credentials::Column::NodeId.eq(node_id))
            .count(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        if known == 0 {
            return Ok(false);
        }
    }
    // Each step below is idempotent, so a leave whose cleanup failed after
    // the revoke is finished by its retry. Titles it shared stop being
    // shared; their files stay here.
    super::branch_catalog::detach_branch_titles(store, node_id, super::DETACHED_LEFT).await?;
    // Its person's state stops travelling over it; what only it brought
    // here goes with it.
    store.forget_person_link(&format!("node:{node_id}")).await?;
    {
        use crate::entities::node_status;
        let probe = node_status::Entity::find().filter(node_status::Column::NodeId.eq(node_id));
        let delete =
            node_status::Entity::delete_many().filter(node_status::Column::NodeId.eq(node_id));
        store
            .exec_bumped(
                delete,
                super::LiveTopic::Nodes,
                super::Bump::IfAny(super::sea_probe(&probe)?),
            )
            .await?;
    }
    if revoked_now {
        let _ = store
            .insert_security_audit_event(&format!("node:{node_id}"), "node_left", None)
            .await;
        tracing::info!(node_id, "branch node left the library");
    }
    notify_all_nodes(
        store,
        NodeMessage::NodeRevoked {
            node_id: node_id.to_string(),
        },
    )
    .await;
    Ok(revoked_now)
}

/// How a redeem shows that it holds the link's secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedeemProof {
    /// An invite: the host's signature over its own keys with the key the
    /// secret derives ([`bookclerk_node_proto::sign_invite`]). The secret
    /// itself never reaches the library.
    Invite {
        /// The signature, base64url without padding.
        sig: String,
    },
    /// A sign-in: the library derived the secret itself from the code and
    /// the verifier ([`authorized_enrollment_link`]).
    SignIn {
        /// The derived secret.
        secret: EnrollmentSecret,
    },
}

/// What a host submits to redeem a link.
#[derive(Clone, PartialEq, Eq)]
pub struct RedeemRequest {
    /// Link id from the token.
    pub link_id: String,
    /// Proof of the link's secret.
    pub proof: RedeemProof,
    /// Ed25519 public signing key (32 bytes).
    pub sign_public_key: Vec<u8>,
    /// X25519 public box key (32 bytes).
    pub box_public_key: Vec<u8>,
    /// Bookclerk version of the host.
    pub software_version: String,
}

impl std::fmt::Debug for RedeemRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedeemRequest")
            .field("link_id", &self.link_id)
            .field("proof", &self.proof)
            .field("software_version", &self.software_version)
            .finish_non_exhaustive()
    }
}

/// Result of a successful redeem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnrolledNode {
    /// Library id.
    pub library_id: String,
    /// Node id minted for the host.
    pub node_id: String,
    /// User who owns the node.
    pub owner_user_id: i64,
    /// True when this answered a retry of an earlier successful redeem.
    pub replayed: bool,
}

/// Receipt payload of a redeem.
#[derive(Debug, Serialize, Deserialize)]
struct RedeemReceipt {
    /// Library id.
    library_id: String,
    /// Node id minted for the host.
    node_id: String,
    /// Owning user.
    owner_user_id: i64,
}

/// Rejects a signing or box key that is not a canonical prime-order
/// Curve25519 point of [`NODE_PUBLIC_KEY_LEN`] bytes.
fn validate_public_keys(sign_public_key: &[u8], box_public_key: &[u8]) -> Result<()> {
    bookclerk_node_proto::validate_sign_public_key(sign_public_key)
        .map_err(|err| LibraryError::Invalid(format!("sign_pk: {err}")))?;
    bookclerk_node_proto::validate_box_public_key(box_public_key)
        .map_err(|err| LibraryError::Invalid(format!("box_pk: {err}")))?;
    Ok(())
}

/// Checks what a redeem would refuse as malformed before anything is
/// written: its keys (canonical Curve25519 points) and `software_version`. A
/// sign-in's redeem runs this before it spends its code, so a malformed
/// request leaves the code for a corrected retry.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for malformed keys or a version that is
/// too long or holds control characters.
pub fn check_redeem_request(req: &RedeemRequest) -> Result<()> {
    validate_public_keys(&req.sign_public_key, &req.box_public_key)?;
    let software_version = req.software_version.trim();
    if software_version.len() > MAX_SOFTWARE_VERSION_BYTES
        || software_version.chars().any(char::is_control)
    {
        return Err(LibraryError::Invalid(
            "software_version must be at most 64 bytes without control characters".into(),
        ));
    }
    Ok(())
}

/// Redeems a link: one canonical batch marks it redeemed, inserts a host
/// `nodes` row owned by the link's user, inserts its `node_credentials`,
/// and records a receipt.
///
/// The batch's predicates re-check the link's key, expiry, single use,
/// revocation, the user's status, and that the enrollment switch is still
/// the revision read as enabled, so a concurrent disable or second redeem
/// fails closed. A retry with the same link, proof, and keys after a lost
/// reply returns the same node (`replayed`).
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for malformed keys,
/// [`LibraryError::Forbidden`] when enrollment is disabled or the link does
/// not redeem (one message for every reason), and the write error when the
/// batch fails.
pub async fn redeem_enrollment_link(
    store: &LibraryStore,
    req: &RedeemRequest,
) -> Result<EnrolledNode> {
    redeem_enrollment_link_as(store, req, super::NodeKind::Branch).await
}

/// [`redeem_enrollment_link`] for a node of `kind`: the same canonical
/// batch, recording `kind` on the `nodes` row.
///
/// A [`super::NodeKind::Shared`] node (a shared branch, which joined with a sign-in
/// an Owner approved as such) shares the library's database, so it gets no
/// `node_credentials` row: it never dials the node socket. The kind is part
/// of the request hash, so a retry of a branch redeem as a shared branch (or the
/// other way round) is refused as a spent link.
///
/// # Errors
///
/// As [`redeem_enrollment_link`].
pub async fn redeem_enrollment_link_as(
    store: &LibraryStore,
    req: &RedeemRequest,
    kind: super::NodeKind,
) -> Result<EnrolledNode> {
    check_redeem_request(req)?;
    let software_version = req.software_version.trim();
    if !is_link_id(&req.link_id) {
        return Err(redeem_refused());
    }
    let invite_key = proven_invite_key(store, req).await?;
    let operation_id = format!("{REDEEM_KIND}:{}", req.link_id);
    let request_hash = redeem_hash(req, &invite_key, kind);
    if let Some(done) = redeem_replay(store, &operation_id, &request_hash).await? {
        return Ok(done);
    }
    let enrollment = load_branch_enrollment(store).await?;
    if !enrollment.body.enabled {
        return Err(enrollment_disabled());
    }
    let library_id = super::load_library_row(store)
        .await?
        .ok_or_else(|| LibraryError::Unavailable("library identity is not initialized".into()))?
        .library_id;
    // The link's user decides the owner; read it for the receipt. The batch
    // re-checks everything this read implies.
    let Some(link) = load_link(store, &req.link_id).await? else {
        return Err(redeem_refused());
    };
    let node_id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now();
    let now_text = stamp(now);
    let receipt = serde_json::to_string(&RedeemReceipt {
        library_id: library_id.clone(),
        node_id: node_id.clone(),
        owner_user_id: link.for_user_id,
    })
    .map_err(|err| LibraryError::Other(anyhow::anyhow!("redeem receipt encode: {err}")))?;
    let (switch_sql, mut switch_binds) = switch_unchanged_predicate(&enrollment);
    let mut claim_binds = vec![
        text(&now_text),
        text(&node_id),
        text(&req.link_id),
        text(&invite_key),
        text(&now_text),
        int(link.for_user_id),
        text(LIBRARY_SCOPE_TYPE),
        text(LIBRARY_SCOPE_ID),
        text(BRANCH_ENROLLMENT_NAMESPACE),
    ];
    claim_binds.append(&mut switch_binds);
    let claim_sql = format!(
        "UPDATE node_enrollment_links SET redeemed_at = ?, redeemed_node_id = ?
          WHERE link_id = ? AND invite_key = ?
            AND redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > ?
            AND for_user_id = ?
            AND for_user_id IN (SELECT id FROM users WHERE status = 'active')
            AND {switch_sql}"
    );
    let expires = stamp(now + Duration::days(REDEEM_RECEIPT_TTL_DAYS));
    let reply = batch::execute_host_batch(
        store,
        request(
            &operation_id,
            vec![
                exec(&claim_sql, claim_binds),
                exec(
                    "INSERT INTO nodes (
                        node_id, library_id, created_at, incarnation, heartbeat_at,
                        software_version, schema_state, compatible, target, labels_json,
                        kind, owner_user_id, owner_confirmed
                     ) SELECT ?, ?, ?, '', ?, ?, '', 0, '', '[]', ?, for_user_id,
                              owner_confirmed
                         FROM node_enrollment_links
                        WHERE link_id = ? AND redeemed_node_id = ?",
                    vec![
                        text(&node_id),
                        text(&library_id),
                        text(&now_text),
                        text(&now_text),
                        text(software_version),
                        text(kind.as_str()),
                        text(&req.link_id),
                        text(&node_id),
                    ],
                ),
                exec(
                    "INSERT INTO node_credentials (
                        node_id, sign_public_key, box_public_key, link_id, enrolled_at
                     ) SELECT ?, ?, ?, link_id, ?
                         FROM node_enrollment_links
                        WHERE link_id = ? AND redeemed_node_id = ? AND ? = 'branch'",
                    vec![
                        text(&node_id),
                        bookclerk_plugin_abi::DbValue::Bytes(req.sign_public_key.clone()),
                        bookclerk_plugin_abi::DbValue::Bytes(req.box_public_key.clone()),
                        text(&now_text),
                        text(&req.link_id),
                        text(&node_id),
                        text(kind.as_str()),
                    ],
                ),
                exec(
                    "INSERT INTO bookclerk_receipts (
                        operation_id, operation_kind, request_hash, status, payload,
                        created_at, expires_at, consume_key
                     ) SELECT ?, ?, ?, 'ok', ?, ?, ?, NULL
                         FROM node_enrollment_links
                        WHERE link_id = ? AND redeemed_node_id = ?",
                    vec![
                        text(&operation_id),
                        text(REDEEM_KIND),
                        text(&request_hash),
                        text(&receipt),
                        text(&now_text),
                        text(&expires),
                        text(&req.link_id),
                        text(&node_id),
                    ],
                ),
                query(
                    "SELECT redeemed_node_id FROM node_enrollment_links WHERE link_id = ?",
                    vec![text(&req.link_id)],
                    1,
                ),
            ],
        ),
    )
    .await?;
    if batch::rows_affected(&reply, 0) == 1 {
        tracing::info!(
            link_id = %req.link_id,
            node_id = %node_id,
            owner_user_id = link.for_user_id,
            kind = kind.as_str(),
            "node enrolled"
        );
        return Ok(EnrolledNode {
            library_id,
            node_id,
            owner_user_id: link.for_user_id,
            replayed: false,
        });
    }
    // A concurrent identical retry may have committed in between.
    if let Some(done) = redeem_replay(store, &operation_id, &request_hash).await? {
        return Ok(done);
    }
    tracing::warn!(link_id = %req.link_id, "branch enrollment redeem refused");
    Err(redeem_refused())
}

/// The stored text of the invite key `req` proves it holds: checked against
/// the link's for an invite, and derived for a sign-in (the redeem batch
/// then matches it against the link's).
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when an invite's link is unknown or
/// its signature does not verify, and the read error.
async fn proven_invite_key(store: &LibraryStore, req: &RedeemRequest) -> Result<String> {
    let sig = match &req.proof {
        RedeemProof::SignIn { secret } => return Ok(invite_key_text(secret)),
        RedeemProof::Invite { sig } => sig,
    };
    let Some(link) = node_enrollment_links::Entity::find_by_id(req.link_id.clone())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Err(redeem_refused());
    };
    let public_key = decode_invite_key(&link.invite_key).ok_or_else(redeem_refused)?;
    let library_key = library_identity(store).await?.key();
    let ctx = InviteContext {
        library_key: &library_key,
        link_id: &req.link_id,
        sign_public_key: &req.sign_public_key,
        box_public_key: &req.box_public_key,
        software_version: &req.software_version,
    };
    if let Err(err) = verify_invite(&public_key, &ctx, sig) {
        tracing::warn!(link_id = %req.link_id, error = %err, "branch enrollment redeem refused");
        return Err(redeem_refused());
    }
    Ok(link.invite_key)
}

/// Reads a stored invite key back ([`invite_key_text`]).
fn decode_invite_key(raw: &str) -> Option<[u8; 32]> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .ok()?
        .try_into()
        .ok()
}

/// Request hash of a redeem: the link, its invite key, both node keys, and
/// (for anything but a branch node) the node kind.
fn redeem_hash(req: &RedeemRequest, invite_key: &str, kind: super::NodeKind) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"bookclerk-enroll-node-v1\0");
    hasher.update(req.link_id.as_bytes());
    hasher.update([0]);
    hasher.update(invite_key.as_bytes());
    hasher.update([0]);
    hasher.update(&req.sign_public_key);
    hasher.update(&req.box_public_key);
    if kind != super::NodeKind::Branch {
        hasher.update([0]);
        hasher.update(kind.as_str().as_bytes());
    }
    hex::encode(hasher.finalize())
}

/// The earlier result of an identical redeem, if one committed.
async fn redeem_replay(
    store: &LibraryStore,
    operation_id: &str,
    request_hash: &str,
) -> Result<Option<EnrolledNode>> {
    let Some(row) = bookclerk_receipts::Entity::find_by_id(operation_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    if row.operation_kind != REDEEM_KIND || row.request_hash != request_hash || row.status != "ok" {
        // Same link, different proof or keys: the link is spent.
        return Err(redeem_refused());
    }
    let receipt: RedeemReceipt = serde_json::from_str(row.payload.as_deref().unwrap_or(""))
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("invalid redeem receipt: {err}")))?;
    Ok(Some(EnrolledNode {
        library_id: receipt.library_id,
        node_id: receipt.node_id,
        owner_user_id: receipt.owner_user_id,
        replayed: true,
    }))
}

/// A branch node's stored credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeCredential {
    /// Branch node.
    pub node_id: String,
    /// Ed25519 public signing key.
    pub sign_public_key: Vec<u8>,
    /// X25519 public box key.
    pub box_public_key: Vec<u8>,
    /// Link that enrolled it.
    pub link_id: String,
    /// RFC 3339 enrollment time.
    pub enrolled_at: String,
    /// RFC 3339 revoke time.
    pub revoked_at: Option<String>,
    /// RFC 3339 time of the last authenticated connection.
    pub last_connected_at: Option<String>,
}

impl From<node_credentials::Model> for NodeCredential {
    fn from(row: node_credentials::Model) -> Self {
        Self {
            node_id: row.node_id,
            sign_public_key: row.sign_public_key,
            box_public_key: row.box_public_key,
            link_id: row.link_id,
            enrolled_at: row.enrolled_at,
            revoked_at: row.revoked_at,
            last_connected_at: row.last_connected_at,
        }
    }
}

/// Reads a branch node's credential.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn load_node_credential(
    store: &LibraryStore,
    node_id: &str,
) -> Result<Option<NodeCredential>> {
    Ok(node_credentials::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .map(NodeCredential::from))
}

/// Stamps `last_connected_at` after a branch node authenticates. Returns
/// false (and stamps nothing) when the credential is missing or revoked,
/// so a revoke that lands mid-handshake still refuses the connection.
///
/// # Errors
///
/// Returns an error when the update fails.
pub async fn record_node_connected(store: &LibraryStore, node_id: &str) -> Result<bool> {
    let updated = node_credentials::Entity::update_many()
        .col_expr(
            node_credentials::Column::LastConnectedAt,
            Expr::value(stamp(Utc::now())),
        )
        .filter(node_credentials::Column::NodeId.eq(node_id))
        .filter(node_credentials::Column::RevokedAt.is_null())
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(updated.rows_affected == 1)
}

/// Revokes a branch node's credential and tells every node, so the node
/// holding that host's connection can close it.
///
/// The operator and an Owner may revoke any branch node; any other active
/// user may revoke the nodes they own. Revoking twice keeps the first time.
///
/// # Errors
///
/// Returns [`LibraryError::NotFound`] when the node is unknown or not the
/// caller's (the two read the same), [`LibraryError::Invalid`] when the
/// node has no host credential (a shared node), and the write error when
/// the update fails.
pub async fn revoke_node_credential(
    store: &LibraryStore,
    actor: &EnrollmentActor,
    node_id: &str,
) -> Result<NodeCredential> {
    let resolved = resolve(store, actor).await?;
    let not_found = || LibraryError::not_found(EntityKind::Node, node_id);
    let node = match super::load_node(store, node_id).await {
        Ok(node) => node,
        Err(LibraryError::NotFound(_)) => return Err(not_found()),
        Err(err) => return Err(err),
    };
    let owned = node
        .owner_user_id
        .is_some_and(|owner| resolved.covers_user(owner));
    if !matches!(resolved, Resolved::Admin { .. }) && !owned {
        return Err(not_found());
    }
    if load_node_credential(store, node_id).await?.is_none() {
        return Err(LibraryError::Invalid(format!(
            "node {node_id} has no host credential to revoke"
        )));
    }
    node_credentials::Entity::update_many()
        .col_expr(
            node_credentials::Column::RevokedAt,
            Expr::value(stamp(Utc::now())),
        )
        .filter(node_credentials::Column::NodeId.eq(node_id))
        .filter(node_credentials::Column::RevokedAt.is_null())
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let credential = load_node_credential(store, node_id)
        .await?
        .ok_or_else(not_found)?;
    // A revoked branch is one that left: it holds nothing here any more.
    super::branch_catalog::detach_branch_titles(store, node_id, super::DETACHED_LEFT).await?;
    // Its person's state stops travelling over it; what only it brought
    // here goes with it.
    store.forget_person_link(&format!("node:{node_id}")).await?;
    tracing::info!(node_id, "revoked branch node credential");
    notify_all_nodes(
        store,
        NodeMessage::NodeRevoked {
            node_id: node_id.to_string(),
        },
    )
    .await;
    Ok(credential)
}
