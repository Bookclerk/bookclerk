//! One work as its detail view shows it: the work, its editions grouped
//! with their expression, each edition's store listings and the holdings
//! of those listings.
//!
//! A podcast show's detail includes its episodes' editions, each naming
//! the episode work it belongs to. Every stored enum is parsed into its
//! typed value; a row whose stored text names no known value is skipped
//! rather than shown wrong.

use std::collections::{HashMap, HashSet};

use bookclerk_resolve::{
    Abridgement, CreditRole, Entitlement, ExpressionKind, HoldingAccess, IdentifierScheme, MediaKind, WorkFormat, WorkKind,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::library_index::counted_listings;
use super::library_model::{find_chunked, find_chunked_paged};
use super::LibraryStore;
use crate::entities::{
    contributors, credits, edition_acquisitions, edition_identifiers, editions, expressions, holdings, store_listings,
    user_title_state, works,
};
use crate::error::{LibraryError, Result};
use crate::models::{AcquireStatus, UserTitleState};

/// The cover an edition shows: the first non-blank URL among
/// `candidates`, which callers give in this order:
///
/// 1. the edition's own `cover_url`;
/// 2. its listings' store covers (`store_listings.cover_url`), in id order
///    so the choice is stable, and on a work the library vouches for only
///    those of listings it vouches for;
/// 3. its work's cover (`works.cover_url`, which a title's enrichment
///    fills), and for an episode its show's.
///
/// A link writes no cover onto the edition, so most editions show a
/// store's art or their work's.
///
/// # Arguments
///
/// * `candidates` - Cover URLs in the order above; `None` and blank
///   entries are skipped.
///
/// # Returns
///
/// The cover URL, or `None` when no candidate has one.
pub(crate) fn edition_cover<'a>(
    candidates: impl IntoIterator<Item = Option<&'a str>>,
) -> Option<&'a str> {
    candidates
        .into_iter()
        .flatten()
        .find(|url| !url.trim().is_empty())
}

/// Who holds a listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldingHolder {
    /// A store account, by plugin and account id.
    Account {
        /// The account's plugin.
        plugin_key: String,
        /// The account id at that plugin.
        account_id: String,
    },
    /// A branch library's node, by node id.
    Node {
        /// The node id.
        node_id: String,
    },
    /// A patron who uploaded the book, by user id.
    Patron {
        /// The person's `users.id`.
        user_id: i64,
    },
}

/// One holding of a listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingHolding {
    /// Holding id.
    pub id: String,
    /// Who holds the listing.
    pub holder: HoldingHolder,
    /// On what terms the holder has it.
    pub entitlement: Entitlement,
    /// Whether the holder can download or play it now.
    pub access: HoldingAccess,
    /// RFC 3339 purchase time, when the store reported one.
    pub purchased_at: Option<String>,
    /// RFC 3339 time the holding was first recorded.
    pub added_at: String,
}

/// One store listing of an edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionListing {
    /// Listing id.
    pub id: String,
    /// The storefront plugin that lists it.
    pub plugin_key: String,
    /// Store marketplace (`us`, `uk`, …), empty when the store has one.
    pub marketplace: String,
    /// The store's product id (ASIN, ISBN, product UUID, …).
    pub product_id: String,
    /// The product page, when known.
    pub url: Option<String>,
    /// The listing's holdings, by id.
    pub holdings: Vec<ListingHolding>,
}

/// One identifier of an edition, as `edition_identifiers` stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionIdentifier {
    /// The identifier's scheme (ISBN, ASIN, OpenLibrary edition).
    pub scheme: IdentifierScheme,
    /// The normalised value: an ISBN-13, an upper-case ASIN, an `OL…M` id.
    pub value: String,
    /// The marketplace an ASIN belongs to; `None` for a scheme that has none.
    pub marketplace: Option<String>,
}

