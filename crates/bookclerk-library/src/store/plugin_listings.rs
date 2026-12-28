//! What the stores say about the editions the library's accounts hold, as
//! plugins read it through `env.LIBRARY`
//! (`docs/adr/plugin-library-bindings.md`).
//!
//! The answer names no account, patron, entitlement or date of purchase, and
//! leaves out what a store wrote itself, such as its description. An edition
//! only an upload or a branch holds is not listed: the library has no store
//! of its own that says anything about it.

use std::collections::{BTreeSet, HashMap};

use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{
    Abridgement, EditionListing, Identifier, IdentifierScheme as WireScheme, ListingPage,
    PluginError, SeriesEntry,
};
use bookclerk_resolve::names::split_display_names;
use bookclerk_resolve::{normalize_identifier, IdentifierScheme, MediaKind, WorkKind};
use sea_orm::sea_query::{Query, SelectStatement};
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};

use super::library_model::{find_chunked, find_chunked_paged};
use super::patron_activity::refusal;
use super::patron_activity_lists::{PageOrder, Position};
use super::plugin_library::media_kind;
use super::LibraryStore;
use crate::entities::{editions, expressions, holdings, store_listings, works};
use crate::error::Result;

/// The listings a store account holds.
fn held_by_an_account() -> SelectStatement {
    Query::select()
        .column(holdings::Column::ListingId)
        .from(holdings::Entity)
        .and_where(holdings::Column::HolderKind.eq("account"))
        .to_owned()
}

/// The editions of books, so not those of podcasts and their episodes.
fn editions_of_books() -> SelectStatement {
    let works = Query::select()
        .column(works::Column::Id)
        .from(works::Entity)
        .and_where(works::Column::Kind.eq(WorkKind::Book.as_str()))
        .to_owned();
    let expressions = Query::select()
        .column(expressions::Column::Id)
        .from(expressions::Entity)
        .and_where(expressions::Column::WorkId.in_subquery(works))
        .to_owned();
    Query::select()
        .column(editions::Column::Id)
        .from(editions::Entity)
        .and_where(editions::Column::ExpressionId.in_subquery(expressions))
        .to_owned()
}

/// A stored text; `None` when it is blank.
fn said(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}

/// The names in a stored display string.
fn names(display: Option<String>) -> Vec<String> {
    display
        .as_deref()
        .map(split_display_names)
        .unwrap_or_default()
}

/// Whether `id` is the store's own product id of the edition.
fn names_product(id: &Identifier, product_id: &str) -> bool {
    let same = |scheme| normalize_identifier(scheme, product_id).as_ref() == Some(&id.value);
    match id.scheme {
        WireScheme::Asin => same(IdentifierScheme::Asin),
        WireScheme::Isbn => same(IdentifierScheme::Isbn),
        WireScheme::SourceEdition => id
            .value
            .split_once(':')
            .is_some_and(|(_, value)| value == product_id),
        WireScheme::OpenLibraryEdition
        | WireScheme::OpenLibraryWork
        | WireScheme::HardcoverBook
        | WireScheme::HardcoverEdition
        | WireScheme::CatalogEdition
        | WireScheme::CatalogWork
        | WireScheme::SourceWork => false,
    }
}

/// Those of an edition's identifiers its store can have given.
///
/// The library keeps one set of identifiers for an edition, whoever gave
/// them: another store, or a metadata lookup that found an ASIN by the
/// title. Passed on as this store's word, such a likeness would become a
/// fact, so what may be another's is left out:
///
/// - an identifier that is the store's product id is the store's;
/// - the edition's ISBNs are too, while no other store lists the edition;
/// - a store with product ids of its own reached the edition by an ISBN it
///   gave, which is known while the edition has just one.
///
/// # Arguments
///
/// * `ids` - The edition's identifiers.
/// * `product_id` - The store's id of the edition.
/// * `shared` - Whether another store lists the edition too.
fn stated_identifiers(ids: Vec<Identifier>, product_id: &str, shared: bool) -> Vec<Identifier> {
    let own = ids.iter().any(|id| names_product(id, product_id));
    let isbns = ids
        .iter()
        .filter(|id| id.scheme == WireScheme::Isbn)
        .count();
    let keep_isbns = if own { !shared } else { isbns == 1 };
    ids.into_iter()
        .filter(|id| names_product(id, product_id) || (keep_isbns && id.scheme == WireScheme::Isbn))
        .collect()
}

/// A listing as plugins see it.
///
/// # Arguments
///
/// * `row` - The stored listing.
/// * `source_package` - The published package of the store's plugin.
/// * `media` - What kind of edition it is of.
/// * `work_id` - The work of that edition.
/// * `identifiers` - The identifiers the store gives the edition.
fn edition_listing(
    row: store_listings::Model,
    source_package: Option<String>,
    media: MediaKind,
    work_id: Option<String>,
    identifiers: Vec<Identifier>,
) -> EditionListing {
    EditionListing {
        work_id,
        edition_id: row.edition_id,
        identifiers,
        source_package,
        media_kind: media_kind(media),
        title: row.title,
        subtitle: said(row.subtitle),
        authors: names(row.authors),
        narrators: names(row.narrators),
        series: said(row.series)
            .map(|name| SeriesEntry {
                name,
                position: said(row.series_index),
                store_series_id: None,
            })
            .into_iter()
            .collect(),
        publisher: said(row.publisher),
        published_at: said(row.published_at),
        length_minutes: row
            .length_minutes
            .and_then(|minutes| u64::try_from(minutes).ok())
            .filter(|minutes| *minutes > 0),
        language: said(row.language),
        abridgement: match row.is_abridged {
            None => Abridgement::Unknown,
            Some(0) => Abridgement::Unabridged,
            Some(_) => Abridgement::Abridged,
        },
    }
}

