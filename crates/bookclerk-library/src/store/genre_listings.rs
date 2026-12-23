//! The shared pool's listings of one genre: what a store is already known to
//! sell in it, read without asking the store.

use bookclerk_plugin_abi::LimitExceeded;
use bookclerk_resolve::MediaKind;
use sea_orm::sea_query::{Expr, ExprTrait as _, Func, Query, SimpleExpr};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::work_detail::with_genre_paths;
use super::LibraryStore;
use crate::entities::{editions, expressions, store_listings};
use crate::error::{LibraryError, Result};

/// Longest stem of a genre's name in a `LIKE` pattern, in bytes: with its
/// two `%` it is the shortest `maxPatternBytes` a database plugin declares.
const STEM_BYTES: usize = 14;

/// Shortest stem worth matching, in bytes: the vocabulary's shortest name
/// ("SF").
const MIN_STEM_BYTES: usize = 2;

/// Shortest word whose last `s` may have followed an apostrophe, less it.
const MIN_PLURAL_BYTES: usize = 3;

/// One pooled listing of a genre, with what a caller needs to judge it
/// before reading the whole listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenreListing {
    /// The listing (`store_listings.id`).
    pub id: String,
    /// The store's product id.
    pub product_id: String,
    /// The work the pool resolved the listing into, when it has one.
    pub work_id: Option<String>,
    /// The title as the store prints it.
    pub title: String,
    /// The subtitle, when the store gives one.
    pub subtitle: Option<String>,
    /// The language as the store gives it, when it does.
    pub language: Option<String>,
}

/// One row of the genre read, by column name.
#[derive(Debug, sea_orm::FromQueryResult)]
struct GenreRow {
    /// `store_listings.id`.
    id: String,
    /// `store_listings.product_id`.
    product_id: String,
    /// `expressions.work_id` of the listing's edition.
    work_id: Option<String>,
    /// `store_listings.title`.
    title: String,
    /// `store_listings.subtitle`.
    subtitle: Option<String>,
    /// `store_listings.language`.
    language: Option<String>,
    /// `store_listings.categories`: the store's genre text.
    categories: Option<String>,
    /// How many ratings the listing has, 0 when the store gives none.
    ratings: i64,
}

/// The `LIKE` patterns a listing's lower-cased genre text must match one of
/// to name a genre with one of `keys` ([`genre_keys`]).
///
/// A key has lost what its label had between words and any apostrophe, so a
/// space matches anything, and a word's last `s` may follow an apostrophe. A key with "and" may have been written "&": its longer side
/// is matched alone. A pattern is cut to [`STEM_BYTES`], which only widens
/// it; the texts read are resolved to the vocabulary afterwards. Keys with
/// letters outside ASCII are left out, as `lower` folds only ASCII on some
/// databases.
///
/// # Arguments
///
/// * `keys` - The keys of the genre and of those below it.
fn genre_patterns(keys: &[&str]) -> Vec<String> {
    let mut stems: Vec<String> = keys
        .iter()
        .filter(|key| key.is_ascii())
        .filter_map(|key| key.split(" and ").max_by_key(|side| side.len()))
        .map(|side| {
            let words: Vec<String> = side
                .split(' ')
                .map(|word| match word.strip_suffix('s') {
                    Some(stem) if stem.len() >= MIN_PLURAL_BYTES => format!("{stem}%s"),
                    _ => word.to_string(),
                })
                .collect();
            let stem: String = words.join("%").chars().take(STEM_BYTES).collect();
            stem.trim_end_matches('%').to_string()
        })
        .filter(|stem| stem.len() >= MIN_STEM_BYTES)
        .collect();
    stems.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    // A text matching a stem matches every stem within it.
    let mut kept: Vec<String> = Vec::new();
    for stem in stems {
        if !kept.iter().any(|shorter| stem.contains(shorter.as_str())) {
            kept.push(stem);
        }
    }
    kept.into_iter().map(|stem| format!("%{stem}%")).collect()
}

/// Whether a store's genre text names the concept `id` or one below it. A
/// broad label of two genres counts for the one the text's other labels
/// name ([`bookclerk_genres::Vocabulary::settled_concepts`]).
fn names_genre(categories: &str, id: &bookclerk_genres::ConceptId) -> bool {
    let vocabulary = bookclerk_genres::Vocabulary::bundled();
    with_genre_paths(&[categories], |paths| {
        vocabulary.settled_concepts(paths).iter().any(|found| {
            found.id == *id || vocabulary.ancestors(&found.id).iter().any(|c| c.id == *id)
        })
    })
}

/// The keys of the names of the concept `id` and of every concept below it:
/// a store with flat labels may name only the narrower one ("Space Opera").
fn genre_keys<'a>(
    vocabulary: &'a bookclerk_genres::Vocabulary,
    id: &bookclerk_genres::ConceptId,
) -> Vec<&'a str> {
    vocabulary
        .concepts()
        .iter()
        .filter(|concept| {
            concept.id == *id
                || vocabulary
                    .ancestors(&concept.id)
                    .iter()
                    .any(|above| above.id == *id)
        })
        .flat_map(|concept| vocabulary.label_keys(&concept.id))
        .collect()
}

