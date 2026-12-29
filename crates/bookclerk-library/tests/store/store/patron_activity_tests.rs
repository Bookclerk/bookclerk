//! What plugins change and look up for patrons, and the outside accounts
//! patrons link, under every database profile.

use bookclerk_plugin_abi::activity::{
    check_activity_query, check_redeem_code, CheckedRedeem, LinkCodeRef,
};
use bookclerk_plugin_abi::{
    ActivityChange, ActivityEdit, ActivityEntry, ActivityFollowKind, ActivityFollowRef,
    ActivityKind, ActivityOutcome, ActivityPage, ActivityQuery, ActivityRemove, BookRef,
    FinishedSet, LinkCodeKind, LinkCodeMade, PluginErrorCode, PositionSet, RatingSet,
    ReadingStatus, ReadingStatusSet, RedeemCodeParams, ReviewSet, WishAdd,
};
use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _, QueryOrder as _};

use crate::entities::{
    domain_events, plugin_link_codes, plugin_patron_link_requests, series, title_requests,
};
use crate::models::{UserRole, UserStatus};
use crate::test_support::{sqlite::memory, Profile};
use crate::{
    EditionProgressEdit, LibraryStore, PlaybackMs, PluginChangeKind, RedeemedLinkCode,
    UserStateEdit,
};

/// The plugin the tests act as.
const PLUGIN: &str = "local:discord";

/// A library with one held book, one listed book and two patrons.
struct Shelf {
    /// The library.
    store: LibraryStore,
    /// The patron the plugin mostly acts for.
    riley: i64,
    /// Another patron.
    sam: i64,
    /// The held book's work.
    work: String,
    /// The held book's edition.
    edition: String,
}

/// A listing of `title` at Audible.
fn listing(product: &str, title: &str, author: &str) -> crate::CatalogListing {
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: title.into(),
        credits: vec![(author.into(), resolve::CreditRole::Author, None)],
        series: vec![("The Expanse".into(), Some("1".into()))],
        identifiers: vec![(resolve::IdentifierScheme::Asin, product.into(), None)],
        ..resolve::ListingDraft::default()
    };
    crate::CatalogListing {
        draft,
        detail: crate::ListingDetail {
            authors: Some(author.into()),
            series: Some("The Expanse".into()),
            ..crate::ListingDetail::default()
        },
        offers: Vec::new(),
    }
}

impl Shelf {
    /// The library, with "Held Book" held and "Listed Book" only listed.
    async fn new(profile: Profile) -> Self {
        let store = memory(profile).await.into_store();
        let mut users = Vec::new();
        for name in ["Riley", "Sam"] {
            users.push(
                store
                    .create_user(UserRole::Member, Some(name), None)
                    .await
                    .unwrap()
                    .id,
            );
        }
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = crate::NewBook::minimal("B0HELD0001", "acct", "us", "Held Book");
        book.length_minutes = Some(600);
        let record = store.upsert_book(&book).await.unwrap();
        store
            .record_catalog_listings(&[listing("B0LISTED01", "Listed Book", "Ann Author")])
            .await
            .unwrap();
        Self {
            riley: users[0],
            sam: users[1],
            work: store
                .work_of_holding(&record.holding_id)
                .await
                .unwrap()
                .unwrap(),
            edition: store
                .edition_of_holding(&record.holding_id)
                .await
                .unwrap()
                .unwrap(),
            store,
        }
    }

    /// The held book by its work.
    fn held(&self) -> BookRef {
        BookRef {
            work_id: Some(self.work.clone()),
            ..BookRef::default()
        }
    }

    /// Makes `change` for `patron` as [`PLUGIN`].
    async fn change(
        &self,
        patron: i64,
        change: ActivityChange,
    ) -> Result<ActivityOutcome, PluginErrorCode> {
        self.store
            .change_patron_activity(
                PLUGIN,
                &ActivityEdit {
                    patron_id: patron.to_string(),
                    change,
                },
            )
            .await
            .map(|changed| changed.outcome)
            .map_err(|err| err.code)
    }

    /// Looks up one page.
    async fn page(&self, query: ActivityQuery, identity: bool) -> ActivityPage {
        self.store
            .list_patron_activity(&check_activity_query(&query).unwrap(), identity)
            .await
            .unwrap()
    }

    /// Every entry of `kind`.
    async fn all(&self, kind: ActivityKind, identity: bool) -> Vec<ActivityEntry> {
        self.page(
            ActivityQuery {
                kind,
                ..ActivityQuery::default()
            },
            identity,
        )
        .await
        .entries
    }

    /// The types and payloads of every event a plugin caused, oldest first.
    async fn plugin_events(&self) -> Vec<(String, serde_json::Value)> {
        domain_events::Entity::find()
            .order_by_asc(domain_events::Column::OccurredAt)
            .all(self.store.db())
            .await
            .unwrap()
            .into_iter()
            .map(|event| {
                let payload: serde_json::Value = serde_json::from_str(&event.payload).unwrap();
                (event.event_type, payload)
            })
            .filter(|(_, payload)| payload["origin"] == "plugin")
            .collect()
    }
}

/// A book named by its ASIN.
fn asin(asin: &str) -> BookRef {
    BookRef {
        asin: Some(asin.into()),
        ..BookRef::default()
    }
}

