//! The audio fingerprints plugins read through `env.LIBRARY`, under every
//! database profile.

use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{
    FingerprintedCopy, IdentifierScheme, PluginErrorCode, MAX_FINGERPRINT_FILES,
};
use sea_orm::{
    ActiveModelTrait as _, ActiveValue::Set, ColumnTrait as _, EntityTrait as _, QueryFilter as _,
};

use crate::entities::{
    edition_file_fingerprints, edition_files, edition_identifiers, store_listings,
};
use crate::test_support::{sqlite::memory, Profile};
use crate::{FileOwner, FileRole, LibraryStore, NewBook, NewFilePrint, UnprintedFile};

/// How the tests' prints were made.
const ALGORITHM: &str = "chromaprint-1";

/// A lowercase hex digest that ends in `n`.
pub(super) fn digest(n: usize) -> String {
    format!("{n:064x}")
}

/// A library with `titles` books and their editions, by edition id.
pub(super) async fn library(profile: Profile, titles: usize) -> (LibraryStore, Vec<String>) {
    let store = memory(profile).await.into_store();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let mut editions = Vec::new();
    for n in 0..titles {
        let book = NewBook::minimal(format!("B0PRINT{n:03}"), "acct", "us", format!("Book {n}"));
        let book = store.upsert_book(&book).await.unwrap();
        editions.push(
            store
                .edition_of_holding(&book.holding_id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    editions.sort();
    (store, editions)
}

/// An audio file to record.
#[derive(Clone, Copy)]
pub(super) struct Recorded<'a> {
    /// Where it is stored.
    pub(super) destination: &'a str,
    /// Its key there.
    pub(super) key: &'a str,
    /// What it is.
    pub(super) role: FileRole,
    /// Where it plays, from 1.
    pub(super) order: Option<i64>,
    /// The copy it is of, as its format and quality.
    pub(super) copy: Option<(&'a str, &'a str)>,
    /// The language a copy per language wrote it in.
    pub(super) language: Option<&'a str>,
    /// The store it came from.
    pub(super) store: Option<&'a str>,
    /// Which print it has; `None` for none yet.
    pub(super) print: Option<usize>,
}

impl<'a> Recorded<'a> {
    /// The one audio file of a copy at `key`, with print `print`.
    pub(super) fn whole(key: &'a str, print: usize) -> Self {
        Self {
            destination: "local",
            key,
            role: FileRole::Audio,
            order: None,
            copy: None,
            language: None,
            store: None,
            print: Some(print),
        }
    }

    /// Records it for `edition`.
    pub(super) async fn of(self, store: &LibraryStore, edition: &str) {
        let owner = FileOwner::Edition(edition.to_owned());
        assert!(store
            .record_edition_file(self.destination, self.key, &owner, self.role)
            .await
            .unwrap());
        let row =
            edition_files::Entity::find_by_id((self.destination.to_owned(), self.key.to_owned()))
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
        let written_at = row.written_at.clone();
        let mut row: edition_files::ActiveModel = row.into();
        row.play_order = Set(self.order);
        row.copy_format = Set(self.copy.map(|(format, _)| format.to_owned()));
        row.copy_quality = Set(self.copy.map(|(_, quality)| quality.to_owned()));
        row.copy_language = Set(self.language.map(ToOwned::to_owned));
        row.source_store = Set(self.store.map(ToOwned::to_owned));
        row.update(store.db()).await.unwrap();
        let Some(print) = self.print else {
            return;
        };
        let file = UnprintedFile {
            destination: self.destination.to_owned(),
            storage_key: self.key.to_owned(),
            owner,
            written_at,
        };
        let segments: Vec<Vec<u8>> = (0..5u8).map(|part| vec![part + 1; 20_000]).collect();
        let stored = store
            .store_file_fingerprint(
                &file,
                &NewFilePrint {
                    algorithm: ALGORITHM,
                    hashes: 9_000,
                    duration_ms: 1_114_290,
                    digest: &digest(print),
                    segments: &segments,
                },
            )
            .await
            .unwrap();
        assert!(stored);
    }
}

/// Every copy listed, read `limit` at a time.
async fn listed(store: &LibraryStore, limit: u32) -> Vec<FingerprintedCopy> {
    let mut copies = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..40 {
        let page = CheckedPage {
            cursor: cursor.as_deref(),
            limit,
        };
        let page = store.plugin_fingerprints(page).await.unwrap();
        assert!(page.copies.len() <= usize::try_from(limit).unwrap());
        copies.extend(page.copies);
        cursor = page.cursor;
        if cursor.is_none() {
            return copies;
        }
    }
    panic!("the walk does not end");
}

/// The prints of each copy, by number.
fn prints_of(copies: &[FingerprintedCopy]) -> Vec<Vec<usize>> {
    let number = |digest: &String| usize::from_str_radix(digest, 16).unwrap();
    copies
        .iter()
        .map(|copy| copy.files.iter().map(|file| number(&file.digest)).collect())
        .collect()
}

#[tokio::test]
async fn a_copy_says_what_it_is_and_nothing_about_where() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let [edition] = editions.as_slice() else {
            panic!("one edition");
        };
        Recorded {
            store: Some("audible"),
            copy: Some(("m4b", "original")),
            ..Recorded::whole("A/A.m4b", 7)
        }
        .of(&store, edition)
        .await;
        // A file of no library copy may be an upload, so it names no store.
        Recorded {
            store: Some("audible"),
            ..Recorded::whole("A/upload.m4b", 8)
        }
        .of(&store, edition)
        .await;
        let copies = listed(&store, 10).await;
        let [copy, upload] = copies.as_slice() else {
            panic!("two copies under {profile:?}: {copies:?}");
        };
        assert_eq!(prints_of(&copies), [vec![7], vec![8]]);
        assert_eq!(upload.store, None);
        let work = store
            .works_of_editions([edition.clone()].into())
            .await
            .unwrap()
            .remove(edition);
        assert!(work.is_some());
        assert_eq!(copy.work_id, work);
        assert_eq!(&copy.edition_id, edition);
        assert_eq!(copy.store.as_deref(), Some("audible"));
        let [asin] = copy.identifiers.as_slice() else {
            panic!("one identifier: {copy:?}");
        };
        assert_eq!(asin.scheme, IdentifierScheme::Asin);
        assert_eq!(asin.value, "B0PRINT000");
        assert_eq!(asin.marketplace.as_deref(), Some("us"));
        let [file] = copy.files.as_slice() else {
            panic!("one file: {copy:?}");
        };
        assert_eq!(file.algorithm, ALGORITHM);
        assert_eq!(file.digest, digest(7));
        assert_eq!((file.hashes, file.duration_ms), (9_000, 1_114_290));
        // The store gave the ASIN, and nothing says so of an upload.
        assert_eq!(copy.store_identifiers, copy.identifiers);
        assert!(upload.store_identifiers.is_empty());
    }
}

