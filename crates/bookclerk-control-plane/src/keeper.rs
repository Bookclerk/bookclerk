//! One refresh keeper for each single-keeper store account that travelled
//! with its person ("Accounts" in `docs/adr/library-catalog-network.md`).
//!
//! A storefront that declares `credentials = "single_keeper"` (Audible)
//! must not have one login refreshed in several places. When such an
//! account is shared between a library and the person's branch, the branch
//! keeps it: its sign-ins and refreshes are the account's, and it pushes
//! each new sign-in up the person's links (`accounts.update`). The library
//! never saves its own refreshes of it, applies only the branch's pushes,
//! and only ones newer than the last it applied
//! (`account_credential_revisions`).
//!
//! Which side keeps follows from `account_shares`, so no lease row is
//! needed: a library holds a share with the branch node (`node:<id>`), the
//! branch holds one with the library (`link:<library>`). An account with no
//! share stays its own keeper. Which storefronts are single-keeper is the
//! daemon's to decide from the plugins' manifests; these functions take the
//! account as given.

use std::collections::BTreeSet;

use bookclerk_node_proto::CarriedAccount;
use bookclerk_plugin_abi::DbValue;
use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::batch::{self, int, text};
use super::carried_accounts::node_peer;
use crate::entities::{account_credential_revisions, account_shares, encrypted_secrets};
use crate::error::{LibraryError, Result};
use crate::scope::SourceScope;
use crate::secrets::{build_sealed_record, secret_account_type};
use crate::store::LibraryStore;

/// Prefix of an `account_shares.peer` that names a branch node.
const NODE_PEER: &str = "node:";

/// Prefix of an `account_shares.peer` that names a library this install
/// joined.
const LINK_PEER: &str = "link:";

/// Largest read page these functions ask for; smaller when the database
/// plugin's `maxResultRows` is.
const READ_PAGE: u64 = 256;

/// Rows per read page under the database plugin's result limit.
pub(super) fn read_page(store: &LibraryStore) -> u64 {
    match store.db_capabilities().max_result_rows {
        0 => READ_PAGE,
        rows => u64::from(rows).clamp(1, READ_PAGE),
    }
}

/// An account's current sign-in on its keeper ([`sign_in_revision`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignIn {
    /// Milliseconds since the Unix epoch of the account's newest secret
    /// write here: the revision a push of it carries, unless that would
    /// not be above the last one sent.
    pub at: i64,
    /// A non-zero fingerprint of every secret the account holds here (each
    /// one's kind, name, sealed value and write time). Every secret write
    /// seals with a fresh nonce, so any write changes it, even two in the
    /// same millisecond or one whose time went back.
    pub fingerprint: i64,
}

