//! Member controls: what a patron may do in the library, beside what they
//! see (see `docs/adr/patron-scopes.md`).
//!
//! Six switches, each on out of the box except upload ([`MemberControl`],
//! [`MemberControls::default`]), so letting patrons add files is a
//! deliberate choice. The library's
//! default (the `core.member_controls` library document) sets every switch
//! for Members; single switches can be overridden for one patron (a
//! `patron_controls` row), and a Member's other switches keep following
//! the default. An Administrator follows no default: only overrides an
//! Owner or the operator set limit them. Owners are never limited, and a
//! user who is not active may do none of it.
//!
//! The scope's visibility rules ([`super::PatronScope`]) are separate: a
//! patron's own rules replace the default rules as a whole, while a
//! control override replaces one switch.

use chrono::Utc;
use sea_orm::EntityTrait;
use serde::{Deserialize, Serialize};

use super::documents::{
    self, import_if_absent, load_document, replace_document, DocumentKey, ReplaceOutcome,
    StoredDocument,
};
use super::{document, ConfigActor, ConfigurationDocument};
use crate::batch::{self, int, text};
use crate::entities::patron_controls;
use crate::error::{LibraryError, Result};
use crate::models::{UserRecord, UserRole, UserStatus};
use crate::store::LibraryStore;
use crate::{bump, EntityKind, LiveTopic};

pub use bookclerk_library::config_documents::documents::MEMBER_CONTROLS_NAMESPACE;

/// Schema version of [`MemberControls`] in the default document and of
/// [`ControlOverrides`] in `patron_controls.controls_json`.
pub const MEMBER_CONTROLS_SCHEMA_VERSION: i64 = 1;

/// One thing a patron may be allowed or refused.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MemberControl {
    /// Connect a store account, or sign in to one again, here or by
    /// bringing it from another library. Accounts already connected keep
    /// working, and an Administrator can still remove them.
    LinkAccounts,
    /// Take copies of the library's files: downloads to a branch or a
    /// clerk, streaming and library-card sync.
    Download,
    /// Change a book's metadata.
    EditMetadata,
    /// Add books to the library by uploading files.
    Upload,
    /// Ask a branch for a book it listed (interlibrary requests).
    RequestBooks,
    /// See prices and store links in Discover and the wishlist.
    SeePrices,
}

impl MemberControl {
    /// Every control, in the order the editors list them.
    pub const ALL: [Self; 6] = [
        Self::LinkAccounts,
        Self::Download,
        Self::EditMetadata,
        Self::Upload,
        Self::RequestBooks,
        Self::SeePrices,
    ];

    /// The control's wire name (`link_accounts`, `download`, ...).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LinkAccounts => "link_accounts",
            Self::Download => "download",
            Self::EditMetadata => "edit_metadata",
            Self::Upload => "upload",
            Self::RequestBooks => "request_books",
            Self::SeePrices => "see_prices",
        }
    }

    /// Parses a wire name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|control| control.as_str() == raw)
    }
}

/// The serde default of every switch but upload: allowed.
fn allowed() -> bool {
    true
}

/// The serde default of the upload switch: refused until an Administrator
/// turns it on.
fn refused() -> bool {
    false
}

/// A value for each control: the library's default, or what applies to
/// one user.
// Read by a strict hand-written reader (module `strict`); the serde
// attributes here shape the schema and match what that reader takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberControls {
    /// May connect store accounts ([`MemberControl::LinkAccounts`]).
    #[serde(default = "allowed")]
    #[schema(example = false)]
    pub link_accounts: bool,
    /// May take copies of the library's files ([`MemberControl::Download`]).
    #[serde(default = "allowed")]
    #[schema(example = true)]
    pub download: bool,
    /// May change metadata ([`MemberControl::EditMetadata`]).
    #[serde(default = "allowed")]
    #[schema(example = true)]
    pub edit_metadata: bool,
    /// May upload books ([`MemberControl::Upload`]); off unless set.
    #[serde(default = "refused")]
    #[schema(example = false)]
    pub upload: bool,
    /// May ask branches for books ([`MemberControl::RequestBooks`]).
    #[serde(default = "allowed")]
    #[schema(example = true)]
    pub request_books: bool,
    /// May see prices and store links ([`MemberControl::SeePrices`]).
    #[serde(default = "allowed")]
    #[schema(example = true)]
    pub see_prices: bool,
}

impl Default for MemberControls {
    /// The library default before an Administrator changes it: everything
    /// allowed except upload.
    fn default() -> Self {
        Self {
            upload: false,
            ..Self::all(true)
        }
    }
}

impl MemberControls {
    /// Every control set to `value`.
    #[must_use]
    pub fn all(value: bool) -> Self {
        Self {
            link_accounts: value,
            download: value,
            edit_metadata: value,
            upload: value,
            request_books: value,
            see_prices: value,
        }
    }