#[tokio::test]
async fn a_copy_tells_what_its_store_gave_from_what_a_lookup_found() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let edition = &editions[0];
        Recorded {
            store: Some("audible"),
            copy: Some(("m4b", "original")),
            ..Recorded::whole("A/A.m4b", 7)
        }
        .of(&store, edition)
        .await;
        // An ASIN another marketplace has for a book of the same title, an
        // ISBN and an Open Library id: all found by a lookup, not given by
        // the store, though nothing stored says so of the ISBN.
        for (scheme, value) in [
            ("asin", "B0LOOKUP00"),
            ("isbn", "9780306406157"),
            ("openlibrary_edition", "OL7M"),
        ] {
            edition_identifiers::ActiveModel {
                edition_id: Set(edition.clone()),
                scheme: Set(scheme.into()),
                value: Set(value.into()),
                marketplace: Set(String::new()),
                strength: Set("strong".into()),
                strong_key: Set(Some(format!("test:{scheme}:{value}"))),
                vouched: Set(1),
                created_at: Set("2026-12-01T00:00:00Z".into()),
            }
            .insert(store.db())
            .await
            .unwrap();
        }
        let copies = listed(&store, 10).await;
        let [copy] = copies.as_slice() else {
            panic!("one copy under {profile:?}: {copies:?}");
        };
        assert_eq!(copy.identifiers.len(), 4, "{copy:?}");
        let given: Vec<&str> = copy
            .store_identifiers
            .iter()
            .map(|id| id.value.as_str())
            .collect();
        assert_eq!(given, ["B0PRINT000"], "under {profile:?}");
    }
}

