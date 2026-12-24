//! One refresh of a store sign-in at a time, before the call that uses it.
//!
//! A storefront guest that finds its access token expired renews it with the
//! refresh token it was sent. When two calls were sent the same sign-in, both
//! renew it, and the host keeps only the first answer
//! ([`SourceScope::replace_refreshed_credentials`]): a store whose refresh
//! tokens are single-use then loses the one it issued last, and may revoke
//! the sign-in for presenting the old one twice.
//!
//! So every call that uses this install's own sign-in (scans, downloads,
//! quality checks, personal state) takes it from [`ready_sign_in`]. When the
//! access token is due ([`REFRESH_AHEAD`]), that loads the sign-in, renews it
//! through `refreshCredentials` and stores the answer while holding the
//! account's [`RefreshLease`], which a branch's keeper and metadata lookups
//! take too. The lease is never held while the call itself runs, so a long
//! scan or download holds no one up.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bookclerk_library::{LibraryStore, SourceScope};
use bookclerk_source::abi::credentials_to_bytes;
use bookclerk_source::CredentialRefresh;
use sha2::{Digest, Sha256};

/// How long before its access token expires a sign-in is renewed.
pub(crate) const REFRESH_AHEAD: Duration = Duration::from_secs(30 * 60);

/// How long a sign-in whose expiry the store did not say is used before the
/// guest is asked again.
const RECHECK: Duration = Duration::from_secs(15 * 60);

/// The refresh ends before an idle guest does, and before its lease would
/// lapse unrenewed.
const _: () = {
    let longest = 2 * READ_LIMIT.as_secs()
        + REFRESH_START.as_secs()
        + REFRESH_LIMIT.as_secs()
        + SAVE_LIMIT.as_secs();
    assert!(longest < crate::STOREFRONT_IDLE_TIMEOUT.as_secs());
    assert!(WAKE_LIMIT.as_secs() + longest + LEASE_SPARE.as_secs() <= LEASE_TTL.as_secs());
};

/// How long a sign-in is used as stored after a refresh failed, and the
/// least time between two refreshes of one sign-in.
const RETRY: Duration = Duration::from_secs(60);

/// How long a node holds an account's lease without renewing it. It covers a
/// whole refresh, starting a sleeping guest and reads and saves that hang
/// included, with [`LEASE_SPARE`] left over.
/// So a node that cannot reach the library to renew the lease still has the
/// account to itself until its guest has answered. A node that dies during a
/// refresh leaves the stored sign-in in use for that long.
const LEASE_TTL: Duration = Duration::from_secs(7 * 60);

/// Longest taking a lease may last. Its time runs from before the library is
/// asked, so one that took longer to get no longer covers a whole refresh.
const LEASE_SPARE: Duration = Duration::from_secs(60);

/// How often a held lease is renewed.
const LEASE_RENEW: Duration = Duration::from_secs(30);

/// Longest a refresh waits for a sleeping storefront to start. The start
/// carries on without it, so the next refresh finds the guest running.
pub(crate) const WAKE_LIMIT: Duration = Duration::from_secs(60);

/// Longest each of the two reads before the guest is asked may take: which
/// sign-in to renew, and who keeps it.
const READ_LIMIT: Duration = Duration::from_secs(10);

/// Longest a refresh may take to start at the guest while its lease is held:
/// only a guest that is still opening makes it wait.
pub(crate) const REFRESH_START: Duration = Duration::from_secs(30);

/// Longest a guest may take to answer `refreshCredentials` before the host
/// drops the call: a store that never answers must not hold the account's
/// lease for good. It is past [`READY_WAIT`], since the store may already
/// have used the old token up, and only the answer has the new one. With
/// [`REFRESH_START`] and [`SAVE_LIMIT`] it stays under the storefront's idle
/// timeout, so a refresh nobody waits for ends before its guest is put to
/// sleep.
pub(crate) const REFRESH_LIMIT: Duration = Duration::from_secs(3 * 60);

/// How long a renewed sign-in is offered to a library that cannot store it.
pub(crate) const SAVE_LIMIT: Duration = Duration::from_secs(60);

/// Longest a call waits for its sign-in, and [`RefreshLease::take`] for
/// other refreshes of it. The call then goes ahead with the stored sign-in,
/// while a refresh already running finishes and stores its answer.
const READY_WAIT: Duration = Duration::from_secs(150);

/// Pause between two attempts to take a lease another node holds.
const LEASE_POLL: Duration = Duration::from_millis(500);

/// The library lease one account's refresh runs under.
pub(crate) fn refresh_lease_name(plugin_key: &str, account_id: &str) -> String {
    format!("account.refresh.{plugin_key}.{account_id}")
}