    /// Whether `control` is allowed.
    #[must_use]
    pub fn allows(&self, control: MemberControl) -> bool {
        match control {
            MemberControl::LinkAccounts => self.link_accounts,
            MemberControl::Download => self.download,
            MemberControl::EditMetadata => self.edit_metadata,
            MemberControl::Upload => self.upload,
            MemberControl::RequestBooks => self.request_books,
            MemberControl::SeePrices => self.see_prices,
        }
    }

    /// Sets `control` to `value`.
    pub fn set(&mut self, control: MemberControl, value: bool) {
        let slot = match control {
            MemberControl::LinkAccounts => &mut self.link_accounts,
            MemberControl::Download => &mut self.download,
            MemberControl::EditMetadata => &mut self.edit_metadata,
            MemberControl::Upload => &mut self.upload,
            MemberControl::RequestBooks => &mut self.request_books,
            MemberControl::SeePrices => &mut self.see_prices,
        };
        *slot = value;
    }
}

/// One patron's overrides: a value for some controls; the rest (an absent
/// or `null` field) follow the library's default for a Member and are
/// allowed for an Administrator.
// Read by a strict hand-written reader (module `strict`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ControlOverrides {
    /// Overrides [`MemberControls::link_accounts`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = false)]
    pub link_accounts: Option<bool>,
    /// Overrides [`MemberControls::download`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub download: Option<bool>,
    /// Overrides [`MemberControls::edit_metadata`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub edit_metadata: Option<bool>,
    /// Overrides [`MemberControls::upload`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub upload: Option<bool>,
    /// Overrides [`MemberControls::request_books`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub request_books: Option<bool>,
    /// Overrides [`MemberControls::see_prices`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub see_prices: Option<bool>,
}

impl ControlOverrides {
    /// The override of `control`, if any.
    #[must_use]
    pub fn get(&self, control: MemberControl) -> Option<bool> {
        match control {
            MemberControl::LinkAccounts => self.link_accounts,
            MemberControl::Download => self.download,
            MemberControl::EditMetadata => self.edit_metadata,
            MemberControl::Upload => self.upload,
            MemberControl::RequestBooks => self.request_books,
            MemberControl::SeePrices => self.see_prices,
        }
    }

    /// Sets or clears (`None`) the override of `control`.
    pub fn set(&mut self, control: MemberControl, value: Option<bool>) {
        let slot = match control {
            MemberControl::LinkAccounts => &mut self.link_accounts,
            MemberControl::Download => &mut self.download,
            MemberControl::EditMetadata => &mut self.edit_metadata,
            MemberControl::Upload => &mut self.upload,
            MemberControl::RequestBooks => &mut self.request_books,
            MemberControl::SeePrices => &mut self.see_prices,
        };
        *slot = value;
    }

    /// True when no control is overridden.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        MemberControl::ALL
            .into_iter()
            .all(|control| self.get(control).is_none())
    }

    /// `defaults` with these overrides applied.
    #[must_use]
    pub fn apply(&self, defaults: MemberControls) -> MemberControls {
        let mut controls = defaults;
        for control in MemberControl::ALL {
            if let Some(value) = self.get(control) {
                controls.set(control, value);
            }
        }
        controls
    }
}

/// What a change does to one control of one patron.
// Read by a strict hand-written reader (module `strict`) that takes only
// the three strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlChoice {
    /// Allow the control for this patron, whatever the default says.
    On,
    /// Refuse the control for this patron, whatever the default says.
    Off,
    /// Follow the library's default again (for an Administrator: allowed).
    Default,
}

impl ControlChoice {
    /// The stored override: `Some(true)`, `Some(false)`, or `None` to
    /// follow the default.
    #[must_use]
    pub fn value(self) -> Option<bool> {
        match self {
            Self::On => Some(true),
            Self::Off => Some(false),
            Self::Default => None,
        }
    }

    /// The choice that stores `value`.
    #[must_use]
    pub fn of(value: Option<bool>) -> Self {
        match value {
            Some(true) => Self::On,
            Some(false) => Self::Off,
            None => Self::Default,
        }
    }

    /// The wire spelling (`on`, `off`, `default`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Default => "default",
        }
    }
}

/// Changes to some of one patron's overrides: a choice for each named
/// control; a control left out (or `null`) keeps what it had, so two
/// Administrators editing different controls do not undo each other.
// Read by a strict hand-written reader (module `strict`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ControlChanges {
    /// Change to [`MemberControl::LinkAccounts`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "off")]
    pub link_accounts: Option<ControlChoice>,
    /// Change to [`MemberControl::Download`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub download: Option<ControlChoice>,
    /// Change to [`MemberControl::EditMetadata`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub edit_metadata: Option<ControlChoice>,
    /// Change to [`MemberControl::Upload`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub upload: Option<ControlChoice>,
    /// Change to [`MemberControl::RequestBooks`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub request_books: Option<ControlChoice>,
    /// Change to [`MemberControl::SeePrices`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(null))]
    pub see_prices: Option<ControlChoice>,
}

