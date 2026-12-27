//! Refresh grants and authorization codes of the OpenID provider, under
//! every database profile.

use bookclerk_library::{
    LibraryStore, NewOidcRefreshGrant, OidcAuthCode, OidcCodeClient, UserRole, UserStatus,
};
use chrono::{DateTime, Duration, Utc};

use super::event_outbox::guard_tests::wait_for_a_lock_waiter;
use super::tests::txn_lock_tests::planned_store;
use crate::test_support::{sqlite::memory, Profile};

/// A member, their local identity and one portal session of theirs, whose
/// token hash is `<name>-session`: the person, the identity, the session.
async fn signed_in(store: &LibraryStore, name: &str) -> (i64, i64, i64) {
    let user = store
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap()
        .id;
    let identity = store
        .ensure_local_portal_identity(user, Some(name))
        .await
        .unwrap()
        .id;
    (user, identity, session(store, identity, name).await)
}

/// Another session of `identity`, whose token hash is `<tag>-session`.
async fn session(store: &LibraryStore, identity: i64, tag: &str) -> i64 {
    let token = format!("{tag}-session");
    store
        .insert_portal_session(&token, identity, Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    store.portal_session_id(&token).await.unwrap().unwrap()
}

/// Stores the code `<tag>-code`, approved by `user` in `session` for one of
/// Bookclerk's own clients; false when the approval has ended.
async fn store_code(
    store: &LibraryStore,
    tag: &str,
    user: i64,
    session: Option<i64>,
    expires_at: DateTime<Utc>,
) -> bool {
    store_code_for(
        store,
        OidcCodeClient::BuiltIn,
        tag,
        user,
        session,
        expires_at,
    )
    .await
}

/// [`store_code`] for the registration `client` of `app`.
async fn store_code_for(
    store: &LibraryStore,
    client: OidcCodeClient,
    tag: &str,
    user: i64,
    session: Option<i64>,
    expires_at: DateTime<Utc>,
) -> bool {
    store
        .insert_oidc_auth_code(
            &format!("{tag}-code"),
            OidcAuthCode {
                client_id: "app".into(),
                user_id: user,
                redirect_uri: "https://app.example/cb".into(),
                code_challenge: "c".into(),
                code_challenge_method: "S256".into(),
                scope: "openid".into(),
                session_id: session,
            },
            client,
            expires_at,
        )
        .await
        .unwrap()
}

/// Stores the grant `<tag>-grant` with the token `<tag>-1` for the code
/// `<tag>-code`; false when the approval has ended.
async fn store_grant(
    store: &LibraryStore,
    tag: &str,
    user: i64,
    session: Option<i64>,
    expires_at: DateTime<Utc>,
) -> bool {
    store
        .insert_oidc_refresh_grant(&NewOidcRefreshGrant {
            grant_hash: &format!("{tag}-grant"),
            token_hash: &format!("{tag}-1"),
            code_hash: &format!("{tag}-code"),
            client_id: "app",
            user_id: user,
            session_id: session,
            scope: "openid",
            expires_at,
        })
        .await
        .unwrap()
}

/// Stores the code and the grant of `tag`; false when the approval has
/// ended.
pub(super) async fn approve(
    store: &LibraryStore,
    tag: &str,
    user: i64,
    session: Option<i64>,
    expires_at: DateTime<Utc>,
) -> bool {
    let code = store_code(store, tag, user, session, expires_at).await;
    let grant = store_grant(store, tag, user, session, expires_at).await;
    assert_eq!(grant, code, "{tag}: the grant and the code differ");
    grant
}

/// Whether the grant and the code of `tag` still work, which end together.
async fn live(store: &LibraryStore, tag: &str) -> bool {
    let grant = store
        .get_oidc_refresh_grant(&format!("{tag}-grant"))
        .await
        .unwrap()
        .is_some();
    let code = store
        .peek_oidc_auth_code(&format!("{tag}-code"))
        .await
        .unwrap()
        .is_some();
    assert_eq!(grant, code, "{tag}: the grant and the code differ");
    grant
}

#[tokio::test]
async fn a_token_is_replaced_once_and_an_ended_grant_stays_ended() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, _, _) = signed_in(&store, "Riley").await;
        let later = Utc::now() + Duration::days(1);
        assert!(approve(&store, "a", user, None, later).await);

        let rotate = |used: &'static str, next: &'static str| {
            let store = store.clone();
            async move {
                store
                    .rotate_oidc_refresh_token("a-grant", used, next, later)
                    .await
                    .unwrap()
            }
        };
        assert!(rotate("a-1", "a-2").await, "{name}");
        assert!(!rotate("a-1", "a-3").await, "{name}: a used token rotated");
        let grant = store
            .get_oidc_refresh_grant("a-grant")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grant.token_hash, "a-2", "{name}");
        assert_eq!((grant.client_id.as_str(), grant.user_id), ("app", user));

        assert!(store.revoke_oidc_refresh_grant("a-grant").await.unwrap());
        assert!(!store.revoke_oidc_refresh_grant("a-grant").await.unwrap());
        assert!(
            !rotate("a-2", "a-3").await,
            "{name}: an ended grant rotated"
        );

        // An expired grant is neither read nor rotated.
        let past = Utc::now() - Duration::seconds(1);
        assert!(approve(&store, "old", user, None, past).await);
        assert!(!live(&store, "old").await, "{name}");
        assert!(!store
            .rotate_oidc_refresh_token("old-grant", "old-1", "old-2", later)
            .await
            .unwrap());
    }
}

