//! On a branch: patron links, each patron's own link to their account on a
//! library this branch joined (`docs/adr/person-state.md`).
//!
//! A branch's link to a library binds one person: the Owner who ran the
//! join (`LibraryLink::person_user_id`). Any other patron of the branch
//! links themselves: they sign in on the library with the scope
//! [`bookclerk_node_proto::PERSON_SYNC_SCOPE`], and the branch keeps the
//! token it gets. [`record_patron_link`] seals that token with this
//! install's DEK into one `encrypted_secrets` row (`kind = patron_card`,
//! `provider` = the library id, `account_type = user`, `account_id` = the
//! local user id) and writes the `patron_links` row. The patron's own
//! state then goes over the person link [`patron_person_link`].
//!
//! A patron link exists only beside an active link of the branch to the
//! same library: [`record_patron_link`] refuses one otherwise, and the
//! branch signs its patron links out when it leaves.
//!
//! The token never leaves this module in plain form except as a
//! [`LibraryCard`], a zeroizing buffer whose `Debug` output is redacted.

use chrono::{SecondsFormat, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use serde::Serialize;

use crate::control_plane::{batch, bump, load_library_link, Bump, LibraryCard, LiveTopic};
use crate::entities::patron_links;
use crate::error::{LibraryError, Result};
use crate::models::UserStatus;
use crate::secrets::{
    build_sealed_record, get_secret, secret_account_type, secret_kind, unseal_secret,
};
use crate::store::LibraryStore;
use crate::EntityKind;

/// Held while a patron link is recorded or a signed-out one is cleaned
/// up, so these run one at a time on this host: they share the patron's
/// person link id.
static RECORDING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Held while a person pass checks a patron link and writes what crossed
/// on it ([`hold_patron_links`]): no patron link is recorded, signed out
/// or cleaned up on this host meanwhile.
#[must_use = "the hold ends when dropped"]
pub struct PatronLinkHold(
    /// The recording lock's guard.
    #[allow(dead_code)] // Held for its drop only.
    tokio::sync::MutexGuard<'static, ()>,
);

/// Waits until no patron link is being recorded, signed out or cleaned
/// up, and holds that until the answer is dropped, so a check of a
/// patron link's generation and the writes that follow it see no relink
/// or unlink in between. Hold it only across local database work.
pub async fn hold_patron_links() -> PatronLinkHold {
    PatronLinkHold(RECORDING.lock().await)
}

/// Runs `work` holding [`RECORDING`], in a task of its own that owns the
/// lock: a caller that stops waiting (a request deadline, an aborted
/// reader) drops only its wait, and the work, including a database call
/// already sent, runs to its end before the next record, sign-out or
/// clean-up starts. They all share the patron's person link id.
///
/// # Errors
///
/// Returns `work`'s error, or [`LibraryError::Other`] if its task panicked.
async fn while_recording<T, F>(work: F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>> + Send + 'static,
    T: Send + 'static,
{
    bookclerk_config::task::spawn(async move {
        let _recording = RECORDING.lock().await;
        work.await
    })
    .await
    .map_err(|err| LibraryError::Other(anyhow::anyhow!("a patron link step stopped: {err}")))?
}

/// `encrypted_secrets.name` of a patron link's token.
pub const PATRON_CARD_NAME: &str = "patron_link";

/// Why a link to an account another patron here already linked is refused.
const TAKEN: &str = "another patron here already linked that account on the library";

/// Why a link is refused when another link of the patron, or another
/// patron's link to the account, landed while this one was recorded.
const LINKED_MEANWHILE: &str =
    "that library account was linked here a moment ago: unlink it first to link again";

/// Whether this install still holds a patron link's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PatronLinkState {
    /// The token is held; the branch dials the library for the patron.
    Active,
    /// The library ended the link, the branch left the library, or the
    /// patron unlinked; the token is deleted and nothing dials.
    SignedOut,
}

impl PatronLinkState {
    /// The `patron_links.state` spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::SignedOut => "signed_out",
        }
    }

    /// Parses a stored state; anything unknown reads as signed out, so a
    /// damaged row never dials.
    fn from_column(raw: &str) -> Self {
        if raw == Self::Active.as_str() {
            Self::Active
        } else {
            Self::SignedOut
        }
    }
}