/// One edition of a work with its expression and listings.
#[derive(Debug, Clone, PartialEq)]
pub struct EditionDetail {
    /// Edition id.
    pub id: String,
    /// The work the edition realises: the work itself, or one of a show's
    /// episodes.
    pub work_id: String,
    /// The expression the edition carries.
    pub expression_id: String,
    /// How the expression realises the work.
    pub expression_kind: ExpressionKind,
    /// The expression's language tag, when known.
    pub language: Option<String>,
    /// Whether the expression is abridged.
    pub abridgement: Abridgement,
    /// Carrier of the edition.
    pub media_kind: MediaKind,
    /// What it is read or listened to as.
    pub format: WorkFormat,
    /// The edition's title.
    pub title: String,
    /// The edition's subtitle.
    pub subtitle: Option<String>,
    /// Publication date as the store gave it.
    pub published_at: Option<String>,
    /// Running time in minutes, for audio.
    pub duration_minutes: Option<i64>,
    /// Who reads it, in billing order: the narrators credited on the
    /// expression or the edition, else the names a store lists.
    pub narrators: Vec<String>,
    /// Who published it: the publisher credited on the edition, else the
    /// one a store lists.
    pub publisher: Option<String>,
    /// Cover image URL from the store, when known.
    pub cover_url: Option<String>,
    /// The edition's acquire state.
    pub acquire_status: AcquireStatus,
    /// The edition's listings, by id.
    pub listings: Vec<EditionListing>,
    /// The edition's identifiers, by scheme then value. A store's product
    /// id says nothing of its scheme (an Audible ASIN can be all digits,
    /// like an ISBN-10), so these are what name an edition's ASIN and ISBN.
    pub identifiers: Vec<EditionIdentifier>,
    /// The languages the edition's stored audio reads in, its own first,
    /// then the rest in code order: one file can carry readings in
    /// several. Empty until a stored file is probed.
    pub languages: Vec<super::stream_expressions::EditionLanguage>,
}

/// A top-level work with everything its detail view shows.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkDetail {
    /// Work id.
    pub id: String,
    /// Book or podcast.
    pub kind: WorkKind,
    /// Display title.
    pub title: String,
    /// Blurb or synopsis (may contain HTML).
    pub description: Option<String>,
    /// Authors (hosts for a podcast), in billing order.
    pub authors: Vec<String>,
    /// First series name.
    pub series: Option<String>,
    /// Position in [`Self::series`].
    pub series_position: Option<String>,
    /// Editions, by id; a show's episodes' editions included.
    pub editions: Vec<EditionDetail>,
    /// The genre vocabulary concepts the work's labels resolve to, most
    /// specific only (the page index adds their ancestors).
    pub genres: Vec<WorkGenre>,
    /// The genre labels each source gave, as stored: the work's own
    /// metadata first, then each store listing that has any.
    pub store_genres: Vec<StoreGenres>,
}

/// One genre vocabulary concept of a work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkGenre {
    /// The concept's stable id, which the `genre` filter takes.
    pub id: String,
    /// The concept's name as shown.
    pub label: String,
    /// The vocabulary facet: `genre`, `audience`, `form` or `theme`.
    pub facet: &'static str,
}

/// The genre labels one source gave a work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreGenres {
    /// The storefront plugin of the listing; `None` for the work's own
    /// metadata (a metadata source or a file's tags).
    pub plugin_key: Option<String>,
    /// Each label path, its pieces joined with `" > "`.
    pub labels: Vec<String>,
}

/// The labels of one stored genre text, each path's pieces joined with
/// `" > "`.
///
/// # Arguments
///
/// * `text` - A stored `categories` value.
fn label_lines(text: &str) -> Vec<String> {
    bookclerk_plugin_abi::genre_labels::genre_labels_from_text(text)
        .into_iter()
        .map(|label| {
            label
                .path
                .iter()
                .map(|piece| piece.name.as_str())
                .collect::<Vec<_>>()
                .join(" > ")
        })
        .collect()
}

/// A work's genre concepts and per-source labels from its stored texts.
///
/// # Arguments
///
/// * `own` - The work's own `categories`.
/// * `listings` - Each listing's plugin key and `categories`.
///
/// # Returns
///
/// The most specific concepts and the labels by source.
fn work_genres(
    own: Option<&str>,
    listings: &[(String, Option<String>)],
) -> (Vec<WorkGenre>, Vec<StoreGenres>) {
    let mut store_genres: Vec<StoreGenres> = Vec::new();
    let mut texts: Vec<&str> = Vec::new();
    let sources = std::iter::once((None, own)).chain(
        listings
            .iter()
            .map(|(key, text)| (Some(key), text.as_deref())),
    );
    for (plugin_key, text) in sources {
        let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        texts.push(text);
        let labels = label_lines(text);
        let known = store_genres
            .iter()
            .any(|g| g.plugin_key.as_ref() == plugin_key && g.labels == labels);
        if !labels.is_empty() && !known {
            store_genres.push(StoreGenres {
                plugin_key: plugin_key.cloned(),
                labels,
            });
        }
    }
    (genre_concepts_of(&texts), store_genres)
}