#[tokio::test]
async fn a_plugin_wishes_for_known_and_unknown_books_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let wish = |book: BookRef| {
            ActivityChange::AddWish(WishAdd {
                book,
                title: None,
                authors: None,
            })
        };
        let listed = BookRef {
            plugin_key: Some("audible".into()),
            product_id: Some("B0LISTED01".into()),
            ..BookRef::default()
        };
        // A book a store lists, one nobody knows yet, and one by a store's
        // own number.
        let unnumbered = BookRef {
            product_id: Some("4711".into()),
            ..BookRef::default()
        };
        for book in [listed.clone(), asin("B0NEW00001"), unnumbered.clone()] {
            assert_eq!(
                shelf.change(shelf.riley, wish(book.clone())).await,
                Ok(ActivityOutcome::Saved),
                "{name}: {book:?}"
            );
            assert_eq!(
                shelf.change(shelf.riley, wish(book.clone())).await,
                Ok(ActivityOutcome::Unchanged),
                "{name}: {book:?} again"
            );
        }
        let wishes = shelf.all(ActivityKind::Wish, true).await;
        let mut titles: Vec<_> = wishes
            .iter()
            .map(|entry| match entry {
                ActivityEntry::Wish(wish) => {
                    assert_eq!(wish.patron_id, Some(shelf.riley.to_string()));
                    wish.title.clone()
                }
                other => panic!("{other:?}"),
            })
            .collect();
        titles.sort();
        assert_eq!(
            titles,
            ["ASIN B0NEW00001", "Listed Book", "discord 4711"],
            "{name}"
        );
        // Their stores are asked about all three, by the usual job.
        let intake = shelf.store.catalog_intake_page(10).await.unwrap();
        assert_eq!(intake.len(), 3, "{name}");
        assert!(intake
            .iter()
            .any(|item| item.payload.contains(r#""product_id":"4711""#)));

        // An id the library does not have is no wish.
        let nothing = BookRef {
            work_id: Some("nope".into()),
            ..BookRef::default()
        };
        assert_eq!(
            shelf.change(shelf.riley, wish(nothing)).await,
            Err(PluginErrorCode::NotFound)
        );

        for book in [listed.clone(), asin("B0NEW00001"), unnumbered] {
            assert_eq!(
                shelf
                    .change(shelf.riley, ActivityChange::RemoveWish(book))
                    .await,
                Ok(ActivityOutcome::Saved),
                "{name}"
            );
        }
        assert_eq!(
            shelf
                .change(shelf.riley, ActivityChange::RemoveWish(listed))
                .await,
            Ok(ActivityOutcome::Unchanged),
            "{name}"
        );
        assert_eq!(
            shelf
                .change(shelf.riley, ActivityChange::RemoveWish(asin("B0NOBODY01")))
                .await,
            Err(PluginErrorCode::NotFound),
            "{name}"
        );
        let events = shelf.plugin_events().await;
        assert!(
            events
                .iter()
                .all(|(_, payload)| payload["originPlugin"] == PLUGIN),
            "{name}: {events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|(kind, _)| kind == "wishlist_removed")
                .count(),
            3,
            "{name}: {events:?}"
        );
    }
}

#[tokio::test]
async fn a_wish_is_known_by_its_name_and_not_its_title_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let titled = |book: &BookRef, authors: &str| {
            ActivityChange::AddWish(WishAdd {
                book: book.clone(),
                title: Some("Emma".into()),
                authors: Some(authors.into()),
            })
        };
        let first = asin("B0EMMA0001");
        let other = asin("B0EMMA0002");
        let numbered = BookRef {
            product_id: Some("4711".into()),
            ..BookRef::default()
        };
        for (book, authors) in [
            (&first, "Jane Austen"),
            (&other, "Someone Else"),
            (&numbered, "A Third"),
        ] {
            assert_eq!(
                shelf.change(shelf.riley, titled(book, authors)).await,
                Ok(ActivityOutcome::Saved),
                "{name}: {book:?}"
            );
        }
        assert_eq!(
            shelf
                .change(shelf.riley, titled(&numbered, "A Third"))
                .await,
            Ok(ActivityOutcome::Unchanged),
            "{name}"
        );
        // No store has placed any of them: the name they were wished by
        // finds each again.
        for left in [&numbered, &other, &first].iter().zip([2, 1, 0]) {
            let (book, left) = left;
            assert_eq!(
                shelf
                    .change(shelf.riley, ActivityChange::RemoveWish((*book).clone()))
                    .await,
                Ok(ActivityOutcome::Saved),
                "{name}: {book:?}"
            );
            assert_eq!(
                shelf.all(ActivityKind::Wish, true).await.len(),
                left,
                "{name}: {book:?}"
            );
        }
    }
}

/// A store's number nobody has looked up may be another recording of a book
/// the patron wished for already, whatever its title says. It is a wish of
/// its own, and looked up, until a store has placed it.
#[tokio::test]
async fn an_unplaced_product_is_not_taken_for_a_wish_of_its_title_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let wish = |book: &BookRef| {
            ActivityChange::AddWish(WishAdd {
                book: book.clone(),
                title: Some("Listed Book".into()),
                authors: Some("Ann Author".into()),
            })
        };
        let listed = BookRef {
            plugin_key: Some("audible".into()),
            product_id: Some("B0LISTED01".into()),
            ..BookRef::default()
        };
        let numbered = BookRef {
            product_id: Some("4711".into()),
            ..BookRef::default()
        };
        // Either way round: the known recording neither takes the unplaced
        // wish over nor is taken for it.
        for order in [[&listed, &numbered], [&numbered, &listed]] {
            for book in order {
                assert_eq!(
                    shelf.change(shelf.riley, wish(book)).await,
                    Ok(ActivityOutcome::Saved),
                    "{name}: {book:?}"
                );
            }
            for book in order {
                assert_eq!(
                    shelf.change(shelf.riley, wish(book)).await,
                    Ok(ActivityOutcome::Unchanged),
                    "{name}: {book:?} again"
                );
            }
            let mut wishes = title_requests::Entity::find()
                .filter(title_requests::Column::Status.eq("open"))
                .all(shelf.store.db())
                .await
                .unwrap();
            assert_eq!(wishes.len(), 2, "{name}");
            assert_eq!(wishes[0].work_id, wishes[1].work_id, "{name}: one title");
            let intake = shelf.store.catalog_intake_page(10).await.unwrap();
            assert!(
                intake
                    .iter()
                    .any(|item| item.payload.contains(r#""product_id":"4711""#)),
                "{name}: its store is asked"
            );

            // The store says it is the recording wished for already: one wish.
            let known = wishes.iter().position(|w| w.edition_id.is_some()).unwrap();
            let known = wishes.swap_remove(known);
            let placed = crate::WishWork {
                work_id: known.work_id.clone(),
                edition_id: known.edition_id.clone(),
            };
            let unplaced = wishes.remove(0);
            assert_eq!(
                shelf
                    .store
                    .repoint_read_wish(unplaced, &placed)
                    .await
                    .unwrap(),
                crate::Repointed::Folded(known.uuid),
                "{name}"
            );
            assert_eq!(shelf.all(ActivityKind::Wish, true).await.len(), 1, "{name}");
            assert_eq!(
                shelf
                    .change(shelf.riley, ActivityChange::RemoveWish(listed.clone()))
                    .await,
                Ok(ActivityOutcome::Saved),
                "{name}"
            );
        }
    }
}

