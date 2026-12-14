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
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use serde::Serialize;

use crate::control_plane::{load_library_link, sea_probe, Bump, LibraryCard, LiveTopic};
use crate::entities::patron_links;
use crate::error::{LibraryError, Result};
use crate::models::UserStatus;
use crate::secrets::{
    build_sealed_record, delete_secret, get_secret, secret_account_type, secret_kind,
    unseal_secret, upsert_secret,
};
use crate::store::LibraryStore;
use crate::EntityKind;

/// `encrypted_secrets.name` of a patron link's token.
pub const PATRON_CARD_NAME: &str = "patron_link";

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
/// The token row is written first, so a link row never names a token
/// that is not stored. A link to another account on the library than
/// before forgets what the earlier one brought here.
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
    // Another patron's signed-out link to the same account holds no token
    // and no queue: it gives way.
    patron_links::Entity::delete_many()
        .filter(patron_links::Column::LibraryId.eq(link.library_id.as_str()))
        .filter(patron_links::Column::RemoteUserId.eq(link.remote_user_id))
        .filter(patron_links::Column::UserId.ne(link.user_id))
        .filter(patron_links::Column::State.eq(PatronLinkState::SignedOut.as_str()))
        .exec(store.db())
        .await?;
    // The library keeps one queue per account and branch; a second patron
    // here reading it would take records meant for the first.
    let taken = patron_links::Entity::find()
        .filter(patron_links::Column::LibraryId.eq(link.library_id.as_str()))
        .filter(patron_links::Column::RemoteUserId.eq(link.remote_user_id))
        .filter(patron_links::Column::UserId.ne(link.user_id))
        .one(store.db())
        .await?;
    if taken.is_some() {
        return Err(LibraryError::Conflict(
            "another patron here already linked that account on the library".into(),
        ));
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
    upsert_secret(store.db(), &record).await?;
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true);
    let row = patron_links::ActiveModel {
        library_id: Set(link.library_id.clone()),
        user_id: Set(link.user_id),
        remote_user_id: Set(link.remote_user_id),
        display_name: Set(link.display_name.clone()),
        state: Set(PatronLinkState::Active.as_str().into()),
        created_at: Set(now.clone()),
        updated_at: Set(now),
    };
    let insert = patron_links::Entity::insert(row).on_conflict(
        OnConflict::columns([
            patron_links::Column::LibraryId,
            patron_links::Column::UserId,
        ])
        .update_columns([
            patron_links::Column::RemoteUserId,
            patron_links::Column::DisplayName,
            patron_links::Column::State,
            patron_links::Column::CreatedAt,
            patron_links::Column::UpdatedAt,
        ])
        .to_owned(),
    );
    if let Err(err) = store
        .exec_bumped(insert, LiveTopic::Libraries, Bump::Always)
        .await
    {
        // No row names the token (an earlier row of this patron is signed
        // out and holds none): drop it rather than keep it unnamed.
        let _ = delete_secret(
            store.db(),
            secret_kind::PATRON_CARD,
            Some(&link.library_id),
            secret_account_type::USER,
            Some(&account),
            PATRON_CARD_NAME,
        )
        .await;
        return Err(err);
    }
    if previous.is_some_and(|prev| prev.remote_user_id != link.remote_user_id) {
        store
            .forget_person_link(&patron_person_link(&link.library_id, link.user_id))
            .await?;
    }
    load_patron_link(store, &link.library_id, link.user_id)
        .await?
        .ok_or_else(|| LibraryError::not_found(EntityKind::PatronLink, &link.library_id))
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

/// Marks a patron link signed out, deletes its token, and forgets what
/// the patron's state brought here over it. Answers the link as it now
/// stands, or `None` when there is no such link.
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
) -> Result<Option<PatronLink>> {
    let Some(mut link) = load_patron_link(store, library_id, user_id).await? else {
        return Ok(None);
    };
    let signed_out = PatronLinkState::SignedOut.as_str();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true);
    let update = patron_links::Entity::update_many()
        .col_expr(patron_links::Column::State, Expr::value(signed_out))
        .col_expr(patron_links::Column::UpdatedAt, Expr::value(now.clone()))
        .filter(patron_links::Column::LibraryId.eq(library_id))
        .filter(patron_links::Column::UserId.eq(user_id));
    let probe = patron_links::Entity::find()
        .filter(patron_links::Column::LibraryId.eq(library_id))
        .filter(patron_links::Column::UserId.eq(user_id))
        .filter(patron_links::Column::State.ne(signed_out));
    // State first: a signed-out link is never dialed, even if a delete
    // below fails.
    store
        .exec_bumped(
            update,
            LiveTopic::Libraries,
            Bump::IfAny(sea_probe(&probe)?),
        )
        .await?;
    let account = user_id.to_string();
    delete_secret(
        store.db(),
        secret_kind::PATRON_CARD,
        Some(library_id),
        secret_account_type::USER,
        Some(&account),
        PATRON_CARD_NAME,
    )
    .await?;
    store
        .forget_person_link(&patron_person_link(library_id, user_id))
        .await?;
    if link.is_active() {
        link.state = PatronLinkState::SignedOut;
        link.updated_at = now;
    }
    Ok(Some(link))
}

/// Deletes a signed-out patron link's row, so it leaves the patron's list.
/// Answers false when there was no such link.
///
/// # Errors
///
/// Returns [`LibraryError::Conflict`] while the link is active (sign out
/// first), and the write error.
pub async fn forget_patron_link(
    store: &LibraryStore,
    library_id: &str,
    user_id: i64,
) -> Result<bool> {
    let Some(link) = load_patron_link(store, library_id, user_id).await? else {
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
        .filter(patron_links::Column::State.eq(PatronLinkState::SignedOut.as_str()));
    let removed = store
        .exec_bumped(delete, LiveTopic::Libraries, Bump::Always)
        .await?;
    Ok(removed == 1)
}

#[cfg(test)]
#[path = "patron_links_tests.rs"]
mod tests;