#[tokio::test]
async fn a_copy_is_listed_only_while_all_of_it_has_prints() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let edition = &editions[0];
        let part = |key, order, print| Recorded {
            role: FileRole::Part,
            order: Some(order),
            print,
            ..Recorded::whole(key, 0)
        };
        // The order they play in is not the order of their names.
        part("A/b.mp3", 1, Some(1)).of(&store, edition).await;
        part("A/a.mp3", 2, None).of(&store, edition).await;
        assert!(listed(&store, 10).await.is_empty(), "{profile:?}");
        part("A/a.mp3", 2, Some(2)).of(&store, edition).await;
        assert_eq!(prints_of(&listed(&store, 10).await), [[1, 2]]);

        // A rewritten file's print is of bytes no longer there.
        let row = edition_files::Entity::find_by_id(("local".to_owned(), "A/b.mp3".to_owned()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let mut row: edition_files::ActiveModel = row.into();
        row.written_at = Set("2099-01-01T00:00:00Z".into());
        row.update(store.db()).await.unwrap();
        assert!(listed(&store, 10).await.is_empty(), "{profile:?}");
        assert_eq!(
            store.fingerprint_segments(&digest(1), 0, 1).await.unwrap(),
            None
        );
    }
}

#[tokio::test]
async fn an_editions_copies_are_told_apart() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 2).await;
        let edition = &editions[0];
        let copy = |key, copy, print| Recorded {
            copy: Some(copy),
            ..Recorded::whole(key, print)
        };
        copy("A/A.m4b", ("m4b", "original"), 1)
            .of(&store, edition)
            .await;
        copy("A/A.mp3", ("mp3", "original"), 2)
            .of(&store, edition)
            .await;
        // The same sound elsewhere is the same copy; this one's row knows
        // the store.
        Recorded {
            destination: "s3",
            store: Some("libro"),
            ..copy("A/A.m4b", ("m4b", "original"), 1)
        }
        .of(&store, edition)
        .await;
        // Another language's recording is no part of the copy it was
        // delivered with.
        Recorded {
            role: FileRole::Part,
            language: Some("de"),
            ..copy("A/A.de.mp3", ("mp3", "original"), 3)
        }
        .of(&store, edition)
        .await;
        let mp3 = edition_files::Entity::find_by_id(("local".to_owned(), "A/A.mp3".to_owned()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let mut mp3: edition_files::ActiveModel = mp3.into();
        mp3.copy_language = Set(Some("en".into()));
        mp3.update(store.db()).await.unwrap();
        // Two whole files recorded together are two of something, not one
        // copy.
        Recorded::whole("B/one.m4b", 4)
            .of(&store, &editions[1])
            .await;
        Recorded::whole("B/two.m4b", 5)
            .of(&store, &editions[1])
            .await;

        for limit in [1, 10] {
            let copies = listed(&store, limit).await;
            assert_eq!(prints_of(&copies), [[1], [2]], "{profile:?} by {limit}");
            assert_eq!(copies[0].store.as_deref(), Some("libro"));
            assert_eq!(copies[1].store, None);
        }
    }
}

#[tokio::test]
async fn a_walk_reads_every_copy_once() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 11).await;
        let mut expected = Vec::new();
        for (n, edition) in editions.iter().enumerate() {
            // Every third book has no print, or only one that cannot be
            // listed.
            if n % 3 == 1 {
                continue;
            }
            let key = format!("{n}/book.m4b");
            Recorded::whole(&key, n + 1).of(&store, edition).await;
            if n % 3 == 2 {
                let other = format!("{n}/other.m4b");
                Recorded {
                    print: None,
                    ..Recorded::whole(&other, 0)
                }
                .of(&store, edition)
                .await;
                continue;
            }
            expected.push(vec![n + 1]);
        }
        for limit in [1, 2, 3, 100] {
            assert_eq!(
                prints_of(&listed(&store, limit).await),
                expected,
                "{profile:?} by {limit}"
            );
        }
        let page = CheckedPage {
            cursor: Some("nonsense"),
            limit: 5,
        };
        let refused = store.plugin_fingerprints(page).await.unwrap_err();
        assert_eq!(refused.code, PluginErrorCode::InvalidCursor);
    }
}