#[tokio::test]
async fn a_wish_under_another_sign_in_is_the_same_wish() {
    let shelf = Shelf::new(Profile::ALL[0]).await;
    shelf
        .store
        .ensure_local_portal_identity(shelf.riley, Some("Riley"))
        .await
        .unwrap();
    let other = shelf
        .store
        .upsert_portal_identity("integration", "riley-1", Some("Riley"))
        .await
        .unwrap();
    crate::entities::portal_identities::Entity::update_many()
        .col_expr(
            crate::entities::portal_identities::Column::UserId,
            sea_orm::sea_query::Expr::value(shelf.riley),
        )
        .filter(crate::entities::portal_identities::Column::Id.eq(other.id))
        .exec(shelf.store.db())
        .await
        .unwrap();
    shelf
        .store
        .create_title_request_for(
            &crate::NewTitleRequest {
                uuid: None,
                identity_id: Some(other.id),
                title: "Held Book".into(),
                authors: None,
                asin: None,
                isbn: None,
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            },
            Some(&crate::WishWork {
                work_id: shelf.work.clone(),
                edition_id: None,
            }),
            crate::ChangeOrigin::Patron,
        )
        .await
        .unwrap();
    let wish = ActivityChange::AddWish(WishAdd {
        book: shelf.held(),
        title: None,
        authors: None,
    });
    assert_eq!(
        shelf.change(shelf.riley, wish).await,
        Ok(ActivityOutcome::Unchanged)
    );
    assert_eq!(shelf.all(ActivityKind::Wish, true).await.len(), 1);
}

#[tokio::test]
async fn an_old_change_does_not_bring_a_removed_review_back_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
        let write = |at: Option<u64>| {
            ActivityChange::SetReview(ReviewSet {
                book: shelf.held(),
                title: None,
                text: "Liked it".into(),
                changed_at_unix_ms: at,
            })
        };
        let old = now - 86_400_000;
        assert_eq!(
            shelf.change(shelf.riley, write(Some(old))).await,
            Ok(ActivityOutcome::Saved),
            "{name}"
        );
        // The patron takes it back, in the app.
        shelf
            .store
            .write_user_review(shelf.riley, &shelf.work, None, None)
            .await
            .unwrap();
        assert_eq!(
            shelf.change(shelf.riley, write(Some(old))).await,
            Ok(ActivityOutcome::Outdated),
            "{name}"
        );
        assert_eq!(
            shelf.change(shelf.riley, write(None)).await,
            Ok(ActivityOutcome::Saved),
            "{name}: written after the removal"
        );
    }
}

#[tokio::test]
async fn the_end_of_an_edition_keeps_it_finished() {
    let shelf = Shelf::new(Profile::ALL[0]).await;
    let edition = BookRef {
        edition_id: Some(shelf.edition.clone()),
        ..BookRef::default()
    };
    shelf
        .change(
            shelf.riley,
            ActivityChange::SetFinished(FinishedSet {
                book: edition.clone(),
                finished: true,
                changed_at_unix_ms: None,
            }),
        )
        .await
        .unwrap();
    shelf
        .change(
            shelf.riley,
            ActivityChange::SetPosition(PositionSet {
                book: edition,
                position_ms: 600 * 60_000,
                changed_at_unix_ms: None,
            }),
        )
        .await
        .unwrap();
    let state =
        crate::entities::user_title_state::Entity::find_by_id((shelf.riley, shelf.work.clone()))
            .one(shelf.store.db())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(state.is_finished, 1);
}