/// The keeper's view of an account's sign-in: when its newest secret was
/// written here and a fingerprint of all of them, or `None` when it has no
/// secret.
///
/// # Errors
///
/// Returns the read error, or [`LibraryError::Invalid`] for a stored time
/// that does not parse.
pub async fn sign_in_revision(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
) -> Result<Option<SignIn>> {
    use sha2::Digest as _;
    let page = read_page(store);
    let mut newest = None;
    let mut digest = sha2::Sha256::new();
    let mut offset = 0_u64;
    loop {
        // Ordered by the rest of the primary key, so pages don't overlap.
        let rows = encrypted_secrets::Entity::find()
            .filter(encrypted_secrets::Column::AccountType.eq(secret_account_type::INTEGRATION))
            .filter(encrypted_secrets::Column::Provider.eq(plugin_key))
            .filter(encrypted_secrets::Column::AccountId.eq(account_id))
            .order_by_asc(encrypted_secrets::Column::Kind)
            .order_by_asc(encrypted_secrets::Column::Name)
            .offset(offset)
            .limit(page)
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
        for row in rows {
            let at = chrono::DateTime::parse_from_rfc3339(&row.updated_at)
                .map_err(|err| LibraryError::Invalid(format!("secret updated_at: {err}")))?
                .timestamp_millis();
            newest = Some(newest.map_or(at, |seen: i64| seen.max(at)));
            // Length-prefixed, so no two secret lists hash the same bytes.
            for part in [
                row.kind.as_bytes(),
                row.name.as_bytes(),
                &row.ciphertext,
                row.cipher_nonce.as_deref().unwrap_or_default(),
                row.updated_at.as_bytes(),
            ] {
                digest.update(u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
                digest.update(part);
            }
        }
        if !full {
            break;
        }
        offset = offset.saturating_add(page);
    }
    let Some(at) = newest else {
        return Ok(None);
    };
    let hash = digest.finalize();
    let mut first = [0_u8; 8];
    first.copy_from_slice(&hash[..8]);
    // 0 means "never sent" on a share.
    let fingerprint = match i64::from_le_bytes(first) {
        0 => 1,
        value => value,
    };
    Ok(Some(SignIn { at, fingerprint }))
}

/// The branch that keeps this account for this library: the node of its
/// earliest-recorded share with a branch, or `None` when no branch holds
/// it (this library keeps it).
///
/// # Errors
///
/// Returns the read error.
pub async fn keeping_branch(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
) -> Result<Option<String>> {
    let first = account_shares::Entity::find()
        .filter(account_shares::Column::PluginKey.eq(plugin_key))
        .filter(account_shares::Column::AccountId.eq(account_id))
        .filter(account_shares::Column::Peer.starts_with(NODE_PEER))
        .order_by_asc(account_shares::Column::SharedAt)
        .order_by_asc(account_shares::Column::Peer)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(first.and_then(|share| share.peer.strip_prefix(NODE_PEER).map(str::to_owned)))
}

/// The branch that has taken over this account's sign-in for this library:
/// its [`keeping_branch`], once that branch has pushed a sign-in here
/// (`accounts.update`). Until then the library still keeps the account
/// itself (saves its own refreshes and takes write-backs), so a branch that
/// was sent the account but could not keep it never leaves it unrefreshed.
///
/// # Errors
///
/// Returns the read error.
pub async fn confirmed_keeping_branch(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
) -> Result<Option<String>> {
    let Some(node_id) = keeping_branch(store, plugin_key, account_id).await? else {
        return Ok(None);
    };
    // One row by its primary key.
    let pushed = account_credential_revisions::Entity::find_by_id((
        plugin_key.to_owned(),
        account_id.to_owned(),
        node_peer(&node_id),
    ))
    .one(store.db())
    .await
    .map_err(LibraryError::Orm)?
    .is_some();
    Ok(pushed.then_some(node_id))
}

/// True when this install keeps the account for the library it joined as
/// `library_id` (it holds a share with that library).
///
/// # Errors
///
/// Returns the read error.
pub async fn keeps_for_link(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
    library_id: &str,
) -> Result<bool> {
    let peer = format!("{LINK_PEER}{library_id}");
    Ok(account_shares::Entity::find()
        .filter(account_shares::Column::PluginKey.eq(plugin_key))
        .filter(account_shares::Column::AccountId.eq(account_id))
        .filter(account_shares::Column::Peer.eq(peer))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .is_some())
}

/// One account this install shares with a library it joined, as the keeper
/// sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptShare {
    /// Provenance-qualified plugin key of the storefront.
    pub plugin_key: String,
    /// Store account id.
    pub account_id: String,
    /// The library id.
    pub library_id: String,
    /// The revision last sent to that library; 0 before the first push.
    pub pushed: i64,
    /// The [`SignIn::fingerprint`] of the sign-in last sent; 0 before the
    /// first push.
    pub observed: i64,
}

impl KeptShare {
    /// The revision to send for `sign_in`, or `None` when that sign-in was
    /// already sent. A sign-in counts as new whenever its fingerprint
    /// differs from the one last sent, and each push carries a revision
    /// above the last one sent (its write time, when that is higher), so
    /// the library takes it even after the clock went back.
    #[must_use]
    pub fn next_revision(&self, sign_in: &SignIn) -> Option<i64> {
        (sign_in.fingerprint != self.observed)
            .then(|| sign_in.at.max(self.pushed.saturating_add(1)))
    }
}