impl ControlChanges {
    /// The change to `control`, if any.
    #[must_use]
    pub fn get(&self, control: MemberControl) -> Option<ControlChoice> {
        match control {
            MemberControl::LinkAccounts => self.link_accounts,
            MemberControl::Download => self.download,
            MemberControl::EditMetadata => self.edit_metadata,
            MemberControl::Upload => self.upload,
            MemberControl::RequestBooks => self.request_books,
            MemberControl::SeePrices => self.see_prices,
        }
    }

    /// Sets or clears (`None`) the change to `control`.
    pub fn set(&mut self, control: MemberControl, choice: Option<ControlChoice>) {
        let slot = match control {
            MemberControl::LinkAccounts => &mut self.link_accounts,
            MemberControl::Download => &mut self.download,
            MemberControl::EditMetadata => &mut self.edit_metadata,
            MemberControl::Upload => &mut self.upload,
            MemberControl::RequestBooks => &mut self.request_books,
            MemberControl::SeePrices => &mut self.see_prices,
        };
        *slot = choice;
    }

    /// These changes with `control` set to `choice`.
    #[must_use]
    pub fn with(mut self, control: MemberControl, choice: ControlChoice) -> Self {
        self.set(control, Some(choice));
        self
    }

    /// `overrides` with these changes applied.
    #[must_use]
    pub fn apply(&self, overrides: ControlOverrides) -> ControlOverrides {
        let mut next = overrides;
        for control in MemberControl::ALL {
            if let Some(choice) = self.get(control) {
                next.set(control, choice.value());
            }
        }
        next
    }
}

impl ControlOverrides {
    /// These overrides with `control` set to `value`.
    #[must_use]
    pub fn with(mut self, control: MemberControl, value: bool) -> Self {
        self.set(control, Some(value));
        self
    }
}

/// A user's controls: the library's default, their overrides, and what
/// applies to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssignedControls {
    /// The library's default.
    pub defaults: MemberControls,
    /// The user's own overrides.
    pub overrides: ControlOverrides,
    /// What applies to the user: everything for an active Owner or
    /// Administrator, nothing for a user who is not active, and the
    /// default with the overrides applied for an active Member.
    pub effective: MemberControls,
}

/// Loads the library's default member controls document.
///
/// # Returns
///
/// The stored document, or `None` when nobody has written one: every
/// control is then allowed.
///
/// # Errors
///
/// Returns the read error, or an error when the stored document is invalid
/// or of an unknown schema.
pub async fn load_default_member_controls(
    store: &LibraryStore,
) -> Result<Option<ConfigurationDocument<MemberControls>>> {
    load_document(store, &DocumentKey::library(MEMBER_CONTROLS_NAMESPACE))
        .await?
        .map(parse_default)
        .transpose()
}

/// The library's default member controls: the stored document, or every
/// control allowed.
///
/// # Errors
///
/// Returns the read or parse error.
pub async fn default_member_controls(store: &LibraryStore) -> Result<MemberControls> {
    Ok(load_default_member_controls(store)
        .await?
        .map(|document| document.body)
        .unwrap_or_default())
}

/// Replaces the library's default member controls under compare-and-swap,
/// creating the document when absent and retrying a few times on a
/// concurrent edit.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `actor` - Who is writing, for authorization and the audit log.
/// * `controls` - The new default.
///
/// # Errors
///
/// Returns an error when the actor may not write, or
/// [`LibraryError::Conflict`] when the document keeps changing underneath.
pub async fn set_default_member_controls(
    store: &LibraryStore,
    actor: &ConfigActor,
    controls: MemberControls,
) -> Result<ConfigurationDocument<MemberControls>> {
    write_default(store, actor, |_| controls).await
}

/// Changes only the named default controls under compare-and-swap: each
/// attempt applies `changes` to the stored default it read, so a
/// concurrent edit of another control is kept rather than overwritten.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `actor` - Who is writing, for authorization and the audit log.
/// * `changes` - The new value of each control to change; a control left
///   out keeps its stored value.
///
/// # Errors
///
/// Returns an error when the actor may not write, or
/// [`LibraryError::Conflict`] when the document keeps changing underneath.
pub async fn change_default_member_controls(
    store: &LibraryStore,
    actor: &ConfigActor,
    changes: &ControlOverrides,
) -> Result<ConfigurationDocument<MemberControls>> {
    write_default(store, actor, |controls| changes.apply(controls)).await
}