#[tokio::test]
async fn a_code_is_used_once_with_what_it_was_approved_for() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let (user, _, session) = signed_in(&store, "Riley").await;
        let later = Utc::now() + Duration::minutes(5);
        assert!(approve(&store, "a", user, Some(session), later).await);
        let code = store
            .consume_oidc_auth_code("a-code")
            .await
            .unwrap()
            .unwrap();
        assert_eq!((code.user_id, code.session_id), (user, Some(session)));
        assert!(store
            .consume_oidc_auth_code("a-code")
            .await
            .unwrap()
            .is_none());
    }
}

#[tokio::test]
async fn ending_a_session_ends_only_what_was_approved_in_it() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, identity, first) = signed_in(&store, "Riley").await;
        let second = session(&store, identity, "second").await;
        let (_, stranger, _) = signed_in(&store, "Sam").await;
        let later = Utc::now() + Duration::days(1);
        assert!(approve(&store, "first", user, Some(first), later).await);
        assert!(approve(&store, "second", user, Some(second), later).await);
        assert!(approve(&store, "free", user, None, later).await);

        // Another person's identity ends nothing.
        assert!(!store
            .delete_portal_session_by_id(first, &[stranger])
            .await
            .unwrap());
        assert!(live(&store, "first").await, "{name}");

        assert!(store
            .delete_portal_session_by_id(first, &[stranger, identity])
            .await
            .unwrap());
        assert!(!live(&store, "first").await, "{name}");
        assert!(live(&store, "second").await, "{name}");

        assert!(store.delete_portal_session("second-session").await.unwrap());
        assert!(!store.delete_portal_session("second-session").await.unwrap());
        assert!(!live(&store, "second").await, "{name}");
        assert!(live(&store, "free").await, "{name}");
    }
}

#[tokio::test]
async fn signing_a_person_out_ends_every_grant_of_theirs() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let later = Utc::now() + Duration::days(1);
        let (other, _, _) = signed_in(&store, "Other").await;
        assert!(approve(&store, "other", other, None, later).await);
        for how in ["sign-out", "password", "disable"] {
            let (user, _, session) = signed_in(&store, how).await;
            assert!(approve(&store, &format!("{how}-tied"), user, Some(session), later).await);
            assert!(approve(&store, &format!("{how}-free"), user, None, later).await);
            match how {
                "sign-out" => {
                    let ended = store.delete_portal_sessions_for_user(user).await.unwrap();
                    assert_eq!(ended, 1, "{name}");
                }
                "password" => {
                    store
                        .set_user_password_hash(user, Some("$argon2id$x"))
                        .await
                        .unwrap();
                }
                _ => {
                    store
                        .set_user_status(user, UserStatus::Disabled)
                        .await
                        .unwrap();
                }
            }
            assert!(!live(&store, &format!("{how}-tied")).await, "{name}: {how}");
            assert!(!live(&store, &format!("{how}-free")).await, "{name}: {how}");
        }
        assert!(
            live(&store, "other").await,
            "{name}: another person's grant"
        );
    }
}

