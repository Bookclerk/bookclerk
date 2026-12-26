//! Places the ISBNs of store feed entries under their works: one batch of
//! the `edition_lookup` job (see `docs/adr/storefront-feeds.md`).
//!
//! A bestseller list names print and ebook editions. Discover records each
//! entry and queues its ISBN ([`LibraryStore::replace_store_feed_works`]);
//! a batch here asks the metadata providers' `MetadataProvider.editions`
//! which work each ISBN's edition belongs to and which audio editions that
//! work has. The edition is resolved into the book model as a catalog work
//! ([`LibraryStore::catalog_work_for_listing`]), so the entry is a work
//! recommendation, and its audio ISBNs are what Discover asks the ISBN
//! storefronts about.

use bookclerk_enrich::{MetadataProviders, ProvidedEditionGroup};
use bookclerk_library::{EditionLookup, EditionLookupOutcome, LibraryStore};
use bookclerk_plugin_abi::{Identifier, IdentifierScheme, MediaKind, MetadataEditionsParams};
use chrono::{DateTime, Utc};

use crate::error::DiscoverError;

/// Most ISBNs one batch asks about.
///
/// Fewer than the plugin contract allows, because a provider that spaces
/// its requests to a service's rate limit must finish the whole batch
/// within the host's call timeout. Placing a book reads its edition and its
/// work, and the catalog plugin reads each with up to six neighbours: 20
/// books are at most seven of its requests.
const LOOKUP_BATCH_ISBNS: u64 = 20;

/// Most work ids a feed entry's listing carries beside its ISBN.
const MAX_WORK_IDS: usize = bookclerk_resolve::listing::MAX_IDENTIFIERS - 1;

/// What one lookup batch did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LookupBatch {
    /// ISBNs asked about.
    pub asked: usize,
    /// ISBNs placed under a work.
    pub placed: usize,
    /// ISBNs no provider knew.
    pub missed: usize,
    /// ISBNs no provider could answer for; asked again after a backoff.
    pub failed: usize,
}

/// An ISBN as the lookup queue keys it: ISBN-13 without separators.
///
/// # Returns
///
/// `None` when `raw` is blank or is not 13 digits once normalized.
#[must_use]
pub fn isbn13(raw: &str) -> Option<String> {
    let value =
        bookclerk_resolve::normalize_identifier(bookclerk_resolve::IdentifierScheme::Isbn, raw)?;
    (value.len() == 13 && value.bytes().all(|b| b.is_ascii_digit())).then_some(value)
}

/// Looks up one batch of due ISBNs (at most 20).
///
/// # Arguments
///
/// * `library` - The library whose lookup queue is read and written.
/// * `providers` - The deployed metadata providers.
/// * `now` - The time due rows are judged against and answers recorded at.
///
/// # Returns
///
/// `None` when no ISBN is due or no provider is deployed (the rows stay
/// due, so deploying a provider places them); otherwise what the batch did.
///
/// # Errors
///
/// Returns the library error of reading or recording the queue; a provider
/// that fails only marks its ISBNs failed.
pub async fn look_up_due_editions(
    library: &LibraryStore,
    providers: &dyn MetadataProviders,
    now: DateTime<Utc>,
) -> Result<Option<LookupBatch>, DiscoverError> {
    if providers.provider_keys().is_empty() {
        return Ok(None);
    }
    let due = library.edition_lookups_due(now, LOOKUP_BATCH_ISBNS).await?;
    if due.is_empty() {
        return Ok(None);
    }
    let params = MetadataEditionsParams {
        identifiers: due
            .iter()
            .map(|lookup| Identifier {
                scheme: IdentifierScheme::Isbn,
                value: lookup.isbn.clone(),
                marketplace: None,
            })
            .collect(),
        media_kinds: vec![MediaKind::Audio],
        credential: Default::default(),
    };
    let answer = providers.editions(&params).await;
    let any_failed = !answer.failures.is_empty();
    let mut batch = LookupBatch {
        asked: due.len(),
        ..LookupBatch::default()
    };
    let mut outcomes = Vec::with_capacity(due.len());
    for lookup in due {
        let groups: Vec<&ProvidedEditionGroup> = answer
            .groups
            .iter()
            .filter(|g| isbn13(&g.group.identifier.value).as_deref() == Some(lookup.isbn.as_str()))
            .collect();
        // A provider without work ids (Hardcover) cannot place the entry,
        // but the audio editions it lists still count.
        let placing = groups.iter().find(|g| !g.group.work_identifiers.is_empty());
        let outcome = match placing {
            Some(first) => place(library, &first.provider, &lookup, &groups).await,
            None if any_failed => EditionLookupOutcome::Failed,
            None => EditionLookupOutcome::Missed,
        };
        match outcome {
            EditionLookupOutcome::Placed { .. } => batch.placed += 1,
            EditionLookupOutcome::Missed => batch.missed += 1,
            EditionLookupOutcome::Failed => batch.failed += 1,
        }
        outcomes.push((lookup, outcome));
    }
    library.finish_edition_lookups(&outcomes, now).await?;
    Ok(Some(batch))
}