/// One patron's link to their account on one library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PatronLink {
    /// The library id.
    pub library_id: String,
    /// The local patron.
    pub user_id: i64,
    /// The patron's user id on the library.
    pub remote_user_id: i64,
    /// The patron's display name on the library, when it has one.
    pub display_name: Option<String>,
    /// Whether the token is still held.
    pub state: PatronLinkState,
    /// RFC 3339 time of the link: a new link to the same library replaces
    /// it with a later time.
    pub created_at: String,
    /// RFC 3339 time of the last change.
    pub updated_at: String,
}

impl PatronLink {
    /// True while the branch should dial the library for the patron.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.state == PatronLinkState::Active
    }
}

impl From<patron_links::Model> for PatronLink {
    fn from(row: patron_links::Model) -> Self {
        Self {
            library_id: row.library_id,
            user_id: row.user_id,
            remote_user_id: row.remote_user_id,
            display_name: row.display_name,
            state: PatronLinkState::from_column(&row.state),
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// The person link a patron link's own state goes over on this branch.
#[must_use]
pub fn patron_person_link(library_id: &str, user_id: i64) -> String {
    format!("patron:{library_id}:{user_id}")
}

/// What a patron's sign-in returned, to record with [`record_patron_link`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPatronLink {
    /// The library id, as the branch's link and the token answer named it.
    pub library_id: String,
    /// The local patron who signed in.
    pub user_id: i64,
    /// The patron's user id on the library, from the token answer.
    pub remote_user_id: i64,
    /// The patron's display name on the library, from the token answer.
    pub display_name: Option<String>,
}

/// Why `user_id` may not link their account on `library_id` from this
/// branch, or `None` when they may.
///
/// A patron may link while the branch has an active link to the library,
/// the patron is an active user here, and the branch's link does not
/// already bind them (their state follows them over that link).
///
/// # Errors
///
/// Returns the read error.
pub async fn patron_link_refusal(
    store: &LibraryStore,
    library_id: &str,
    user_id: i64,
) -> Result<Option<&'static str>> {
    let Some(link) = load_library_link(store, library_id)
        .await?
        .filter(|link| link.is_active())
    else {
        return Ok(Some("this branch is not joined to that library"));
    };
    if link.person_user_id == Some(user_id) {
        return Ok(Some(
            "this branch's link to that library already keeps your state in step",
        ));
    }
    if !store
        .get_user(user_id)
        .await?
        .is_some_and(|user| user.status == UserStatus::Active)
    {
        return Ok(Some("this account is not active"));
    }
    Ok(None)
}

/// Seals `card` and records the patron's link as active, replacing an
/// earlier link of the same patron to the same library.
///
/// The token and the row land in one guarded batch, so a link row never
/// names a token that is not stored, and of two records racing for one
/// patron or one account only the first lands. A link to another account
/// on the library than before forgets what the earlier one brought here.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a malformed library id, user id
/// or display name, [`LibraryError::Conflict`] when
/// [`patron_link_refusal`] refuses the link, the patron's link is still
/// active, or another patron here holds a live link to the same account
/// on the library (a signed-out one gives way), an error when no master key
/// is configured, and the write error.
pub async fn record_patron_link(
    store: &LibraryStore,
    link: &NewPatronLink,
    card: &LibraryCard,
) -> Result<PatronLink> {
    if !bookclerk_node_proto::is_library_id(&link.library_id) {
        return Err(LibraryError::Invalid("not a library id".into()));
    }
    if link.remote_user_id <= 0 || link.user_id <= 0 {
        return Err(LibraryError::Invalid("user ids must be positive".into()));
    }
    if link.display_name.as_deref().is_some_and(|name| {
        name.len() > bookclerk_node_proto::MAX_CLERK_DISPLAY_NAME_BYTES
            || name.chars().any(char::is_control)
    }) {
        return Err(LibraryError::Invalid(
            "display name is not displayable".into(),
        ));
    }
    // One link is recorded at a time: a callback that loses a race must
    // see the winner's active row before it clears anything, or its
    // cleanup of the patron's earlier link would delete what the winner
    // has started to bring over (the person link id is the patron's, not
    // the account's).
    let (store, link, card) = (store.clone(), link.clone(), card.clone());
    while_recording(async move { record_held(&store, &link, &card).await }).await
}

/// [`record_patron_link`] for a caller that holds [`RECORDING`].
async fn record_held(
    store: &LibraryStore,
    link: &NewPatronLink,
    card: &LibraryCard,
) -> Result<PatronLink> {
    if let Some(refusal) = patron_link_refusal(store, &link.library_id, link.user_id).await? {
        return Err(LibraryError::Conflict(refusal.into()));
    }
    let previous = load_patron_link(store, &link.library_id, link.user_id).await?;
    // A live link is unlinked first, so its reader and its session at the
    // library end with it.
    if previous.as_ref().is_some_and(PatronLink::is_active) {
        return Err(LibraryError::Conflict(
            "your account is already linked to that library: unlink it first".into(),
        ));
    }
    // The library keeps one queue per account and branch; a second patron
    // here reading it would take records meant for the first.
    let taken = patron_links::Entity::find()
        .filter(patron_links::Column::LibraryId.eq(link.library_id.as_str()))
        .filter(patron_links::Column::RemoteUserId.eq(link.remote_user_id))
        .filter(patron_links::Column::UserId.ne(link.user_id))
        .filter(patron_links::Column::State.eq(PatronLinkState::Active.as_str()))
        .one(store.db())
        .await?;
    if taken.is_some() {
        return Err(LibraryError::Conflict(TAKEN.into()));
    }
    let account = link.user_id.to_string();
    let record = build_sealed_record(
        card.expose().as_bytes(),
        secret_kind::PATRON_CARD,
        &link.library_id,
        secret_account_type::USER,
        &account,
        PATRON_CARD_NAME,
    )?;
    // What this patron's earlier (signed-out) link brought here goes
    // first, whichever account it was: its sign-out may have stopped half
    // way, and the batch below deletes the row the sweep would finish it
    // from. Nothing reads a signed-out link, and the new link pulls the
    // account's state anew.
    if previous.is_some() {
        store
            .forget_person_link(&patron_person_link(&link.library_id, link.user_id))
            .await?;
    }
    // Another patron's signed-out link to the same account gives way
    // below; what it brought to that patron goes first, so the row the
    // supervisor sweep would finish from is never deleted before that.
    let given_way = patron_links::Entity::find()
        .filter(patron_links::Column::LibraryId.eq(link.library_id.as_str()))
        .filter(patron_links::Column::RemoteUserId.eq(link.remote_user_id))
        .filter(patron_links::Column::UserId.ne(link.user_id))
        .filter(patron_links::Column::State.eq(PatronLinkState::SignedOut.as_str()))
        .all(store.db())
        .await?;
    for other in given_way {
        store
            .forget_person_link(&patron_person_link(&link.library_id, other.user_id))
            .await?;
    }
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true);
    // One batch, every write guarded by the same check, so two callbacks
    // racing for one patron cannot pair one's token with the other's row:
    // the first to land makes the link active and the second changes
    // nothing. A signed-out row (this patron's earlier one, or another
    // patron's for the same account) holds no token and no queue: it
    // gives way. The guard also repeats [`patron_link_refusal`] at
    // commit time: a branch that left the library, a link that came to
    // bind this patron, or a patron disabled since the check records
    // nothing.
    let guard = "NOT EXISTS (SELECT 1 FROM patron_links \
                 WHERE library_id = ? AND user_id = ? AND state = 'active') \
                 AND NOT EXISTS (SELECT 1 FROM patron_links \
                 WHERE library_id = ? AND remote_user_id = ? AND user_id <> ? \
                 AND state = 'active') \
                 AND EXISTS (SELECT 1 FROM library_links \
                 WHERE parent_library_id = ? AND state = ? \
                 AND (person_user_id IS NULL OR person_user_id <> ?)) \
                 AND EXISTS (SELECT 1 FROM users WHERE id = ? AND status = ?)";
    let guard_params = [
        batch::text(&link.library_id),
        batch::int(link.user_id),
        batch::text(&link.library_id),
        batch::int(link.remote_user_id),
        batch::int(link.user_id),
        batch::text(&link.library_id),
        batch::text(crate::control_plane::library_links::LIBRARY_LINK_ACTIVE),
        batch::int(link.user_id),
        batch::int(link.user_id),
        batch::text(UserStatus::Active.as_str()),
    ];
    let guard_it = |statement| batch::guarded(statement, guard, &guard_params);
    let statements = vec![
        guard_it(batch::exec(
            "DELETE FROM patron_links WHERE library_id = ? \
             AND (user_id = ? OR remote_user_id = ?) AND state = 'signed_out'",
            vec![
                batch::text(&link.library_id),
                batch::int(link.user_id),
                batch::int(link.remote_user_id),
            ],
        ))?,
        guard_it(batch::exec(
            "DELETE FROM encrypted_secrets \
             WHERE kind = ? AND provider = ? AND account_type = ? \
               AND account_id = ? AND name = ?",
            vec![
                batch::text(&record.kind),
                batch::text_opt(record.provider.as_deref()),
                batch::text(&record.account_type),
                batch::text_opt(record.account_id.as_deref()),
                batch::text(&record.name),
            ],
        ))?,
        guard_it(batch::exec(
            "INSERT INTO encrypted_secrets (\
                kind, provider, account_type, account_id, name, format, ciphertext, \
                kdf_algorithm, kdf_salt, kdf_m_cost, kdf_t_cost, kdf_p_cost, \
                cipher_algorithm, cipher_nonce, created_at, updated_at\
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            vec![
                batch::text(&record.kind),
                batch::text_opt(record.provider.as_deref()),
                batch::text(&record.account_type),
                batch::text_opt(record.account_id.as_deref()),
                batch::text(&record.name),
                batch::text(&record.format),
                batch::blob(&record.ciphertext),
                batch::text_opt(record.kdf_algorithm.as_deref()),
                batch::blob_opt(record.kdf_salt.as_deref()),
                batch::int_opt(record.kdf_m_cost.map(i64::from)),
                batch::int_opt(record.kdf_t_cost.map(i64::from)),
                batch::int_opt(record.kdf_p_cost.map(i64::from)),
                batch::text_opt(record.cipher_algorithm.as_deref()),
                batch::blob_opt(record.cipher_nonce.as_deref()),
                batch::text(&now),
                batch::text(&now),
            ],
        ))?,
        // Last: the row it adds is what the guard reads. It also needs
        // the token this batch wrote, so a patron disabled and enabled
        // again between the two statements gets no link without a token.
        batch::guarded(
            batch::exec(
                "INSERT INTO patron_links (\
                library_id, user_id, remote_user_id, display_name, state, created_at, updated_at\
             ) VALUES (?, ?, ?, ?, 'active', ?, ?)",
                vec![
                    batch::text(&link.library_id),
                    batch::int(link.user_id),
                    batch::int(link.remote_user_id),
                    batch::text_opt(link.display_name.as_deref()),
                    batch::text(&now),
                    batch::text(&now),
                ],
            ),
            &format!(
                "{guard} AND EXISTS (SELECT 1 FROM encrypted_secrets \
                 WHERE kind = ? AND provider = ? AND account_type = ? \
                 AND account_id = ? AND name = ? AND cipher_nonce = ?)"
            ),
            &[
                guard_params.as_slice(),
                &[
                    batch::text(&record.kind),
                    batch::text_opt(record.provider.as_deref()),
                    batch::text(&record.account_type),
                    batch::text_opt(record.account_id.as_deref()),
                    batch::text(&record.name),
                    batch::blob_opt(record.cipher_nonce.as_deref()),
                ],
            ]
            .concat(),
        )?,
        // Each statement reads the guard afresh, so a patron disabled
        // between the token and the row leaves a token with no link:
        // take it back in the same batch. A link that is active keeps
        // its token, whichever callback wrote it.
        batch::exec(
            "DELETE FROM encrypted_secrets \
             WHERE kind = ? AND provider = ? AND account_type = ? \
               AND account_id = ? AND name = ? \
               AND NOT EXISTS (SELECT 1 FROM patron_links \
               WHERE library_id = ? AND user_id = ? AND state = 'active')",
            vec![
                batch::text(&record.kind),
                batch::text_opt(record.provider.as_deref()),
                batch::text(&record.account_type),
                batch::text_opt(record.account_id.as_deref()),
                batch::text(&record.name),
                batch::text(&link.library_id),
                batch::int(link.user_id),
            ],
        ),
        bump(LiveTopic::Libraries),
    ];
    let operation_id = format!("patron-link-record-{}", uuid::Uuid::new_v4());
    let reply = store
        .execute_host_batch(batch::request(&operation_id, statements))
        .await?;
    if batch::rows_affected(&reply, 3) == 0 {
        // Another callback for this patron, or another patron for this
        // account, linked first, or the branch or the patron changed.
        if let Some(refusal) = patron_link_refusal(store, &link.library_id, link.user_id).await? {
            return Err(LibraryError::Conflict(refusal.into()));
        }
        return Err(LibraryError::Conflict(LINKED_MEANWHILE.into()));
    }
    Ok(PatronLink {
        library_id: link.library_id.clone(),
        user_id: link.user_id,
        remote_user_id: link.remote_user_id,
        display_name: link.display_name.clone(),
        state: PatronLinkState::Active,
        created_at: now.clone(),
        updated_at: now,
    })
}