/// Writes the default that `next` makes of the stored one, under
/// compare-and-swap, creating the document when absent and retrying a few
/// times on a concurrent edit.
async fn write_default(
    store: &LibraryStore,
    actor: &ConfigActor,
    next: impl Fn(MemberControls) -> MemberControls,
) -> Result<ConfigurationDocument<MemberControls>> {
    let key = DocumentKey::library(MEMBER_CONTROLS_NAMESPACE);
    for attempt in 0..4 {
        let current = match load_default_member_controls(store).await? {
            Some(document) => document,
            None => parse_default(
                import_if_absent(
                    store,
                    actor,
                    &key,
                    MEMBER_CONTROLS_SCHEMA_VERSION,
                    &to_json(&MemberControls::default())?,
                    "core-member-controls-default",
                )
                .await?,
            )?,
        };
        let controls = next(current.body);
        if current.body == controls {
            return Ok(current);
        }
        let operation_id = format!(
            "core-member-controls-{}-{attempt}-{}",
            current.revision,
            uuid::Uuid::new_v4().simple()
        );
        match replace_document(
            store,
            actor,
            &key,
            MEMBER_CONTROLS_SCHEMA_VERSION,
            current.revision,
            &to_json(&controls)?,
            &operation_id,
        )
        .await?
        {
            ReplaceOutcome::Applied(stored) => {
                // Open Discover pages reload: the controls decide whether
                // they carry prices.
                store.bump_live_topic(LiveTopic::Discover).await?;
                return parse_default(stored);
            }
            ReplaceOutcome::Conflict { .. } | ReplaceOutcome::Replayed { .. } => {}
        }
    }
    Err(LibraryError::Conflict(
        "core.member_controls kept changing; retry".into(),
    ))
}

/// The overrides stored for `user_id` (none when there is no row).
///
/// # Errors
///
/// Returns the read error, or an error when the stored row is invalid.
pub async fn member_control_overrides(
    store: &LibraryStore,
    user_id: i64,
) -> Result<ControlOverrides> {
    patron_controls::Entity::find_by_id(user_id)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .map_or_else(|| Ok(ControlOverrides::default()), |row| parse_row(&row))
}

/// The controls of `user`: the library's default, their overrides, and
/// what applies to them.
///
/// # Errors
///
/// Returns a read or parse error; callers fail closed on it.
pub async fn assigned_member_controls(
    store: &LibraryStore,
    user: &UserRecord,
) -> Result<AssignedControls> {
    let defaults = default_member_controls(store).await?;
    let overrides = member_control_overrides(store, user.id).await?;
    let effective = effective_controls(user, defaults, overrides);
    Ok(AssignedControls {
        defaults,
        overrides,
        effective,
    })
}

/// Whether member controls ever limit a role: Members and Administrators
/// can be limited; Owners never are.
///
/// An Administrator's controls are set only by an Owner or the operator,
/// because an Administrator may manage Members alone.
#[must_use]
pub fn role_has_controls(role: UserRole) -> bool {
    match role {
        UserRole::Member | UserRole::Administrator => true,
        UserRole::Owner => false,
    }
}

/// Whether a role follows the library's default controls: Members do.
/// An Administrator may do everything except the controls set
/// for them alone, so a default meant for patrons never limits staff.
#[must_use]
pub fn role_follows_default_controls(role: UserRole) -> bool {
    match role {
        UserRole::Member => true,
        UserRole::Administrator | UserRole::Owner => false,
    }
}

/// What applies to `user` given the library's default and their
/// overrides: nothing for a user who is not active, everything for an
/// active Owner, the overrides over "everything allowed" for an active
/// Administrator, and the overrides over the default for an active Member.
#[must_use]
pub fn effective_controls(
    user: &UserRecord,
    defaults: MemberControls,
    overrides: ControlOverrides,
) -> MemberControls {
    if user.status != UserStatus::Active {
        MemberControls::all(false)
    } else if role_follows_default_controls(user.role) {
        overrides.apply(defaults)
    } else if role_has_controls(user.role) {
        overrides.apply(MemberControls::all(true))
    } else {
        MemberControls::all(true)
    }
}

/// Whether `user_id` may do `control` here. An unknown user may not.
///
/// # Errors
///
/// Returns a read or parse error; callers fail closed on it.
pub async fn user_may(store: &LibraryStore, user_id: i64, control: MemberControl) -> Result<bool> {
    let Some(user) = store.get_user(user_id).await? else {
        return Ok(false);
    };
    Ok(assigned_member_controls(store, &user)
        .await?
        .effective
        .allows(control))
}

/// Replaces the overrides of `user_id`; with none, the user follows the
/// library's default for every control again.
///
/// The caller has already checked that the actor may manage the user. The
/// write is guarded on the role read here ([`set_member_control_overrides_for`]).
///
/// # Errors
///
/// Returns [`LibraryError::NotFound`] for an unknown user, or the errors
/// of [`set_member_control_overrides_for`].
pub async fn set_member_control_overrides(
    store: &LibraryStore,
    user_id: i64,
    overrides: ControlOverrides,
) -> Result<AssignedControls> {
    let Some(user) = store.get_user(user_id).await? else {
        return Err(LibraryError::not_found(EntityKind::User, user_id));
    };
    set_member_control_overrides_for(store, &user, overrides)
        .await
        .map(|(_, assigned)| assigned)
}

