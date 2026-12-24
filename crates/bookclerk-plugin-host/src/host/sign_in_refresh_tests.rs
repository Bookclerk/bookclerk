//! Tests of [`super::ready_sign_in`] and [`super::RefreshLease`].

use std::sync::atomic::AtomicUsize;

use super::*;

/// The storefront's PluginKey in these tests.
const KEY: &str = "local:refresh";

/// A minute in milliseconds.
const MINUTE: u64 = 60_000;

/// A scope with account `a` signed in as `t-0`, and the process key lock
/// the test holds until it is done.
async fn scope() -> (tokio::sync::MutexGuard<'static, ()>, SourceScope) {
    let dek = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    bookclerk_library::configure_master_key(dir.path()).unwrap();
    let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap();
    let scope = store.scope(KEY, "refresh");
    scope.upsert_account("a", "us", None, true).await.unwrap();
    scope
        .save_credentials_json("a", &serde_json::json!({"token": "t-0"}))
        .await
        .unwrap();
    (dek, scope)
}

/// A store with single-use refresh tokens: each refresh issues the next one
/// and refuses any other than the last it issued.
#[derive(Default)]
struct RotatingStore {
    /// Tokens issued so far; `t-<issued>` is the only one that works.
    issued: AtomicUsize,
    /// Refreshes that presented a used token.
    reused: AtomicUsize,
}

impl RotatingStore {
    /// Renews `stored` and saves the answer, as the guest and host do; the
    /// new token lives `minutes`.
    async fn refresh(
        self: Arc<Self>,
        scope: SourceScope,
        stored: Vec<u8>,
        minutes: u64,
    ) -> bookclerk_source::Result<Option<CredentialRefresh>> {
        let sent: serde_json::Value = serde_json::from_slice(&stored).unwrap();
        let current = self.issued.load(Ordering::SeqCst);
        if sent["token"] != format!("t-{current}") {
            self.reused.fetch_add(1, Ordering::SeqCst);
            return Err(bookclerk_source::SourceError::Auth("token reused".into()));
        }
        // Long enough for every other caller to reach its own refresh.
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.issued.store(current + 1, Ordering::SeqCst);
        scope
            .save_credentials_json(
                "a",
                &serde_json::json!({"token": format!("t-{}", current + 1)}),
            )
            .await
            .unwrap();
        Ok(Some(CredentialRefresh {
            refreshed: true,
            valid_until_unix_ms: Some(now_ms() + minutes * MINUTE),
        }))
    }
}

/// Takes the account's sign-in for a call, renewing it at `store`.
async fn take(
    sign_ins: &Arc<SignIns>,
    scope: &SourceScope,
    store: &Arc<RotatingStore>,
) -> ReadySignIn {
    let (store, refresh_scope) = (Arc::clone(store), scope.clone());
    ready_sign_in(sign_ins, scope, "a", move |stored| {
        store.refresh(refresh_scope, stored, 120)
    })
    .await
    .unwrap()
    .unwrap()
}