/// Every account this install shares with a library it joined, each library
/// once, with the revision last pushed there.
///
/// # Errors
///
/// Returns the read error.
pub async fn kept_shares(store: &LibraryStore) -> Result<Vec<KeptShare>> {
    let page = read_page(store);
    let mut keys = BTreeSet::new();
    let mut offset = 0_u64;
    loop {
        // Ordered by the primary key, so pages don't overlap.
        let rows = account_shares::Entity::find()
            .filter(account_shares::Column::Peer.starts_with(LINK_PEER))
            .order_by_asc(account_shares::Column::PluginKey)
            .order_by_asc(account_shares::Column::AccountId)
            .order_by_asc(account_shares::Column::Peer)
            .offset(offset)
            .limit(page)
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
        keys.extend(
            rows.into_iter()
                .map(|share| (share.plugin_key, share.account_id, share.peer)),
        );
        if !full {
            break;
        }
        offset = offset.saturating_add(page);
    }
    let mut kept = Vec::with_capacity(keys.len());
    for (plugin_key, account_id, peer) in keys {
        let Some(library_id) = peer.strip_prefix(LINK_PEER) else {
            continue;
        };
        // One row by its primary key.
        let (pushed, observed) = account_credential_revisions::Entity::find_by_id((
            plugin_key.clone(),
            account_id.clone(),
            peer.clone(),
        ))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .map_or((0, 0), |row| (row.revision, row.observed));
        kept.push(KeptShare {
            library_id: library_id.to_owned(),
            plugin_key,
            account_id,
            pushed,
            observed,
        });
    }
    Ok(kept)
}

/// Records that the keeper sent `revision` of the account to the library
/// `library_id` (whether it applied it or already had it), for the sign-in
/// whose fingerprint is `observed` ([`SignIn::fingerprint`]). Never lowers
/// the recorded revision.
///
/// # Errors
///
/// Returns the write error.
pub async fn record_pushed_revision(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
    library_id: &str,
    revision: i64,
    observed: i64,
) -> Result<()> {
    let peer = format!("{LINK_PEER}{library_id}");
    let now = Utc::now().to_rfc3339();
    let statements = revision_statements(
        plugin_key,
        account_id,
        &peer,
        (revision, observed),
        &now,
        None,
    );
    let operation_id = format!("keeper-pushed-{}", uuid::Uuid::new_v4());
    store
        .execute_host_batch(batch::request(&operation_id, statements.to_vec()))
        .await?;
    Ok(())
}

/// The two statements that raise one share's revision to `revision`, with
/// its `observed` sign-in fingerprint (update, then insert), each applied only
/// while `guard` holds and the stored revision is lower.
fn revision_statements(
    plugin_key: &str,
    account_id: &str,
    peer: &str,
    (revision, observed): (i64, i64),
    now: &str,
    guard: Option<(&str, Vec<DbValue>)>,
) -> [bookclerk_plugin_abi::TypedDbStatement; 2] {
    let (guard_sql, guard_binds) = guard.map_or((String::new(), Vec::new()), |(sql, binds)| {
        (format!(" AND {sql}"), binds)
    });
    let mut update = vec![
        int(revision),
        int(observed),
        text(now),
        text(plugin_key),
        text(account_id),
        text(peer),
        int(revision),
    ];
    update.extend(guard_binds.iter().cloned());
    let mut insert = vec![
        text(plugin_key),
        text(account_id),
        text(peer),
        int(revision),
        int(observed),
        text(now),
        text(plugin_key),
        text(account_id),
    ];
    insert.extend(guard_binds);
    [
        batch::exec(
            &format!(
                "UPDATE account_credential_revisions SET revision = ?, observed = ?, \
                 refresh_wanted_at = NULL, updated_at = ? \
                 WHERE plugin_key = ? AND account_id = ? AND peer = ? AND revision < ?{guard_sql}"
            ),
            update,
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO account_credential_revisions \
                 (plugin_key, account_id, peer, revision, observed, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ? WHERE EXISTS ( \
                    SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ?){guard_sql}"
            ),
            insert,
        ),
    ]
}

/// Asks the branch that keeps this account for this library to refresh
/// its sign-in now: one of the library's own guest calls found the access
/// token expired and, the account being kept elsewhere, could not refresh
/// it here (`refresh_kept_elsewhere`). Marks the keeper's `node:` row
/// (`refresh_wanted_at`); the keeper reads the marks over its link
/// ([`refreshes_wanted_from`]) and the next push that applies clears it.
///
/// No lock or check that the keeper is online: it reads the mark whenever
/// it next connects, and refreshes ahead of expiry on its own anyway.
///
/// # Returns
///
/// True when a keeper's row was marked (false when no branch has pushed a
/// sign-in for the account here, so the library still keeps it itself).
///
/// # Errors
///
/// Returns the write error.
pub async fn request_keeper_refresh(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let reply = store
        .execute_host_batch(batch::request(
            &format!("keeper-refresh-wanted-{}", uuid::Uuid::new_v4()),
            vec![batch::exec(
                "UPDATE account_credential_revisions SET refresh_wanted_at = ? \
                 WHERE plugin_key = ? AND account_id = ? AND peer LIKE 'node:%' \
                 AND refresh_wanted_at IS NULL",
                vec![text(&now), text(plugin_key), text(account_id)],
            )],
        ))
        .await?;
    if batch::rows_affected(&reply, 0) > 0 {
        return Ok(true);
    }
    // Already asked: still a keeper's row.
    let asked = account_credential_revisions::Entity::find()
        .filter(account_credential_revisions::Column::PluginKey.eq(plugin_key))
        .filter(account_credential_revisions::Column::AccountId.eq(account_id))
        .filter(account_credential_revisions::Column::Peer.starts_with(NODE_PEER))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .is_some();
    Ok(asked)
}