/// Replaces the overrides of `user`, as the caller read them when it
/// checked that the actor may manage them; with none, the user follows the
/// library's default for every control again.
///
/// One atomic batch updates the stored row, inserts it when there is none,
/// or deletes it when no control is overridden. Every statement is guarded
/// on the user still having the role in `user`, so a role change made after
/// the caller authorized the write (an Owner promoting a Member to
/// Administrator, say) stops it rather than letting it through under the
/// old authorization.
///
/// # Returns
///
/// The user as read after the write, with the controls that apply to them
/// computed from that same record, so a caller describing both never mixes
/// two roles.
///
/// # Errors
///
/// Returns [`LibraryError::Conflict`] when the user did not have the role
/// in `user` as the batch ran (nothing was written; whether the role
/// changes again afterwards does not matter), [`LibraryError::NotFound`]
/// when the user is gone, or the read or write error.
pub async fn set_member_control_overrides_for(
    store: &LibraryStore,
    user: &UserRecord,
    overrides: ControlOverrides,
) -> Result<(UserRecord, AssignedControls)> {
    let user_id = user.id;
    let role = user.role.as_str();
    let same_role = "EXISTS (SELECT 1 FROM users WHERE id = ? AND role = ?)";
    let now = Utc::now().to_rfc3339();
    let operation_id = format!(
        "patron-controls-{user_id}-{}",
        uuid::Uuid::new_v4().simple()
    );
    // Every statement carries the role guard, and the reply's row counts
    // say whether it held: with overrides, exactly one of the update and
    // the insert touches a row when it did; without, a guarded placeholder
    // insert makes sure the guarded delete has a row to remove.
    let (mut statements, guard_rows): (Vec<_>, &[usize]) = if overrides.is_empty() {
        (
            vec![
                batch::exec(
                    &format!(
                        "INSERT OR IGNORE INTO patron_controls (user_id, controls_json, updated_at) \
                         SELECT ?, '{{}}', ? WHERE {same_role}"
                    ),
                    vec![int(user_id), text(&now), int(user_id), text(role)],
                ),
                batch::exec(
                    &format!("DELETE FROM patron_controls WHERE user_id = ? AND {same_role}"),
                    vec![int(user_id), int(user_id), text(role)],
                ),
            ],
            &[1],
        )
    } else {
        let json = serde_json::to_string(&overrides).map_err(|err| invalid(&err.to_string()))?;
        (
            vec![
                batch::exec(
                    &format!(
                        "UPDATE patron_controls SET controls_json = ?, updated_at = ? \
                         WHERE user_id = ? AND {same_role}"
                    ),
                    vec![
                        text(&json),
                        text(&now),
                        int(user_id),
                        int(user_id),
                        text(role),
                    ],
                ),
                batch::exec(
                    &format!(
                        "INSERT OR IGNORE INTO patron_controls (user_id, controls_json, updated_at) \
                         SELECT ?, ?, ? WHERE {same_role}"
                    ),
                    vec![
                        int(user_id),
                        text(&json),
                        text(&now),
                        int(user_id),
                        text(role),
                    ],
                ),
            ],
            &[0, 1],
        )
    };
    // The user's open Discover page reloads: the controls decide whether it
    // carries prices. A refused write only makes it reload to the same.
    statements.push(bump(LiveTopic::Discover));
    let reply = store
        .execute_host_batch(batch::request(&operation_id, statements))
        .await?;
    let written: u64 = guard_rows
        .iter()
        .map(|index| batch::rows_affected(&reply, *index))
        .sum();
    let Some(current) = store.get_user(user_id).await? else {
        return Err(LibraryError::not_found(EntityKind::User, user_id));
    };
    if written == 0 {
        return Err(LibraryError::Conflict(format!(
            "user {user_id} is no longer {role} as their controls were read; read them again"
        )));
    }
    let assigned = assigned_member_controls(store, &current).await?;
    Ok((current, assigned))
}

/// Changes only the named overrides of `user_id`, keeping every other
/// override as stored ([`change_member_control_overrides_for`]).
///
/// The caller has already checked that the actor may manage the user. The
/// write is guarded on the role read here.
///
/// # Errors
///
/// Returns [`LibraryError::NotFound`] for an unknown user, or the errors
/// of [`change_member_control_overrides_for`].
pub async fn change_member_control_overrides(
    store: &LibraryStore,
    user_id: i64,
    changes: &ControlChanges,
) -> Result<AssignedControls> {
    let Some(user) = store.get_user(user_id).await? else {
        return Err(LibraryError::not_found(EntityKind::User, user_id));
    };
    change_member_control_overrides_for(store, &user, changes)
        .await
        .map(|(_, assigned)| assigned)
}