/// The token in `ready`.
fn token(ready: &ReadySignIn) -> String {
    let value: serde_json::Value = serde_json::from_slice(&ready.credentials).unwrap();
    value["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn calls_at_once_refresh_a_sign_in_once() {
    let (_dek, scope) = scope().await;
    let store = Arc::new(RotatingStore::default());
    let sign_ins = Arc::new(SignIns::default());
    let ready = futures::future::join_all((0..6).map(|_| take(&sign_ins, &scope, &store))).await;
    for ready in &ready {
        assert_eq!(token(ready), "t-1");
        assert!(!ready.is_due());
    }
    assert_eq!(store.issued.load(Ordering::SeqCst), 1);
    assert_eq!(store.reused.load(Ordering::SeqCst), 0);
    // Known to be fresh: the next call asks nothing.
    take(&sign_ins, &scope, &store).await;
    assert_eq!(store.issued.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn sessions_that_know_nothing_of_each_other_never_reuse_a_token() {
    let (_dek, scope) = scope().await;
    let store = Arc::new(RotatingStore::default());
    let (one, two) = (Arc::new(SignIns::default()), Arc::new(SignIns::default()));
    tokio::join!(take(&one, &scope, &store), take(&two, &scope, &store));
    assert_eq!(store.reused.load(Ordering::SeqCst), 0);
    // Whoever went second still sends the newest sign-in.
    let last = format!("t-{}", store.issued.load(Ordering::SeqCst));
    assert_eq!(token(&take(&two, &scope, &store).await), last);
}

#[tokio::test]
async fn another_sign_in_is_due_at_once() {
    let (_dek, scope) = scope().await;
    let store = Arc::new(RotatingStore::default());
    let sign_ins = Arc::new(SignIns::default());
    take(&sign_ins, &scope, &store).await;
    let bytes = stored_sign_in(&scope, "a").await.unwrap().unwrap();
    assert!(sign_ins.due_at("a", &bytes) > now_ms());
    assert_eq!(sign_ins.due_at("a", b"{\"token\":\"other\"}"), 0);
    assert_eq!(sign_ins.due_at("b", &bytes), 0);
}

#[tokio::test]
async fn a_guest_that_cannot_refresh_is_asked_once() {
    let (_dek, scope) = scope().await;
    let sign_ins = Arc::new(SignIns::default());
    let asked = Arc::new(AtomicUsize::new(0));
    for _ in 0..3 {
        let asked = Arc::clone(&asked);
        let ready = ready_sign_in(&sign_ins, &scope, "a", move |_| async move {
            asked.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(token(&ready), "t-0");
        assert!(!ready.is_due());
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failed_refresh_uses_the_stored_sign_in_and_waits_before_the_next() {
    let (_dek, scope) = scope().await;
    let sign_ins = Arc::new(SignIns::default());
    let asked = Arc::new(AtomicUsize::new(0));
    for _ in 0..2 {
        let asked = Arc::clone(&asked);
        let ready = ready_sign_in(&sign_ins, &scope, "a", move |_| async move {
            asked.fetch_add(1, Ordering::SeqCst);
            Err(bookclerk_source::SourceError::api("store is down"))
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(token(&ready), "t-0");
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_account_with_no_sign_in_is_not_refreshed() {
    let (_dek, scope) = scope().await;
    let ready = ready_sign_in(&Arc::new(SignIns::default()), &scope, "gone", |_| async {
        panic!("nothing to refresh")
    })
    .await
    .unwrap();
    assert!(ready.is_none());
}

#[tokio::test]
async fn a_caller_that_stops_waiting_does_not_lose_the_refresh() {
    let (_dek, scope) = scope().await;
    let store = Arc::new(RotatingStore::default());
    let sign_ins = Arc::new(SignIns::default());
    let gave_up =
        tokio::time::timeout(Duration::from_millis(20), take(&sign_ins, &scope, &store)).await;
    assert!(gave_up.is_err());
    // Waits for the refresh left running, then uses what it stored.
    assert_eq!(token(&take(&sign_ins, &scope, &store).await), "t-1");
    assert_eq!(store.issued.load(Ordering::SeqCst), 1);
    assert_eq!(store.reused.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_lease_another_node_holds_is_waited_for() {
    let (_dek, scope) = scope().await;
    let library = scope.store().clone();
    let elsewhere = bookclerk_control_plane::acquire_lease(
        &library,
        &refresh_lease_name(KEY, "a"),
        "node-elsewhere",
        LEASE_TTL,
    )
    .await
    .unwrap()
    .unwrap();
    let process = bookclerk_source::account_refresh_lock(KEY, "a")
        .lock_owned()
        .await;
    assert!(RefreshLease::try_take(&library, KEY, "a", process)
        .await
        .unwrap()
        .is_none());
    let (lease, ()) = tokio::join!(RefreshLease::take(&library, KEY, "a"), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        bookclerk_control_plane::release_lease(&library, &elsewhere)
            .await
            .unwrap();
    });
    let lease = lease.unwrap().expect("free once the other node is done");
    lease.release().await;
    // Released at once, not after it expires.
    assert!(RefreshLease::take(&library, KEY, "a")
        .await
        .unwrap()
        .is_some());
}

#[test]
fn a_sign_in_is_due_ahead_of_its_expiry() {
    let now = 1_000_000_000_000;
    // A day left: half an hour before it ends.
    assert_eq!(
        next_due(now, Some(now + 24 * 60 * MINUTE)),
        now + (24 * 60 - 30) * MINUTE
    );
    // A token that lives 40 minutes is renewed half-way, not on every call.
    assert_eq!(next_due(now, Some(now + 40 * MINUTE)), now + 20 * MINUTE);
    // Lapsed, or a newer sign-in kept: soon, but not at once.
    assert_eq!(next_due(now, Some(0)), now + MINUTE);
    assert_eq!(next_due(now, None), now + 15 * MINUTE);
}

#[test]
fn a_ready_sign_in_says_when_it_is_due() {
    assert!(!ReadySignIn::as_stored(b"{}".to_vec()).is_due());
    let renewed = ReadySignIn::just_renewed(b"{\"token\":\"secret\"}".to_vec());
    assert!(!renewed.is_due());
    assert!(!format!("{renewed:?}").contains("secret"));
}

/// Makes every lease of the library unreadable.
async fn break_leases(library: &LibraryStore) {
    use sea_orm::ConnectionTrait as _;
    library
        .db()
        .execute_unprepared("DROP TABLE library_leases")
        .await
        .unwrap();
}

#[tokio::test]
async fn a_sign_in_is_sent_as_stored_when_its_lease_cannot_be_read() {
    let (_dek, scope) = scope().await;
    break_leases(scope.store()).await;
    let store = Arc::new(RotatingStore::default());
    let ready = take(&Arc::default(), &scope, &store).await;
    assert_eq!(token(&ready), "t-0");
    assert_eq!(store.issued.load(Ordering::SeqCst), 0);
    // Tried again soon, not before every call.
    assert!(!ready.is_due());
}

#[tokio::test]
async fn a_lease_that_can_no_longer_be_given_back_still_frees_this_process() {
    let (_dek, scope) = scope().await;
    let lease = RefreshLease::take(scope.store(), KEY, "a")
        .await
        .unwrap()
        .unwrap();
    break_leases(scope.store()).await;
    lease.release().await;
    assert!(bookclerk_source::account_refresh_lock(KEY, "a")
        .try_lock_owned()
        .is_ok());
}

#[tokio::test]
async fn an_account_signed_out_during_its_refresh_has_nothing_to_send() {
    let (_dek, scope) = scope().await;
    let refresh_scope = scope.clone();
    let ready = ready_sign_in(&Arc::default(), &scope, "a", move |_| async move {
        bookclerk_source::revoke_credentials_default(&refresh_scope, "a")
            .await
            .unwrap();
        Ok(Some(CredentialRefresh {
            refreshed: false,
            valid_until_unix_ms: None,
        }))
    })
    .await
    .unwrap();
    assert!(ready.is_none());
}

#[tokio::test]
async fn callers_stop_waiting_together_and_a_late_answer_is_still_stored() {
    let (_dek, scope) = scope().await;
    let sign_ins = Arc::new(SignIns {
        wait: Duration::from_millis(300),
        ..SignIns::default()
    });
    let (answer, answered) = tokio::sync::oneshot::channel::<()>();
    let mut answered = Some(answered);
    let calls = (0..4).map(|_| {
        let refresh_scope = scope.clone();
        // Only the first call reaches the store; the rest wait behind it.
        let answered = answered.take();
        let (sign_ins, scope) = (&sign_ins, &scope);
        async move {
            ready_sign_in(sign_ins, scope, "a", move |_| async move {
                answered.expect("one refresh").await.unwrap();
                refresh_scope
                    .save_credentials_json("a", &serde_json::json!({"token": "t-1"}))
                    .await
                    .unwrap();
                Ok(Some(CredentialRefresh {
                    refreshed: true,
                    valid_until_unix_ms: Some(now_ms() + 120 * MINUTE),
                }))
            })
            .await
            .unwrap()
            .unwrap()
        }
    });
    let started = std::time::Instant::now();
    for ready in futures::future::join_all(calls).await {
        assert_eq!(token(&ready), "t-0");
        assert!(!ready.is_due());
    }
    // Side by side, not one after another.
    assert!(started.elapsed() < Duration::from_millis(900));

    // Nobody else may refresh until the late answer is stored.
    let lock = bookclerk_source::account_refresh_lock(KEY, "a");
    assert!(Arc::clone(&lock).try_lock_owned().is_err());
    answer.send(()).unwrap();
    drop(lock.lock_owned().await);
    let ready = ready_sign_in(&sign_ins, &scope, "a", |_| async {
        panic!("the late refresh made it fresh")
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(token(&ready), "t-1");
}

#[tokio::test(start_paused = true)]
async fn a_read_that_hangs_ends_before_the_lease_does() {
    let started = tokio::time::Instant::now();
    let read = read_in_time(std::future::pending::<bookclerk_source::Result<()>>()).await;
    assert!(read.is_err());
    assert!(started.elapsed() < LEASE_TTL);
}

#[tokio::test(start_paused = true)]
async fn a_lease_that_took_too_long_to_get_does_not_cover_a_refresh() {
    let asked = tokio::time::Instant::now();
    assert!(covers_a_refresh(asked));
    tokio::time::advance(LEASE_SPARE).await;
    assert!(!covers_a_refresh(asked));
}