#[tokio::test]
async fn a_plugin_records_reading_and_the_newest_change_wins_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let position = |ms, at| {
            ActivityChange::SetPosition(PositionSet {
                book: shelf.held(),
                position_ms: ms,
                changed_at_unix_ms: at,
            })
        };
        assert_eq!(
            shelf.change(shelf.riley, position(60_000, None)).await,
            Ok(ActivityOutcome::Saved),
            "{name}"
        );
        assert_eq!(
            shelf.change(shelf.riley, position(60_000, None)).await,
            Ok(ActivityOutcome::Unchanged),
            "{name}"
        );
        assert_eq!(
            shelf
                .change(shelf.riley, position(30_000, Some(1_000)))
                .await,
            Ok(ActivityOutcome::Outdated),
            "{name}: 1970 is older than a moment ago"
        );
        match shelf.all(ActivityKind::Progress, true).await.as_slice() {
            [ActivityEntry::Progress(entry)] => {
                assert_eq!(entry.patron_id, Some(shelf.riley.to_string()));
                assert_eq!(entry.work_id.as_ref(), Some(&shelf.work));
                assert_eq!(entry.edition_id, shelf.edition);
                assert_eq!(entry.position_ms, 60_000);
                assert!(!entry.finished);
                assert!(entry.changed_at_unix_ms > 0);
            }
            other => panic!("{name}: {other:?}"),
        }

        // A shelf and a finished mark follow each other as in the editor.
        assert_eq!(
            shelf
                .change(
                    shelf.riley,
                    ActivityChange::SetReadingStatus(ReadingStatusSet {
                        book: shelf.held(),
                        status: ReadingStatus::Read,
                        started_on: Some("2026-01-02".into()),
                        finished_on: None,
                        changed_at_unix_ms: None,
                    })
                )
                .await,
            Ok(ActivityOutcome::Saved),
            "{name}"
        );
        match shelf
            .all(ActivityKind::ReadingStatus, false)
            .await
            .as_slice()
        {
            [ActivityEntry::ReadingStatus(entry)] => {
                assert_eq!(entry.patron_id, None, "{name}: not without consent");
                assert_eq!(entry.status, ReadingStatus::Read);
                assert!(entry.finished, "{name}");
                assert_eq!(entry.started_on.as_deref(), Some("2026-01-02"));
            }
            other => panic!("{name}: {other:?}"),
        }
        assert_eq!(
            shelf
                .change(
                    shelf.riley,
                    ActivityChange::SetFinished(FinishedSet {
                        book: shelf.held(),
                        finished: true,
                        changed_at_unix_ms: None,
                    })
                )
                .await,
            Ok(ActivityOutcome::Unchanged),
            "{name}: read is finished"
        );
        assert!(shelf
            .plugin_events()
            .await
            .iter()
            .any(|(kind, _)| kind == crate::READING_STATUS_CHANGED));
    }
}

#[tokio::test]
async fn a_plugin_rates_and_reviews_without_posting_to_stores_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let rate = |overall, story| {
            ActivityChange::SetRating(RatingSet {
                book: shelf.held(),
                overall,
                performance: None,
                story,
                changed_at_unix_ms: None,
            })
        };
        assert_eq!(
            shelf.change(shelf.riley, rate(Some(4.5), None)).await,
            Ok(ActivityOutcome::Saved)
        );
        // The rating left out stays.
        assert_eq!(
            shelf.change(shelf.riley, rate(None, Some(3.0))).await,
            Ok(ActivityOutcome::Saved)
        );
        match shelf.all(ActivityKind::Rating, true).await.as_slice() {
            [ActivityEntry::Rating(entry)] => {
                assert_eq!(
                    (entry.overall, entry.performance, entry.story),
                    (Some(4.5), None, Some(3.0)),
                    "{name}"
                );
            }
            other => panic!("{name}: {other:?}"),
        }
        let remove = || ActivityRemove {
            book: shelf.held(),
            changed_at_unix_ms: None,
        };
        assert_eq!(
            shelf
                .change(shelf.riley, ActivityChange::RemoveRating(remove()))
                .await,
            Ok(ActivityOutcome::Saved)
        );
        assert!(shelf.all(ActivityKind::Rating, true).await.is_empty());

        // The patron had asked for their review to be posted on their store.
        // Words they did not write are not.
        shelf
            .store
            .write_user_review(
                shelf.riley,
                &shelf.work,
                Some(&crate::Review {
                    title: None,
                    text: "Mine".into(),
                }),
                Some(true),
            )
            .await
            .unwrap();
        assert_eq!(
            shelf
                .change(
                    shelf.riley,
                    ActivityChange::SetReview(ReviewSet {
                        book: shelf.held(),
                        title: Some("Great".into()),
                        text: "  A plugin's words.  ".into(),
                        changed_at_unix_ms: None,
                    })
                )
                .await,
            Ok(ActivityOutcome::Saved)
        );
        let stored =
            crate::entities::user_reviews::Entity::find_by_id((shelf.riley, shelf.work.clone()))
                .one(shelf.store.db())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(stored.body, "A plugin's words.", "{name}");
        assert_eq!(stored.post_to_store, Some(0), "{name}");
        let page = serde_json::to_string(&shelf.all(ActivityKind::Review, true).await).unwrap();
        assert!(!page.contains("words"), "{name}: {page}");
        assert_eq!(
            shelf
                .change(shelf.riley, ActivityChange::RemoveReview(remove()))
                .await,
            Ok(ActivityOutcome::Saved)
        );
        assert!(shelf.all(ActivityKind::Review, true).await.is_empty());
    }
}

