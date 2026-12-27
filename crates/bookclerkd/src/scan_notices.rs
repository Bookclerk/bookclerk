//! Tells a store account's patrons that a scan brought books in
//! (`library_books_arrived`).
//!
//! A first scan of a large account takes minutes, and the person who linked
//! it has usually gone on to something else by then. The notification lands
//! in their inbox, so the bell, a browser or desktop notification and any
//! notifier they chose say when the books are there.

use bookclerk_library::notifications::{NewNotification, LIBRARY_BOOKS_ARRIVED_NOTIFICATION_TYPE};
use bookclerk_library::LibraryStore;
use bookclerk_plugin_abi::{NotificationAlertAction, NotificationAudience, NotificationSeverity};
use bookclerk_source::SourceRegistry;
use chrono::{DateTime, Utc};
use tracing::warn;

use crate::api::AppState;

/// Notifies the patrons of each account of `accounts` that gained books
/// since `since`. Accounts another node scans meanwhile are left to it.
/// Best effort: a failure is logged and the scan's own result stands.
///
/// # Arguments
///
/// * `state` - Daemon state, for the send jobs' queue limits.
/// * `library` - Open library store.
/// * `registry` - The storefronts, which name the store in the message.
/// * `accounts` - `(plugin_key, account_id)` of the accounts the scan read.
/// * `since` - When the scan started.
pub(crate) async fn notify_books_arrived(
    state: &AppState,
    library: &LibraryStore,
    registry: &SourceRegistry,
    accounts: &[(String, String)],
    since: DateTime<Utc>,
) {
    if let Err(err) = notify(state, library, registry, accounts, since).await {
        warn!(error = %err, "a scan's new books were not announced");
    }
}

/// [`notify_books_arrived`], with its error.
///
/// # Errors
///
/// Returns the database error of a read or of the notification's write.
async fn notify(
    state: &AppState,
    library: &LibraryStore,
    registry: &SourceRegistry,
    accounts: &[(String, String)],
    since: DateTime<Utc>,
) -> anyhow::Result<()> {
    let limits = crate::jobs::notify_queue_limits(state).await;
    for (plugin_key, account_id) in accounts {
        let added = library
            .count_account_holdings_since(plugin_key, account_id, since)
            .await?;
        if added == 0 {
            continue;
        }
        let total = library
            .count_account_holdings(plugin_key, account_id)
            .await?;
        let store = registry
            .get(plugin_key)
            .map_or_else(|| plugin_key.clone(), |s| s.display_name().to_owned());
        let (title, text) = message(&store, added, total);
        for patron in library
            .users_linked_to_account(plugin_key, account_id)
            .await?
        {
            let notification = NewNotification {
                notification_type: LIBRARY_BOOKS_ARRIVED_NOTIFICATION_TYPE.into(),
                audience: NotificationAudience::Patron,
                severity: NotificationSeverity::Info,
                title: title.clone(),
                text: text.clone(),
                link_path: Some("/library".into()),
                fields: Vec::new(),
                group_key: None,
                alert_action: NotificationAlertAction::None,
                alert_key: None,
                source: String::new(),
                patron: Some(patron),
            };
            library.route_notification(&notification, limits).await?;
        }
    }
    Ok(())
}

/// The title and text for `added` new books of an account at `store` that
/// now holds `total`.
fn message(store: &str, added: u64, total: u64) -> (String, String) {
    let books = |n: u64| {
        if n == 1 {
            String::from("1 book")
        } else {
            format!("{n} books")
        }
    };
    if added >= total {
        (
            format!("Your {store} library is here"),
            format!("{} from {store} arrived in your library.", books(added)),
        )
    } else {
        (
            format!("New from {store}"),
            format!("{} arrived from {store}.", books(added)),
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // a failed fixture is the test failing
mod tests {
    use bookclerk_library::{NewBook, UserRole};

    use super::*;

    /// The account's patron hears of a first scan's books and of a later
    /// one's, and of nothing when a scan brought none; nobody else does.
    #[tokio::test]
    async fn the_accounts_patron_hears_what_a_scan_brought() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::test_support::test_state(&files).await;
        let registry = SourceRegistry::new();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut users = Vec::new();
        for name in ["riley", "sam"] {
            let user = library
                .create_user(UserRole::Member, Some(name), None)
                .await
                .unwrap();
            let identity = library
                .link_portal_identity_to_user("local", name, user.id, Some(name))
                .await
                .unwrap();
            users.push((user.id, identity.id));
        }
        let (riley, sam) = (users[0], users[1]);
        library
            .link_account(riley.1, "audible", "acct", "us")
            .await
            .unwrap();
        let titles = |user: i64| {
            let library = library.clone();
            async move {
                library
                    .inbox(user, None, 10)
                    .await
                    .unwrap()
                    .items
                    .into_iter()
                    .map(|entry| entry.notification.notification)
                    .map(|told| (told.title, told.text))
                    .collect::<Vec<_>>()
            }
        };
        let add = |asin: &'static str| {
            let library = library.clone();
            async move {
                library
                    .upsert_book(&NewBook::minimal(asin, "acct", "us", asin))
                    .await
                    .unwrap();
            }
        };

        let accounts = [("audible".to_owned(), "acct".to_owned())];
        let started = Utc::now();
        notify_books_arrived(&state, &library, &registry, &accounts, started).await;
        assert!(titles(riley.0).await.is_empty());

        add("B00ONE").await;
        add("B00TWO").await;
        // A scan of other accounts leaves them to the scan that reads them.
        notify_books_arrived(&state, &library, &registry, &[], started).await;
        assert!(titles(riley.0).await.is_empty());
        notify_books_arrived(&state, &library, &registry, &accounts, started).await;
        let first = titles(riley.0).await;
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].0, "Your audible library is here");
        assert_eq!(first[0].1, "2 books from audible arrived in your library.");

        let again = Utc::now();
        add("B00THREE").await;
        notify_books_arrived(&state, &library, &registry, &accounts, again).await;
        let later = titles(riley.0).await;
        assert_eq!(later.len(), 2, "{later:?}");
        assert!(later
            .iter()
            .any(|(title, text)| title == "New from audible"
                && text == "1 book arrived from audible."));
        assert!(titles(sam.0).await.is_empty());
    }
}