impl LibraryStore {
    /// The pooled audiobook listings a store sells in a genre, the most
    /// rated first; the pool holds print and ebook editions as well.
    ///
    /// The database narrows the store's listings by the genre's names, and
    /// each genre text read is then resolved to the genre vocabulary, so a
    /// listing counts when its genres include this one or a narrower one.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store's plugin key.
    /// * `marketplace` - The marketplace; a listing that names none counts
    ///   in every one.
    /// * `genre` - A genre of the vocabulary, by id or label.
    /// * `limit` - Most rows read from the database; the answer has at most
    ///   as many.
    ///
    /// # Returns
    ///
    /// The listings by ratings, most first, then by id; empty for a genre
    /// the vocabulary does not know.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn pooled_genre_listings(
        &self,
        plugin_key: &str,
        marketplace: &str,
        genre: &str,
        limit: u64,
    ) -> Result<Vec<GenreListing>> {
        use store_listings::Column as L;
        let vocabulary = bookclerk_genres::Vocabulary::bundled();
        let Some(id) = vocabulary.find(genre).map(|concept| concept.id.clone()) else {
            return Ok(Vec::new());
        };
        let patterns = genre_patterns(&genre_keys(vocabulary, &id));
        if patterns.is_empty() {
            return Ok(Vec::new());
        }
        let ratings = || {
            SimpleExpr::from(Func::coalesce([
                Expr::col(L::RatingCount),
                Expr::val(0_i64),
            ]))
        };
        let named = patterns.iter().fold(Condition::any(), |any, pattern| {
            any.add(SimpleExpr::from(Func::lower(Expr::col(L::Categories))).like(pattern.as_str()))
        });
        let audio = Query::select()
            .expr(Expr::value(1_i64))
            .from(editions::Entity)
            .and_where(
                Expr::col((editions::Entity, editions::Column::Id))
                    .equals((store_listings::Entity, L::EditionId)),
            )
            .and_where(editions::Column::MediaKind.eq(MediaKind::Audio.as_str()))
            .to_owned();
        let expression = Query::select()
            .column((editions::Entity, editions::Column::ExpressionId))
            .from(editions::Entity)
            .and_where(
                Expr::col((editions::Entity, editions::Column::Id))
                    .equals((store_listings::Entity, L::EditionId)),
            )
            .to_owned();
        let work = Query::select()
            .column((expressions::Entity, expressions::Column::WorkId))
            .from(expressions::Entity)
            .and_where(expressions::Column::Id.in_subquery(expression))
            .to_owned();
        let query = store_listings::Entity::find()
            .select_only()
            .columns([
                L::Id,
                L::ProductId,
                L::Title,
                L::Subtitle,
                L::Language,
                L::Categories,
            ])
            .column_as(ratings(), "ratings")
            .column_as(SimpleExpr::from(work), "work_id")
            .filter(L::PluginKey.eq(plugin_key))
            .filter(L::Marketplace.is_in(["", marketplace]))
            .filter(L::Categories.is_not_null())
            .filter(named)
            .filter(Expr::exists(audio))
            .order_by_desc(ratings())
            .order_by_asc(L::Id);
        let mut out = Vec::new();
        let mut read = 0_u64;
        let mut last: Option<(i64, String)> = None;
        let mut width = super::keyset::result_page(self);
        while read < limit {
            let take = Ord::min(width, limit - read);
            let mut page = query.clone().limit(take);
            if let Some((count, id)) = &last {
                page = page.filter(
                    Condition::any().add(ratings().lt(*count)).add(
                        Condition::all()
                            .add(ratings().eq(*count))
                            .add(L::Id.gt(id.as_str())),
                    ),
                );
            }
            let rows = match page.into_model::<GenreRow>().all(&self.db).await {
                Ok(rows) => rows,
                // Long genre texts can pass one answer's bytes: fewer rows.
                Err(err) if take > 1 && LimitExceeded::from_message(&err.to_string()).is_some() => {
                    width = take / 2;
                    continue;
                }
                Err(err) => return Err(LibraryError::from_db_err(err)),
            };
            let got = u64::try_from(rows.len()).unwrap_or(u64::MAX);
            read = read.saturating_add(got);
            last = rows.last().map(|row| (row.ratings, row.id.clone()));
            out.extend(
                rows.into_iter()
                    .filter(|row| {
                        row.categories
                            .as_deref()
                            .is_some_and(|text| names_genre(text, &id))
                    })
                    .map(|row| GenreListing {
                        id: row.id,
                        product_id: row.product_id,
                        work_id: row.work_id,
                        title: row.title,
                        subtitle: row.subtitle,
                        language: row.language,
                    }),
            );
            if got < take {
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "../../tests/store/store/genre_listings_tests.rs"]
mod tests;