/// This process's holder name for refresh leases.
fn refresh_holder() -> &'static str {
    static HOLDER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOLDER.get_or_init(|| format!("process:{}", uuid::Uuid::new_v4()))
}

/// The right to refresh one account's sign-in, held from reading it until
/// the renewed one is stored.
///
/// It is the account's process-wide lock
/// ([`bookclerk_source::account_refresh_lock`]) plus a library lease, since
/// the nodes of one library share its accounts. Renewed while it is held;
/// give it back with [`Self::release`]. A lease that is only dropped (its
/// task panicked) expires on its own.
#[derive(Debug)]
pub struct RefreshLease {
    /// The process-wide lock.
    _process: tokio::sync::OwnedMutexGuard<()>,
    /// The library the lease lives in.
    store: LibraryStore,
    /// The lease row held.
    lease: bookclerk_control_plane::LibraryLease,
    /// Renews the lease every [`LEASE_RENEW`]; aborted on drop.
    renewing: tokio::task::JoinHandle<()>,
}

impl Drop for RefreshLease {
    fn drop(&mut self) {
        self.renewing.abort();
    }
}

impl RefreshLease {
    /// Takes the library lease at once, for a caller that already holds the
    /// account's process-wide lock.
    ///
    /// # Arguments
    ///
    /// * `store` - The library the account belongs to.
    /// * `plugin_key` - The storefront's PluginKey.
    /// * `account_id` - The account.
    /// * `process` - The account's held process-wide lock.
    ///
    /// # Returns
    ///
    /// `None` when another node holds the lease.
    ///
    /// # Errors
    ///
    /// Returns an error when the lease cannot be read or written.
    pub(crate) async fn try_take(
        store: &LibraryStore,
        plugin_key: &str,
        account_id: &str,
        process: tokio::sync::OwnedMutexGuard<()>,
    ) -> bookclerk_library::Result<Option<Self>> {
        Self::attempt(store, plugin_key, account_id, process)
            .await
            .map(Result::ok)
    }

    /// Takes the account's lease, waiting up to two and a half minutes for
    /// other refreshes of it, in this process and on other nodes, to end.
    ///
    /// # Arguments
    ///
    /// * `store` - The library the account belongs to.
    /// * `plugin_key` - The storefront's PluginKey.
    /// * `account_id` - The account.
    ///
    /// # Returns
    ///
    /// `None` when another refresh still runs after the wait.
    ///
    /// # Errors
    ///
    /// Returns an error when the lease cannot be read or written.
    pub async fn take(
        store: &LibraryStore,
        plugin_key: &str,
        account_id: &str,
    ) -> bookclerk_library::Result<Option<Self>> {
        let give_up = tokio::time::Instant::now() + READY_WAIT;
        match process_lock(plugin_key, account_id, give_up).await {
            Some(process) => Self::poll(store, plugin_key, account_id, process, give_up).await,
            None => Ok(None),
        }
    }

    /// Tries for the library lease until `give_up`, holding the account's
    /// process-wide lock; `None` when another node still has it then.
    async fn poll(
        store: &LibraryStore,
        plugin_key: &str,
        account_id: &str,
        mut process: tokio::sync::OwnedMutexGuard<()>,
        give_up: tokio::time::Instant,
    ) -> bookclerk_library::Result<Option<Self>> {
        loop {
            match Self::attempt(store, plugin_key, account_id, process).await? {
                Ok(lease) => return Ok(Some(lease)),
                Err(_) if tokio::time::Instant::now() >= give_up => return Ok(None),
                Err(held) => process = held,
            }
            tokio::time::sleep(LEASE_POLL).await;
        }
    }