impl LibraryStore {
    /// Those of each edition's identifiers a store that lists it can have
    /// given ([`stated_identifiers`]), over the listings a store account
    /// holds. An edition no account holds a listing of has none.
    ///
    /// # Arguments
    ///
    /// * `edition_ids` - The editions.
    /// * `identifiers` - Their identifiers ([`Self::wire_identifiers_of`]).
    pub(super) async fn stated_identifiers_of(
        &self,
        edition_ids: &[String],
        identifiers: &HashMap<String, Vec<Identifier>>,
    ) -> Result<HashMap<String, Vec<Identifier>>> {
        use store_listings::Column as C;
        let listed =
            find_chunked_paged::<store_listings::Entity, _>(self, edition_ids, &[C::Id], |part| {
                store_listings::Entity::find().filter(C::EditionId.is_in(part.iter().cloned()))
            })
            .await?;
        let held: BTreeSet<String> = find_chunked_paged::<store_listings::Entity, _>(
            self,
            edition_ids,
            &[C::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(C::EditionId.is_in(part.iter().cloned()))
                    .filter(C::Id.in_subquery(held_by_an_account()))
            },
        )
        .await?
        .into_iter()
        .map(|listing| listing.id)
        .collect();
        let mut stores: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        for listing in &listed {
            stores
                .entry(listing.edition_id.as_str())
                .or_default()
                .insert(listing.plugin_key.as_str());
        }
        let mut stated: HashMap<String, Vec<Identifier>> = HashMap::new();
        for listing in listed.iter().filter(|listing| held.contains(&listing.id)) {
            let edition = listing.edition_id.as_str();
            let shared = stores.get(edition).is_some_and(|stores| stores.len() > 1);
            let given = stated_identifiers(
                identifiers.get(edition).cloned().unwrap_or_default(),
                &listing.product_id,
                shared,
            );
            let of_edition = stated.entry(listing.edition_id.clone()).or_default();
            for id in given {
                if !of_edition.contains(&id) {
                    of_edition.push(id);
                }
            }
        }
        Ok(stated)
    }

    /// One page of what the stores say about the editions of books the
    /// library's store accounts hold, by listing id.
    ///
    /// The caller has checked that the operator approved reading them.
    ///
    /// # Arguments
    ///
    /// * `page` - The checked cursor and limit.
    /// * `package_of` - The published package a stored plugin key names;
    ///   `None` for one whose name is not for others to read.
    ///
    /// # Errors
    ///
    /// `invalid_cursor` for a cursor this did not answer, and `unavailable`
    /// when the library cannot be read.
    pub async fn plugin_listings(
        &self,
        page: CheckedPage<'_>,
        package_of: impl Fn(&str) -> Option<String>,
    ) -> std::result::Result<ListingPage, PluginError> {
        let from = Position::parse(page.cursor, 1)?;
        self.listings_from(&from, page.limit, package_of)
            .await
            .map_err(refusal)
    }

    /// [`Self::plugin_listings`] from a position: the last listing the page
    /// before named.
    async fn listings_from(
        &self,
        from: &Position,
        limit: u32,
        package_of: impl Fn(&str) -> Option<String>,
    ) -> Result<ListingPage> {
        use store_listings::Column as C;
        let select = store_listings::Entity::find()
            .filter(C::Id.in_subquery(held_by_an_account()))
            .filter(C::EditionId.in_subquery(editions_of_books()));
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::Id],
                    ties: Vec::new(),
                },
                from,
                limit,
                |row| [row.id.clone()],
            )
            .await?;
        let named: BTreeSet<String> = rows.iter().map(|row| row.edition_id.clone()).collect();
        let edition_ids: Vec<String> = named.iter().cloned().collect();
        let media: HashMap<String, MediaKind> =
            find_chunked::<editions::Entity, _>(self, &edition_ids, |part| {
                editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|edition| Some((edition.id, MediaKind::parse(&edition.media_kind)?)))
            .collect();
        let identifiers = self.wire_identifiers_of(&edition_ids).await?;
        let works = self.works_of_editions(named).await?;
        let mut stores: HashMap<String, BTreeSet<String>> = HashMap::new();
        for listing in
            find_chunked_paged::<store_listings::Entity, _>(self, &edition_ids, &[C::Id], |part| {
                store_listings::Entity::find().filter(C::EditionId.is_in(part.iter().cloned()))
            })
            .await?
        {
            stores
                .entry(listing.edition_id)
                .or_default()
                .insert(listing.plugin_key);
        }
        let mut packages: HashMap<String, Option<String>> = HashMap::new();
        let listings = rows
            .into_iter()
            .filter(|row| !row.title.trim().is_empty())
            .filter_map(|row| {
                let edition = row.edition_id.as_str();
                let media = *media.get(edition)?;
                let work_id = works.get(edition).cloned();
                let shared = stores.get(edition).is_some_and(|stores| stores.len() > 1);
                let named = stated_identifiers(
                    identifiers.get(edition).cloned().unwrap_or_default(),
                    &row.product_id,
                    shared,
                );
                let package = packages
                    .entry(row.plugin_key.clone())
                    .or_insert_with(|| package_of(&row.plugin_key))
                    .clone();
                Some(edition_listing(row, package, media, work_id, named))
            })
            .collect();
        Ok(ListingPage { listings, cursor })
    }
}