#[tokio::test]
async fn a_plugin_follows_a_series_once_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let id = series::Entity::find()
            .one(shelf.store.db())
            .await
            .unwrap()
            .unwrap()
            .id;
        let follow = ActivityFollowRef {
            kind: ActivityFollowKind::Series,
            id,
        };
        for (change, expected) in [
            (
                ActivityChange::AddFollow(follow.clone()),
                ActivityOutcome::Saved,
            ),
            (
                ActivityChange::AddFollow(follow.clone()),
                ActivityOutcome::Unchanged,
            ),
        ] {
            assert_eq!(shelf.change(shelf.riley, change).await, Ok(expected));
        }
        match shelf.all(ActivityKind::Follow, true).await.as_slice() {
            [ActivityEntry::Follow(entry)] => {
                assert_eq!(entry.name, "The Expanse", "{name}");
                assert_eq!(entry.follow, follow);
                assert_eq!(entry.patron_id, Some(shelf.riley.to_string()));
            }
            other => panic!("{name}: {other:?}"),
        }
        for expected in [ActivityOutcome::Saved, ActivityOutcome::Unchanged] {
            assert_eq!(
                shelf
                    .change(shelf.riley, ActivityChange::RemoveFollow(follow.clone()))
                    .await,
                Ok(expected),
                "{name}"
            );
        }
        assert_eq!(
            shelf
                .change(
                    shelf.riley,
                    ActivityChange::AddFollow(ActivityFollowRef {
                        kind: ActivityFollowKind::Person,
                        id: "nope".into(),
                    })
                )
                .await,
            Err(PluginErrorCode::NotFound)
        );
        let kinds: Vec<_> = shelf
            .plugin_events()
            .await
            .into_iter()
            .map(|(kind, payload)| (kind, payload["originPlugin"].clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("follow_added".to_owned(), PLUGIN.into()),
                ("follow_removed".to_owned(), PLUGIN.into())
            ],
            "{name}"
        );
        let mut noted: Vec<_> = shelf
            .store
            .plugin_changes_for(shelf.riley, 10)
            .await
            .unwrap()
            .into_iter()
            .map(|change| (change.kind, change.title, change.changes, change.plugin_key))
            .collect();
        noted.sort_by_key(|(kind, ..)| kind.as_str());
        assert_eq!(
            noted,
            [
                (
                    PluginChangeKind::AddFollow,
                    "The Expanse".to_owned(),
                    1,
                    PLUGIN.to_owned()
                ),
                (
                    PluginChangeKind::RemoveFollow,
                    "The Expanse".to_owned(),
                    1,
                    PLUGIN.to_owned()
                ),
            ],
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_series_of_hidden_books_cannot_be_followed() {
    use crate::config_documents::{
        set_default_patron_scope, verify_patron_administrator, PatronScope, RuleEffect, ScopeField,
        ScopeRule,
    };
    let shelf = Shelf::new(Profile::ALL[0]).await;
    let admin = shelf
        .store
        .create_user(UserRole::Administrator, Some("Ada"), None)
        .await
        .unwrap();
    let actor = verify_patron_administrator(&shelf.store, admin.id)
        .await
        .unwrap();
    // The series' own name is not hidden, only every book of it.
    set_default_patron_scope(
        &shelf.store,
        &actor,
        PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "Ann Author".into(),
                effect: RuleEffect::Exclude,
            }],
            explicit: Default::default(),
        },
    )
    .await
    .unwrap();
    let series = series::Entity::find()
        .one(shelf.store.db())
        .await
        .unwrap()
        .unwrap()
        .id;
    let follow = ActivityChange::AddFollow(ActivityFollowRef {
        kind: ActivityFollowKind::Series,
        id: series,
    });
    assert_eq!(
        shelf.change(shelf.riley, follow.clone()).await,
        Err(PluginErrorCode::NotFound)
    );
    assert_eq!(
        shelf.change(admin.id, follow).await,
        Ok(ActivityOutcome::Saved)
    );
}

#[tokio::test]
async fn a_plugin_has_the_patrons_own_limits_under_every_profile() {
    use crate::config_documents::{
        set_default_patron_scope, verify_patron_administrator, PatronScope, RuleEffect, ScopeField,
        ScopeRule,
    };
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let admin = shelf
            .store
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();
        let actor = verify_patron_administrator(&shelf.store, admin.id)
            .await
            .unwrap();
        set_default_patron_scope(
            &shelf.store,
            &actor,
            PatronScope {
                rules: vec![
                    ScopeRule {
                        field: ScopeField::Author,
                        value: "Ann Author".into(),
                        effect: RuleEffect::Exclude,
                    },
                    ScopeRule {
                        field: ScopeField::Series,
                        value: "The Expanse".into(),
                        effect: RuleEffect::Exclude,
                    },
                ],
                explicit: Default::default(),
            },
        )
        .await
        .unwrap();
        let hidden = asin("B0LISTED01");
        let listed = shelf
            .store
            .match_listening_items(&[crate::ListeningIdentifiers {
                asin: Some("B0LISTED01".into()),
                isbn: None,
            }])
            .await
            .unwrap();
        assert!(listed[0].work_id.is_some(), "{name}: the library knows it");
        let series = series::Entity::find()
            .one(shelf.store.db())
            .await
            .unwrap()
            .unwrap()
            .id;
        for change in [
            ActivityChange::AddWish(WishAdd {
                book: hidden.clone(),
                title: None,
                authors: None,
            }),
            ActivityChange::SetFinished(FinishedSet {
                book: hidden.clone(),
                finished: true,
                changed_at_unix_ms: None,
            }),
            ActivityChange::AddFollow(ActivityFollowRef {
                kind: ActivityFollowKind::Series,
                id: series,
            }),
        ] {
            assert_eq!(
                shelf.change(shelf.riley, change.clone()).await,
                Err(PluginErrorCode::NotFound),
                "{name}: {change:?}"
            );
            // The library staff see everything.
            assert_eq!(
                shelf.change(admin.id, change.clone()).await,
                Ok(ActivityOutcome::Saved),
                "{name}: {change:?}"
            );
        }
        // Nobody acts for a patron who is disabled or not there.
        let mark = |book| {
            ActivityChange::SetFinished(FinishedSet {
                book,
                finished: true,
                changed_at_unix_ms: None,
            })
        };
        shelf
            .store
            .set_user_status(shelf.sam, UserStatus::Disabled)
            .await
            .unwrap();
        assert_eq!(
            shelf.change(shelf.sam, mark(shelf.held())).await,
            Err(PluginErrorCode::Forbidden),
            "{name}"
        );
        assert_eq!(
            shelf.change(9_999, mark(shelf.held())).await,
            Err(PluginErrorCode::NotFound),
            "{name}"
        );
        let names: Vec<_> = shelf
            .store
            .list_patrons(None, 10)
            .await
            .unwrap()
            .patrons
            .into_iter()
            .map(|patron| patron.name)
            .collect();
        assert_eq!(names, ["Riley", "Ada"], "{name}: the disabled are left out");
    }
}