/// One account a library asks its keeper branch to refresh
/// ([`request_keeper_refresh`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshWanted {
    /// Provenance-qualified plugin key of the storefront.
    pub plugin_key: String,
    /// Store account id.
    pub account_id: String,
}

/// The accounts this library asks the branch `node_id` to refresh now,
/// oldest request first, at most one read page (`read_page`); the rest
/// are answered once pushes clear these.
///
/// # Errors
///
/// Returns the read error.
pub async fn refreshes_wanted_from(
    store: &LibraryStore,
    node_id: &str,
) -> Result<Vec<RefreshWanted>> {
    let rows = account_credential_revisions::Entity::find()
        .filter(account_credential_revisions::Column::Peer.eq(node_peer(node_id)))
        .filter(account_credential_revisions::Column::RefreshWantedAt.is_not_null())
        .order_by_asc(account_credential_revisions::Column::RefreshWantedAt)
        .order_by_asc(account_credential_revisions::Column::PluginKey)
        .order_by_asc(account_credential_revisions::Column::AccountId)
        .limit(read_page(store))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(rows
        .into_iter()
        .map(|row| RefreshWanted {
            plugin_key: row.plugin_key,
            account_id: row.account_id,
        })
        .collect())
}

/// What [`apply_keeper_update`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeeperUpdate {
    /// The account's secrets here now hold the pushed sign-in.
    Applied,
    /// This revision, or a newer one, was already applied from the branch.
    Stale,
    /// The account is not `user_id`'s here, or not shared with the branch.
    NotShared,
}

