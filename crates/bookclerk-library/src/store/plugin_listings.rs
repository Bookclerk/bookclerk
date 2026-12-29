//! What the stores say about the editions the library's accounts hold, as
//! plugins read it through `env.LIBRARY`
//! (`docs/adr/plugin-library-bindings.md`).
//!
//! The answer names no account, patron, entitlement or date of purchase, and
//! leaves out what a store wrote itself, such as its description. An edition
//! only an upload or a branch holds is not listed, nor is a listing only a
//! patron or their own branch reported for an account: the library has no
//! store of its own that says anything about it.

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
use crate::entities::{accounts, editions, expressions, holdings, store_listings, works};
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
    /// The ISBNs and ASINs that are a store's own product id of an edition, by
    /// the edition and the store's plain id (the alias its plugin's accounts
    /// carry, as [`Self::sole_store_of_edition`] names stores), over the
    /// listings a store account holds and the library vouches for.
    ///
    /// This is narrower than [`stated_identifiers`]: an identifier row does
    /// not say who gave it, and a metadata lookup writes the ISBN it found
    /// by the title beside the store's, so only the identifier that equals
    /// the store's product id is certain to be the store's.
    ///
    /// # Arguments
    ///
    /// * `edition_ids` - The editions.
    /// * `identifiers` - Their identifiers ([`Self::wire_identifiers_of`]).
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub(super) async fn product_identifiers_of(
        &self,
        edition_ids: &[String],
        identifiers: &HashMap<String, Vec<Identifier>>,
    ) -> Result<HashMap<(String, String), Vec<Identifier>>> {
        use store_listings::Column as C;
        let held =
            find_chunked_paged::<store_listings::Entity, _>(self, edition_ids, &[C::Id], |part| {
                store_listings::Entity::find()
                    .filter(C::EditionId.is_in(part.iter().cloned()))
                    // A listing only outside word reported is not the
                    // library's own evidence of what the store sells.
                    .filter(C::Vouched.ne(0))
                    .filter(C::Id.in_subquery(held_by_an_account()))
            })
            .await?;
        let plugins: Vec<String> = held
            .iter()
            .map(|listing| listing.plugin_key.clone())
            .collect::<BTreeSet<String>>()
            .into_iter()
            .collect();
        let mut aliases: HashMap<String, BTreeSet<String>> = HashMap::new();
        let of_plugins =
            find_chunked_paged::<accounts::Entity, _>(self, &plugins, &[accounts::Column::Id], {
                |part| {
                    accounts::Entity::find()
                        .filter(accounts::Column::PluginKey.is_in(part.iter().cloned()))
                }
            })
            .await?;
        for account in of_plugins {
            aliases
                .entry(account.plugin_key)
                .or_default()
                .insert(account.source);
        }
        let mut given: HashMap<(String, String), Vec<Identifier>> = HashMap::new();
        for listing in &held {
            let own: Vec<&Identifier> = identifiers
                .get(&listing.edition_id)
                .into_iter()
                .flatten()
                // A source's own id matches by its value alone, whichever
                // source it is of, so it proves nothing here.
                .filter(|id| matches!(id.scheme, WireScheme::Asin | WireScheme::Isbn))
                .filter(|id| names_product(id, &listing.product_id))
                .collect();
            for store in aliases.get(&listing.plugin_key).into_iter().flatten() {
                let of_store = given
                    .entry((listing.edition_id.clone(), store.clone()))
                    .or_default();
                for id in &own {
                    if !of_store.contains(id) {
                        of_store.push((*id).clone());
                    }
                }
            }
        }
        Ok(given)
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
            .filter(C::Vouched.ne(0))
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
                store_listings::Entity::find()
                    .filter(C::EditionId.is_in(part.iter().cloned()))
                    .filter(C::Vouched.ne(0))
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