/// The genre vocabulary concepts a record's genre texts resolve to, most
/// specific only: what the library's work details show as a work's genres,
/// so a store record that is not (yet) a library work shows the same.
///
/// # Arguments
///
/// * `texts` - Genre texts as stores and metadata sources give them (label
///   paths split on `,`, `;`, `|` or new lines, pieces joined with `>`).
///
/// # Returns
///
/// The concepts, most specific only, in the vocabulary's order.
#[must_use]
pub fn genre_concepts_of(texts: &[&str]) -> Vec<WorkGenre> {
    with_genre_paths(texts, |paths| {
        bookclerk_genres::Vocabulary::bundled()
            .record_concepts(paths)
            .into_iter()
            .map(|c| WorkGenre {
                id: c.id.as_str().to_string(),
                label: c.label.clone(),
                facet: c.facet.as_str(),
            })
            .collect()
    })
}

/// Runs `read` on the label paths of genre texts, each broadest first.
///
/// # Arguments
///
/// * `texts` - Genre texts as [`genre_concepts_of`] takes them.
/// * `read` - What to do with the paths.
pub(crate) fn with_genre_paths<R>(
    texts: &[&str],
    read: impl FnOnce(&[Vec<bookclerk_genres::LabelPiece<'_>>]) -> R,
) -> R {
    let labels: Vec<bookclerk_plugin_abi::GenreLabel> = texts
        .iter()
        .flat_map(|t| bookclerk_plugin_abi::genre_labels::genre_labels_from_text(t))
        .collect();
    let paths: Vec<Vec<bookclerk_genres::LabelPiece<'_>>> = labels
        .iter()
        .map(|label| {
            label
                .path
                .iter()
                .map(|piece| bookclerk_genres::LabelPiece {
                    name: &piece.name,
                    source_id: piece.source_id.as_deref(),
                })
                .collect()
        })
        .collect();
    read(&paths)
}

/// Who a store files a book for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readership {
    /// Children alone (the genre vocabulary's `children` audience; a book
    /// for teens is not).
    Children,
    /// Adults, whether or not children as well.
    Adults,
}

/// Who a store files a book for, by its genre text; `None` when the text
/// does not say.
///
/// A store may file one book in several places. When it also names a genre
/// outside the children's and teens' departments ("Children's Audiobooks >
/// Fantasy; Science Fiction & Fantasy > Epic"), the book is for adults too.
/// Only a label that spells its path can say so: in a flat list ("Children's
/// Fiction, Fantasy") the other labels describe the same children's book.
///
/// # Arguments
///
/// * `text` - The store's genre text.
#[must_use]
pub fn readership_of(text: &str) -> Option<Readership> {
    let vocabulary = bookclerk_genres::Vocabulary::bundled();
    with_genre_paths(&[text], |paths| {
        let mut readership = None;
        for path in paths {
            let concepts = vocabulary.match_path(path).concepts;
            let names = |id: &str| concepts.iter().any(|(c, _, _)| c.as_str() == id);
            if names("children") {
                readership = Some(Readership::Children);
            } else if path.len() > 1 && !concepts.is_empty() && !names("teen") {
                return Some(Readership::Adults);
            }
        }
        readership
    })
}

/// Reads a stored holding; `None` when its holder kind or entitlement is
/// not one this binary knows, or a holder column it needs is empty.
fn listing_holding(model: holdings::Model) -> Option<ListingHolding> {
    let holder = match model.holder_kind.as_str() {
        "account" => HoldingHolder::Account {
            plugin_key: model.plugin_key?,
            account_id: model.account_id?,
        },
        "node" => HoldingHolder::Node {
            node_id: model.node_id?,
        },
        "patron" => HoldingHolder::Patron {
            user_id: model.user_id?,
        },
        _ => return None,
    };
    Some(ListingHolding {
        holder,
        entitlement: Entitlement::parse(&model.entitlement)?,
        // An unknown stored access reads as available, as acquire reads it.
        access: HoldingAccess::parse(&model.access).unwrap_or(HoldingAccess::Available),
        id: model.id,
        purchased_at: model.purchased_at,
        added_at: model.created_at,
    })
}

/// The names credited on the recordings and editions of one work, by target
/// id (an expression's or an edition's) and role, in billing order.
type EditionCredits = HashMap<(String, String), Vec<String>>;

/// The names a store lists for an edition when nothing is credited on it.
#[derive(Debug, Clone, Default)]
struct ListedNames {
    /// The narrators of the first listing that names any.
    narrators: Vec<String>,
    /// The publisher of the first listing that names one.
    publisher: Option<String>,
}

impl ListedNames {
    /// Fills what is still missing from one more listing.
    fn add(&mut self, listing: &store_listings::Model) {
        if self.narrators.is_empty() {
            self.narrators = listing
                .narrators
                .as_deref()
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect();
        }
        if self.publisher.is_none() {
            self.publisher = listing
                .publisher
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string);
        }
    }
}