/// Changes only the named overrides of `user`, as the caller read them
/// when it checked that the actor may manage them.
///
/// Each attempt applies `changes` to the stored row it read and writes the
/// result back in one atomic batch guarded on that row being unchanged and
/// on the user still having the role in `user`. A concurrent edit of
/// another control is therefore kept rather than overwritten, and a role
/// change made after the caller authorized the write stops it. With no
/// override left, the row is deleted and the user follows the library's
/// default for every control again.
///
/// # Returns
///
/// The user as read after the write, with the controls that apply to them
/// computed from that same record.
///
/// # Errors
///
/// Returns [`LibraryError::Conflict`] when the user did not have the role
/// in `user` as the write ran (nothing was written; whether the role
/// changes again afterwards does not matter) or the row keeps changing
/// underneath,
/// [`LibraryError::NotFound`] when the user is gone, or the read or write
/// error.
pub async fn change_member_control_overrides_for(
    store: &LibraryStore,
    user: &UserRecord,
    changes: &ControlChanges,
) -> Result<(UserRecord, AssignedControls)> {
    let user_id = user.id;
    let role = user.role.as_str();
    let same_role = "EXISTS (SELECT 1 FROM users WHERE id = ? AND role = ?)";
    let role_moved = || {
        LibraryError::Conflict(format!(
            "user {user_id} is no longer {role} as their controls were read; read them again"
        ))
    };
    for attempt in 0..4 {
        let row = patron_controls::Entity::find_by_id(user_id)
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        let current = row.as_ref().map(parse_row).transpose()?.unwrap_or_default();
        let next = changes.apply(current);
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(&next).map_err(|err| invalid(&err.to_string()))?;
        let statement = match (&row, next.is_empty()) {
            (_, _) if next == current => None,
            (Some(old), true) => Some(batch::exec(
                &format!(
                    "DELETE FROM patron_controls WHERE user_id = ? AND controls_json = ? \
                     AND {same_role}"
                ),
                vec![
                    int(user_id),
                    text(&old.controls_json),
                    int(user_id),
                    text(role),
                ],
            )),
            (Some(old), false) => Some(batch::exec(
                &format!(
                    "UPDATE patron_controls SET controls_json = ?, updated_at = ? \
                     WHERE user_id = ? AND controls_json = ? AND {same_role}"
                ),
                vec![
                    text(&json),
                    text(&now),
                    int(user_id),
                    text(&old.controls_json),
                    int(user_id),
                    text(role),
                ],
            )),
            (None, _) => Some(batch::exec(
                &format!(
                    "INSERT OR IGNORE INTO patron_controls (user_id, controls_json, updated_at) \
                     SELECT ?, ?, ? WHERE {same_role}"
                ),
                vec![
                    int(user_id),
                    text(&json),
                    text(&now),
                    int(user_id),
                    text(role),
                ],
            )),
        };
        let written = match statement {
            // Nothing to write; the role must still be the one read.
            None => None,
            Some(statement) => {
                let operation_id = format!(
                    "patron-controls-{user_id}-{attempt}-{}",
                    uuid::Uuid::new_v4().simple()
                );
                let reply = store
                    .execute_host_batch(batch::request(
                        &operation_id,
                        vec![statement, bump(LiveTopic::Discover)],
                    ))
                    .await?;
                Some(batch::rows_affected(&reply, 0) == 1)
            }
        };
        let Some(fresh) = store.get_user(user_id).await? else {
            return Err(LibraryError::not_found(EntityKind::User, user_id));
        };
        // A write that went through did so while the role held, whatever
        // the role is now; one that did not, or none at all, needs the
        // role to still be the one read.
        if written != Some(true) && fresh.role != user.role {
            return Err(role_moved());
        }
        if written != Some(false) {
            let assigned = assigned_member_controls(store, &fresh).await?;
            return Ok((fresh, assigned));
        }
    }
    Err(LibraryError::Conflict(format!(
        "the controls of user {user_id} kept changing; retry"
    )))
}

/// The stored state one decision on a control was made from, which a host
/// batch re-checks so that a change made while the batch was being built
/// stops it ([`control_guard`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ControlGuard {
    /// The user (`users.id`).
    user_id: i64,
    /// The user's stored role.
    role: String,
    /// The user's stored overrides, or empty when they have no row.
    overrides_json: String,
    /// Revision of the default document, or 0 when there is none.
    default_revision: i64,
}

impl ControlGuard {
    /// SQL condition, true while the user is active and their role, their
    /// overrides and the library's default are as they were read. Bind
    /// [`ControlGuard::values`] to it in order.
    pub(crate) const SQL: &'static str =
        "EXISTS (SELECT 1 FROM users WHERE id = ? AND status = 'active' AND role = ?) \
         AND COALESCE((SELECT controls_json FROM patron_controls WHERE user_id = ?), '') = ? \
         AND COALESCE((SELECT revision FROM configuration_documents \
         WHERE scope_type = ? AND scope_id = ? AND namespace = ?), 0) = ?";

    /// The values [`ControlGuard::SQL`] binds.
    pub(crate) fn values(&self) -> Vec<bookclerk_plugin_abi::DbValue> {
        vec![
            int(self.user_id),
            text(&self.role),
            int(self.user_id),
            text(&self.overrides_json),
            text(documents::LIBRARY_SCOPE_TYPE),
            text(documents::LIBRARY_SCOPE_ID),
            text(MEMBER_CONTROLS_NAMESPACE),
            int(self.default_revision),
        ]
    }
}