/// Applies a keeper branch's push of one account's newest sign-in.
///
/// One atomic batch replaces the account's secrets (re-sealed with this
/// install's key) and records `revision`, every statement applied only
/// while the account is linked to `user_id` (the branch's owner), shared
/// with the branch `node_id`, and `revision` is above the last one applied
/// from it. So a push that lost a race with a newer one, or that arrives
/// after the person disconnected the account, changes nothing.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a revision that is not positive or
/// an account without secrets, a seal error, or a read or write error.
pub async fn apply_keeper_update(
    store: &LibraryStore,
    user_id: i64,
    node_id: &str,
    account: &CarriedAccount,
    revision: i64,
) -> Result<KeeperUpdate> {
    if revision <= 0 {
        return Err(LibraryError::Invalid(
            "keeper revision must be positive".into(),
        ));
    }
    if account.secrets.is_empty() {
        return Err(LibraryError::Invalid(
            "a pushed sign-in carries no secret".into(),
        ));
    }
    let peer = node_peer(node_id);
    let guard = "plugin_key = ? AND account_id = ? \
                 AND EXISTS (SELECT 1 FROM account_links WHERE plugin_key = ? AND account_id = ? \
                    AND identity_id IN (SELECT id FROM portal_identities WHERE user_id = ?)) \
                 AND EXISTS (SELECT 1 FROM account_shares WHERE plugin_key = ? AND account_id = ? \
                    AND peer = ?) \
                 AND ? > COALESCE((SELECT revision FROM account_credential_revisions \
                    WHERE plugin_key = ? AND account_id = ? AND peer = ?), 0)";
    let guard_binds = || {
        vec![
            text(&account.plugin_key),
            text(&account.account_id),
            text(&account.plugin_key),
            text(&account.account_id),
            int(user_id),
            text(&account.plugin_key),
            text(&account.account_id),
            text(&peer),
            int(revision),
            text(&account.plugin_key),
            text(&account.account_id),
            text(&peer),
        ]
    };
    // Each statement runs its guard against `accounts`, so the account's
    // own row names it.
    let held = format!("EXISTS (SELECT 1 FROM accounts WHERE {guard})");
    let now = Utc::now().to_rfc3339();
    let mut statements = Vec::new();
    let mut records = Vec::new();
    for secret in &account.secrets {
        let record = build_sealed_record(
            secret.value.expose(),
            &secret.kind,
            &account.plugin_key,
            secret_account_type::INTEGRATION,
            &account.account_id,
            &secret.name,
        )?;
        let sealed = vec![
            text(&record.format),
            batch::blob(&record.ciphertext),
            batch::text_opt(record.cipher_algorithm.as_deref()),
            batch::blob_opt(record.cipher_nonce.as_deref()),
        ];
        let names = vec![
            text(&record.kind),
            text(&account.plugin_key),
            text(secret_account_type::INTEGRATION),
            text(&account.account_id),
            text(&record.name),
        ];
        let mut update = sealed.clone();
        update.push(text(&now));
        update.extend(names.clone());
        update.extend(guard_binds());
        statements.push(batch::exec(
            &format!(
                "UPDATE encrypted_secrets SET format = ?, ciphertext = ?, cipher_algorithm = ?, \
                 cipher_nonce = ?, kdf_algorithm = NULL, kdf_salt = NULL, kdf_m_cost = NULL, \
                 kdf_t_cost = NULL, kdf_p_cost = NULL, updated_at = ? \
                 WHERE kind = ? AND provider = ? AND account_type = ? AND account_id = ? \
                 AND name = ? AND {held}"
            ),
            update,
        ));
        let mut insert = names;
        insert.extend(sealed);
        insert.push(text(&now));
        insert.push(text(&now));
        insert.extend(guard_binds());
        statements.push(batch::exec(
            &format!(
                "INSERT OR IGNORE INTO encrypted_secrets \
                 (kind, provider, account_type, account_id, name, format, ciphertext, \
                  cipher_algorithm, cipher_nonce, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ? WHERE {held}"
            ),
            insert,
        ));
        records.push(record);
    }
    // The revision goes last: once it is raised, the guard no longer holds.
    let revision_index = statements.len();
    statements.extend(revision_statements(
        &account.plugin_key,
        &account.account_id,
        &peer,
        (revision, 0),
        &now,
        Some((&held, guard_binds())),
    ));
    let operation_id = format!("keeper-update-{}", uuid::Uuid::new_v4());
    let reply = store
        .execute_host_batch(batch::request(&operation_id, statements))
        .await?;
    for record in &records {
        crate::secrets::forget_cached_secret(record);
    }
    let raised = batch::rows_affected(&reply, revision_index)
        + batch::rows_affected(&reply, revision_index + 1);
    if raised > 0 {
        return Ok(KeeperUpdate::Applied);
    }
    let applied = account_credential_revisions::Entity::find()
        .filter(account_credential_revisions::Column::PluginKey.eq(&account.plugin_key))
        .filter(account_credential_revisions::Column::AccountId.eq(&account.account_id))
        .filter(account_credential_revisions::Column::Peer.eq(&peer))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .is_some_and(|row| row.revision >= revision);
    Ok(if applied {
        KeeperUpdate::Stale
    } else {
        KeeperUpdate::NotShared
    })
}

/// When `rfc3339` was, in milliseconds since the Unix epoch.
fn millis(rfc3339: &str) -> Result<i64> {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|at| at.timestamp_millis())
        .map_err(|err| LibraryError::Invalid(format!("shared_at: {err}")))
}

/// The share row of `account` with `peer`, if there is one.
async fn share_with(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
    peer: &str,
) -> Result<Option<account_shares::Model>> {
    account_shares::Entity::find()
        .filter(account_shares::Column::PluginKey.eq(plugin_key))
        .filter(account_shares::Column::AccountId.eq(account_id))
        .filter(account_shares::Column::Peer.eq(peer))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)
}

/// True when two copies of an account hold the same secrets (each kind,
/// name and value), in any order.
fn same_secrets(a: &CarriedAccount, b: &CarriedAccount) -> bool {
    let key = |account: &CarriedAccount| {
        account
            .secrets
            .iter()
            .map(|secret| {
                (
                    secret.kind.clone(),
                    secret.name.clone(),
                    secret.value.expose().to_vec(),
                )
            })
            .collect::<BTreeSet<_>>()
    };
    a.secrets.len() == b.secrets.len() && key(a) == key(b)
}