#[tokio::test]
async fn pages_cover_every_entry_once_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let name = profile.name();
        let mut works = vec![shelf.work.clone()];
        for n in 0..3 {
            let record = shelf
                .store
                .upsert_book(&crate::NewBook::minimal(
                    format!("B0MORE000{n}"),
                    "acct",
                    "us",
                    format!("More {n}"),
                ))
                .await
                .unwrap();
            works.push(
                shelf
                    .store
                    .work_of_holding(&record.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        let mut expected = Vec::new();
        for work in &works {
            for user in [shelf.riley, shelf.sam] {
                shelf
                    .store
                    .edit_user_title_state(
                        user,
                        work,
                        &UserStateEdit {
                            is_finished: Some(true),
                            ..UserStateEdit::default()
                        },
                    )
                    .await
                    .unwrap();
                expected.push((work.clone(), user.to_string()));
            }
        }
        expected.sort();
        for limit in [1, 2, 3, 5] {
            let mut seen = Vec::new();
            let mut cursor = None;
            loop {
                let page = shelf
                    .page(
                        ActivityQuery {
                            kind: ActivityKind::ReadingStatus,
                            limit: Some(limit),
                            cursor: cursor.take(),
                            ..ActivityQuery::default()
                        },
                        true,
                    )
                    .await;
                assert!(page.entries.len() <= limit as usize, "{name}");
                for entry in page.entries {
                    match entry {
                        ActivityEntry::ReadingStatus(e) => {
                            seen.push((e.work_id, e.patron_id.unwrap()));
                        }
                        other => panic!("{name}: {other:?}"),
                    }
                }
                match page.cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            seen.sort();
            assert_eq!(seen, expected, "{name}: {limit} at a time");
        }
        let one = shelf
            .page(
                ActivityQuery {
                    kind: ActivityKind::ReadingStatus,
                    patron_id: Some(shelf.sam.to_string()),
                    work_id: Some(shelf.work.clone()),
                    ..ActivityQuery::default()
                },
                true,
            )
            .await;
        assert_eq!(one.entries.len(), 1, "{name}");
        // Who is asked about is who: refused without that consent.
        let query = ActivityQuery {
            kind: ActivityKind::ReadingStatus,
            patron_id: Some(shelf.sam.to_string()),
            ..ActivityQuery::default()
        };
        let refused = shelf
            .store
            .list_patron_activity(&check_activity_query(&query).unwrap(), false)
            .await
            .unwrap_err();
        assert_eq!(refused.code, PluginErrorCode::Forbidden, "{name}");

        // Positions by work cross the recordings of that work only.
        shelf
            .store
            .set_edition_progress(
                shelf.riley,
                &shelf.edition,
                Some(&shelf.work),
                &EditionProgressEdit {
                    position: Some(PlaybackMs::new(5_000).unwrap()),
                    duration: None,
                    finished: None,
                },
            )
            .await
            .unwrap();
        for (work, found) in [(&works[0], 1), (&works[1], 0)] {
            let page = shelf
                .page(
                    ActivityQuery {
                        kind: ActivityKind::Progress,
                        work_id: Some(work.clone()),
                        ..ActivityQuery::default()
                    },
                    false,
                )
                .await;
            assert_eq!(page.entries.len(), found, "{name}");
        }

        let mut names = Vec::new();
        let mut after = None;
        loop {
            let page = shelf.store.list_patrons(after, 1).await.unwrap();
            names.extend(page.patrons.into_iter().map(|patron| patron.name));
            match page.cursor {
                Some(next) => after = Some(next.parse().unwrap()),
                None => break,
            }
        }
        assert_eq!(names, ["Riley", "Sam"], "{name}");
    }
}

#[tokio::test]
async fn a_patron_links_an_outside_account_once_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let store = &shelf.store;
        let name = profile.name();
        let first = store
            .new_patron_link(PLUGIN, "42", "riley#1")
            .await
            .unwrap();
        // Asking again replaces the address.
        let link = store
            .new_patron_link(PLUGIN, "42", "riley#1")
            .await
            .unwrap();
        assert_eq!(
            store.pending_patron_link(&first.token).await.unwrap(),
            None,
            "{name}"
        );
        let pending = store
            .pending_patron_link(&link.token)
            .await
            .unwrap()
            .expect("the address works");
        assert_eq!(pending.plugin_key, PLUGIN);
        assert_eq!(pending.label, "riley#1");
        let kept = plugin_patron_link_requests::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_ne!(
            kept.token_hash,
            link.token.expose(),
            "{name}: only its digest"
        );
        assert_eq!(store.linked_patron(PLUGIN, "42").await.unwrap(), None);

        assert!(!store
            .confirm_patron_link(
                &crate::PatronLinkToken::parse(&"A".repeat(43)).unwrap(),
                shelf.riley
            )
            .await
            .unwrap());
        assert!(!store.confirm_patron_link(&link.token, 9_999).await.unwrap());
        assert!(store
            .confirm_patron_link(&link.token, shelf.riley)
            .await
            .unwrap());
        assert!(
            !store
                .confirm_patron_link(&link.token, shelf.sam)
                .await
                .unwrap(),
            "{name}: an address works once"
        );
        assert_eq!(
            store.linked_patron(PLUGIN, "42").await.unwrap(),
            Some(shelf.riley)
        );
        // Another plugin's account of the same id is another account.
        assert_eq!(
            store.linked_patron("local:slack", "42").await.unwrap(),
            None
        );
        let links = store.patron_links_of(shelf.riley, 10).await.unwrap();
        assert_eq!(links.len(), 1, "{name}");
        assert_eq!(links[0].label, "riley#1");

        // Linking it anew moves it.
        let again = store
            .new_patron_link(PLUGIN, "42", "riley#1")
            .await
            .unwrap();
        assert!(store
            .confirm_patron_link(&again.token, shelf.sam)
            .await
            .unwrap());
        assert_eq!(
            store.linked_patron(PLUGIN, "42").await.unwrap(),
            Some(shelf.sam)
        );
        assert!(
            !store
                .remove_patron_link(PLUGIN, "42", Some(shelf.riley))
                .await
                .unwrap(),
            "{name}: no longer Riley's"
        );
        store
            .set_user_status(shelf.sam, UserStatus::Disabled)
            .await
            .unwrap();
        assert_eq!(
            store.linked_patron(PLUGIN, "42").await.unwrap(),
            None,
            "{name}: a disabled patron is nobody"
        );
        assert!(store.remove_patron_link(PLUGIN, "42", None).await.unwrap());
        assert!(!store.remove_patron_link(PLUGIN, "42", None).await.unwrap());

        // An address past its time is no address.
        let late = store.new_patron_link(PLUGIN, "43", "late").await.unwrap();
        plugin_patron_link_requests::Entity::update_many()
            .col_expr(
                plugin_patron_link_requests::Column::ExpiresAtMs,
                sea_orm::sea_query::Expr::value(1_i64),
            )
            .filter(plugin_patron_link_requests::Column::ExternalId.eq("43"))
            .exec(store.db())
            .await
            .unwrap();
        assert_eq!(store.pending_patron_link(&late.token).await.unwrap(), None);
        assert!(!store
            .confirm_patron_link(&late.token, shelf.riley)
            .await
            .unwrap());
    }
}

