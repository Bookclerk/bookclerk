//! "In your library": whether the library already holds a catalog search
//! hit, shown on the hit's row.
//!
//! Search is a store browser, so unlike Discover's shelves it keeps books
//! the library holds; the row says so instead. A hit is matched to the
//! library through the data model, never by comparing titles in the
//! browser:
//!
//! 1. **This recording** when one of the hit's identifiers belongs to a
//!    held edition: its ASIN or ISBN identifies an edition an account or a
//!    branch holds a listing of, or one of its store products is a held
//!    listing ([`LibraryStore::held_identifiers`]).
//! 2. **Another edition** when the hit's work is held but none of those
//!    identifiers is: the work of a store listing the shared listing pool
//!    holds for one of its store editions, or else the work the library's
//!    resolver places the hit in, exactly as it would place a scanned
//!    listing ([`LibraryStore::work_for`]), and an account or a branch
//!    holds an edition of that work ([`LibraryStore::held_works`]). That is
//!    another recording of the book, or the same recording bought from
//!    another store.
//!
//! A held hit also says which languages the library holds its work in
//! (`library_languages`): each held edition's own, and each language its
//! stored audio reads in, since one file can carry readings in several
//! ([`LibraryStore::held_work_languages`]).
//!
//! A patron who may not see a held book is told nothing of it: for a caller
//! with a scope, a hit whose work the scope hides, or whose work cannot be
//! told, is marked as one the library does not have. A hit that joins
//! editions of several works is told by the first held one the caller may
//! see.
//!
//! The mark is filled when a search page is read, never stored, so a book
//! the library gains or loses shows on the next search.

use std::collections::{BTreeSet, HashMap, HashSet};

use bookclerk_control_plane::works_of_listings;
use bookclerk_library::{LibraryStore, TitleQuery, WorkScope};

use crate::catalog_search::CatalogSearchHit;
use crate::error::Result;

/// How the library holds a catalog search hit.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LibraryCopy {
    /// The library holds this edition: one of the hit's ASIN, ISBN or
    /// store products belongs to a held edition.
    ThisEdition,
    /// The library holds another edition of the hit's book (another
    /// recording, or this recording from another store), but none with the
    /// hit's identifiers.
    OtherEdition,
}

/// The identifiers of `hit` that can name a held edition: its ASIN, its
/// ISBN as given and canonical, and each store edition's product id, which
/// is also checked as an ASIN and an ISBN (Audible's product ids are ASINs,
/// Libro.fm's are ISBNs).
fn identifiers_of(hit: &CatalogSearchHit) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut asins: Vec<String> = hit.asin.iter().cloned().collect();
    let mut isbns: Vec<String> = Vec::new();
    if let Some(isbn) = hit.isbn.as_deref() {
        isbns.push(isbn.to_string());
        let canonical = bookclerk_enrich::canonicalize_isbn(isbn);
        if !canonical.is_empty() {
            isbns.push(canonical);
        }
    }
    let products: Vec<String> = hit
        .store_editions
        .iter()
        .map(|e| e.product_id.clone())
        .filter(|p| !p.trim().is_empty())
        .collect();
    asins.extend(products.iter().cloned());
    isbns.extend(products.iter().cloned());
    (asins, isbns, products)
}

/// Whether a store's product id is among the held ones, as a product, an
/// ASIN or an ISBN.
fn held_product(product_id: &str, held: &bookclerk_library::HeldIdentifiers) -> bool {
    held.product_ids.contains(product_id)
        || held.asins.contains(&product_id.to_ascii_uppercase())
        || held.isbns.contains(product_id)
}

/// Whether one of `hit`'s identifiers is among the held ones.
fn holds_this_edition(hit: &CatalogSearchHit, held: &bookclerk_library::HeldIdentifiers) -> bool {
    let (asins, isbns, products) = identifiers_of(hit);
    asins
        .iter()
        .any(|a| held.asins.contains(&a.to_ascii_uppercase()))
        || isbns.iter().any(|i| held.isbns.contains(i))
        || products.iter().any(|p| held.product_ids.contains(p))
}