/// Every patron link, oldest first.
///
/// # Errors
///
/// Returns the read error.
pub async fn list_patron_links(store: &LibraryStore) -> Result<Vec<PatronLink>> {
    // Paged, so a database that returns few rows per read still lists
    // every link.
    let select = patron_links::Entity::find()
        .order_by_asc(patron_links::Column::CreatedAt)
        .order_by_asc(patron_links::Column::LibraryId)
        .order_by_asc(patron_links::Column::UserId);
    Ok(
        crate::control_plane::catalog_lookup::read_paged(store, select, None)
            .await?
            .into_iter()
            .map(PatronLink::from)
            .collect(),
    )
}

/// One patron's links, one per library at most.
///
/// # Errors
///
/// Returns the read error.
pub async fn patron_links_of(store: &LibraryStore, user_id: i64) -> Result<Vec<PatronLink>> {
    let select = patron_links::Entity::find()
        .filter(patron_links::Column::UserId.eq(user_id))
        .order_by_asc(patron_links::Column::LibraryId);
    Ok(
        crate::control_plane::catalog_lookup::read_paged(store, select, None)
            .await?
            .into_iter()
            .map(PatronLink::from)
            .collect(),
    )
}

/// One patron link.
///
/// # Errors
///
/// Returns the read error.
pub async fn load_patron_link(
    store: &LibraryStore,
    library_id: &str,
    user_id: i64,
) -> Result<Option<PatronLink>> {
    Ok(
        patron_links::Entity::find_by_id((library_id.to_string(), user_id))
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(PatronLink::from),
    )
}