/// A plugin that takes both kinds of link code.
fn taker(plugin_key: &str) -> crate::LinkCodePlugin {
    crate::LinkCodePlugin {
        plugin_key: plugin_key.into(),
        queue: "link-codes".into(),
        patron: None,
        library: None,
    }
}

/// The checked call that uses up `code`, from account `external` or for the
/// library.
fn redeem(code: &str, external: Option<&str>) -> CheckedRedeem {
    check_redeem_code(&RedeemCodeParams {
        kind: external.map_or(LinkCodeKind::Library, |_| LinkCodeKind::Patron),
        code: Some(code.into()),
        external_id: external.map(Into::into),
        label: external.map(|id| format!("user {id}")),
        ..RedeemCodeParams::default()
    })
    .unwrap()
}

/// What `plugin` gets for using up `code`, from account `external` or for
/// the library.
async fn use_code(
    store: &LibraryStore,
    plugin: &str,
    code: &str,
    external: Option<&str>,
) -> Option<RedeemedLinkCode> {
    let asked = redeem(code, external);
    store.redeem_link_code(plugin, &asked).await.unwrap()
}

/// Makes every code old enough for the next one to be made.
async fn age_codes(store: &LibraryStore) {
    plugin_link_codes::Entity::update_many()
        .col_expr(
            plugin_link_codes::Column::MadeAtMs,
            sea_orm::sea_query::Expr::value(1_i64),
        )
        .exec(store.db())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_link_code_links_whoever_types_it_once_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let store = &shelf.store;
        let name = profile.name();
        let plugin = taker(PLUGIN);
        let first = store.new_link_code(&plugin, Some(shelf.riley)).await;
        let first = first.unwrap().expect("the first");
        assert!(
            store
                .new_link_code(&plugin, Some(shelf.riley))
                .await
                .unwrap()
                .is_none(),
            "{name}: one at a time"
        );
        // Neither another patron nor the library waits for Riley.
        let sams = store.new_link_code(&plugin, Some(shelf.sam)).await;
        let sams = sams.unwrap().expect("Sam's own");
        let librarys = store.new_link_code(&plugin, None).await;
        let librarys = librarys.unwrap().expect("the library's own");

        // The plugin hears the hash of each, never the code.
        let told = domain_events::Entity::find()
            .filter(domain_events::Column::QueueName.eq("link-codes"))
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(told.len(), 3, "{name}");
        let made: Vec<LinkCodeMade> = told
            .iter()
            .map(|event| serde_json::from_str(&event.payload).unwrap())
            .collect();
        let of_library: Vec<_> = made
            .iter()
            .filter(|made| made.kind == LinkCodeKind::Library)
            .collect();
        assert_eq!(of_library.len(), 1);
        assert_eq!(
            of_library[0].expires_at_unix_ms,
            u64::try_from(librarys.expires_at_ms).unwrap()
        );

        // A new one replaces the one before.
        age_codes(store).await;
        let second = store.new_link_code(&plugin, Some(shelf.riley)).await;
        let second = second.unwrap().expect("time has passed");
        let used = use_code(store, PLUGIN, &first.shown, Some("42"));
        assert_eq!(used.await, None, "{name}: replaced");

        // Its own plugin only, and its own kind only.
        let used = use_code(store, "local:slack", &second.shown, Some("42"));
        assert_eq!(used.await, None);
        let used = use_code(store, PLUGIN, &second.shown, None);
        assert_eq!(used.await, None);
        let used = use_code(store, PLUGIN, &librarys.shown, Some("42"));
        assert_eq!(used.await, None);

        let used = use_code(store, PLUGIN, &second.shown, Some("42"));
        assert_eq!(
            used.await,
            Some(RedeemedLinkCode::Patron(shelf.riley)),
            "{name}"
        );
        let used = use_code(store, PLUGIN, &second.shown, Some("43"));
        assert_eq!(used.await, None, "{name}: once");
        // By its hash, as a service that never saw the code names it, and the
        // account moves to whoever's code it was.
        let by_hash = CheckedRedeem {
            code: LinkCodeRef::Hash(
                made.iter()
                    .map(|made| made.code_hash.clone())
                    .find(|hash| {
                        use base64::Engine as _;
                        use sha2::Digest as _;
                        let code = sams.shown.replace('-', "");
                        *hash
                            == base64::engine::general_purpose::URL_SAFE_NO_PAD
                                .encode(sha2::Sha256::digest(code.as_bytes()))
                    })
                    .expect("Sam's hash was announced"),
            ),
            ..redeem(&sams.shown, Some("42"))
        };
        assert_eq!(
            store.redeem_link_code(PLUGIN, &by_hash).await.unwrap(),
            Some(RedeemedLinkCode::Patron(shelf.sam))
        );
        assert_eq!(
            store.linked_patron(PLUGIN, "42").await.unwrap(),
            Some(shelf.sam)
        );
        let used = use_code(store, PLUGIN, &librarys.shown, None);
        assert_eq!(used.await, Some(RedeemedLinkCode::Library));
        let used = use_code(store, PLUGIN, &librarys.shown, None);
        assert_eq!(used.await, None, "{name}: once");

        // A disabled patron's code and one past its time do nothing.
        let code = store.new_link_code(&plugin, Some(shelf.sam)).await;
        let code = code.unwrap().expect("made");
        store
            .set_user_status(shelf.sam, UserStatus::Disabled)
            .await
            .unwrap();
        let used = use_code(store, PLUGIN, &code.shown, Some("44"));
        assert_eq!(used.await, None);
        let late = store.new_link_code(&plugin, Some(shelf.riley)).await;
        let late = late.unwrap().expect("made");
        plugin_link_codes::Entity::update_many()
            .col_expr(
                plugin_link_codes::Column::ExpiresAtMs,
                sea_orm::sea_query::Expr::value(1_i64),
            )
            .exec(store.db())
            .await
            .unwrap();
        let used = use_code(store, PLUGIN, &late.shown, Some("44"));
        assert_eq!(used.await, None, "{name}: expired");
        assert_eq!(store.linked_patron(PLUGIN, "44").await.unwrap(), None);
    }
}