    /// One attempt at the library lease; hands `process` back when another
    /// node holds it.
    async fn attempt(
        store: &LibraryStore,
        plugin_key: &str,
        account_id: &str,
        process: tokio::sync::OwnedMutexGuard<()>,
    ) -> bookclerk_library::Result<Result<Self, tokio::sync::OwnedMutexGuard<()>>> {
        let name = refresh_lease_name(plugin_key, account_id);
        let asked = tokio::time::Instant::now();
        let taken =
            bookclerk_control_plane::acquire_lease(store, &name, refresh_holder(), LEASE_TTL)
                .await?;
        let Some(lease) = taken else {
            return Ok(Err(process));
        };
        if !covers_a_refresh(asked) {
            // Best effort: a lease not given back expires on its own.
            let _ = bookclerk_control_plane::release_lease(store, &lease).await;
            return Err(bookclerk_library::LibraryError::Unavailable(
                "the library took too long to grant a sign-in refresh lease".to_owned(),
            ));
        }
        let renewing = {
            let (store, lease) = (store.clone(), lease.clone());
            bookclerk_config::task::spawn(async move {
                loop {
                    tokio::time::sleep(LEASE_RENEW).await;
                    match bookclerk_control_plane::renew_fenced_lease(&store, &lease, LEASE_TTL)
                        .await
                    {
                        Ok(true) => {}
                        Ok(false) => {
                            tracing::warn!(lease = %lease.name, "another node took a refresh lease over");
                            return;
                        }
                        Err(err) => {
                            tracing::warn!(lease = %lease.name, error = %err, "refresh lease not renewed");
                        }
                    }
                }
            })
        };
        Ok(Ok(Self {
            _process: process,
            store: store.clone(),
            lease,
            renewing,
        }))
    }

    /// Gives the lease back, so the next refresh need not wait for it to
    /// expire. A failure is logged; the lease then expires on its own.
    pub async fn release(self) {
        self.renewing.abort();
        if let Err(err) = bookclerk_control_plane::release_lease(&self.store, &self.lease).await {
            tracing::warn!(lease = %self.lease.name, error = %err, "refresh lease not released");
        }
    }
}

/// True when a lease asked for at `asked` and answered now still outlasts a
/// refresh that starts now.
fn covers_a_refresh(asked: tokio::time::Instant) -> bool {
    asked.elapsed() < LEASE_SPARE
}

/// The account's process-wide refresh lock, or `None` when another refresh
/// in this process still holds it at `give_up`.
async fn process_lock(
    plugin_key: &str,
    account_id: &str,
    give_up: tokio::time::Instant,
) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    let lock = bookclerk_source::account_refresh_lock(plugin_key, account_id);
    tokio::time::timeout_at(give_up, lock.lock_owned())
        .await
        .ok()
}

/// The current time in UTC Unix milliseconds.
fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

/// `wait` in whole milliseconds.
fn millis(wait: Duration) -> u64 {
    u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)
}

/// When a sign-in found or made fresh at `now` is next due a refresh.
///
/// # Arguments
///
/// * `now` - UTC Unix milliseconds.
/// * `valid_until` - When its access token expires, UTC Unix milliseconds;
///   `None` when the store does not say.
///
/// # Returns
///
/// UTC Unix milliseconds: [`REFRESH_AHEAD`] before the expiry, or half-way
/// to it for a token that lives less than twice that (it would otherwise be
/// renewed before every call), and never sooner than [`RETRY`].
fn next_due(now: u64, valid_until: Option<u64>) -> u64 {
    let wait = valid_until.map_or(millis(RECHECK), |until| {
        let left = until.saturating_sub(now);
        if left > millis(REFRESH_AHEAD).saturating_mul(2) {
            left - millis(REFRESH_AHEAD)
        } else {
            left / 2
        }
    });
    now.saturating_add(wait.max(millis(RETRY)))
}

/// What one storefront session knows about its accounts' sign-ins: when each
/// is next due a refresh.
pub(crate) struct SignIns {
    /// Longest a call waits for its sign-in ([`READY_WAIT`]).
    wait: Duration,
    /// By account id, the SHA-256 of the sign-in last looked at and when it
    /// is due (UTC Unix milliseconds). Another sign-in is due at once.
    due: Mutex<HashMap<String, ([u8; 32], u64)>>,
    /// The guest does not implement `refreshCredentials`: it is not asked
    /// again.
    unsupported: AtomicBool,
}

impl Default for SignIns {
    fn default() -> Self {
        Self {
            wait: READY_WAIT,
            due: Mutex::default(),
            unsupported: AtomicBool::new(false),
        }
    }
}

impl SignIns {
    /// `credentials`, the stored sign-in of `account_id`, with when it is due.
    fn ready(&self, account_id: &str, credentials: Vec<u8>) -> ReadySignIn {
        ReadySignIn {
            due_at: self.due_at(account_id, &credentials),
            credentials,
        }
    }

    /// When `credentials` is next due a refresh, `0` when nothing is known
    /// about it.
    fn due_at(&self, account_id: &str, credentials: &[u8]) -> u64 {
        if self.unsupported.load(Ordering::Relaxed) {
            return u64::MAX;
        }
        let Ok(due) = self.due.lock() else {
            return 0;
        };
        match due.get(account_id) {
            Some((digest, at)) if digest[..] == Sha256::digest(credentials)[..] => *at,
            _ => 0,
        }
    }