/// Unseals the token of an active `link`.
///
/// The caller registers the token with the log redactor before using it.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when the link is signed out,
/// [`LibraryError::NotFound`] when the token row is missing, and
/// [`LibraryError::Invalid`] when it does not hold a token.
pub async fn load_patron_card(store: &LibraryStore, link: &PatronLink) -> Result<LibraryCard> {
    if !link.is_active() {
        return Err(LibraryError::Forbidden(format!(
            "the link to {} was signed out",
            link.library_id
        )));
    }
    let account = link.user_id.to_string();
    let record = get_secret(
        store.db(),
        secret_kind::PATRON_CARD,
        Some(&link.library_id),
        secret_account_type::USER,
        Some(&account),
        PATRON_CARD_NAME,
    )
    .await?
    .ok_or_else(|| LibraryError::not_found(EntityKind::PatronLink, &link.library_id))?;
    let plaintext = zeroize::Zeroizing::new(unseal_secret(&record)?);
    let token = std::str::from_utf8(&plaintext)
        .map_err(|_| LibraryError::Invalid("stored patron link is not text".into()))?
        .to_string();
    LibraryCard::new(token)
}

/// Marks the patron link created at `created_at` signed out, deletes its
/// token, and forgets what the patron's state brought here over it.
/// Answers the link as it now stands, or `None` when there is no such
/// link or a newer one replaced it.
///
/// The state and the token change in one batch, and only for the link
/// generation the caller read (`created_at`), so a stale call never
/// signs out a link made since. Forgetting what crossed runs after; if
/// it fails, [`finish_signed_out_patron_links`] does it again.
///
/// Used when the library ends the link (close 4401 or a 401 answer), when
/// the branch leaves the library, and when the patron unlinks.
///
/// # Errors
///
/// Returns the read or write error.
pub async fn sign_out_patron_link(
    store: &LibraryStore,
    library_id: &str,
    user_id: i64,
    created_at: &str,
) -> Result<Option<PatronLink>> {
    // Held through the clean-up: a replacement link recorded meanwhile
    // shares the person link id, so its state must not be forgotten here.
    let store = store.clone();
    let (library_id, created_at) = (library_id.to_owned(), created_at.to_owned());
    while_recording(async move { sign_out_held(&store, &library_id, user_id, &created_at).await })
        .await
}