#[tokio::test]
async fn nothing_is_stored_for_a_session_that_has_ended() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, _, session) = signed_in(&store, "Riley").await;
        let later = Utc::now() + Duration::days(1);
        store.delete_portal_session("Riley-session").await.unwrap();
        assert!(
            !approve(&store, "late", user, Some(session), later).await,
            "{name}"
        );
        assert!(!live(&store, "late").await, "{name}");
    }
}

/// What can end an approval while its code is being exchanged.
#[derive(Debug, Clone, Copy)]
enum Ending {
    /// The account is disabled, and enabled again.
    Disabled,
    /// The account gets a new password.
    NewPassword,
    /// The person is signed out everywhere.
    SignedOut,
    /// The session of the approval ends.
    SessionEnded,
    /// The client is deleted.
    ClientDeleted,
}

#[tokio::test]
async fn an_approval_that_ends_during_the_exchange_leaves_no_grant() {
    for profile in Profile::ALL {
        let name = profile.name();
        for ending in [
            Ending::Disabled,
            Ending::NewPassword,
            Ending::SignedOut,
            Ending::SessionEnded,
            Ending::ClientDeleted,
        ] {
            let store = memory(profile).await.into_store();
            let (user, _, session) = signed_in(&store, "Riley").await;
            let later = Utc::now() + Duration::days(1);
            // Without the session, so only the code can tell.
            assert!(store_code(&store, "a", user, None, later).await);
            assert!(store_code(&store, "s", user, Some(session), later).await);
            for code in ["a-code", "s-code"] {
                let used = store.consume_oidc_auth_code(code).await.unwrap();
                assert!(used.is_some(), "{name}");
            }
            let mut tag = ("a", None);
            match ending {
                Ending::Disabled => {
                    for status in [UserStatus::Disabled, UserStatus::Active] {
                        store.set_user_status(user, status).await.unwrap();
                    }
                }
                Ending::NewPassword => {
                    store
                        .set_user_password_hash(user, Some("hash"))
                        .await
                        .unwrap();
                }
                Ending::SignedOut => {
                    store.delete_portal_sessions_for_user(user).await.unwrap();
                }
                Ending::SessionEnded => {
                    store.delete_portal_session("Riley-session").await.unwrap();
                    tag = ("s", Some(session));
                }
                Ending::ClientDeleted => {
                    store.delete_oidc_client("app").await.unwrap();
                }
            }
            assert!(
                !store_grant(&store, tag.0, user, tag.1, later).await,
                "{name}: {ending:?} left a grant"
            );
        }
    }
}

#[tokio::test]
async fn a_disabled_account_gets_no_code() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let (user, _, _) = signed_in(&store, "Riley").await;
        let later = Utc::now() + Duration::days(1);
        store
            .set_user_status(user, UserStatus::Disabled)
            .await
            .unwrap();
        assert!(
            !store_code(&store, "a", user, None, later).await,
            "{}",
            profile.name()
        );
    }
}

#[tokio::test]
async fn a_session_set_aside_keeps_its_grants_until_it_ends() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, _, session) = signed_in(&store, "Riley").await;
        let (other, _, _) = signed_in(&store, "Sam").await;
        let later = Utc::now() + Duration::days(1);
        assert!(approve(&store, "kept", user, Some(session), later).await);
        let park = |owner| store.park_portal_session("Riley-session", "op", owner);
        assert!(!park(other).await.unwrap(), "{name}: somebody else's");
        assert!(park(user).await.unwrap(), "{name}");
        let at = |hash: &'static str| {
            let store = &store;
            async move { store.portal_session_id(hash).await.unwrap() }
        };
        assert!(at("Riley-session").await.is_none(), "{name}");
        assert!(live(&store, "kept").await, "{name}");

        assert!(!store.resume_portal_session("else", "x").await.unwrap());
        assert!(store.resume_portal_session("op", "new").await.unwrap());
        assert!(!store.resume_portal_session("op", "x").await.unwrap());
        assert_eq!(at("new").await, Some(session), "{name}");
        assert!(!store.end_parked_portal_session("op").await.unwrap());
        assert!(live(&store, "kept").await, "{name}");

        assert!(store.park_portal_session("new", "op", user).await.unwrap());
        assert!(store.end_parked_portal_session("op").await.unwrap());
        assert!(!live(&store, "kept").await, "{name}");
    }
}