/// Resolves the edition `lookup` names into the book model under the work
/// `groups` place it in, and collects that work's audio ISBNs.
///
/// Every provider that knows the ISBN answers a group of its own. Their
/// work ids all name the one book the ISBN belongs to, so the work gets
/// them all (at most [`MAX_WORK_IDS`]), and the audio editions of each are
/// asked for.
///
/// # Arguments
///
/// * `provider` - Plugin key of the first provider that names the work,
///   which derives the catalog edition's id.
/// * `lookup` - The ISBN and the feed entry's title and authors.
/// * `groups` - The groups that answer it, in provider order; at least one
///   names the work.
///
/// # Returns
///
/// [`EditionLookupOutcome::Placed`], or [`EditionLookupOutcome::Failed`]
/// when the edition could not be resolved (logged), so it is tried again.
async fn place(
    library: &LibraryStore,
    provider: &str,
    lookup: &EditionLookup,
    groups: &[&ProvidedEditionGroup],
) -> EditionLookupOutcome {
    let Some(listing) = print_listing(provider, lookup, groups) else {
        tracing::debug!(isbn = %lookup.isbn, "a feed entry is not a valid listing");
        return EditionLookupOutcome::Failed;
    };
    match library.catalog_work_for_listing(&listing).await {
        Ok((work_id, _)) => EditionLookupOutcome::Placed {
            work_id,
            audio_isbns: audio_isbns(groups, &lookup.isbn),
        },
        Err(err) => {
            tracing::warn!(isbn = %lookup.isbn, error = %err, "a feed entry could not be placed");
            EditionLookupOutcome::Failed
        }
    }
}

/// The listing the resolver sees for the print edition a feed entry names:
/// the entry's title and authors, its ISBN, and the work identifiers the
/// providers placed it under. The provider's plugin key and the ISBN derive
/// the catalog edition's id; no store listing is written.
fn print_listing(
    provider: &str,
    lookup: &EditionLookup,
    groups: &[&ProvidedEditionGroup],
) -> Option<bookclerk_resolve::Listing> {
    let credits = lookup
        .authors
        .as_deref()
        .map(bookclerk_resolve::names::split_display_names)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|name| {
            bookclerk_source::records::credit(&name, bookclerk_source::records::CreditRole::Author)
        })
        .collect();
    let mut identifiers = vec![Identifier {
        scheme: IdentifierScheme::Isbn,
        value: lookup.isbn.clone(),
        marketplace: None,
    }];
    for id in groups.iter().flat_map(|g| &g.group.work_identifiers) {
        let names_work = matches!(
            id.scheme,
            IdentifierScheme::OpenLibraryWork
                | IdentifierScheme::CatalogWork
                | IdentifierScheme::SourceWork
        );
        if names_work && identifiers.len() <= MAX_WORK_IDS && !identifiers.contains(id) {
            identifiers.push(id.clone());
        }
    }
    let hit = bookclerk_source::CatalogHit {
        product_id: lookup.isbn.clone(),
        title: lookup.title.clone(),
        work_kind: bookclerk_source::records::WorkKind::Book,
        expression_kind: bookclerk_source::records::ExpressionKind::Text,
        media_kind: MediaKind::Print,
        identifiers,
        credits,
        ..bookclerk_source::CatalogHit::default()
    };
    let mut draft = bookclerk_source::listing::catalog_hit_draft(&hit, "");
    draft.plugin_key = provider.to_string();
    bookclerk_resolve::Listing::from_draft(&draft).ok()
}

