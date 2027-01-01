//! The approved scopes decide what `ACTIVITY` and `PATRONS` do.

use bookclerk_library::models::{JobKind, UserRole};
use bookclerk_plugin_abi::{
    ActivityChange, ActivityEntry, ActivityKind, ActivityOutcome, BookRef, LinkCodeKind,
    PluginErrorCode, RatingSet, WishAdd,
};

use super::*;

/// The plugin the tests act as.
const PLUGIN: &str = "local:discord";

/// An in-memory library with one patron, and the bindings of a plugin with
/// `scopes`.
async fn bindings(scopes: &[&str]) -> (LibraryStore, i64, HostActivity) {
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("memory store"),
    );
    let patron = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .expect("patron")
        .id;
    let scopes: Vec<String> = scopes.iter().map(ToString::to_string).collect();
    let host = HostActivity::new(store.clone(), PLUGIN, &scopes);
    (store, patron, host)
}

/// A wish for a book by its ASIN.
fn wish(patron: i64) -> ActivityEdit {
    ActivityEdit {
        patron_id: patron.to_string(),
        change: ActivityChange::AddWish(WishAdd {
            book: BookRef {
                asin: Some("B0WISHED01".into()),
                ..BookRef::default()
            },
            title: Some("Wished Book".into()),
            authors: None,
        }),
    }
}

/// A lookup of wishes, of one patron or of all.
fn wishes(patron: Option<i64>) -> ActivityQuery {
    ActivityQuery {
        kind: ActivityKind::Wish,
        patron_id: patron.map(|id| id.to_string()),
        ..ActivityQuery::default()
    }
}

/// Who the one wish of a page belongs to.
fn wisher(page: &ActivityPage) -> Option<String> {
    let [ActivityEntry::Wish(wish)] = page.entries.as_slice() else {
        panic!("one wish: {page:?}");
    };
    wish.patron_id.clone().filter(|id| !id.is_empty())
}

#[tokio::test]
async fn a_binding_needs_a_scope_of_its_own() {
    let (_, _, none) = bindings(&["library.books:read"]).await;
    assert!(none.activity().is_none() && none.patrons().is_none());
    let (_, _, one) = bindings(&["activity.ratings:write"]).await;
    assert!(one.activity().is_some() && one.patrons().is_none());
    let (_, _, other) = bindings(&["patrons:read"]).await;
    assert!(other.activity().is_none() && other.patrons().is_some());
}

#[tokio::test]
async fn each_call_needs_its_own_scope() {
    let (_, patron, host) = bindings(&["activity.wishlist:write", "patrons:read"]).await;
    let changed = host.change(wish(patron)).await.expect("approved");
    assert_eq!(changed.outcome, ActivityOutcome::Saved);

    let read = Activity::list(&host, wishes(None)).await.unwrap_err();
    assert_eq!(read.code, PluginErrorCode::Forbidden);
    assert!(read.message.contains("activity.wishlist:read"), "{read:?}");
    let rating = ActivityEdit {
        patron_id: patron.to_string(),
        change: ActivityChange::SetRating(RatingSet {
            book: BookRef {
                asin: Some("B0WISHED01".into()),
                ..BookRef::default()
            },
            overall: Some(5.0),
            ..RatingSet::default()
        }),
    };
    let err = host.change(rating).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Forbidden);

    let page = Patrons::list(&host, PatronListParams::default())
        .await
        .expect("approved");
    assert_eq!(page.patrons.len(), 1);
    let err = host.linked("1".into()).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Forbidden);
}

#[tokio::test]
async fn adding_an_isbn_twice_saves_one_patron_wish_and_only_queues_catalog_intake() {
    let (store, patron, host) = bindings(&["activity.wishlist:write"]).await;
    let edit = ActivityEdit {
        patron_id: patron.to_string(),
        change: ActivityChange::AddWish(WishAdd {
            book: BookRef {
                isbn: Some("9780441172719".into()),
                ..BookRef::default()
            },
            title: Some("Dune".into()),
            authors: Some("Frank Herbert".into()),
        }),
    };
    let reader = HostActivity::new(store.clone(), PLUGIN, &["activity.wishlist:read".into()]);
    let err = reader.change(edit.clone()).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Forbidden);
    for expected in [ActivityOutcome::Saved, ActivityOutcome::Unchanged] {
        let reply = host.change(edit.clone()).await.expect("approved");
        assert_eq!(reply.outcome, expected);
    }

    // Check the same identity-scoped view the web app reads.
    let identity = store
        .first_portal_identity_for_user(patron)
        .await
        .expect("lookup")
        .expect("patron identity");
    let list = store.list_wishlist(Some(identity.id)).await.expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "Dune");
    assert_eq!(list[0].isbn.as_deref(), Some("9780441172719"));
    let other = store
        .create_user(UserRole::Member, Some("Casey"), None)
        .await
        .expect("other patron");
    let other_identity = store
        .ensure_local_portal_identity(other.id, Some("Casey"))
        .await
        .expect("other identity");
    assert!(store
        .list_wishlist(Some(other_identity.id))
        .await
        .expect("other list")
        .is_empty());
    let intake = store.catalog_intake_page(10).await.expect("catalog intake");
    assert_eq!(intake.len(), 1);
    let jobs = store.list_jobs(10).await.expect("jobs");
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].kind, JobKind::IntakeDrain);
}