/// Registers the client `app` and returns the row it got.
async fn register_app(store: &LibraryStore) -> OidcCodeClient {
    let uris = [String::from("https://app.example/cb")];
    let scopes = [String::from("openid")];
    store
        .insert_oidc_client("app", None, &uris, None, true, &scopes, true, None)
        .await
        .unwrap();
    OidcCodeClient::Registered(store.get_oidc_client("app").await.unwrap().unwrap().id)
}

#[tokio::test]
async fn a_client_created_again_inherits_no_grants() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, _, _) = signed_in(&store, "Riley").await;
        let later = Utc::now() + Duration::days(1);
        let first = register_app(&store).await;
        assert!(store_code_for(&store, first, "a", user, None, later).await);
        assert!(store_grant(&store, "a", user, None, later).await);
        assert!(store.delete_oidc_client("app").await.unwrap());
        assert!(!store.delete_oidc_client("app").await.unwrap());
        // An approval that was under way finds no client, nor the next one.
        assert!(
            !store_code_for(&store, first, "late", user, None, later).await,
            "{name}"
        );
        let second = register_app(&store).await;
        assert_ne!(first, second, "{name}");
        assert!(!live(&store, "a").await, "{name}");
        assert!(
            !store_code_for(&store, first, "late", user, None, later).await,
            "{name}"
        );
        assert!(store_code_for(&store, second, "new", user, None, later).await);
    }
}

/// Runs `sql` in the open transaction `txn`.
async fn run(txn: &sea_orm::DatabaseTransaction, sql: &str) {
    use sea_orm::ConnectionTrait as _;
    txn.execute_unprepared(sql).await.unwrap();
}

/// PostgreSQL: an approval, and the exchange of its code, that run while
/// the account is being disabled wait for that and then store nothing, so
/// enabling the account again brings no access back.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_nothing_is_approved_while_the_account_is_disabled() {
    use sea_orm::TransactionTrait as _;

    let store = planned_store().await;
    let (user, _, _) = signed_in(&store, "Riley").await;
    let later = Utc::now() + Duration::days(1);
    assert!(store_code(&store, "used", user, None, later).await);

    for exchange in [false, true] {
        // The writes of `plan_set_user_status`, up to the one that waits.
        #[allow(clippy::disallowed_methods)]
        let disabling = store.db().begin().await.unwrap();
        run(
            &disabling,
            &format!("UPDATE users SET status = 'disabled' WHERE id = {user}"),
        )
        .await;
        if exchange {
            run(&disabling, "DELETE FROM oidc_auth_codes").await;
        }
        let racing = {
            let store = store.clone();
            bookclerk_config::task::spawn(async move {
                if exchange {
                    store_grant(&store, "used", user, None, later).await
                } else {
                    store_code(&store, "late", user, None, later).await
                }
            })
        };
        wait_for_a_lock_waiter(&disabling).await;
        disabling.commit().await.unwrap();
        assert!(!racing.await.unwrap(), "exchange: {exchange}");
        store
            .set_user_status(user, UserStatus::Active)
            .await
            .unwrap();
    }
}

/// PostgreSQL: disabling an account waits for an approval or an exchange
/// already under way, and then ends what it stored.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_disabling_an_account_ends_what_is_being_stored() {
    use sea_orm::TransactionTrait as _;

    let store = planned_store().await;
    let (user, _, _) = signed_in(&store, "Riley").await;
    let later = Utc::now() + Duration::days(1);
    for exchange in [false, true] {
        assert!(store_code(&store, "a", user, None, later).await);
        // The writes of the two inserts, each after the row it holds.
        #[allow(clippy::disallowed_methods)]
        let storing = store.db().begin().await.unwrap();
        if exchange {
            run(
                &storing,
                "UPDATE oidc_auth_codes SET consumed_at = consumed_at",
            )
            .await;
            run(
                &storing,
                &format!(
                    "INSERT INTO oidc_refresh_tokens (grant_hash, token_hash, client_id, \
                     user_id, scope, expires_at, created_at) \
                     VALUES ('a-grant', 'a-1', 'app', {user}, 'openid', '{0}', '{0}')",
                    later.to_rfc3339()
                ),
            )
            .await;
        } else {
            run(
                &storing,
                &format!("UPDATE users SET updated_at = updated_at WHERE id = {user}"),
            )
            .await;
            run(
                &storing,
                "INSERT INTO oidc_auth_codes (code_hash, client_id, user_id, redirect_uri, \
                 code_challenge, code_challenge_method, scope, expires_at, created_at) \
                 SELECT 'b-code', client_id, user_id, redirect_uri, code_challenge, \
                 code_challenge_method, scope, expires_at, created_at FROM oidc_auth_codes",
            )
            .await;
        }
        let disabling = {
            let store = store.clone();
            bookclerk_config::task::spawn(async move {
                store.set_user_status(user, UserStatus::Disabled).await
            })
        };
        wait_for_a_lock_waiter(&storing).await;
        storing.commit().await.unwrap();
        disabling.await.unwrap().unwrap();
        for code in ["a-code", "b-code"] {
            let left = store.peek_oidc_auth_code(code).await.unwrap();
            assert!(left.is_none(), "exchange: {exchange}: {code} is left");
        }
        let grant = store.get_oidc_refresh_grant("a-grant").await.unwrap();
        assert!(grant.is_none(), "exchange: {exchange}: the grant is left");
        store
            .set_user_status(user, UserStatus::Active)
            .await
            .unwrap();
    }
}

