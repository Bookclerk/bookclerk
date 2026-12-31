//! Watching what wished and recommended books cost
//! (`docs/adr/store-prices.md`): when each store was last asked about a
//! book, what each patron was told, and the price a patron waits for.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use bookclerk_plugin_abi::TypedDbStatement;

use super::catalog_listings::ListedProduct;
use super::library_model::{find_chunked, find_chunked_paged};
use super::write_batches::WriteBatches;
use super::{parse_dt, parse_dt_opt, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::{
    editions, expressions, price_alerts, price_watch_asks, price_watches, title_requests,
};
use crate::error::{EntityKind, LibraryError, Result};
use crate::models::{RequestStatus, TargetPrice, TitleRequestRecord};
use crate::notifications::MAX_ROUTES_PER_TYPE;
use crate::store_support::batch;

/// Days it is kept when a store was last asked about a watched book.
pub const PRICE_WATCH_DAYS: i64 = 30;

/// Days it is kept how many books a store was asked about at a time: longer
/// than the day its budget is for.
const PRICE_ASK_DAYS: i64 = 2;

/// Days it is remembered that a patron was told of a sale that is over, or
/// of one whose price nothing is known of any more. One that may still run
/// is remembered as long as its price history is.
pub const PRICE_ALERT_DAYS: i64 = 365;

/// Most prices one notice tells of. Each takes two statements of the batch
/// that stores the notice, which every database must take also when the
/// notice goes to as many addresses as a type may have.
pub const MAX_TOLD_PRICES: usize = 30;

/// Statements that batch holds beside the prices and the deliveries: the
/// patron's choices locked, the notice, its inbox row and the live counter.
const NOTICE_STATEMENTS: usize = 6;

const _: () = assert!(
    2 * MAX_TOLD_PRICES + NOTICE_STATEMENTS + MAX_ROUTES_PER_TYPE
        <= bookclerk_plugin_abi::HOST_MIN_STATEMENTS as usize
);

/// When a store was last asked about a watched book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceWatch {
    /// When it was asked, whether it answered or not.
    pub asked_at: DateTime<Utc>,
    /// Whether it sells the book, by its last answer; `true` until it said
    /// that it does not.
    pub sold: bool,
}

/// What a store said when it was asked about a watched book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedAnswer {
    /// Names the book ([`price_watches`](LibraryStore::price_watches)).
    pub card_key: String,
    /// Whether the store sells it; `None` when it did not answer, which
    /// leaves what it said before.
    pub sold: Option<bool>,
    /// The product it named for the book; `None` leaves the one before.
    pub product_id: Option<String>,
}

/// A price a patron is told of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToldPrice {
    /// What it is asked for, and by which store.
    pub product: ListedProduct,
    /// ISO 4217 currency code.
    pub currency: String,
    /// The price, in minor units of [`Self::currency`].
    pub price_cents: i64,
    /// The price the patron waited for, when that is why they are told.
    pub target_cents: Option<i64>,
}

/// A sale a patron was told of that is over.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EndedPrice {
    /// What was on sale, and at which store.
    pub product: ListedProduct,
    /// ISO 4217 currency code of its price.
    pub currency: String,
    /// When the patron was told of it ([`PriceAlert::alerted_at`]). A price
    /// told since then is another sale, and is not over.
    pub alerted_at: DateTime<Utc>,
}

/// What a patron was last told about the price of one store's product in
/// one currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceAlert {
    /// The product, and its store.
    pub product: ListedProduct,
    /// ISO 4217 currency code.
    pub currency: String,
    /// The price told, in minor units of [`Self::currency`].
    pub price_cents: i64,
    /// The price the patron waited for, when that was why; `None` for a sale.
    pub target_cents: Option<i64>,
    /// When.
    pub alerted_at: DateTime<Utc>,
    /// When the store was next seen to ask its usual price; `None` while
    /// the sale lasts.
    pub ended_at: Option<DateTime<Utc>>,
}

/// When a patron was told, as `price_alerts` keeps it: always with nine
/// decimals, so that later times also sort later as text.
pub(super) fn alert_time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Nanos, false)
}