#[tokio::test]
async fn only_the_identity_scope_says_who() {
    let (store, patron, host) =
        bindings(&["activity.wishlist:read", "activity.wishlist:write"]).await;
    host.change(wish(patron)).await.expect("approved");
    let page = Activity::list(&host, wishes(None)).await.expect("approved");
    assert_eq!(wisher(&page), None);
    let err = Activity::list(&host, wishes(Some(patron)))
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Forbidden);
    assert!(err.message.contains("identity"), "{err:?}");

    let knows = HostActivity::new(
        store,
        PLUGIN,
        &[
            "activity.wishlist:read".to_owned(),
            ActivityArea::Wishlist.identity_scope(),
        ],
    );
    let page = Activity::list(&knows, wishes(Some(patron)))
        .await
        .expect("approved");
    assert_eq!(wisher(&page), Some(patron.to_string()));
}

/// One test for everything that reads the process-wide origin.
#[tokio::test]
async fn a_link_address_keeps_its_token_in_the_fragment() {
    let (store, patron, host) = bindings(&["patrons:write"]).await;
    let ask = PatronLinkParams {
        external_id: "42".into(),
        label: "@riley".into(),
    };
    set_web_app_origin(None);
    let err = host.link_url(ask.clone()).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unavailable);

    set_web_app_origin(Some("https://books.example.org/"));
    let link = host.link_url(ask).await.expect("approved");
    let (page, token) = link.url.split_once('#').expect("a fragment");
    assert_eq!(page, format!("https://books.example.org{PATRON_LINK_PATH}"));
    // A plugin may log the address, or the token without it.
    for line in [format!("sent {}", link.url), format!("made {token}")] {
        let logged = bookclerk_config::redact_str(&line);
        assert!(!logged.contains(token), "{logged}");
    }
    assert_eq!(host.linked("42".into()).await.expect("read"), None);
    assert!(store
        .confirm_patron_link(
            &bookclerk_library::PatronLinkToken::parse(token).expect("a token"),
            patron,
        )
        .await
        .expect("confirmed"));
    assert_eq!(
        host.linked("42".into()).await.expect("read"),
        Some(patron.to_string())
    );
    host.unlink("42".into()).await.expect("removed");
    host.unlink("42".into()).await.expect("nothing to remove");
    assert_eq!(host.linked("42".into()).await.expect("read"), None);
}

#[tokio::test]
async fn a_link_code_works_once_and_only_for_its_plugin() {
    let (store, patron, host) = bindings(&["patrons:write"]).await;
    let plugin = bookclerk_library::LinkCodePlugin {
        plugin_key: PLUGIN.into(),
        queue: "link-codes".into(),
        patron: None,
        library: None,
    };
    let made = store
        .new_link_code(&plugin, Some(patron))
        .await
        .expect("made")
        .expect("the first");
    let redeem = RedeemCodeParams {
        code: Some(made.shown.to_string()),
        external_id: Some("42".into()),
        label: Some("@riley".into()),
        ..RedeemCodeParams::default()
    };
    let not_found = |result: Result<Option<String>>| {
        assert_eq!(result.unwrap_err().code, PluginErrorCode::NotFound);
    };
    let scopes = ["patrons:write".to_owned()];
    let other = HostActivity::new(store.clone(), "local:other", &scopes);
    not_found(other.redeem_code(redeem.clone()).await);
    not_found(
        host.redeem_code(RedeemCodeParams {
            kind: LinkCodeKind::Library,
            code: redeem.code.clone(),
            ..RedeemCodeParams::default()
        })
        .await,
    );
    let linked = host.redeem_code(redeem.clone()).await.expect("approved");
    assert_eq!(linked, Some(patron.to_string()));
    assert_eq!(host.linked("42".into()).await.expect("read"), linked);
    not_found(host.redeem_code(redeem.clone()).await);

    let reader = HostActivity::new(store, PLUGIN, &["patrons:read".to_owned()]);
    let err = reader.redeem_code(redeem).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Forbidden);
}

#[tokio::test]
async fn refused_calls_spend_the_minute_too() {
    let (_, _, host) = bindings(&["patrons:read"]).await;
    for _ in 0..PATRON_CALLS_PER_MINUTE {
        let err = host.linked("1".into()).await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Forbidden);
    }
    // Every open of the session shares one budget.
    let err = Patrons::list(&host.clone(), PatronListParams::default())
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::RateLimited);
}
