//! What a library event changed, in the terms the page index and the search
//! index refresh by, and the works a batch of changes touched.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_library::{LibraryError, LibraryStore};

/// What an event changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    /// An edition's metadata, links or acquire state.
    Edition(String),
    /// One listing's holders.
    Listing(String),
}

/// The work a change touched; `None` when the model no longer has it (an
/// edition or listing deleted since).
///
/// # Errors
///
/// Returns the library error of a failed read.
pub(crate) async fn changed_work(
    library: &LibraryStore,
    change: &Change,
) -> bookclerk_library::Result<Option<String>> {
    match change {
        Change::Edition(edition_id) => library.work_of_edition(edition_id).await,
        Change::Listing(listing_id) => library.work_of_listing(listing_id).await,
    }
}

/// The works a batch of changes touched, in a few lookups for the whole
/// batch.
///
/// When a batched lookup fails, each change is looked up by itself, so one
/// that cannot be read is retried alone and does not hold back the others.
///
/// # Returns
///
/// Per change, in order, what [`changed_work`] answers for it.
pub(crate) async fn changed_works(
    library: &LibraryStore,
    changes: &[&Change],
) -> Vec<bookclerk_library::Result<Option<String>>> {
    let mut editions = BTreeSet::new();
    let mut listings = Vec::new();
    for change in changes {
        match change {
            Change::Edition(id) => {
                editions.insert(id.clone());
            }
            Change::Listing(id) => listings.push(id.clone()),
        }
    }
    let found: Result<(BTreeMap<_, _>, BTreeMap<_, _>), LibraryError> = async {
        Ok((
            library.works_of_editions(editions).await?,
            library.works_by_listing(&listings).await?,
        ))
    }
    .await;
    match found {
        Ok((by_edition, by_listing)) => changes
            .iter()
            .map(|change| {
                Ok(match change {
                    Change::Edition(id) => by_edition.get(id).cloned(),
                    Change::Listing(id) => by_listing.get(id).cloned(),
                })
            })
            .collect(),
        Err(err) => {
            tracing::debug!(error = %err, "batched work lookup failed; looking changes up one by one");
            let mut works = Vec::with_capacity(changes.len());
            for change in changes {
                works.push(changed_work(library, change).await);
            }
            works
        }
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_library::NewBook;

    use super::*;

    /// A batch answers for each change what its own lookup answers, in
    /// order, with deleted editions and listings among them.
    #[tokio::test]
    async fn a_batch_answers_what_single_lookups_answer() {
        let files = tempfile::tempdir().expect("tempdir");
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        let mut changes = vec![Change::Edition("gone".into())];
        for asin in ["B0LOOK1", "B0LOOK2"] {
            let book = library
                .upsert_book(&NewBook::minimal(asin, "acct", "us", asin))
                .await
                .expect("book");
            let edition = library
                .edition_of_holding(&book.holding_id)
                .await
                .expect("read")
                .expect("edition");
            changes.push(Change::Edition(edition));
        }
        changes.push(Change::Listing("gone".into()));
        let refs: Vec<&Change> = changes.iter().collect();
        let batched = changed_works(&library, &refs).await;
        assert_eq!(batched.len(), changes.len());
        for (change, work) in changes.iter().zip(batched) {
            assert_eq!(
                work.expect("batched"),
                changed_work(&library, change).await.expect("single"),
                "{change:?}"
            );
        }
        assert!(changed_works(&library, &[]).await.is_empty());
    }
}