/// An edition's acquire state from its stored row: never acquired without
/// one, `None` (the edition is skipped) for text that names no state.
fn edition_status(stored: Option<&String>) -> Option<AcquireStatus> {
    match stored {
        None => Some(AcquireStatus::NotAcquired),
        Some(text) => AcquireStatus::parse(text),
    }
}

impl LibraryStore {
    /// One top-level work with its editions, listings and holdings.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work. A podcast episode's id reads as missing:
    ///   its show is the work the library lists. The id of a work joined
    ///   into another reads as that work.
    ///
    /// # Returns
    ///
    /// `None` when there is no such top-level work.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn library_work_detail(&self, work_id: &str) -> Result<Option<WorkDetail>> {
        let find = |id: String| async move {
            works::Entity::find_by_id(id)
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)
        };
        let mut found = find(work_id.to_string()).await?;
        if found.is_none() {
            if let Some(survivor) = self.merge_survivor("work", work_id).await? {
                found = find(survivor).await?;
            }
        }
        let Some(mut work) = found else {
            return Ok(None);
        };
        self.complete_work_texts(std::slice::from_mut(&mut work))
            .await?;
        if work.parent_work_id.is_some() {
            return Ok(None);
        }
        let Some(kind) = WorkKind::parse(&work.kind) else {
            return Ok(None);
        };
        let mut work_ids = vec![work.id.clone()];
        let episodes =
            find_chunked_paged::<works::Entity, _>(self, &work_ids, &[works::Column::Id], |part| {
                works::Entity::find()
                    .filter(works::Column::ParentWorkId.is_in(part.iter().cloned()))
            })
            .await?;
        // An episode's own cover comes before its show's.
        let episode_covers: HashMap<String, String> = episodes
            .iter()
            .filter_map(|w| {
                edition_cover([w.cover_url.as_deref()]).map(|c| (w.id.clone(), c.to_string()))
            })
            .collect();
        let doubtful_works: HashSet<String> = std::iter::once(&work)
            .chain(&episodes)
            .filter(|w| w.vouched == 0)
            .map(|w| w.id.clone())
            .collect();
        work_ids.extend(episodes.into_iter().map(|w| w.id));
        let expressions: HashMap<String, expressions::Model> =
            find_chunked_paged::<expressions::Entity, _>(
                self,
                &work_ids,
                &[expressions::Column::Id],
                |part| {
                    expressions::Entity::find()
                        .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|x| (x.id.clone(), x))
            .collect();
        let expression_ids: Vec<String> = expressions.keys().cloned().collect();
        let edition_rows = find_chunked_paged::<editions::Entity, _>(
            self,
            &expression_ids,
            &[editions::Column::Id],
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let edition_ids: Vec<String> = edition_rows.iter().map(|e| e.id.clone()).collect();
        let listings = find_chunked_paged::<store_listings::Entity, _>(
            self,
            &edition_ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let listing_ids: Vec<String> = listings.iter().map(|l| l.id.clone()).collect();
        let listing_genres: Vec<(String, Option<String>)> = counted_listings(&work, &listings)
            .map(|l| (l.plugin_key.clone(), l.categories.clone()))
            .collect();
        let (genres, store_genres) = work_genres(work.categories.as_deref(), &listing_genres);
        let mut holdings_by_listing: HashMap<String, Vec<ListingHolding>> = HashMap::new();
        for holding in find_chunked_paged::<holdings::Entity, _>(
            self,
            &listing_ids,
            &[holdings::Column::Id],
            |part| {
                super::holdings::find_holdings()
                    .filter(holdings::Column::ListingId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            let listing_id = holding.listing_id.clone();
            if let Some(detail) = listing_holding(holding) {
                holdings_by_listing
                    .entry(listing_id)
                    .or_default()
                    .push(detail);
            }
        }
        let mut listing_covers: HashMap<String, String> = HashMap::new();
        let mut listed_names: HashMap<String, ListedNames> = HashMap::new();
        // Everyone sees the cover and the names, so outside word shows them
        // only on a work the library does not vouch for.
        let doubtful_editions: HashSet<&str> = edition_rows
            .iter()
            .filter(|e| {
                expressions
                    .get(&e.expression_id)
                    .is_some_and(|x| doubtful_works.contains(&x.work_id))
            })
            .map(|e| e.id.as_str())
            .collect();
        for listing in listings
            .iter()
            .filter(|l| l.vouched != 0 || doubtful_editions.contains(l.edition_id.as_str()))
        {
            if let Some(cover) = edition_cover([listing.cover_url.as_deref()]) {
                listing_covers
                    .entry(listing.edition_id.clone())
                    .or_insert_with(|| cover.to_string());
            }
            listed_names
                .entry(listing.edition_id.clone())
                .or_default()
                .add(listing);
        }
        let mut listings_by_edition: HashMap<String, Vec<EditionListing>> = HashMap::new();
        for listing in listings {
            let holdings = holdings_by_listing.remove(&listing.id).unwrap_or_default();
            listings_by_edition
                .entry(listing.edition_id)
                .or_default()
                .push(EditionListing {
                    id: listing.id,
                    plugin_key: listing.plugin_key,
                    marketplace: listing.marketplace,
                    product_id: listing.product_id,
                    url: listing.url,
                    holdings,
                });
        }
        let mut identifiers_by_edition: HashMap<String, Vec<EditionIdentifier>> = HashMap::new();
        // Paged by the table's key: one edition may carry more identifiers
        // than a single read returns.
        let identifier_rows = find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            &edition_ids,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Value,
                edition_identifiers::Column::Marketplace,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        // The table's CHECK admits only known schemes; one this build cannot
        // parse is left out rather than guessed.
        for (scheme, row) in identifier_rows
            .into_iter()
            .filter_map(|row| Some((IdentifierScheme::parse(&row.scheme)?, row)))
        {
            identifiers_by_edition
                .entry(row.edition_id)
                .or_default()
                .push(EditionIdentifier {
                    scheme,
                    value: row.value,
                    marketplace: Some(row.marketplace).filter(|m| !m.trim().is_empty()),
                });
        }
        // Rows come back in chunk order; the primary key makes each unique.
        for identifiers in identifiers_by_edition.values_mut() {
            identifiers
                .sort_by(|a, b| (a.scheme.as_str(), &a.value).cmp(&(b.scheme.as_str(), &b.value)));
        }
        // Stored text, so an unknown status (skipped) stays apart from no
        // acquire row at all (never acquired).
        let statuses: HashMap<String, String> =
            find_chunked::<edition_acquisitions::Entity, _>(self, &edition_ids, |part| {
                edition_acquisitions::Entity::find()
                    .filter(edition_acquisitions::Column::EditionId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|a| (a.edition_id, a.status))
            .collect();
        let own_languages: HashMap<String, Option<String>> = edition_rows
            .iter()
            .map(|e| {
                (
                    e.id.clone(),
                    expressions
                        .get(&e.expression_id)
                        .and_then(|x| x.language.clone()),
                )
            })
            .collect();
        let mut languages = self
            .edition_stream_languages(&edition_ids, &own_languages)
            .await?;
        let mut credited = self.edition_credits(&edition_rows).await?;
        let (authors, _) = self.work_authors(&work, &edition_rows).await?;
        let series = self.work_series(&work.id).await?;
        let editions = edition_rows
            .into_iter()
            .filter_map(|edition| {
                let expression = expressions.get(&edition.expression_id)?;
                let expression_kind = ExpressionKind::parse(&expression.kind)?;
                let media_kind = MediaKind::parse(&edition.media_kind)?;
                let mut names = listed_names.remove(&edition.id).unwrap_or_default();
                let role = |id: &str, role: CreditRole| (id.to_string(), role.to_string());
                // Several editions share an expression, so its names stay.
                let narrators = credited
                    .get(&role(&edition.expression_id, CreditRole::Narrator))
                    .or_else(|| credited.get(&role(&edition.id, CreditRole::Narrator)))
                    .cloned();
                let publisher = credited
                    .remove(&role(&edition.id, CreditRole::Publisher))
                    .and_then(|names| names.into_iter().next());
                Some(EditionDetail {
                    narrators: narrators.unwrap_or_else(|| std::mem::take(&mut names.narrators)),
                    publisher: publisher.or(names.publisher),
                    work_id: expression.work_id.clone(),
                    expression_kind,
                    language: expression.language.clone(),
                    abridgement: Abridgement::parse(&expression.abridgement)?,
                    media_kind,
                    format: WorkFormat::of(kind, expression_kind, media_kind),
                    acquire_status: edition_status(statuses.get(&edition.id))?,
                    listings: listings_by_edition.remove(&edition.id).unwrap_or_default(),
                    identifiers: identifiers_by_edition
                        .remove(&edition.id)
                        .unwrap_or_default(),
                    languages: languages.remove(&edition.id).unwrap_or_default(),
                    expression_id: edition.expression_id,
                    title: edition.title,
                    subtitle: edition.subtitle,
                    published_at: edition.published_at,
                    duration_minutes: edition.duration_minutes,
                    cover_url: edition_cover([
                        edition.cover_url.as_deref(),
                        listing_covers.get(&edition.id).map(String::as_str),
                        episode_covers.get(&expression.work_id).map(String::as_str),
                        work.cover_url.as_deref(),
                    ])
                    .map(str::to_string),
                    id: edition.id,
                })
            })
            .collect();
        let (series, series_position) = match series {
            Some((name, position)) => (Some(name), position),
            None => (None, None),
        };
        Ok(Some(WorkDetail {
            id: work.id,
            kind,
            title: work.title,
            description: work.description,
            authors,
            series,
            series_position,
            editions,
            genres,
            store_genres,
        }))
    }

    /// The narrators and publishers credited on `editions` and on the
    /// expressions they carry.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn edition_credits(&self, editions: &[editions::Model]) -> Result<EditionCredits> {
        let targets: Vec<String> = editions
            .iter()
            .flat_map(|e| [e.id.clone(), e.expression_id.clone()])
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut rows = find_chunked_paged::<credits::Entity, _>(
            self,
            &targets,
            &[
                credits::Column::TargetKind,
                credits::Column::TargetId,
                credits::Column::ContributorId,
                credits::Column::Role,
            ],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::TargetKind.is_in(["expression", "edition"]))
                    .filter(credits::Column::TargetId.is_in(part.iter().cloned()))
                    .filter(credits::Column::Role.is_in([
                        CreditRole::Narrator.as_str(),
                        CreditRole::Publisher.as_str(),
                    ]))
            },
        )
        .await?;
        rows.sort_by(|a, b| {
            (a.position, a.contributor_id.as_str()).cmp(&(b.position, b.contributor_id.as_str()))
        });
        let ids: Vec<String> = rows
            .iter()
            .map(|c| c.contributor_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let names: HashMap<String, String> =
            find_chunked::<contributors::Entity, _>(self, &ids, |part| {
                contributors::Entity::find()
                    .filter(contributors::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|c| (c.id, c.name))
            .collect();
        let mut credited = EditionCredits::new();
        for row in rows {
            if let Some(name) = names.get(&row.contributor_id) {
                credited
                    .entry((row.target_id, row.role))
                    .or_default()
                    .push(name.clone());
            }
        }
        Ok(credited)
    }

    /// The subtitles of `edition_ids`, as their editions record them: the
    /// part a store prints after the title proper ("Book Eight of The
    /// Wheel of Time"), which a work's display title often carries too.
    ///
    /// # Arguments
    ///
    /// * `edition_ids` - The editions to read.
    ///
    /// # Returns
    ///
    /// Edition id to subtitle; editions with no subtitle, or a blank one,
    /// are left out.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn edition_subtitles(
        &self,
        edition_ids: &[String],
    ) -> Result<HashMap<String, String>> {
        let edition_rows = find_chunked::<editions::Entity, _>(self, edition_ids, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        Ok(edition_rows
            .into_iter()
            .filter_map(|edition| {
                let subtitle = edition.subtitle?.trim().to_string();
                (!subtitle.is_empty()).then_some((edition.id, subtitle))
            })
            .collect())
    }

    /// The cover URLs of `edition_ids`, for a page of index rows (each
    /// names its cover edition), chosen as `edition_cover` says: the
    /// edition's own, else a listing's, else its work's (or show's).
    ///
    /// # Returns
    ///
    /// Edition id to cover URL; editions with no cover are left out.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn edition_cover_urls(
        &self,
        edition_ids: &[String],
    ) -> Result<HashMap<String, String>> {
        let edition_rows = find_chunked::<editions::Entity, _>(self, edition_ids, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        let mut covers: HashMap<String, String> = HashMap::new();
        for edition in &edition_rows {
            if let Some(own) = edition_cover([edition.cover_url.as_deref()]) {
                covers.insert(edition.id.clone(), own.to_string());
            }
        }
        let uncovered: Vec<String> = edition_rows
            .iter()
            .filter(|e| !covers.contains_key(&e.id))
            .map(|e| e.id.clone())
            .collect();
        // Outside word's covers, which only a work the library does not
        // vouch for shows.
        let mut doubtful: HashMap<String, String> = HashMap::new();
        for listing in find_chunked_paged::<store_listings::Entity, _>(
            self,
            &uncovered,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            if let Some(cover) = edition_cover([listing.cover_url.as_deref()]) {
                let found = if listing.vouched != 0 {
                    &mut covers
                } else {
                    &mut doubtful
                };
                found
                    .entry(listing.edition_id)
                    .or_insert_with(|| cover.to_string());
            }
        }
        let uncovered: Vec<&editions::Model> = edition_rows
            .iter()
            .filter(|e| !covers.contains_key(&e.id))
            .collect();
        if uncovered.is_empty() {
            return Ok(covers);
        }
        let expression_ids: Vec<String> = uncovered
            .iter()
            .map(|e| e.expression_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let work_of_expression: HashMap<String, String> =
            find_chunked::<expressions::Entity, _>(self, &expression_ids, |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id, x.work_id))
            .collect();
        let work_ids: Vec<String> = work_of_expression
            .values()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut works_by_id: HashMap<String, works::Model> = self.works_by_id(&work_ids).await?;
        let parent_ids: Vec<String> = works_by_id
            .values()
            .filter_map(|w| w.parent_work_id.clone())
            .filter(|id| !works_by_id.contains_key(id))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        works_by_id.extend(self.works_by_id(&parent_ids).await?);
        for edition in uncovered {
            let work = work_of_expression
                .get(&edition.expression_id)
                .and_then(|id| works_by_id.get(id));
            let parent = work
                .and_then(|w| w.parent_work_id.as_ref())
                .and_then(|id| works_by_id.get(id));
            let from_outside = doubtful
                .get(&edition.id)
                .filter(|_| work.is_none_or(|w| w.vouched == 0));
            if let Some(cover) = edition_cover([
                from_outside.map(String::as_str),
                work.and_then(|w| w.cover_url.as_deref()),
                parent.and_then(|w| w.cover_url.as_deref()),
            ]) {
                covers.insert(edition.id.clone(), cover.to_string());
            }
        }
        Ok(covers)
    }

    /// Works by id, for the ids that exist.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn works_by_id(&self, ids: &[String]) -> Result<HashMap<String, works::Model>> {
        Ok(find_chunked::<works::Entity, _>(self, ids, |part| {
            works::Entity::find().filter(works::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|w| (w.id.clone(), w))
        .collect())
    }

    /// One user's own state for one work.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user (`users.id`).
    /// * `work_id` - The work (`works.id`).
    ///
    /// # Returns
    ///
    /// `None` when the user recorded nothing for the work.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn user_title_state(
        &self,
        user_id: i64,
        work_id: &str,
    ) -> Result<Option<UserTitleState>> {
        Ok(
            user_title_state::Entity::find_by_id((user_id, work_id.to_string()))
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .map(super::user_title_state::map_state),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genres_resolve_across_sources_and_keep_each_sources_labels() {
        let listings = vec![
            (
                "audible".to_string(),
                Some("Science Fiction & Fantasy > Fantasy > Epic".to_string()),
            ),
            ("libro".to_string(), Some("Fantasy; Audiobooks".to_string())),
            ("chirp".to_string(), None),
        ];
        let (genres, store_genres) = work_genres(Some("Young Adult"), &listings);
        let ids: Vec<&str> = genres.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["teen", "epic-fantasy"]);
        assert_eq!(genres[0].facet, "audience");
        assert_eq!(store_genres.len(), 3);
        assert_eq!(store_genres[0].plugin_key, None);
        assert_eq!(
            store_genres[1].labels,
            ["Science Fiction & Fantasy > Fantasy > Epic"]
        );
        assert_eq!(store_genres[2].labels, ["Fantasy", "Audiobooks"]);
    }

    /// A stored holding row with the given holder columns.
    fn holding(
        kind: &str,
        plugin: Option<&str>,
        account: Option<&str>,
        node: Option<&str>,
    ) -> holdings::Model {
        holdings::Model {
            id: "h1".into(),
            listing_id: "l1".into(),
            holder: String::new(),
            holder_kind: kind.into(),
            plugin_key: plugin.map(Into::into),
            account_id: account.map(Into::into),
            node_id: node.map(Into::into),
            user_id: None,
            entitlement: "purchase".into(),
            access: "available".into(),
            purchased_at: None,
            seen_pass: None,
            vouched: 1,
            share_ref: None,
            share_title: None,
            share_digest: None,
            delivered_digest: None,
            delivered_at: None,
            refused_digest: None,
            refused_at: None,
            created_at: "2026-11-14T00:00:00Z".into(),
            updated_at: "2026-11-14T00:00:00Z".into(),
        }
    }

    #[test]
    fn an_unknown_acquire_status_is_skipped_not_read_as_never_acquired() {
        assert_eq!(edition_status(None), Some(AcquireStatus::NotAcquired));
        assert_eq!(
            edition_status(Some(&"acquired".to_string())),
            Some(AcquireStatus::Acquired)
        );
        assert_eq!(edition_status(Some(&"archived".to_string())), None);
    }

    #[test]
    fn holdings_read_their_holder_or_are_skipped() {
        let account = listing_holding(holding("account", Some("audible"), Some("a1"), None));
        assert_eq!(
            account.map(|h| h.holder),
            Some(HoldingHolder::Account {
                plugin_key: "audible".into(),
                account_id: "a1".into()
            })
        );
        let node = listing_holding(holding("node", None, None, Some("n1")));
        assert_eq!(
            node.map(|h| h.holder),
            Some(HoldingHolder::Node {
                node_id: "n1".into()
            })
        );
        let mut patron = holding("patron", None, None, None);
        patron.user_id = Some(4);
        patron.entitlement = "own".into();
        assert_eq!(
            listing_holding(patron).map(|h| (h.holder, h.entitlement)),
            Some((HoldingHolder::Patron { user_id: 4 }, Entitlement::Own))
        );
        assert!(listing_holding(holding("patron", None, None, None)).is_none());
        assert!(listing_holding(holding("account", Some("audible"), None, None)).is_none());
        assert!(listing_holding(holding("user", None, None, None)).is_none());
        let mut bad = holding("node", None, None, Some("n1"));
        bad.entitlement = "rental".into();
        assert!(listing_holding(bad).is_none());
    }

    #[test]
    fn a_book_is_for_children_when_no_adult_department_names_it() {
        for text in [
            "Children's Audiobooks > Action & Adventure",
            "Children's Audiobooks > Science Fiction & Fantasy > Fantasy & Magic; Children's Audiobooks",
            "Children's Audiobooks > Fantasy; Teen & Young Adult > Fantasy",
            "Children's Fiction, Fantasy, Action & Adventure",
            "Children's Audiobooks > Literature & Fiction > Classics; \
             Children's Audiobooks > Science Fiction & Fantasy > Fantasy & Magic",
        ] {
            assert_eq!(readership_of(text), Some(Readership::Children), "{text}");
        }
        for text in [
            "Children's Audiobooks > Science Fiction & Fantasy > Fantasy & Magic; \
             Science Fiction & Fantasy > Fantasy > Epic",
            "Science Fiction & Fantasy > Fantasy",
        ] {
            assert_eq!(readership_of(text), Some(Readership::Adults), "{text}");
        }
        for text in ["Teen & Young Adult > Fantasy", "Fantasy, Epic", ""] {
            assert_eq!(readership_of(text), None, "{text}");
        }
    }
}