/// Reads whether `user_id` may do `control` and the state that decision
/// rests on.
///
/// # Returns
///
/// The guard when the user may, to re-check inside the write that acts on
/// it; `None` when they may not (an unknown or inactive user, or a
/// control turned off for them).
///
/// # Errors
///
/// Returns a read or parse error; callers fail closed on it.
pub(crate) async fn control_guard(
    store: &LibraryStore,
    user_id: i64,
    control: MemberControl,
) -> Result<Option<ControlGuard>> {
    let Some(user) = store.get_user(user_id).await? else {
        return Ok(None);
    };
    if user.status != UserStatus::Active {
        return Ok(None);
    }
    let default = load_default_member_controls(store).await?;
    let row = patron_controls::Entity::find_by_id(user_id)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let overrides = row
        .as_ref()
        .map_or_else(|| Ok(ControlOverrides::default()), parse_row)?;
    let defaults = default
        .as_ref()
        .map(|document| document.body)
        .unwrap_or_default();
    let allowed = effective_controls(&user, defaults, overrides).allows(control);
    Ok(allowed.then(|| ControlGuard {
        user_id,
        role: user.role.as_str().to_string(),
        overrides_json: row.map(|row| row.controls_json).unwrap_or_default(),
        default_revision: default.map_or(0, |document| document.revision),
    }))
}

/// Parses a stored default document, failing closed on an unknown schema.
fn parse_default(stored: StoredDocument) -> Result<ConfigurationDocument<MemberControls>> {
    if stored.schema_version != MEMBER_CONTROLS_SCHEMA_VERSION {
        return Err(documents::unsupported(
            MEMBER_CONTROLS_NAMESPACE,
            stored.schema_version,
        ));
    }
    let body: MemberControls =
        serde_json::from_str(&stored.document_json).map_err(|err| invalid(&err.to_string()))?;
    Ok(document(stored, body))
}

/// Parses a stored patron's overrides.
fn parse_row(row: &patron_controls::Model) -> Result<ControlOverrides> {
    serde_json::from_str(&row.controls_json).map_err(|err| invalid(&err.to_string()))
}

/// Serializes the default for storage.
fn to_json(controls: &MemberControls) -> Result<String> {
    serde_json::to_string(controls).map_err(|err| invalid(&err.to_string()))
}

/// Error for a document or row that does not parse.
fn invalid(detail: &str) -> LibraryError {
    LibraryError::Invalid(format!("invalid member controls: {detail}"))
}

/// `PATCH /api/users/{id}/controls` body.
// Read by a strict hand-written reader (module `strict`); the serde
// attribute here shapes the schema and matches what that reader takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchUserControls {
    /// The controls to change for this patron and how; a control left out
    /// (or `null`) keeps what it had.
    pub changes: ControlChanges,
}

/// `PATCH /api/users/default-controls` body.
// Read by a strict hand-written reader (module `strict`); the serde
// attribute here shapes the schema and matches what that reader takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchDefaultControls {
    /// The new default of each control to change; a control left out (or
    /// `null`) keeps its stored value.
    pub changes: ControlOverrides,
}

/// Parses the body of `PATCH /api/users/default-controls` from its raw
/// bytes, sans IO, the way the route reads it.
///
/// # Returns
///
/// The new value of each named control; `None` for a control the body
/// leaves out or sets to `null`, which keeps its stored value.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON
/// object with exactly the key `changes`, itself an object of known
/// controls with boolean or `null` values, with no repeated key.
pub fn parse_default_controls_patch(body: &[u8]) -> Result<ControlOverrides> {
    serde_json::from_slice::<PatchDefaultControls>(body)
        .map(|body| body.changes)
        .map_err(|err| invalid(&format!("default controls body: {err}")))
}

/// Parses the body of `PATCH /api/users/{id}/controls` from its raw bytes,
/// sans IO, the way the route reads it.
///
/// # Returns
///
/// The change to each named control; `None` for a control the body leaves
/// out or sets to `null`, which keeps what it had.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON
/// object with exactly the key `changes`, itself an object of known
/// controls whose values are `"on"`, `"off"`, `"default"` or `null`, with
/// no repeated key.
pub fn parse_user_controls_patch(body: &[u8]) -> Result<ControlChanges> {
    serde_json::from_slice::<PatchUserControls>(body)
        .map(|body| body.changes)
        .map_err(|err| invalid(&format!("user controls body: {err}")))
}

/// Strict JSON readers for the controls types.
///
/// A derived reader would also take a struct written as an array
/// (`[true, false, true, true, true, true]`). Controls come from
/// Administrators over the web API and decide what patrons may do, so the
/// readers here take only objects, with no unknown or repeated keys. The
/// `member_controls_request` fuzz target checks them against an
/// independent reading.
pub(crate) mod strict {
    use std::fmt;
    use std::marker::PhantomData;

    use serde::de::{value::MapAccessDeserializer, Deserializer, MapAccess, Visitor};
    use serde::Deserialize;

    use super::{
        allowed, refused, ControlChanges, ControlChoice, ControlOverrides, MemberControls,
        PatchDefaultControls, PatchUserControls,
    };