    /// Records when `credentials` is next due.
    fn record(&self, account_id: &str, credentials: &[u8], at: u64) {
        if let Ok(mut due) = self.due.lock() {
            due.insert(
                account_id.to_string(),
                (Sha256::digest(credentials).into(), at),
            );
        }
    }
}

/// A sign-in to send with a guest call.
#[derive(Clone)]
pub(crate) struct ReadySignIn {
    /// The credential blob as the guest receives it.
    pub(crate) credentials: Vec<u8>,
    /// When it is next due a refresh, UTC Unix milliseconds.
    due_at: u64,
}

impl std::fmt::Debug for ReadySignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadySignIn")
            .field("due_at", &self.due_at)
            .finish_non_exhaustive()
    }
}

impl ReadySignIn {
    /// A sign-in the host does not refresh ahead: a library handed it with
    /// a job, a branch keeps it, or it could not be stored.
    pub(crate) fn as_stored(credentials: Vec<u8>) -> Self {
        Self {
            credentials,
            due_at: u64::MAX,
        }
    }

    /// A sign-in the guest just renewed during a call, so its expiry is not
    /// known yet.
    pub(crate) fn just_renewed(credentials: Vec<u8>) -> Self {
        Self {
            credentials,
            due_at: now_ms().saturating_add(millis(RECHECK)),
        }
    }

    /// A sign-in that is due a refresh now.
    #[cfg(test)]
    pub(crate) fn overdue(credentials: Vec<u8>) -> Self {
        Self {
            credentials,
            due_at: 0,
        }
    }

    /// True once it should be taken from [`ready_sign_in`] again before the
    /// next call.
    pub(crate) fn is_due(&self) -> bool {
        self.due_at <= now_ms()
    }
}

/// Runs one read a refresh makes before it asks the guest, for at most
/// [`READ_LIMIT`]: the account's lease must outlast the refresh.
///
/// # Errors
///
/// Returns the read's error, or that it took too long.
pub(crate) async fn read_in_time<T>(
    read: impl Future<Output = bookclerk_source::Result<T>>,
) -> bookclerk_source::Result<T> {
    tokio::time::timeout(READ_LIMIT, read)
        .await
        .unwrap_or_else(|_| {
            Err(bookclerk_source::SourceError::api(
                "the library took too long to read a sign-in to refresh",
            ))
        })
}

/// The sealed sign-in of `account_id` in `scope`, as the guest receives it;
/// `None` when none is stored.
///
/// # Errors
///
/// Returns an error when it cannot be read or re-encoded.
pub(crate) async fn stored_sign_in(
    scope: &SourceScope,
    account_id: &str,
) -> bookclerk_source::Result<Option<Vec<u8>>> {
    scope
        .load_credentials_json(account_id)
        .await
        .map_err(|e| bookclerk_source::SourceError::Auth(e.to_string()))?
        .as_ref()
        .map(credentials_to_bytes)
        .transpose()
}

/// The sign-in to send with the next guest call for `account_id`, renewed
/// first when it is due.
///
/// A refresh that fails is logged and the stored sign-in is used, so the
/// call itself reports what is wrong. The refresh runs in a task of its own:
/// a caller that stops waiting does not lose the renewed token, and the call
/// waits for it at most two and a half minutes ([`READY_WAIT`]).
///
/// # Arguments
///
/// * `sign_ins` - What this session knows about its accounts.
/// * `scope` - The storefront's part of the library.
/// * `account_id` - The account.
/// * `refresh` - Renews the sign-in it is given (the stored one) and stores
///   the answer; called at most once, under the account's [`RefreshLease`].
///   What was true before the lease was taken may have changed by then.
///   `None` when the guest does not refresh on request.
///
/// # Returns
///
/// `None` when no sign-in is stored.
///
/// # Errors
///
/// Returns an error when the stored sign-in cannot be read.
pub(crate) async fn ready_sign_in<F, Fut>(
    sign_ins: &Arc<SignIns>,
    scope: &SourceScope,
    account_id: &str,
    refresh: F,
) -> bookclerk_source::Result<Option<ReadySignIn>>
where
    F: FnOnce(Vec<u8>) -> Fut + Send + 'static,
    Fut: Future<Output = bookclerk_source::Result<Option<CredentialRefresh>>> + Send,
{
    let give_up = tokio::time::Instant::now() + sign_ins.wait;
    let Some(stored) = stored_sign_in(scope, account_id).await? else {
        return Ok(None);
    };
    let ready = sign_ins.ready(account_id, stored);
    if !ready.is_due() {
        return Ok(Some(ready));
    }
    let task = bookclerk_config::task::spawn({
        let sign_ins = Arc::clone(sign_ins);
        let scope = scope.clone();
        let account_id = account_id.to_string();
        async move { refresh_under_lease(&sign_ins, &scope, &account_id, give_up, refresh).await }
    });
    match tokio::time::timeout_at(give_up, task).await {
        Ok(joined) => joined.map_err(|err| {
            bookclerk_source::SourceError::api(format!("sign-in refresh task failed: {err}"))
        })?,
        Err(_) => {
            tracing::warn!(
                plugin_key = scope.plugin_key(),
                account_id,
                "a sign-in refresh is taking long; using the stored sign-in, and the refresh's \
                 result is stored when it finishes"
            );
            // Not asked again while that refresh may still run, so a store
            // that hangs does not make each call wait in turn.
            let due_at = now_ms().saturating_add(millis(REFRESH_LIMIT));
            use_stored(sign_ins, scope, account_id, due_at).await
        }
    }
}

