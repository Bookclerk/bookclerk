//! Refresh grants and authorization codes of the OpenID provider, under
//! every database profile.

use bookclerk_library::{LibraryStore, NewOidcRefreshGrant, OidcAuthCode, UserRole, UserStatus};
use chrono::{DateTime, Duration, Utc};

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

/// Stores the grant `<tag>-grant` with the token `<tag>-1` and the code
/// `<tag>-code`, both approved by `user` in `session`;
/// false when the session has ended.
async fn approve(
    store: &LibraryStore,
    tag: &str,
    user: i64,
    session: Option<i64>,
    expires_at: DateTime<Utc>,
) -> bool {
    let grant = store
        .insert_oidc_refresh_grant(&NewOidcRefreshGrant {
            grant_hash: &format!("{tag}-grant"),
            token_hash: &format!("{tag}-1"),
            client_id: "app",
            user_id: user,
            session_id: session,
            scope: "openid",
            expires_at,
        })
        .await
        .unwrap();
    let code = store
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
            expires_at,
        )
        .await
        .unwrap();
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

#[tokio::test]
async fn a_client_created_again_inherits_no_grants() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, _, _) = signed_in(&store, "Riley").await;
        let later = Utc::now() + Duration::days(1);
        let uris = [String::from("https://app.example/cb")];
        let scopes = [String::from("openid")];
        let create =
            || store.insert_oidc_client("app", None, &uris, None, true, &scopes, true, None);
        create().await.unwrap();
        assert!(approve(&store, "a", user, None, later).await);
        assert!(store.delete_oidc_client("app").await.unwrap());
        assert!(!store.delete_oidc_client("app").await.unwrap());
        create().await.unwrap();
        assert!(!live(&store, "a").await, "{name}");
    }
}