/// The library's own sign-in to answer a keeper branch's push with instead
/// of applying it ([`KeeperUpdate`]'s first-push race, issue 964).
///
/// Until a branch's first push of an account is applied, the library keeps
/// the account itself and saves its own refreshes. A first push made from
/// the copy the library sent (or a refresh of it) would then replace a
/// newer refresh the library saved since. So the first push is answered
/// with the library's sign-in when all of these hold: no push from the
/// branch was applied yet, the library's secrets were written after it
/// last sent the account to the branch, and the pushed secrets differ from
/// the library's. The branch takes the library's sign-in when its own copy
/// is still the one it was sent ([`still_as_received`]), and pushes it
/// back, which then matches and is applied; otherwise it pushes its own
/// again marked as kept on purpose, which is applied.
///
/// # Returns
///
/// The library's copy of the account to send back, or `None` to apply the
/// push as usual.
///
/// # Errors
///
/// Returns a read or unseal error.
pub async fn keeper_reconcile(
    store: &LibraryStore,
    user_id: i64,
    node_id: &str,
    account: &CarriedAccount,
) -> Result<Option<CarriedAccount>> {
    let (plugin_key, account_id) = (account.plugin_key.as_str(), account.account_id.as_str());
    let peer = node_peer(node_id);
    // One row by its primary key.
    let pushed_before = account_credential_revisions::Entity::find_by_id((
        plugin_key.to_owned(),
        account_id.to_owned(),
        peer.clone(),
    ))
    .one(store.db())
    .await
    .map_err(LibraryError::Orm)?
    .is_some();
    if pushed_before {
        return Ok(None);
    }
    let Some(share) = share_with(store, plugin_key, account_id, &peer).await? else {
        return Ok(None);
    };
    let Some(sign_in) = sign_in_revision(store, plugin_key, account_id).await? else {
        return Ok(None);
    };
    if sign_in.at <= millis(&share.shared_at)? {
        return Ok(None);
    }
    let keep = |key: &str, id: &str| key == plugin_key && id == account_id;
    let Some(own) = super::accounts_to_carry_where(store, user_id, &keep)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    Ok((!same_secrets(&own, account)).then_some(own))
}

/// True when this install's copy of an account it received from the
/// library `library_id` is still the one it was sent: none of its secrets
/// was written after the account last arrived from there.
///
/// # Errors
///
/// Returns a read error, or [`LibraryError::Invalid`] for a stored time
/// that does not parse.
pub async fn still_as_received(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
    library_id: &str,
) -> Result<bool> {
    let peer = format!("{LINK_PEER}{library_id}");
    let Some(share) = share_with(store, plugin_key, account_id, &peer).await? else {
        return Ok(false);
    };
    let arrived = millis(&share.shared_at)?;
    Ok(sign_in_revision(store, plugin_key, account_id)
        .await?
        .is_none_or(|sign_in| sign_in.at <= arrived))
}