/// The two statements that keep what `patron` is told at `at` by the
/// notification `notice`, where that is stored (canonical SQL-v1 has no
/// `DO UPDATE`).
pub(super) fn told_statements(
    patron: i64,
    told: &ToldPrice,
    at: DateTime<Utc>,
    notice: &str,
) -> [TypedDbStatement; 2] {
    let at = alert_time(at);
    let values = || {
        vec![
            batch::int(told.price_cents),
            batch::int_opt(told.target_cents),
            batch::text(&at),
            batch::int(patron),
            batch::text(&told.product.plugin_key),
            batch::text(&told.product.marketplace),
            batch::text(&told.product.product_id),
            batch::text(&told.currency),
            batch::text(notice),
        ]
    };
    [
        batch::exec(
            "UPDATE price_alerts SET price_cents = ?, target_cents = ?, alerted_at = ?, \
             ended_at = NULL \
             WHERE user_id = ? AND plugin_key = ? AND marketplace = ? AND product_id = ? \
             AND currency = ? AND EXISTS (SELECT 1 FROM notifications WHERE id = ?)",
            values(),
        ),
        batch::exec(
            "INSERT OR IGNORE INTO price_alerts \
             (price_cents, target_cents, alerted_at, user_id, plugin_key, marketplace, \
             product_id, currency) SELECT ?, ?, ?, ?, ?, ?, ?, ? \
             WHERE EXISTS (SELECT 1 FROM notifications WHERE id = ?)",
            values(),
        ),
    ]
}

/// Checks the rules of a price a wish waits for.
///
/// # Errors
///
/// [`LibraryError::Invalid`] for a negative price or a currency that is no
/// three capital letters.
fn check_target_price(target: &TargetPrice) -> Result<()> {
    let code = target.currency.as_bytes();
    if target.price_cents < 0 {
        return Err(LibraryError::Invalid("a price is not negative".into()));
    }
    if code.len() != 3 || !code.iter().all(u8::is_ascii_uppercase) {
        return Err(LibraryError::Invalid(
            "a currency is three capital letters, such as USD".into(),
        ));
    }
    Ok(())
}

/// Parses and checks the body of `PUT /api/wishlist/{uuid}/target-price`
/// (sans-IO, so the fuzz target and the route run the same code): one JSON
/// object with a whole, non-negative `price_cents` and a `currency` of three
/// capital letters, and no other or repeated key.
///
/// # Errors
///
/// [`LibraryError::Invalid`] naming the first rule the body breaks.
pub fn parse_target_price_request(body: &[u8]) -> Result<TargetPrice> {
    let invalid =
        |err: serde_json::Error| LibraryError::Invalid(format!("target price body: {err}"));
    let mut reader = serde_json::Deserializer::from_slice(body);
    let target: TargetPrice =
        crate::store_support::json::from_object(&mut reader, "a JSON object").map_err(invalid)?;
    reader.end().map_err(invalid)?;
    check_target_price(&target)?;
    Ok(target)
}