/// [`sign_out_patron_link`] for a caller that holds [`RECORDING`].
async fn sign_out_held(
    store: &LibraryStore,
    library_id: &str,
    user_id: i64,
    created_at: &str,
) -> Result<Option<PatronLink>> {
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true);
    let account = user_id.to_string();
    let statements = vec![
        batch::exec(
            "UPDATE patron_links SET state = 'signed_out', updated_at = ? \
             WHERE library_id = ? AND user_id = ? AND created_at = ? AND state = 'active'",
            vec![
                batch::text(&now),
                batch::text(library_id),
                batch::int(user_id),
                batch::text(created_at),
            ],
        ),
        batch::guarded(
            batch::exec(
                "DELETE FROM encrypted_secrets \
                 WHERE kind = ? AND provider = ? AND account_type = ? \
                   AND account_id = ? AND name = ?",
                vec![
                    batch::text(secret_kind::PATRON_CARD),
                    batch::text(library_id),
                    batch::text(secret_account_type::USER),
                    batch::text(&account),
                    batch::text(PATRON_CARD_NAME),
                ],
            ),
            "EXISTS (SELECT 1 FROM patron_links WHERE library_id = ? AND user_id = ? \
             AND created_at = ? AND state = 'signed_out')",
            &[
                batch::text(library_id),
                batch::int(user_id),
                batch::text(created_at),
            ],
        )?,
        bump(LiveTopic::Libraries),
    ];
    let operation_id = format!("patron-link-sign-out-{}", uuid::Uuid::new_v4());
    store
        .execute_host_batch(batch::request(&operation_id, statements))
        .await?;
    let Some(link) = load_patron_link(store, library_id, user_id)
        .await?
        .filter(|link| link.created_at == created_at)
    else {
        return Ok(None);
    };
    if !link.is_active() {
        store
            .forget_person_link(&patron_person_link(library_id, user_id))
            .await?;
    }
    Ok(Some(link))
}