/// The ISBN-13s of the audio editions in `groups`, in the providers' order,
/// without `asked` and without repeats.
fn audio_isbns(groups: &[&ProvidedEditionGroup], asked: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for edition in groups
        .iter()
        .flat_map(|g| &g.group.editions)
        .filter(|e| e.media_kind == MediaKind::Audio)
    {
        for id in edition
            .identifiers
            .iter()
            .filter(|id| id.scheme == IdentifierScheme::Isbn)
        {
            if let Some(isbn) = isbn13(&id.value) {
                if isbn != asked && !out.contains(&isbn) {
                    out.push(isbn);
                }
            }
        }
    }
    out.truncate(bookclerk_library::MAX_LOOKUP_AUDIO_ISBNS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use bookclerk_enrich::{ChaptersAnswer, EditionsAnswer, MetadataAnswer, ProviderFailure};
    use bookclerk_plugin_abi::{
        MetadataChaptersParams, MetadataEditionGroup, MetadataLookupParams, MetadataRecord,
        MetadataSearchParams,
    };
    use bookclerk_source::records::{ExpressionKind, WorkKind};

    /// Providers that answer `editions` with fixed groups and failures.
    struct Fixed {
        /// The groups every call answers.
        groups: Vec<ProvidedEditionGroup>,
        /// Whether a provider failed.
        fail: bool,
    }

    #[async_trait]
    impl MetadataProviders for Fixed {
        fn provider_keys(&self) -> Vec<String> {
            vec!["openlibrary".into()]
        }

        async fn lookup(&self, _params: &MetadataLookupParams) -> MetadataAnswer {
            MetadataAnswer::default()
        }

        async fn search(&self, _params: &MetadataSearchParams) -> MetadataAnswer {
            MetadataAnswer::default()
        }

        async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
            ChaptersAnswer::default()
        }

        async fn editions(&self, _params: &MetadataEditionsParams) -> EditionsAnswer {
            EditionsAnswer {
                groups: self.groups.clone(),
                failures: if self.fail {
                    vec![ProviderFailure {
                        provider: "other".into(),
                        message: "unavailable".into(),
                        retry_after: None,
                    }]
                } else {
                    Vec::new()
                },
            }
        }
    }

    /// An ISBN identifier.
    fn isbn(value: &str) -> Identifier {
        Identifier {
            scheme: IdentifierScheme::Isbn,
            value: value.into(),
            marketplace: None,
        }
    }

    /// A group placing `asked` under Open Library work `work`, with one
    /// audio edition carrying `audio`.
    fn group(asked: &str, work: &str, audio: &str) -> ProvidedEditionGroup {
        ProvidedEditionGroup {
            provider: "openlibrary".into(),
            group: MetadataEditionGroup {
                identifier: isbn(asked),
                work_identifiers: vec![Identifier {
                    scheme: IdentifierScheme::OpenLibraryWork,
                    value: work.into(),
                    marketplace: None,
                }],
                editions: vec![MetadataRecord {
                    title: "Audio".into(),
                    work_kind: WorkKind::Book,
                    expression_kind: ExpressionKind::Narration,
                    media_kind: MediaKind::Audio,
                    identifiers: vec![isbn(audio), isbn(asked)],
                    ..MetadataRecord::default()
                }],
                other_identifiers: Vec::new(),
            },
        }
    }

    /// A feed entry at `position` for `isbn`.
    fn entry(position: u32, isbn: &str, title: &str) -> bookclerk_library::FeedWork {
        bookclerk_library::FeedWork {
            position,
            rank: position + 1,
            isbn: isbn.into(),
            title: title.into(),
            authors: Some("Andy Weir".into()),
        }
    }

    #[test]
    fn isbn13_normalizes_and_refuses_what_is_not_one() {
        assert_eq!(
            isbn13("978-0-593-13520-4").as_deref(),
            Some("9780593135204")
        );
        assert_eq!(isbn13("0593135202").as_deref(), Some("9780593135204"));
        assert_eq!(isbn13("B00ABCDEFG"), None);
        assert_eq!(isbn13(" "), None);
    }

    #[tokio::test]
    async fn a_batch_places_misses_and_fails() {
        {
            let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
                .await
                .unwrap();
            let now = Utc::now();
            let placed = "9780593135204";
            let unknown = "9780000000002";
            store
                .replace_store_feed_works(
                    "feed",
                    &[
                        entry(0, placed, "Project Hail Mary"),
                        entry(1, unknown, "Unknown"),
                    ],
                    now,
                )
                .await
                .unwrap();
            let providers = Fixed {
                groups: vec![group(placed, "OL21745884W", "9781713630296")],
                fail: false,
            };
            let batch = look_up_due_editions(&store, &providers, now)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                batch,
                LookupBatch {
                    asked: 2,
                    placed: 1,
                    missed: 1,
                    failed: 0
                },
            );
            let works = store.store_feed_works(&["feed".to_string()]).await.unwrap();
            let work_id = works[0].work_id.clone().unwrap();
            assert_eq!(works[0].audio_isbns, ["9781713630296"]);
            assert_eq!(works[1].work_id, None);
            // Nothing is due until the answers age.
            assert!(look_up_due_editions(&store, &providers, now)
                .await
                .unwrap()
                .is_none());

            // A second entry naming the same Open Library work joins its
            // work through the work id, whatever its title.
            let other = "9780593135211";
            store
                .replace_store_feed_works("feed-2", &[entry(0, other, "PHM (movie tie-in)")], now)
                .await
                .unwrap();
            let failing = Fixed {
                groups: vec![group(other, "OL21745884W", "9781713630296")],
                fail: true,
            };
            look_up_due_editions(&store, &failing, now).await.unwrap();
            let works = store
                .store_feed_works(&["feed-2".to_string()])
                .await
                .unwrap();
            assert_eq!(works[0].work_id.as_deref(), Some(work_id.as_str()));

            // With a provider failing, an ISBN nobody placed is not "not
            // found": it fails and is asked again.
            let third = "9780593135228";
            store
                .replace_store_feed_works("feed-3", &[entry(0, third, "Third")], now)
                .await
                .unwrap();
            let batch = look_up_due_editions(&store, &failing, now)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(batch.failed, 1);
        }
    }

    #[tokio::test]
    async fn providers_that_know_the_isbn_add_up() {
        // A catalog id joins works, and so does any other source's id.
        for (other_scheme, other_id) in [
            (IdentifierScheme::CatalogWork, "W06AFKFDX4VVWS5XJ6GN2T8YHQ3"),
            (IdentifierScheme::SourceWork, "goodreads:44767458"),
        ] {
            let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
                .await
                .unwrap();
            let now = Utc::now();
            let (first, second) = ("9780593135204", "9780593135211");
            let from_catalog = |asked: &str, audio: &str| {
                let mut found = group(asked, "", audio);
                found.provider = "catalog".into();
                found.group.work_identifiers = vec![Identifier {
                    scheme: other_scheme,
                    value: other_id.into(),
                    marketplace: None,
                }];
                found
            };
            store
                .replace_store_feed_works(
                    "feed",
                    &[
                        entry(0, first, "Project Hail Mary"),
                        entry(1, second, "PHM"),
                    ],
                    now,
                )
                .await
                .unwrap();
            let providers = Fixed {
                groups: vec![
                    group(first, "OL21745884W", "9781713630296"),
                    from_catalog(first, "9781603935470"),
                    from_catalog(second, "9781713630296"),
                ],
                fail: false,
            };
            let batch = look_up_due_editions(&store, &providers, now)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(batch.placed, 2);
            let works = store.store_feed_works(&["feed".to_string()]).await.unwrap();
            assert_eq!(works[0].audio_isbns, ["9781713630296", "9781603935470"]);
            // The second ISBN is known to the catalog alone; its work id joins
            // it to the work the first one was placed under.
            assert!(works[0].work_id.is_some());
            assert_eq!(works[0].work_id, works[1].work_id);
        }
    }

    #[tokio::test]
    async fn a_provider_without_work_ids_adds_its_audio_but_does_not_place() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let now = Utc::now();
        let (both, alone) = ("9780593135204", "9780593135211");
        let without_work = |asked: &str, audio: &str| {
            let mut found = group(asked, "", audio);
            found.provider = "hardcover".into();
            found.group.work_identifiers.clear();
            found
        };
        store
            .replace_store_feed_works(
                "feed",
                &[entry(0, both, "Project Hail Mary"), entry(1, alone, "PHM")],
                now,
            )
            .await
            .unwrap();
        let providers = Fixed {
            groups: vec![
                without_work(both, "9781603935470"),
                group(both, "OL21745884W", "9781713630296"),
                without_work(alone, "9781603935470"),
            ],
            fail: false,
        };
        let batch = look_up_due_editions(&store, &providers, now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((batch.placed, batch.missed), (1, 1));
        let works = store.store_feed_works(&["feed".to_string()]).await.unwrap();
        assert_eq!(works[0].audio_isbns, ["9781603935470", "9781713630296"]);
        assert_eq!(works[1].work_id, None);
    }

    #[tokio::test]
    async fn many_work_ids_and_repeats_still_place_the_entry() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let now = Utc::now();
        let asked = "9780593135204";
        store
            .replace_store_feed_works("feed", &[entry(0, asked, "Project Hail Mary")], now)
            .await
            .unwrap();
        let mut many = group(asked, "", "9781713630296");
        many.group.work_identifiers = (0..40)
            .map(|n| Identifier {
                scheme: IdentifierScheme::OpenLibraryWork,
                value: format!("OL{}W", 100 + n / 2),
                marketplace: None,
            })
            .collect();
        let groups = [group(asked, "OL100W", "9781713630296"), many];
        let lookup = store.edition_lookups_due(now, 1).await.unwrap().remove(0);
        let refs: Vec<&ProvidedEditionGroup> = groups.iter().collect();
        let listing = print_listing("openlibrary", &lookup, &refs).expect("a valid listing");
        assert_eq!(
            listing.identifiers.len(),
            bookclerk_resolve::listing::MAX_IDENTIFIERS
        );
        let providers = Fixed {
            groups: groups.to_vec(),
            fail: false,
        };
        let batch = look_up_due_editions(&store, &providers, now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(batch.placed, 1);
    }

    #[tokio::test]
    async fn a_batch_stays_small_enough_for_a_paced_provider() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let now = Utc::now();
        let entries: Vec<_> = (0..25u32)
            .map(|n| entry(n, &format!("978{n:010}"), "Title"))
            .collect();
        store
            .replace_store_feed_works("feed", &entries, now)
            .await
            .unwrap();
        let providers = Fixed {
            groups: Vec::new(),
            fail: false,
        };
        for asked in [20, 5] {
            let batch = look_up_due_editions(&store, &providers, now)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(batch.asked, asked);
        }
    }
}