/// What an approval rests on besides its account, for the races below.
#[derive(Debug, Clone, Copy)]
enum Basis {
    /// The browser session it was given in.
    Session,
    /// The registration of the client.
    Client,
}

impl Basis {
    /// The table that holds it.
    fn table(self) -> &'static str {
        match self {
            Self::Session => "portal_sessions",
            Self::Client => "oidc_clients",
        }
    }

    /// Ends it as its routes do.
    async fn end(self, store: &LibraryStore) -> bool {
        match self {
            Self::Session => store.delete_portal_session("Riley-session").await,
            Self::Client => store.delete_oidc_client("app").await,
        }
        .unwrap()
    }
}

/// PostgreSQL: an approval that runs while its session or its client is
/// being deleted waits for that, and then stores no code.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_nothing_is_approved_while_its_session_or_client_ends() {
    use sea_orm::TransactionTrait as _;

    for basis in [Basis::Session, Basis::Client] {
        let store = planned_store().await;
        let (user, _, session) = signed_in(&store, "Riley").await;
        let client = register_app(&store).await;
        let later = Utc::now() + Duration::days(1);
        #[allow(clippy::disallowed_methods)]
        let ending = store.db().begin().await.unwrap();
        let table = basis.table();
        run(&ending, &format!("DELETE FROM {table}")).await;
        run(&ending, "DELETE FROM oidc_auth_codes").await;
        let racing = {
            let store = store.clone();
            bookclerk_config::task::spawn(async move {
                store_code_for(&store, client, "late", user, Some(session), later).await
            })
        };
        wait_for_a_lock_waiter(&ending).await;
        ending.commit().await.unwrap();
        assert!(!racing.await.unwrap(), "{basis:?}");
    }
}

/// PostgreSQL: ending a session or deleting a client waits for an approval
/// already under way, and then ends the code it stored.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_ending_a_session_or_client_ends_what_is_being_approved() {
    use sea_orm::TransactionTrait as _;

    for basis in [Basis::Session, Basis::Client] {
        let store = planned_store().await;
        let (user, _, session) = signed_in(&store, "Riley").await;
        let client = register_app(&store).await;
        let later = Utc::now() + Duration::days(1);
        assert!(store_code_for(&store, client, "a", user, Some(session), later).await);
        #[allow(clippy::disallowed_methods)]
        let storing = store.db().begin().await.unwrap();
        // The row the insert holds for this basis, then its write.
        let table = basis.table();
        run(&storing, &format!("UPDATE {table} SET id = id")).await;
        run(
            &storing,
            "INSERT INTO oidc_auth_codes (code_hash, client_id, user_id, redirect_uri, \
             code_challenge, code_challenge_method, scope, session_id, expires_at, created_at) \
             SELECT 'b-code', client_id, user_id, redirect_uri, code_challenge, \
             code_challenge_method, scope, session_id, expires_at, created_at \
             FROM oidc_auth_codes",
        )
        .await;
        let ending = {
            let store = store.clone();
            bookclerk_config::task::spawn(async move { basis.end(&store).await })
        };
        wait_for_a_lock_waiter(&storing).await;
        storing.commit().await.unwrap();
        assert!(ending.await.unwrap(), "{basis:?}");
        for code in ["a-code", "b-code"] {
            let left = store.peek_oidc_auth_code(code).await.unwrap();
            assert!(left.is_none(), "{basis:?}: {code} is left");
        }
    }
}