/// The hit's own ASIN and ISBN that are held, one per query: they can be
/// held by different works, and the store editions can name yet others.
fn own_identifiers<'a>(
    hit: &'a CatalogSearchHit,
    held: &bookclerk_library::HeldIdentifiers,
) -> Vec<(Option<&'a str>, Option<&'a str>)> {
    let asin = hit
        .asin
        .as_deref()
        .filter(|a| held.asins.contains(&a.to_ascii_uppercase()));
    let isbn = hit.isbn.as_deref().filter(|i| {
        held.isbns.contains(*i) || held.isbns.contains(&bookclerk_enrich::canonicalize_isbn(i))
    });
    let asins = asin.into_iter().map(|a| (Some(a), None));
    let isbns = isbn.into_iter().map(|i| (None, Some(i)));
    asins.chain(isbns).collect()
}

/// Sets `in_library`, `library_work_id` and `library_languages` on every
/// hit of a catalog search page.
///
/// A hit is this edition when one of its ASIN, ISBN or store products
/// belongs to a held edition, and another edition when only its work (from
/// the listing pool, or else the library's resolver) is held. A hit the library
/// does not hold gets `None`. A hit whose work is held also names that work,
/// so its dialog shows the library's own record of the book, and the
/// languages the library holds it in
/// ([`LibraryStore::held_work_languages`]).
///
/// # Arguments
///
/// * `library` - The library whose holdings, pool and resolver are read.
/// * `scope` - What the caller may see, or `None` for everything. A held book
///   it hides is marked as one the library does not have.
/// * `hits` - The page's hits.
/// * `plugin_key_of` - The PluginKey a storefront id's listings are pooled
///   under, or `None` for a source that is not deployed.
///
/// # Errors
///
/// Returns the library read error.
pub async fn join_search_library_copies(
    library: &LibraryStore,
    scope: Option<&WorkScope>,
    hits: &mut [CatalogSearchHit],
    plugin_key_of: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    if hits.is_empty() {
        return Ok(());
    }
    let (mut asins, mut isbns, mut products) = (Vec::new(), Vec::new(), Vec::new());
    for hit in hits.iter() {
        let (a, i, p) = identifiers_of(hit);
        asins.extend(a);
        isbns.extend(i);
        products.extend(p);
    }
    let held = library.held_identifiers(&asins, &isbns, &products).await?;
    let mut copy: Vec<Option<LibraryCopy>> = hits
        .iter()
        .map(|hit| holds_this_edition(hit, &held).then_some(LibraryCopy::ThisEdition))
        .collect();

    // The rest: their work, from the pool first, else from the resolver.
    let keyed =
        |source: &str, product: &str| plugin_key_of(source).map(|key| (key, product.to_string()));
    // Every hit's work, so a held hit also names the library work its
    // dialog opens.
    let listings: Vec<(String, String)> = hits
        .iter()
        .flat_map(|h| {
            h.store_editions
                .iter()
                .filter_map(|e| keyed(&e.source, &e.product_id))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let work_of_listing = if listings.is_empty() {
        HashMap::new()
    } else {
        works_of_listings(library, &listings).await?
    };
    let mut works_of_hit: Vec<Vec<String>> = Vec::with_capacity(hits.len());
    // The works that hold an edition of each hit by its own ASIN or ISBN.
    let mut own_works: Vec<Vec<String>> = Vec::with_capacity(hits.len());
    for hit in hits.iter() {
        let mut of_hit: Vec<String> = Vec::new();
        for edition in &hit.store_editions {
            let work =
                keyed(&edition.source, &edition.product_id).and_then(|k| work_of_listing.get(&k));
            if let Some(work) = work.filter(|w| !of_hit.contains(w)) {
                of_hit.push(work.clone());
            }
        }
        let mut own: Vec<String> = Vec::new();
        for (asin, isbn) in own_identifiers(hit, &held) {
            // A listing under the same id has named the work already.
            let id = asin.or(isbn);
            let listed = hit.store_editions.iter().any(|e| {
                Some(e.product_id.as_str()) == id
                    && keyed(&e.source, &e.product_id)
                        .is_some_and(|k| work_of_listing.contains_key(&k))
            });
            if listed {
                continue;
            }
            own.extend(
                library
                    .work_for(&TitleQuery {
                        title: &hit.title,
                        authors: hit.authors.as_deref(),
                        asin,
                        isbn,
                        series: hit.series.as_deref(),
                        series_index: hit.series_index.as_deref(),
                    })
                    .await?,
            );
        }
        for work in &own {
            if !of_hit.contains(work) {
                of_hit.push(work.clone());
            }
        }
        own_works.push(own);
        if of_hit.is_empty() && !hit.title.trim().is_empty() {
            of_hit.extend(
                library
                    .work_for(&TitleQuery {
                        title: &hit.title,
                        authors: hit.authors.as_deref(),
                        asin: hit.asin.as_deref(),
                        isbn: hit.isbn.as_deref(),
                        series: hit.series.as_deref(),
                        series_index: hit.series_index.as_deref(),
                    })
                    .await?,
            );
        }
        works_of_hit.push(of_hit);
    }
    let works: Vec<String> = works_of_hit
        .iter()
        .flatten()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut held_works = library.held_work_languages(&works).await?;
    let hidden: HashSet<String> = match scope {
        Some(scope) => {
            library
                .works_hidden_by(scope, held_works.keys().cloned().collect::<Vec<_>>())
                .await?
        }
        None => HashSet::new(),
    };
    held_works.retain(|work, _| !hidden.contains(work));
    for (((hit, c), works), own) in hits
        .iter_mut()
        .zip(copy.iter_mut())
        .zip(works_of_hit)
        .zip(own_works)
    {
        let hides_one = works.iter().any(|w| hidden.contains(w));
        // The visible work one of the hit's own store editions, or its own
        // ASIN or ISBN, is held of: that is the copy that plays.
        let exact = hit
            .store_editions
            .iter()
            .filter(|e| held_product(&e.product_id, &held))
            .filter_map(|e| work_of_listing.get(&keyed(&e.source, &e.product_id)?))
            .chain(&own)
            .find(|w| held_works.contains_key(*w))
            .cloned();
        let is_exact = exact.is_some();
        let held = exact.or_else(|| works.into_iter().find(|w| held_works.contains_key(w)));
        // With one of its works hidden, the edition held may be that one's.
        if held.is_some() && (c.is_none() || (hides_one && !is_exact)) {
            *c = Some(LibraryCopy::OtherEdition);
        }
        // Held by its identifiers, but not by a work the caller may see.
        if scope.is_some() && held.is_none() {
            *c = None;
        }
        hit.in_library = *c;
        hit.library_languages = held
            .as_ref()
            .and_then(|w| held_works.get(w))
            .map(|languages| languages.iter().cloned().collect())
            .unwrap_or_default();
        hit.library_work_id = held;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search hit from `source` for `product`, titled `title`, by Frank
    /// Herbert.
    fn hit(source: &str, product: &str, title: &str) -> CatalogSearchHit {
        serde_json::from_value(serde_json::json!({
            "work_key": format!("{source}:{product}"),
            "title": title,
            "authors": "Frank Herbert",
            "narrators": null,
            "series": null,
            "asin": null,
            "isbn": null,
            "store_editions": [{"source": source, "product_id": product}],
            "sources": [source],
        }))
        .unwrap()
    }

    /// Search marks the edition the library holds, another store's or
    /// another recording's edition of that book, and nothing on a sequel
    /// or an unknown book; a library with no books marks nothing.
    #[tokio::test]
    async fn search_hits_say_whether_the_library_holds_them() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let page = || {
            let mut audible = hit("audible", "B002V1OF70", "Dune");
            audible.asin = Some("B002V1OF70".into());
            let mut chirp = hit("chirp", "chirp-dune", "Dune");
            chirp.isbn = Some("9781427201447".into());
            vec![
                audible,
                chirp,
                hit("libro", "messiah", "Dune Messiah"),
                hit("libro", "unknown", "The Dosadi Experiment"),
                hit("libro", "untitled", "  "),
            ]
        };
        let marks = |hits: &[CatalogSearchHit]| {
            hits.iter()
                .map(|h| h.in_library)
                .collect::<Vec<Option<LibraryCopy>>>()
        };
        let plugin_key = |id: &str| Some(id.to_string());

        let mut hits = page();
        join_search_library_copies(&store, None, &mut hits, plugin_key)
            .await
            .unwrap();
        assert_eq!(marks(&hits), [None; 5], "a new library holds nothing");

        store
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let mut dune = bookclerk_library::NewBook::minimal("B002V1OF70", "acct", "us", "Dune");
        dune.authors = Some("Frank Herbert".into());
        dune.asin = Some("B002V1OF70".into());
        dune.series = Some("Dune".into());
        dune.series_index = Some("1".into());
        store.upsert_book(&dune).await.unwrap();

        let mut hits = page();
        join_search_library_copies(&store, None, &mut hits, plugin_key)
            .await
            .unwrap();
        assert_eq!(
            marks(&hits),
            [
                Some(LibraryCopy::ThisEdition),
                Some(LibraryCopy::OtherEdition),
                None,
                None,
                None,
            ]
        );

        // A hit whose ASIN is only in its store editions' product id is
        // still the held edition.
        let mut hits = vec![hit("audible", "B002V1OF70", "Dune: Book One")];
        join_search_library_copies(&store, None, &mut hits, plugin_key)
            .await
            .unwrap();
        assert_eq!(marks(&hits), [Some(LibraryCopy::ThisEdition)]);
        assert!(
            hits[0].library_languages.is_empty(),
            "no language known yet"
        );

        // Its stored file reads in English and German: another store's
        // edition of the book says the library holds it in both.
        let edition = store
            .edition_of_listing("audible", "us", "B002V1OF70")
            .await
            .unwrap()
            .unwrap();
        let owner = bookclerk_library::FileOwner::Edition(edition);
        assert!(store
            .record_edition_file(
                "local",
                "D/D.m4b",
                &owner,
                bookclerk_library::FileRole::Audio
            )
            .await
            .unwrap());
        let reading =
            |track_ref: u32, language: &str, is_default: bool| bookclerk_library::AudioStream {
                track_ref,
                language: Some(language.into()),
                is_default,
                ..bookclerk_library::AudioStream::default()
            };
        let probe = bookclerk_library::FileProbe {
            content_type: "audio/mp4".into(),
            bitrate_kbps: None,
            lossless: false,
            source_store: None,
        };
        assert!(store
            .set_edition_file_probe(
                "local",
                "D/D.m4b",
                &owner,
                &probe,
                &[reading(1, "en", true), reading(2, "de", false)],
            )
            .await
            .unwrap());
        let mut hits = page();
        join_search_library_copies(&store, None, &mut hits, plugin_key)
            .await
            .unwrap();
        assert_eq!(hits[1].in_library, Some(LibraryCopy::OtherEdition));
        assert_eq!(hits[1].library_languages, ["de", "en"]);
        assert!(hits[2].library_languages.is_empty());
        let work = hits[1].library_work_id.clone().unwrap();

        // A patron the book is hidden from by a library tag, which no store
        // listing carries, hears nothing of it; one whose scope hides other
        // books is told as before.
        store
            .set_work_tags(&work, &["Private".to_string()])
            .await
            .unwrap();
        let hides = |tag: &str| WorkScope {
            exclude: vec![(
                bookclerk_library::WorkFacet::Tag,
                bookclerk_library::facet_key(tag),
            )],
            ..WorkScope::default()
        };
        let mut hidden = page();
        join_search_library_copies(&store, Some(&hides("Private")), &mut hidden, plugin_key)
            .await
            .unwrap();
        assert_eq!(marks(&hidden), [None; 5]);
        assert!(hidden
            .iter()
            .all(|h| h.library_work_id.is_none() && h.library_languages.is_empty()));
        let mut seen = page();
        join_search_library_copies(&store, Some(&hides("Other")), &mut seen, plugin_key)
            .await
            .unwrap();
        assert_eq!(marks(&seen), marks(&hits));
        assert_eq!(seen[1].library_work_id, Some(work));

        let mut none: Vec<CatalogSearchHit> = Vec::new();
        join_search_library_copies(&store, None, &mut none, plugin_key)
            .await
            .unwrap();
    }

    /// A hit that joins an edition of a book nobody holds with one the
    /// library holds is told by the held one, whichever comes first, and a
    /// scope that hides the held book leaves nothing.
    #[tokio::test]
    async fn a_hit_of_several_works_is_told_by_the_held_one() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        for account in ["gone", "acct"] {
            store
                .upsert_account("audible", account, "us", Some("Main"), true, "audible")
                .await
                .unwrap();
        }
        let mut ids = Vec::new();
        for (asin, account, title) in [
            ("B002V1OF70", "gone", "Dune"),
            ("B002V1OF71", "acct", "Emma"),
        ] {
            let mut book = bookclerk_library::NewBook::minimal(asin, account, "us", title);
            book.asin = Some(asin.into());
            book.authors = Some("Frank Herbert".into());
            store.upsert_book(&book).await.unwrap();
            let edition = store
                .edition_of_listing("audible", "us", asin)
                .await
                .unwrap()
                .unwrap();
            ids.push(store.work_of_edition(&edition).await.unwrap().unwrap());
        }
        for (work, tag) in ids.iter().zip(["First", "Second"]) {
            store.set_work_tags(work, &[tag.to_string()]).await.unwrap();
        }
        let hides = |tag: &str| WorkScope {
            exclude: vec![(
                bookclerk_library::WorkFacet::Tag,
                bookclerk_library::facet_key(tag),
            )],
            ..WorkScope::default()
        };
        let joined = || {
            let mut h = hit("audible", "B002V1OF70", "Dune and Emma");
            h.store_editions.push(
                serde_json::from_value(serde_json::json!({
                    "source": "audible", "product_id": "B002V1OF71",
                }))
                .unwrap(),
            );
            vec![h]
        };
        let plugin_key = |id: &str| Some(id.to_string());
        for (scope, copy, work) in [
            (None, Some(LibraryCopy::ThisEdition), Some(&ids[0])),
            (
                Some(hides("Third")),
                Some(LibraryCopy::ThisEdition),
                Some(&ids[0]),
            ),
            (
                Some(hides("First")),
                Some(LibraryCopy::ThisEdition),
                Some(&ids[1]),
            ),
            (
                Some(hides("Second")),
                Some(LibraryCopy::ThisEdition),
                Some(&ids[0]),
            ),
        ] {
            let mut hits = joined();
            join_search_library_copies(&store, scope.as_ref(), &mut hits, plugin_key)
                .await
                .unwrap();
            assert_eq!(hits[0].in_library, copy);
            assert_eq!(hits[0].library_work_id.as_ref(), work);
        }

        // The first work is known but no longer held: the second tells the hit.
        store
            .remove_account_holdings("audible", "gone", bookclerk_library::HoldingSelection::All)
            .await
            .unwrap();
        for (scope, copy, work) in [
            (
                Some(hides("Third")),
                Some(LibraryCopy::ThisEdition),
                Some(&ids[1]),
            ),
            (Some(hides("Second")), None, None),
        ] {
            let mut hits = joined();
            join_search_library_copies(&store, scope.as_ref(), &mut hits, plugin_key)
                .await
                .unwrap();
            assert_eq!(hits[0].in_library, copy);
            assert_eq!(hits[0].library_work_id.as_ref(), work);
        }

        // The first work is held again, by another recording than the hit's:
        // the exact copy plays, and with that one hidden the other says so.
        let mut other = bookclerk_library::NewBook::minimal("B002V1OF72", "acct", "us", "Dune");
        other.authors = Some("Frank Herbert".into());
        other.asin = Some("B002V1OF72".into());
        store.upsert_book(&other).await.unwrap();
        for (scope, copy, work) in [
            (
                Some(hides("Third")),
                Some(LibraryCopy::ThisEdition),
                Some(&ids[1]),
            ),
            (
                Some(hides("Second")),
                Some(LibraryCopy::OtherEdition),
                Some(&ids[0]),
            ),
        ] {
            let mut hits = joined();
            join_search_library_copies(&store, scope.as_ref(), &mut hits, plugin_key)
                .await
                .unwrap();
            assert_eq!(hits[0].in_library, copy);
            assert_eq!(hits[0].library_work_id.as_ref(), work);
        }
    }

    /// A hit's own ASIN counts like its store editions: the visible book it
    /// is held of tells the hit, though the only listing is of a hidden one,
    /// and with that book hidden the hit says no more than the other work.
    #[tokio::test]
    async fn a_hit_is_told_by_the_work_its_own_asin_is_held_of() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let mut ids = Vec::new();
        for (asin, title, tag) in [
            ("B002V1OF70", "Dune", "First"),
            ("B002V1OF71", "Emma", "Second"),
        ] {
            let mut book = bookclerk_library::NewBook::minimal(asin, "acct", "us", title);
            book.asin = Some(asin.into());
            book.authors = Some("Frank Herbert".into());
            store.upsert_book(&book).await.unwrap();
            let edition = store
                .edition_of_listing("audible", "us", asin)
                .await
                .unwrap()
                .unwrap();
            let work = store.work_of_edition(&edition).await.unwrap().unwrap();
            store
                .set_work_tags(&work, &[tag.to_string()])
                .await
                .unwrap();
            ids.push(work);
        }
        let hides = |tag: &str| WorkScope {
            exclude: vec![(
                bookclerk_library::WorkFacet::Tag,
                bookclerk_library::facet_key(tag),
            )],
            ..WorkScope::default()
        };
        let exact = Some(LibraryCopy::ThisEdition);
        for (scope, copy, work) in [
            (None, exact, Some(&ids[1])),
            (Some(hides("First")), exact, Some(&ids[1])),
            (Some(hides("Second")), exact, Some(&ids[0])),
        ] {
            let mut h = hit("audible", "B002V1OF71", "Dune");
            h.asin = Some("B002V1OF70".into());
            // The listing's work is Emma's; the hit's own ASIN is Dune's.
            let mut hits = vec![h];
            join_search_library_copies(&store, scope.as_ref(), &mut hits, |id| {
                Some(id.to_string())
            })
            .await
            .unwrap();
            assert_eq!(hits[0].in_library, copy);
            assert_eq!(hits[0].library_work_id.as_ref(), work);
        }

        // Only an unheld listing beside it: the ASIN's own work alone counts.
        store
            .upsert_account("audible", "gone", "us", Some("Gone"), true, "audible")
            .await
            .unwrap();
        let mut book =
            bookclerk_library::NewBook::minimal("B002V1OF73", "gone", "us", "Persuasion");
        book.asin = Some("B002V1OF73".into());
        book.authors = Some("Jane Austen".into());
        store.upsert_book(&book).await.unwrap();
        store
            .remove_account_holdings("audible", "gone", bookclerk_library::HoldingSelection::All)
            .await
            .unwrap();
        for (scope, copy, work) in [
            (Some(hides("Second")), exact, Some(&ids[0])),
            (Some(hides("First")), None, None),
        ] {
            let mut h = hit("audible", "B002V1OF73", "Dune");
            h.asin = Some("B002V1OF70".into());
            let mut hits = vec![h];
            join_search_library_copies(&store, scope.as_ref(), &mut hits, |id| {
                Some(id.to_string())
            })
            .await
            .unwrap();
            assert_eq!(hits[0].in_library, copy);
            assert_eq!(hits[0].library_work_id.as_ref(), work);
        }
    }

    /// The mark is on the wire as a snake-case word, and absent when the
    /// library holds neither.
    #[test]
    fn the_mark_serializes_as_a_word_and_is_left_out_when_absent() {
        let mut h = hit("audible", "B1", "Dune");
        assert!(!serde_json::to_string(&h).unwrap().contains("in_library"));
        h.in_library = Some(LibraryCopy::OtherEdition);
        assert!(serde_json::to_string(&h)
            .unwrap()
            .contains(r#""in_library":"other_edition""#));
    }
}