/// Records `files` chapters of `edition`, each with a print, and returns
/// their keys in playing order.
pub(super) async fn many_files(store: &LibraryStore, edition: &str, files: usize) -> Vec<String> {
    let mut keys = Vec::new();
    for n in 0..files {
        let key = format!("{edition}/{n:05}.mp3");
        let now = "2026-12-26T00:00:00Z";
        edition_files::ActiveModel {
            destination: Set("local".into()),
            storage_key: Set(key.clone()),
            owner_kind: Set("edition".into()),
            owner_id: Set(edition.to_owned()),
            role: Set("chapter".into()),
            lossless: Set(0),
            writer: Set("test".into()),
            written_at: Set(now.into()),
            write_complete: Set(1),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .unwrap();
        edition_file_fingerprints::ActiveModel {
            destination: Set("local".into()),
            storage_key: Set(key.clone()),
            stream_index: Set(0),
            written_at: Set(now.into()),
            algorithm: Set(ALGORITHM.into()),
            status: Set("ok".into()),
            hashes: Set(10),
            segments: Set(1),
            duration_ms: Set(1_000),
            digest: Set(digest(n)),
            computed_at: Set(now.into()),
        }
        .insert(store.db())
        .await
        .unwrap();
        keys.push(key);
    }
    keys
}

#[tokio::test]
async fn a_page_ends_before_it_names_too_many_files() {
    let (store, editions) = library(Profile::FirstParty, 3).await;
    let most = usize::try_from(MAX_FINGERPRINT_FILES).unwrap();
    // The first book is in more files than a copy may have, and the other
    // two do not fit one page together.
    for (edition, files) in editions.iter().zip([most + 1, most / 2 + 1, most / 2]) {
        many_files(&store, edition, files).await;
    }
    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = CheckedPage {
            cursor: cursor.as_deref(),
            limit: 100,
        };
        let page = store.plugin_fingerprints(page).await.unwrap();
        pages.push(
            page.copies
                .iter()
                .map(|copy| copy.files.len())
                .collect::<Vec<_>>(),
        );
        cursor = page.cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages, [vec![most / 2 + 1], vec![most / 2]]);
}

#[tokio::test]
async fn a_print_is_read_by_its_name_a_run_at_a_time() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        Recorded::whole("A/A.m4b", 1).of(&store, &editions[0]).await;
        let run = |first, count| {
            let store = &store;
            async move {
                store
                    .fingerprint_segments(&digest(1), first, count)
                    .await
                    .unwrap()
                    .map(|print| {
                        assert_eq!((print.algorithm.as_str(), print.hashes), (ALGORITHM, 9_000));
                        let firsts: Vec<u8> = print.segments.iter().map(|part| part[0]).collect();
                        firsts
                    })
            }
        };
        assert_eq!(run(0, 9).await, Some(vec![1, 2, 3, 4, 5]), "{profile:?}");
        assert_eq!(run(1, 3).await, Some(vec![2, 3, 4]));
        assert_eq!(run(4, 1).await, Some(vec![5]));
        assert_eq!(run(5, 1).await, Some(Vec::new()));
        assert_eq!(run(u32::MAX, u32::MAX).await, Some(Vec::new()));
        assert_eq!(
            store.fingerprint_segments(&digest(2), 0, 1).await.unwrap(),
            None
        );

        // A print that lost a segment answers nothing where it is missing.
        crate::entities::edition_file_fingerprint_segments::Entity::delete_by_id((
            "local".to_owned(),
            "A/A.m4b".to_owned(),
            0,
            2,
        ))
        .exec(store.db())
        .await
        .unwrap();
        assert_eq!(run(0, 2).await, Some(vec![1, 2]));
        assert_eq!(run(2, 1).await, None);
        assert_eq!(run(1, 3).await, None);
    }
}