#[tokio::test]
async fn a_plugin_takes_codes_while_a_node_consumes_its_queue() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let text = |name: &str| crate::LinkCodeText {
        name: name.into(),
        hint: "Type /link and the code.".into(),
    };
    let takes = |plugin: &str| {
        let mut row = crate::EventCatalogSubscription::queue("link-codes");
        row.link_codes = Some(crate::LinkCodeCatalog {
            plugin_key: plugin.into(),
            patron: Some(text("Discord")),
            library: None,
        });
        [crate::EventCatalogSubscription::queue("jobs"), row]
    };
    for (node, plugin, enabled) in [
        ("n-1", PLUGIN, true),
        ("n-2", PLUGIN, true),
        ("n-1", "local:off", false),
    ] {
        store
            .upsert_event_subscriber(node, plugin, &takes(plugin), enabled)
            .await
            .unwrap();
    }
    assert_eq!(
        store.link_code_plugins().await.unwrap(),
        [crate::LinkCodePlugin {
            patron: Some(text("Discord")),
            ..taker(PLUGIN)
        }]
    );

    // Others name the same queue, one of them for codes of its own. Neither
    // hears of a code that isn't theirs.
    let plain = [crate::EventCatalogSubscription::queue("link-codes")];
    store
        .upsert_event_subscriber("n-1", "local:plain", &plain, true)
        .await
        .unwrap();
    store
        .upsert_event_subscriber("n-1", "local:slack", &takes("local:slack"), true)
        .await
        .unwrap();
    let made = store.new_link_code(&taker(PLUGIN), None).await.unwrap();
    assert!(made.is_some());
    let event = store.next_undispatched_event().await.unwrap();
    let mut event = event.expect("announced");
    let catalog = store.list_live_event_subscribers().await.unwrap();
    let heard = |event: &crate::DomainEventRecord| {
        let mut ids: Vec<_> = crate::catalog_subscribers_for_event(&catalog, event)
            .into_iter()
            .map(|subscriber| subscriber.plugin_id)
            .collect();
        ids.sort();
        ids.dedup();
        ids
    };
    assert_eq!(heard(&event), [PLUGIN]);
    // A plugin's own message reaches everyone who consumes the queue.
    event.source = PLUGIN.into();
    let mut everyone = vec![
        PLUGIN.to_owned(),
        "local:plain".into(),
        "local:slack".into(),
    ];
    everyone.sort();
    assert_eq!(heard(&event), everyone);
}

#[tokio::test]
async fn one_of_two_who_type_a_code_at_once_is_linked_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile).await;
        let store = &shelf.store;
        let name = profile.name();
        let plugin = taker(PLUGIN);
        let (one, two) = tokio::join!(
            store.new_link_code(&plugin, Some(shelf.riley)),
            store.new_link_code(&plugin, Some(shelf.riley)),
        );
        let made: Vec<_> = [one.unwrap(), two.unwrap()].into_iter().flatten().collect();
        assert_eq!(made.len(), 1, "{name}: one code");
        let (a, b) = tokio::join!(
            use_code(store, PLUGIN, &made[0].shown, Some("42")),
            use_code(store, PLUGIN, &made[0].shown, Some("43")),
        );
        let linked = [a, b].into_iter().flatten().count();
        assert_eq!(linked, 1, "{name}: one account");
        let owners = [
            store.linked_patron(PLUGIN, "42").await.unwrap(),
            store.linked_patron(PLUGIN, "43").await.unwrap(),
        ];
        assert_eq!(owners.into_iter().flatten().count(), 1, "{name}");
    }
}

/// Every kind a change is recorded under reads back.
#[test]
fn recorded_kinds_round_trip() {
    for kind in PluginChangeKind::ALL {
        assert_eq!(PluginChangeKind::parse(kind.as_str()), Some(kind));
        assert_eq!(
            serde_json::to_value(kind).unwrap(),
            serde_json::json!(kind.as_str())
        );
    }
    assert_eq!(PluginChangeKind::parse("burn_book"), None);
}