    /// Reads a JSON object, and only an object, as `T`.
    pub(crate) struct Object<T>(pub(crate) PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    /// [`MemberControls`] as the derived reader takes it from an object.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawControls {
        /// See [`MemberControls::link_accounts`].
        #[serde(default = "allowed")]
        link_accounts: bool,
        /// See [`MemberControls::download`].
        #[serde(default = "allowed")]
        download: bool,
        /// See [`MemberControls::edit_metadata`].
        #[serde(default = "allowed")]
        edit_metadata: bool,
        /// See [`MemberControls::upload`].
        #[serde(default = "refused")]
        upload: bool,
        /// See [`MemberControls::request_books`].
        #[serde(default = "allowed")]
        request_books: bool,
        /// See [`MemberControls::see_prices`].
        #[serde(default = "allowed")]
        see_prices: bool,
    }

    impl<'de> Deserialize<'de> for MemberControls {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            let raw: RawControls = de.deserialize_map(Object(PhantomData))?;
            Ok(Self {
                link_accounts: raw.link_accounts,
                download: raw.download,
                edit_metadata: raw.edit_metadata,
                upload: raw.upload,
                request_books: raw.request_books,
                see_prices: raw.see_prices,
            })
        }
    }

    /// [`ControlOverrides`] as the derived reader takes it from an object.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawOverrides {
        /// See [`ControlOverrides::link_accounts`].
        #[serde(default)]
        link_accounts: Option<bool>,
        /// See [`ControlOverrides::download`].
        #[serde(default)]
        download: Option<bool>,
        /// See [`ControlOverrides::edit_metadata`].
        #[serde(default)]
        edit_metadata: Option<bool>,
        /// See [`ControlOverrides::upload`].
        #[serde(default)]
        upload: Option<bool>,
        /// See [`ControlOverrides::request_books`].
        #[serde(default)]
        request_books: Option<bool>,
        /// See [`ControlOverrides::see_prices`].
        #[serde(default)]
        see_prices: Option<bool>,
    }

    impl<'de> Deserialize<'de> for ControlOverrides {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            let raw: RawOverrides = de.deserialize_map(Object(PhantomData))?;
            Ok(Self {
                link_accounts: raw.link_accounts,
                download: raw.download,
                edit_metadata: raw.edit_metadata,
                upload: raw.upload,
                request_books: raw.request_books,
                see_prices: raw.see_prices,
            })
        }
    }

    /// Reads a [`ControlChoice`] from one of its three strings, and only
    /// from a string (a derived reader would also take `{"on": null}`).
    struct Choice;

    impl Visitor<'_> for Choice {
        type Value = ControlChoice;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("\"on\", \"off\" or \"default\"")
        }

        fn visit_str<E: serde::de::Error>(self, raw: &str) -> Result<ControlChoice, E> {
            match raw {
                "on" => Ok(ControlChoice::On),
                "off" => Ok(ControlChoice::Off),
                "default" => Ok(ControlChoice::Default),
                other => Err(E::unknown_variant(other, &["on", "off", "default"])),
            }
        }
    }

    impl<'de> Deserialize<'de> for ControlChoice {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            de.deserialize_str(Choice)
        }
    }

    /// [`ControlChanges`] as the derived reader takes it from an object.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawChanges {
        /// See [`ControlChanges::link_accounts`].
        #[serde(default)]
        link_accounts: Option<ControlChoice>,
        /// See [`ControlChanges::download`].
        #[serde(default)]
        download: Option<ControlChoice>,
        /// See [`ControlChanges::edit_metadata`].
        #[serde(default)]
        edit_metadata: Option<ControlChoice>,
        /// See [`ControlChanges::upload`].
        #[serde(default)]
        upload: Option<ControlChoice>,
        /// See [`ControlChanges::request_books`].
        #[serde(default)]
        request_books: Option<ControlChoice>,
        /// See [`ControlChanges::see_prices`].
        #[serde(default)]
        see_prices: Option<ControlChoice>,
    }

    impl<'de> Deserialize<'de> for ControlChanges {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            let raw: RawChanges = de.deserialize_map(Object(PhantomData))?;
            Ok(Self {
                link_accounts: raw.link_accounts,
                download: raw.download,
                edit_metadata: raw.edit_metadata,
                upload: raw.upload,
                request_books: raw.request_books,
                see_prices: raw.see_prices,
            })
        }
    }

    /// [`PatchUserControls`] as the derived reader takes it from an object.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawPatchUserControls {
        /// See [`PatchUserControls::changes`].
        changes: ControlChanges,
    }

    impl<'de> Deserialize<'de> for PatchUserControls {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            let raw: RawPatchUserControls = de.deserialize_map(Object(PhantomData))?;
            Ok(Self {
                changes: raw.changes,
            })
        }
    }

    /// [`PatchDefaultControls`] as the derived reader takes it from an
    /// object.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawPatchDefaultControls {
        /// See [`PatchDefaultControls::changes`].
        changes: ControlOverrides,
    }

    impl<'de> Deserialize<'de> for PatchDefaultControls {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            let raw: RawPatchDefaultControls = de.deserialize_map(Object(PhantomData))?;
            Ok(Self {
                changes: raw.changes,
            })
        }
    }
}

#[cfg(test)]
#[path = "member_controls_tests.rs"]
mod tests;