/// A book the store `shop` sells under `product`, held by its account, and
/// its edition.
async fn sold_by_shop(store: &LibraryStore, product: &str, isbn: &str) -> String {
    store
        .upsert_account("shop", "acct", "", None, true, "shop")
        .await
        .unwrap();
    let mut book = NewBook::minimal(product, "acct", "", "Sold elsewhere");
    book.plugin_key = "shop".into();
    book.source = "shop".into();
    book.asin = None;
    book.isbn = Some(isbn.into());
    let book = store.upsert_book(&book).await.unwrap();
    store
        .edition_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// Makes every listing of the edition `from` one of the edition `to`, as
/// when the library learns that they are one edition.
async fn relist(store: &LibraryStore, from: &str, to: &str) {
    if from == to {
        return;
    }
    let listings = store_listings::Entity::find()
        .filter(store_listings::Column::EditionId.eq(from))
        .all(store.db())
        .await
        .unwrap();
    for listing in listings {
        let mut listing: store_listings::ActiveModel = listing.into();
        listing.edition_id = Set(to.to_owned());
        listing.update(store.db()).await.unwrap();
    }
}

/// The values of what the copy's store gave.
fn given(copy: &FingerprintedCopy) -> Vec<&str> {
    copy.store_identifiers
        .iter()
        .map(|id| id.value.as_str())
        .collect()
}

#[tokio::test]
async fn an_identifier_two_listings_give_is_named_once() {
    let isbn = "9780306406157";
    for profile in Profile::ALL {
        let (store, _) = library(profile, 0).await;
        // One store sells the edition under both spellings of its ISBN.
        let first = sold_by_shop(&store, isbn, isbn).await;
        let second = sold_by_shop(&store, "0306406152", isbn).await;
        relist(&store, &second, &first).await;
        Recorded {
            store: Some("shop"),
            copy: Some(("m4b", "original")),
            ..Recorded::whole("S/S.m4b", 7)
        }
        .of(&store, &first)
        .await;
        let copies = listed(&store, 10).await;
        let [copy] = copies.as_slice() else {
            panic!("one copy under {profile:?}: {copies:?}");
        };
        assert_eq!(given(copy), [isbn], "under {profile:?}: {copy:?}");
        // The store's product id as a source's own id is not one to offer.
        assert!(
            copy.store_identifiers
                .iter()
                .all(|id| matches!(id.scheme, IdentifierScheme::Isbn | IdentifierScheme::Asin)),
            "under {profile:?}: {copy:?}"
        );
    }
}

#[tokio::test]
async fn a_copy_is_told_only_what_its_own_store_gave() {
    let isbn = "9780306406157";
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let edition = &editions[0];
        // Another store sells the same edition under its ISBN.
        let other = sold_by_shop(&store, isbn, isbn).await;
        relist(&store, &other, edition).await;
        edition_identifiers::Entity::update_many()
            .col_expr(
                edition_identifiers::Column::EditionId,
                sea_orm::sea_query::Expr::value(edition.clone()),
            )
            .filter(edition_identifiers::Column::EditionId.eq(other.as_str()))
            .exec(store.db())
            .await
            .unwrap();
        Recorded {
            store: Some("audible"),
            copy: Some(("m4b", "original")),
            ..Recorded::whole("A/A.m4b", 7)
        }
        .of(&store, edition)
        .await;
        Recorded {
            store: Some("shop"),
            copy: Some(("mp3", "original")),
            ..Recorded::whole("S/S.mp3", 8)
        }
        .of(&store, edition)
        .await;
        let copies = listed(&store, 10).await;
        let of = |name: &str| {
            let copy = copies
                .iter()
                .find(|copy| copy.store.as_deref() == Some(name))
                .unwrap_or_else(|| panic!("a copy from {name} under {profile:?}: {copies:?}"));
            given(copy)
        };
        assert_eq!(of("audible"), ["B0PRINT000"], "under {profile:?}");
        assert_eq!(of("shop"), [isbn], "under {profile:?}");
    }
}

#[tokio::test]
async fn a_listing_only_outside_word_reported_gives_a_copy_nothing() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let edition = &editions[0];
        store_listings::Entity::update_many()
            .col_expr(
                store_listings::Column::Vouched,
                sea_orm::sea_query::Expr::value(0),
            )
            .filter(store_listings::Column::EditionId.eq(edition.as_str()))
            .exec(store.db())
            .await
            .unwrap();
        Recorded {
            store: Some("audible"),
            copy: Some(("m4b", "original")),
            ..Recorded::whole("A/A.m4b", 7)
        }
        .of(&store, edition)
        .await;
        let copies = listed(&store, 10).await;
        let [copy] = copies.as_slice() else {
            panic!("one copy under {profile:?}: {copies:?}");
        };
        assert!(given(copy).is_empty(), "under {profile:?}: {copy:?}");
    }
}