/// Finishes the clean-up of every signed-out patron link: deletes a
/// token still stored for it and forgets what crossed on it, so a
/// sign-out whose clean-up failed half way is completed later. Each link
/// is tried on its own; the first error is returned after the rest ran.
///
/// # Returns
///
/// How many signed-out links had something left to clean up.
///
/// # Errors
///
/// Returns the first read or write error.
pub async fn finish_signed_out_patron_links(store: &LibraryStore) -> Result<usize> {
    let mut finished = 0;
    let mut first_error = None;
    for link in list_patron_links(store).await? {
        if link.is_active() {
            continue;
        }
        let account = link.user_id.to_string();
        let person_link = patron_person_link(&link.library_id, link.user_id);
        let store = store.clone();
        // Under the recording lock, and only while the row is still this
        // signed-out generation: a link recorded since shares the person
        // link id.
        let step = while_recording(async move {
            let store = &store;
            let current = load_patron_link(store, &link.library_id, link.user_id).await?;
            if !current.is_some_and(|now| now.created_at == link.created_at && !now.is_active()) {
                return Ok::<bool, LibraryError>(false);
            }
            let token = get_secret(
                store.db(),
                secret_kind::PATRON_CARD,
                Some(&link.library_id),
                secret_account_type::USER,
                Some(&account),
                PATRON_CARD_NAME,
            )
            .await?;
            let crossed = store.person_link(&person_link).await?;
            if token.is_none() && crossed.is_none() {
                return Ok(false);
            }
            if token.is_some() {
                // Only while the row read is still the signed-out one.
                sign_out_held(store, &link.library_id, link.user_id, &link.created_at).await?;
            } else {
                store.forget_person_link(&person_link).await?;
            }
            Ok(true)
        });
        match step.await {
            Ok(true) => finished += 1,
            Ok(false) => {}
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(finished),
    }
}

/// Deletes the signed-out patron link created at `created_at`, so it
/// leaves the patron's list. Answers false when there was no such link
/// (or a newer one replaced it).
///
/// # Errors
///
/// Returns [`LibraryError::Conflict`] while the link is active (sign out
/// first), and the write error.
pub async fn forget_patron_link(
    store: &LibraryStore,
    library_id: &str,
    user_id: i64,
    created_at: &str,
) -> Result<bool> {
    let Some(link) = load_patron_link(store, library_id, user_id)
        .await?
        .filter(|link| link.created_at == created_at)
    else {
        return Ok(false);
    };
    if link.is_active() {
        return Err(LibraryError::Conflict(
            "unlink the library before removing it".into(),
        ));
    }
    let delete = patron_links::Entity::delete_many()
        .filter(patron_links::Column::LibraryId.eq(library_id))
        .filter(patron_links::Column::UserId.eq(user_id))
        .filter(patron_links::Column::CreatedAt.eq(created_at))
        .filter(patron_links::Column::State.eq(PatronLinkState::SignedOut.as_str()));
    let removed = store
        .exec_bumped(delete, LiveTopic::Libraries, Bump::Always)
        .await?;
    Ok(removed == 1)
}

#[cfg(test)]
#[path = "patron_links_tests.rs"]
mod tests;