/// Takes the library's sign-in of an account it answered a first push
/// with ([`keeper_reconcile`]) as this install's own.
///
/// One atomic batch writes each of the library's secrets (re-sealed with
/// this install's key), every statement applied only while the account is
/// still shared with the library `library_id` and none of its secrets here
/// was written after the account last arrived from there, other than by
/// this batch. So a sign-in or refresh made here meanwhile is kept, and
/// the caller pushes it instead.
///
/// # Returns
///
/// True when the library's sign-in was taken.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for an account without secrets, a
/// seal error, or a read or write error.
pub async fn adopt_library_sign_in(
    store: &LibraryStore,
    library_id: &str,
    account: &CarriedAccount,
) -> Result<bool> {
    if account.secrets.is_empty() {
        return Err(LibraryError::Invalid(
            "the library's sign-in carries no secret".into(),
        ));
    }
    let peer = format!("{LINK_PEER}{library_id}");
    let Some(share) = share_with(store, &account.plugin_key, &account.account_id, &peer).await?
    else {
        return Ok(false);
    };
    let now = Utc::now().to_rfc3339();
    // `updated_at` values are RFC 3339 UTC text written the same way, so
    // they order as text; this batch's own writes carry `now`.
    let held = "EXISTS (SELECT 1 FROM account_shares WHERE plugin_key = ? AND account_id = ? \
                AND peer = ? AND shared_at = ?) \
                AND NOT EXISTS (SELECT 1 FROM encrypted_secrets WHERE provider = ? \
                AND account_type = ? AND account_id = ? AND updated_at > ? AND updated_at <> ?)";
    let held_binds = || {
        vec![
            text(&account.plugin_key),
            text(&account.account_id),
            text(&peer),
            text(&share.shared_at),
            text(&account.plugin_key),
            text(secret_account_type::INTEGRATION),
            text(&account.account_id),
            text(&share.shared_at),
            text(&now),
        ]
    };
    let mut statements = Vec::new();
    let mut records = Vec::new();
    for secret in &account.secrets {
        let record = build_sealed_record(
            secret.value.expose(),
            &secret.kind,
            &account.plugin_key,
            secret_account_type::INTEGRATION,
            &account.account_id,
            &secret.name,
        )?;
        let sealed = vec![
            text(&record.format),
            batch::blob(&record.ciphertext),
            batch::text_opt(record.cipher_algorithm.as_deref()),
            batch::blob_opt(record.cipher_nonce.as_deref()),
        ];
        let names = vec![
            text(&record.kind),
            text(&account.plugin_key),
            text(secret_account_type::INTEGRATION),
            text(&account.account_id),
            text(&record.name),
        ];
        let mut update = sealed.clone();
        update.push(text(&now));
        update.extend(names.clone());
        update.extend(held_binds());
        statements.push(batch::exec(
            &format!(
                "UPDATE encrypted_secrets SET format = ?, ciphertext = ?, cipher_algorithm = ?, \
                 cipher_nonce = ?, kdf_algorithm = NULL, kdf_salt = NULL, kdf_m_cost = NULL, \
                 kdf_t_cost = NULL, kdf_p_cost = NULL, updated_at = ? \
                 WHERE kind = ? AND provider = ? AND account_type = ? AND account_id = ? \
                 AND name = ? AND {held}"
            ),
            update,
        ));
        let mut insert = names;
        insert.extend(sealed);
        insert.push(text(&now));
        insert.push(text(&now));
        insert.extend(held_binds());
        statements.push(batch::exec(
            &format!(
                "INSERT OR IGNORE INTO encrypted_secrets \
                 (kind, provider, account_type, account_id, name, format, ciphertext, \
                  cipher_algorithm, cipher_nonce, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ? WHERE {held}"
            ),
            insert,
        ));
        records.push(record);
    }
    let count = statements.len();
    let operation_id = format!("keeper-adopt-{}", uuid::Uuid::new_v4());
    let reply = store
        .execute_host_batch(batch::request(&operation_id, statements))
        .await?;
    for record in &records {
        crate::secrets::forget_cached_secret(record);
    }
    Ok((0..count).any(|index| batch::rows_affected(&reply, index) > 0))
}

/// Keeper reads and requests on a storefront's [`SourceScope`].
///
/// These were inherent methods of the scope. They read and write the
/// keeper records this module owns ([`confirmed_keeping_branch`],
/// [`request_keeper_refresh`]), which sit above the store, so they live
/// here as an extension of the scope rather than in `bookclerk-library`,
/// which may not name this crate. Import the trait to call them.
pub trait SourceScopeKeeper {
    /// The branch that keeps this account's login fresh for this library
    /// (the branch it was shared with, once that branch has pushed a
    /// sign-in here; see [`confirmed_keeping_branch`]), or `None` when
    /// this install keeps it. For a single-keeper storefront the host then
    /// saves none of its own refreshes of the account: the branch pushes
    /// them.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    fn keeping_branch(
        &self,
        account_id: &str,
    ) -> impl std::future::Future<Output = Result<Option<String>>> + Send;

    /// Asks the branch that keeps this account's sign-in for this library
    /// to refresh it now ([`request_keeper_refresh`]): a guest call found
    /// the access token expired and was told not to refresh it here.
    ///
    /// # Returns
    ///
    /// True when a keeper was asked.
    ///
    /// # Errors
    ///
    /// Returns the write error.
    fn request_keeper_refresh(
        &self,
        account_id: &str,
    ) -> impl std::future::Future<Output = Result<bool>> + Send;
}

impl SourceScopeKeeper for SourceScope {
    async fn keeping_branch(&self, account_id: &str) -> Result<Option<String>> {
        confirmed_keeping_branch(self.store(), self.plugin_key(), account_id).await
    }

    async fn request_keeper_refresh(&self, account_id: &str) -> Result<bool> {
        request_keeper_refresh(self.store(), self.plugin_key(), account_id).await
    }
}