/// Takes the account's lease, then loads, renews and stores its sign-in, as
/// [`ready_sign_in`] describes. Gives up on the lease at `give_up`.
async fn refresh_under_lease<F, Fut>(
    sign_ins: &SignIns,
    scope: &SourceScope,
    account_id: &str,
    give_up: tokio::time::Instant,
    refresh: F,
) -> bookclerk_source::Result<Option<ReadySignIn>>
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: Future<Output = bookclerk_source::Result<Option<CredentialRefresh>>>,
{
    let plugin_key = scope.plugin_key();
    let mut lease = None;
    // Another refresh may run for that long after this one gave up on it.
    let mut again = REFRESH_LIMIT;
    if let Some(process) = process_lock(plugin_key, account_id, give_up).await {
        // Whoever held the lock may have settled it, so callers that waited
        // together do not each wait for the lease in turn.
        let Some(stored) = stored_sign_in(scope, account_id).await? else {
            return Ok(None);
        };
        let ready = sign_ins.ready(account_id, stored);
        if !ready.is_due() {
            return Ok(Some(ready));
        }
        lease = RefreshLease::poll(scope.store(), plugin_key, account_id, process, give_up)
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(plugin_key, account_id, error = %err, "sign-in refresh lease unavailable");
                again = RETRY;
                None
            });
    }
    let Some(lease) = lease else {
        tracing::warn!(
            plugin_key,
            account_id,
            "sign-in not refreshed ahead: its refresh lease is not free"
        );
        let due_at = now_ms().saturating_add(millis(again));
        return use_stored(sign_ins, scope, account_id, due_at).await;
    };
    let ready = renew(sign_ins, scope, account_id, refresh).await;
    lease.release().await;
    ready
}

/// Renews the stored sign-in while the caller holds its lease.
async fn renew<F, Fut>(
    sign_ins: &SignIns,
    scope: &SourceScope,
    account_id: &str,
    refresh: F,
) -> bookclerk_source::Result<Option<ReadySignIn>>
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: Future<Output = bookclerk_source::Result<Option<CredentialRefresh>>>,
{
    // Read again: the refresh this one waited for may have replaced it.
    let Some(stored) = read_in_time(stored_sign_in(scope, account_id)).await? else {
        return Ok(None);
    };
    let ready = sign_ins.ready(account_id, stored);
    if !ready.is_due() {
        return Ok(Some(ready));
    }
    let due_at = match refresh(ready.credentials).await {
        Ok(Some(done)) => next_due(now_ms(), done.valid_until_unix_ms),
        Ok(None) => {
            sign_ins.unsupported.store(true, Ordering::Relaxed);
            u64::MAX
        }
        Err(err) => {
            tracing::warn!(
                plugin_key = scope.plugin_key(),
                account_id,
                error = %err,
                "could not refresh a sign-in ahead of its call; using it as stored"
            );
            now_ms().saturating_add(millis(RETRY))
        }
    };
    use_stored(sign_ins, scope, account_id, due_at).await
}

/// The sign-in stored now, next due at `due_at` (UTC Unix milliseconds).
async fn use_stored(
    sign_ins: &SignIns,
    scope: &SourceScope,
    account_id: &str,
    due_at: u64,
) -> bookclerk_source::Result<Option<ReadySignIn>> {
    let Some(credentials) = stored_sign_in(scope, account_id).await? else {
        return Ok(None);
    };
    sign_ins.record(account_id, &credentials, due_at);
    Ok(Some(ReadySignIn {
        credentials,
        due_at,
    }))
}

#[cfg(test)]
#[path = "sign_in_refresh_tests.rs"]
mod tests;