impl LibraryStore {
    /// When one store was last asked about each of `card_keys`.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store.
    /// * `card_keys` - The watched books; one never asked about has none.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn price_watches(
        &self,
        plugin_key: &str,
        card_keys: &[String],
    ) -> Result<HashMap<String, PriceWatch>> {
        Ok(
            find_chunked::<price_watches::Entity, _>(self, card_keys, |part| {
                price_watches::Entity::find()
                    .filter(price_watches::Column::PluginKey.eq(plugin_key))
                    .filter(price_watches::Column::CardKey.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| {
                let watch = PriceWatch {
                    asked_at: parse_dt(&row.asked_at),
                    sold: row.sold != 0,
                };
                (row.card_key, watch)
            })
            .collect(),
        )
    }

    /// The products stores named for the watched books `card_keys`, when a
    /// watch asked them.
    ///
    /// # Returns
    ///
    /// PluginKey and product id of each store's, by the book's key.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn watched_products(
        &self,
        card_keys: &[String],
    ) -> Result<HashMap<String, Vec<(String, String)>>> {
        let rows = find_chunked::<price_watches::Entity, _>(self, card_keys, |part| {
            price_watches::Entity::find()
                .filter(price_watches::Column::ProductId.is_not_null())
                .filter(price_watches::Column::CardKey.is_in(part.iter().cloned()))
        })
        .await?;
        let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for row in rows {
            if let Some(product) = row.product_id {
                let named = out.entry(row.card_key).or_default();
                named.push((row.plugin_key, product));
            }
        }
        Ok(out)
    }

    /// How many watched books one store was asked about since `since`, a book
    /// asked about twice counting twice. It is known for the last two days.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn price_asks_since(&self, plugin_key: &str, since: DateTime<Utc>) -> Result<u64> {
        let books: Vec<i64> = price_watch_asks::Entity::find()
            .filter(price_watch_asks::Column::PluginKey.eq(plugin_key))
            .filter(price_watch_asks::Column::AskedAt.gt(since.to_rfc3339()))
            .into_column(price_watch_asks::Column::Books)
            .all(&self.db)
            .await?;
        Ok(books
            .into_iter()
            .filter_map(|books| u64::try_from(books).ok())
            .sum())
    }

    /// Keeps that a store was asked about watched books, which counts
    /// against its day's budget, and what it said about each.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store.
    /// * `asked` - The books, with the store's answers.
    /// * `at` - When it was asked.
    ///
    /// # Errors
    ///
    /// Returns the database error; books of other batches may be kept.
    pub async fn record_price_watches(
        &self,
        plugin_key: &str,
        asked: &[WatchedAnswer],
        at: DateTime<Utc>,
    ) -> Result<()> {
        if asked.is_empty() {
            return Ok(());
        }
        let old = (at - Duration::days(PRICE_ASK_DAYS)).to_rfc3339();
        let at = at.to_rfc3339();
        let mut batches = WriteBatches::new(self.db_capabilities(), "price watch");
        let books = i64::try_from(asked.len()).unwrap_or(i64::MAX);
        let counted = vec![
            batch::exec(
                "INSERT INTO price_watch_asks (id, plugin_key, asked_at, books) \
                 VALUES (?, ?, ?, ?)",
                vec![
                    batch::text(&uuid::Uuid::new_v4().to_string()),
                    batch::text(plugin_key),
                    batch::text(&at),
                    batch::int(books),
                ],
            ),
            batch::exec(
                "DELETE FROM price_watch_asks WHERE plugin_key = ? AND asked_at <= ?",
                vec![batch::text(plugin_key), batch::text(&old)],
            ),
        ];
        if let Some(full) = batches.push_group(counted)? {
            self.run_price_batch(full).await?;
        }
        for answer in asked {
            let mut moved = vec![batch::text(&at)];
            let mut set = String::new();
            if let Some(sold) = answer.sold {
                moved.push(batch::int(i64::from(sold)));
                set.push_str(", sold = ?");
            }
            if let Some(product) = &answer.product_id {
                moved.push(batch::text(product));
                set.push_str(", product_id = ?");
            }
            moved.extend([batch::text(plugin_key), batch::text(&answer.card_key)]);
            let group = vec![
                batch::exec(
                    &format!(
                        "UPDATE price_watches SET asked_at = ?{set} \
                         WHERE plugin_key = ? AND card_key = ?"
                    ),
                    moved,
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO price_watches \
                     (asked_at, sold, product_id, plugin_key, card_key) VALUES (?, ?, ?, ?, ?)",
                    vec![
                        batch::text(&at),
                        batch::int(i64::from(answer.sold.unwrap_or(true))),
                        batch::text_opt(answer.product_id.as_deref()),
                        batch::text(plugin_key),
                        batch::text(&answer.card_key),
                    ],
                ),
            ];
            if let Some(full) = batches.push_group(group)? {
                self.run_price_batch(full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.run_price_batch(last).await?;
        }
        Ok(())
    }

    /// Runs one batch of the writes here.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn run_price_batch(&self, statements: Vec<TypedDbStatement>) -> Result<()> {
        let id = format!("price-watch-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&id, statements))
            .await?;
        Ok(())
    }

    /// The recordings (expression ids) of watched books whose stores' search
    /// results are placed by the book itself.
    ///
    /// # Arguments
    ///
    /// * `books` - Each book's work, and the edition it is watched in when
    ///   that is known.
    ///
    /// # Returns
    ///
    /// The recordings of each book, in order: the edition's one, else every
    /// recording of the work.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn watched_recordings(
        &self,
        books: &[(String, Option<String>)],
    ) -> Result<Vec<BTreeSet<String>>> {
        let unique = |ids: &mut dyn Iterator<Item = &String>| -> Vec<String> {
            ids.collect::<BTreeSet<_>>().into_iter().cloned().collect()
        };
        let edition_ids = unique(&mut books.iter().filter_map(|(_, edition)| edition.as_ref()));
        let of_edition: BTreeMap<String, String> =
            find_chunked::<editions::Entity, _>(self, &edition_ids, |part| {
                editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|edition| (edition.id, edition.expression_id))
            .collect();
        let work_ids = unique(
            &mut books
                .iter()
                .filter(|(_, edition)| edition.is_none())
                .map(|(work, _)| work),
        );
        let mut of_work: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for row in find_chunked_paged::<expressions::Entity, _>(
            self,
            &work_ids,
            &[expressions::Column::Id],
            |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            of_work.entry(row.work_id).or_default().insert(row.id);
        }
        Ok(books
            .iter()
            .map(|(work, edition)| match edition {
                Some(edition) => of_edition.get(edition).cloned().into_iter().collect(),
                None => of_work.get(work).cloned().unwrap_or_default(),
            })
            .collect())
    }

    /// When patron `patron` was last told of any price; `None` when they
    /// never were. Read before [`Self::price_alerts`], it says whether they
    /// were told of more since
    /// ([`route_price_alert`](Self::route_price_alert)).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn last_price_alert(&self, patron: i64) -> Result<Option<DateTime<Utc>>> {
        let last: Option<String> = price_alerts::Entity::find()
            .filter(price_alerts::Column::UserId.eq(patron))
            .order_by_desc(price_alerts::Column::AlertedAt)
            .limit(1)
            .into_column(price_alerts::Column::AlertedAt)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(parse_dt_opt(last.as_deref()))
    }

    /// What patron `patron` was last told about the prices of `products`,
    /// given in their stored spelling.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn price_alerts(
        &self,
        patron: i64,
        products: &BTreeSet<ListedProduct>,
    ) -> Result<Vec<PriceAlert>> {
        let product_ids: Vec<String> = products
            .iter()
            .map(|product| &product.product_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        // Several stores can share a product id (an ISBN), so the read is
        // paged by result rows, not only by bind count.
        let rows = find_chunked_paged::<price_alerts::Entity, _>(
            self,
            &product_ids,
            &[
                price_alerts::Column::PluginKey,
                price_alerts::Column::Marketplace,
                price_alerts::Column::ProductId,
                price_alerts::Column::Currency,
            ],
            |part| {
                price_alerts::Entity::find()
                    .filter(price_alerts::Column::UserId.eq(patron))
                    .filter(price_alerts::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| PriceAlert {
                product: ListedProduct::new(row.plugin_key, row.marketplace, row.product_id),
                currency: row.currency,
                price_cents: row.price_cents,
                target_cents: row.target_cents,
                alerted_at: parse_dt(&row.alerted_at),
                ended_at: parse_dt_opt(row.ended_at.as_deref()),
            })
            .filter(|alert| products.contains(&alert.product))
            .collect())
    }

    /// Keeps that prices patron `patron` was told of are over, so the next
    /// sale counts as a new one.
    ///
    /// # Arguments
    ///
    /// * `patron` - The patron.
    /// * `over` - The prices. One that is over already stays as it is, and
    ///   so does one told again since it was read.
    /// * `at` - When that was seen.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn end_price_alerts(
        &self,
        patron: i64,
        over: &[EndedPrice],
        at: DateTime<Utc>,
    ) -> Result<()> {
        let at = at.to_rfc3339();
        let mut batches = WriteBatches::new(self.db_capabilities(), "price alert");
        for ended in over {
            let statement = batch::exec(
                "UPDATE price_alerts SET ended_at = ? \
                 WHERE user_id = ? AND plugin_key = ? AND marketplace = ? \
                 AND product_id = ? AND currency = ? AND alerted_at = ? \
                 AND ended_at IS NULL",
                vec![
                    batch::text(&at),
                    batch::int(patron),
                    batch::text(&ended.product.plugin_key),
                    batch::text(&ended.product.marketplace),
                    batch::text(&ended.product.product_id),
                    batch::text(&ended.currency),
                    batch::text(&alert_time(ended.alerted_at)),
                ],
            );
            if let Some(full) = batches.push(statement)? {
                self.run_price_batch(full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.run_price_batch(last).await?;
        }
        Ok(())
    }

    /// Sets the price an open wish waits for, or drops it.
    ///
    /// # Arguments
    ///
    /// * `uuid` - The wish.
    /// * `target` - The price; `None` waits for none.
    ///
    /// # Returns
    ///
    /// The wish as it reads now.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a negative price, a currency that is no
    /// three capital letters or a wish that is no longer open,
    /// [`LibraryError::NotFound`] for an unknown wish, else the database
    /// error.
    pub async fn set_wish_target_price(
        &self,
        uuid: &str,
        target: Option<&TargetPrice>,
    ) -> Result<TitleRequestRecord> {
        if let Some(target) = target {
            check_target_price(target)?;
        }
        // The wish itself is as it was: no new event, and no newer version
        // of it for a library the patron is linked to. One closed meanwhile,
        // such as a wish folded into another, is left as it is.
        let written = title_requests::Entity::update_many()
            .col_expr(
                title_requests::Column::TargetPriceCents,
                Expr::value(target.map(|t| t.price_cents)),
            )
            .col_expr(
                title_requests::Column::TargetPriceCurrency,
                Expr::value(target.map(|t| t.currency.clone())),
            )
            .filter(title_requests::Column::Uuid.eq(uuid))
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let wish = self
            .get_title_request_by_uuid(uuid)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::TitleRequest, uuid))?;
        if written.rows_affected == 0 {
            return Err(LibraryError::Invalid(
                "only an open wish can wait for a price".into(),
            ));
        }
        Ok(wish)
    }
}
