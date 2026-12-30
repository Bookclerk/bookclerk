//! The `price_watch` job: asks the stores what wished and recommended books
//! cost, and tells patrons when one is on sale (`docs/adr/store-prices.md`).
//!
//! The job is pinned to the node that admitted it, because each node asks
//! the stores deployed on it. A scheduler sweep admits it while a store is
//! due to be asked about a book. When each store was asked is kept in the
//! library, so two nodes with the same store share its schedule.
//!
//! A wish raises `wish_price_drop`: one notice per book, or one that counts
//! them when many are on sale at once. Recommendations raise
//! `recommended_price_drop`, one notice a day at most, and only for patrons
//! who asked for it. What a patron was told is kept with the notice, so a
//! sale is told once.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use bookclerk_control_plane::MemberControl;
use bookclerk_discover::{
    CardPrices, DropReason, PriceDrop, PricedCard, PurchaseHintsQuery, StoreEdition, UsualPrice,
    WatchCard,
};
use bookclerk_library::notifications::{
    host_notification_type, NewNotification, RECOMMENDED_PRICE_DROP_NOTIFICATION_TYPE,
    WISH_PRICE_DROP_NOTIFICATION_TYPE,
};
use bookclerk_library::{
    DiscoverSubject, EndedPrice, EnqueueJobSpec, JobKind, JobPayload, JobTrigger, LibraryError,
    LibraryStore, PriceAlert, RequestStatus, TitleRequestRecord, ToldPrice, UserStatus,
    MAX_TOLD_PRICES,
};
use bookclerk_plugin_abi::{
    NotificationAlertAction, MAX_NOTIFICATION_TEXT_BYTES, MAX_NOTIFICATION_TITLE_BYTES,
};
use chrono::{DateTime, Utc};
use tracing::warn;

use crate::api::AppState;
use crate::embedding::this_node;
use crate::follows::{admitted, clipped, notification_cap, one_line};
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, notify_queue_limits, queue_limits, AdmitJob};
use crate::wish_intake::WISH_REGION;

/// How often the watched books are gone through for stores that are due.
#[doc(hidden)]
pub const PRICE_SWEEP: Duration = Duration::from_secs(3 * 60 * 60);

/// Most recommendations watched for one patron, their best first.
const MAX_RECOMMENDATIONS: usize = 60;

/// Titles of each shelf the recommendations are picked from, as many as a
/// row of the Discover page.
const SHELF_TITLES: usize = 24;

/// How long after a wish was made a price counts as the one its patron saw
/// then: the stores are asked right after the wish is accepted.
const SEEN_WITH_WISH: chrono::Duration = chrono::Duration::hours(1);

/// How old a recommendation's lower price may be and still be told.
const RECOMMENDATION_NEWS: chrono::Duration = chrono::Duration::days(7);

/// How long after a sale was told the next one at the same price is news.
const NEXT_SALE: chrono::Duration = chrono::Duration::days(7);

/// Most wished books that get a notice each; more get one that counts them.
const MAX_SINGLE_NOTICES: usize = 5;

/// Books a notice names before it counts the rest.
const MAX_BOOKS_NAMED: usize = 10;

/// How long a notice keeps the same one quiet, for two nodes that saw one
/// price at once. What was told before is kept in `price_alerts`.
const QUIET: chrono::Duration = chrono::Duration::hours(1);

/// How long a notice of recommendations keeps the next one quiet.
const RECOMMENDATIONS_QUIET: chrono::Duration = chrono::Duration::hours(20);

/// Where a watched book comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    /// An open wish of the patron's.
    Wish,
    /// The patron's stored recommendations.
    Recommendation,
}

/// One book watched for one patron.
#[derive(Debug, Clone)]
struct Book {
    /// Why it is watched.
    from: Watched,
    /// The work (`works.id`).
    work_id: String,
    /// Its title, on one line.
    title: String,
    /// Names the book in the stores' schedule.
    key: String,
    /// The book as its prices are judged for the patron.
    card: PricedCard,
}

impl Book {
    /// The book as the stores are asked about it.
    fn watch_card(&self) -> WatchCard {
        WatchCard {
            key: self.key.clone(),
            query: self.card.query.clone(),
            every: match self.from {
                Watched::Wish => bookclerk_discover::WISH_EVERY,
                Watched::Recommendation => bookclerk_discover::RECOMMENDATION_EVERY,
            },
        }
    }
}

/// A patron and the books watched for them.
#[derive(Debug, Clone)]
struct Patron {
    /// `users.id`.
    id: i64,
    /// Their wishes, then their recommendations.
    books: Vec<Book>,
}

/// Admits this node's price watch; one already waiting here takes this
/// one's place.
///
/// # Errors
///
/// Returns the node identity or admission error.
async fn enqueue_price_watch(state: &AppState, trigger: JobTrigger) -> anyhow::Result<AdmitJob> {
    let node_id = this_node(state).await?;
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::PriceWatch,
            payload: JobPayload {
                trigger,
                node_id: Some(node_id),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Admits a price watch on this node when a store deployed here is due to be
/// asked about a watched book.
///
/// # Returns
///
/// Whether a watch was admitted (or one was already waiting).
///
/// # Errors
///
/// Returns the library or admission error.
#[doc(hidden)]
pub async fn sweep_price_watch(state: &AppState) -> anyhow::Result<bool> {
    let registry = state.sources.read().await.clone();
    if registry.all().is_empty() {
        return Ok(false);
    }
    let library = state.library_snapshot().await;
    let now = Utc::now();
    let cards = watch_cards(&watched_books(state, &library, now).await?);
    if !bookclerk_discover::due_cards(&registry, &library, &cards, now).await? {
        return Ok(false);
    }
    match enqueue_price_watch(state, JobTrigger::Scheduler).await? {
        AdmitJob::Created(_) | AdmitJob::Duplicate(_) => Ok(true),
        AdmitJob::QueueFull => Ok(false),
    }
}

/// Runs a `price_watch` job: asks this node's stores about the watched books
/// that are due, then tells each patron of the lower prices they were not
/// told of yet.
///
/// # Errors
///
/// Returns the library error, or a cancellation. A store that fails is no
/// error: it is asked again when its books are next due. A patron who can't
/// be told is one, once every other patron was.
#[doc(hidden)]
pub async fn run_price_watch(state: &AppState, ctx: Option<&JobExecCtx>) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    // Cloned so its lock is not held while the stores answer.
    let registry = state.sources.read().await.clone();
    let patrons = watched_books(state, &library, Utc::now()).await?;
    let cards = watch_cards(&patrons);
    let report = bookclerk_discover::watch_prices(
        &registry,
        &library,
        &cards,
        &|| Box::pin(job_cancelled(ctx, &library)),
        Utc::now(),
    )
    .await?;
    let mut told = 0_usize;
    let mut failed = None;
    for patron in &patrons {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("price watch cancelled after {told} notice(s)");
        }
        match tell_patron(state, &library, &registry, patron, Utc::now()).await {
            Ok(raised) => told += raised,
            Err(err) => {
                warn!(patron = patron.id, error = %err, "a patron was not told of lower prices");
                failed = Some(err);
            }
        }
    }
    if let Some(err) = failed {
        // What was told is kept, so another try tells the others only.
        return Err(err.context(format!("not every patron was told; {told} notice(s)")));
    }
    Ok(format!(
        "watched {} book(s): {} asked about, {} priced today already, {} without an answer; {told} notice(s)",
        cards.len(),
        report.answered,
        report.fresh,
        report.unanswered
    ))
}

/// The books of `patrons` as the stores are asked about them: each once,
/// every wish before any recommendation.
fn watch_cards(patrons: &[Patron]) -> Vec<WatchCard> {
    let mut seen = BTreeSet::new();
    let books = |from: Watched| {
        patrons
            .iter()
            .flat_map(|patron| &patron.books)
            .filter(move |book| book.from == from)
    };
    books(Watched::Wish)
        .chain(books(Watched::Recommendation))
        .filter(|book| seen.insert(book.key.clone()))
        .map(Book::watch_card)
        .collect()
}

/// The books watched for every patron who may see prices.
///
/// # Errors
///
/// Returns the library error.
async fn watched_books(
    state: &AppState,
    library: &LibraryStore,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<Patron>> {
    let mut wishes: HashMap<i64, Vec<TitleRequestRecord>> = HashMap::new();
    for wish in library
        .list_title_requests(Some(RequestStatus::Open))
        .await?
    {
        // The operator's own wishes belong to nobody who could be told.
        if let Some(identity) = wish.identity_id {
            wishes.entry(identity).or_default().push(wish);
        }
    }
    let mut patrons = Vec::new();
    for user in library.list_users().await? {
        if user.status != UserStatus::Active {
            continue;
        }
        let mut own = Vec::new();
        let mut stores = BTreeSet::new();
        for identity in library.list_portal_identities_for_user(user.id).await? {
            own.extend(wishes.remove(&identity.id).unwrap_or_default());
            let links = library.list_account_links(identity.id).await?;
            stores.extend(links.into_iter().map(|l| l.source.to_ascii_lowercase()));
        }
        let recommended = library
            .patron_asked_for(user.id, RECOMMENDED_PRICE_DROP_NOTIFICATION_TYPE)
            .await?;
        if own.is_empty() && !recommended {
            continue;
        }
        if !bookclerk_control_plane::user_may(library, user.id, MemberControl::SeePrices).await? {
            continue;
        }
        let stores: Vec<String> = stores.into_iter().collect();
        let mut books = wished_books(library, &own, &stores).await?;
        if recommended {
            let wished: BTreeSet<&str> = own.iter().map(|wish| wish.work_id.as_str()).collect();
            books.extend(recommended_books(library, user.id, &wished, &stores, now).await?);
        }
        keep_visible(state, library, user.id, &mut books).await?;
        if !books.is_empty() {
            patrons.push(Patron { id: user.id, books });
        }
    }
    Ok(patrons)
}

/// Leaves out of `books` those outside patron `patron`'s scope. The stored
/// recommendations may be older than a change of it.
///
/// # Errors
///
/// Returns the library error.
async fn keep_visible(
    state: &AppState,
    library: &LibraryStore,
    patron: i64,
    books: &mut Vec<Book>,
) -> anyhow::Result<()> {
    let subject = DiscoverSubject::User(patron);
    let scope = bookclerk_control_plane::work_scope_for_subject(library, &subject).await?;
    if books.is_empty() || scope.is_none() {
        return Ok(());
    }
    let ids: Vec<String> = books.iter().map(|book| book.work_id.clone()).collect();
    let visible: BTreeSet<String> =
        admitted(state, library, &ids, None, scope.as_ref(), "price_watch")
            .await
            .map_err(|(status, _)| {
                anyhow::anyhow!("a patron's scope could not be applied ({status})")
            })?
            .into_iter()
            .collect();
    books.retain(|book| visible.contains(&book.work_id));
    Ok(())
}

/// The books of a patron's open wishes that the library has not got in the
/// recording they wished for.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `wishes` - The patron's open wishes.
/// * `stores` - The stores they have an account at.
///
/// # Errors
///
/// Returns the library error.
async fn wished_books(
    library: &LibraryStore,
    wishes: &[TitleRequestRecord],
    stores: &[String],
) -> anyhow::Result<Vec<Book>> {
    let ids: Vec<String> = wishes.iter().map(|wish| wish.work_id.clone()).collect();
    let held = library.held_editions(&ids, None).await?;
    Ok(wishes
        .iter()
        .filter(|wish| {
            !held.get(&wish.work_id).is_some_and(|editions| {
                editions
                    .iter()
                    .any(|edition| edition.answers(wish.recording.as_ref()))
            })
        })
        .map(|wish| wished_book(wish, stores))
        .collect())
}

/// One wish as a watched book.
fn wished_book(wish: &TitleRequestRecord, stores: &[String]) -> Book {
    let edition = wish.edition_id.as_deref().unwrap_or("-");
    Book {
        from: Watched::Wish,
        work_id: wish.work_id.clone(),
        title: one_line(&wish.title),
        key: format!("{}:{edition}", wish.work_id),
        card: PricedCard {
            query: PurchaseHintsQuery {
                title: wish.title.clone(),
                authors: wish.authors.clone(),
                asin: wish.asin.clone(),
                isbn: wish.isbn.clone(),
                candidate_source: None,
                candidate_product_id: None,
                store_editions: wish
                    .sources
                    .iter()
                    .map(|s| StoreEdition::new(&s.source, &s.product_id))
                    .collect(),
                region: Some(String::from(WISH_REGION)),
                preferred_sources: stores.to_vec(),
            },
            since: wish.created_at + SEEN_WITH_WISH,
            target: wish.target_price.clone(),
        },
    }
}

/// A lower price of a wished book, for the Wishlist.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct WishSaleJson {
    /// The store, by id.
    #[schema(example = "libro")]
    pub source: String,
    /// The store, by name.
    #[schema(example = "Libro.fm")]
    pub store: String,
    /// What it asks, in minor units of `currency`.
    #[schema(example = 499)]
    pub price_cents: i64,
    /// ISO 4217 currency code.
    #[schema(example = "USD")]
    pub currency: String,
    /// The price as text.
    #[schema(example = "$4.99")]
    pub price_label: String,
    /// What the store usually asks, as text; absent when that is not known,
    /// or not more.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "$14.99")]
    pub usual_label: Option<String>,
    /// When the sale ends (RFC 3339); absent when the store did not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "2026-12-31T07:59:00Z")]
    pub ends_at: Option<DateTime<Utc>>,
}

/// The wishes that cost less now than they usually do, or as little as was
/// asked, by the prices kept. No store is asked.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - Open library store.
/// * `wishes` - Wishes of one patron, who may see prices.
/// * `stores` - The stores that patron has an account at.
///
/// # Returns
///
/// The sale of each wish that has one, by the wish's uuid.
///
/// # Errors
///
/// Returns the library error.
pub async fn wish_sales(
    state: &AppState,
    library: &LibraryStore,
    wishes: &[TitleRequestRecord],
    stores: &[String],
) -> anyhow::Result<BTreeMap<String, WishSaleJson>> {
    let registry = state.sources.read().await.clone();
    let cards: Vec<PricedCard> = wishes
        .iter()
        .map(|wish| wished_book(wish, stores).card)
        .collect();
    let prices = bookclerk_discover::price_drops(&registry, library, &cards, Utc::now()).await?;
    Ok(wishes
        .iter()
        .zip(prices)
        .filter_map(|(wish, prices)| {
            let found = prices.drops.into_iter().next()?.drop;
            let sale = WishSaleJson {
                store: bookclerk_discover::store_display_name(&found.source),
                source: found.source,
                price_cents: found.price_cents,
                currency: found.currency,
                price_label: found.price_label,
                usual_label: found.usual_label,
                ends_at: found.ends_at,
            };
            Some((wish.uuid.clone(), sale))
        })
        .collect())
}

/// The best of a patron's stored recommendations that the library has not
/// got and the patron did not wish for.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `patron` - The patron (`users.id`).
/// * `wished` - The works they wished for.
/// * `stores` - The stores they have an account at.
/// * `now` - The time.
///
/// # Errors
///
/// Returns the library error.
async fn recommended_books(
    library: &LibraryStore,
    patron: i64,
    wished: &BTreeSet<&str>,
    stores: &[String],
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<Book>> {
    let subject = DiscoverSubject::User(patron);
    let prefs = library
        .get_user_preferences_or_default(&subject.key(), None)
        .await?;
    let hidden = bookclerk_discover::hidden_shelves(
        prefs.disabled_shelves,
        &prefs.discover_excluded_sources,
    );
    let window = bookclerk_discover::FeedWindow::Rows(SHELF_TITLES);
    let Some(stored) =
        bookclerk_discover::stored_subject_feed(library, &subject, &hidden, &window, None).await?
    else {
        return Ok(Vec::new());
    };
    let mut books = Vec::new();
    let mut seen = BTreeSet::new();
    for card in bookclerk_discover::flatten_feed(&stored.feed, usize::MAX) {
        let (Some(work_id), Some(source), Some(product_id)) = (
            card.work_id,
            card.candidate_source,
            card.candidate_product_id,
        ) else {
            continue;
        };
        if card.passed_over || wished.contains(work_id.as_str()) || !seen.insert(work_id.clone()) {
            continue;
        }
        books.push(Book {
            from: Watched::Recommendation,
            title: one_line(&card.title),
            key: format!("{work_id}:{source}:{product_id}"),
            work_id,
            card: PricedCard {
                query: PurchaseHintsQuery {
                    title: card.title,
                    authors: card.authors,
                    asin: card.asin,
                    isbn: card.isbn,
                    candidate_source: Some(source),
                    candidate_product_id: Some(product_id),
                    store_editions: card.store_editions,
                    region: Some(String::from(WISH_REGION)),
                    preferred_sources: stores.to_vec(),
                },
                since: now - RECOMMENDATION_NEWS,
                target: None,
            },
        });
        if books.len() == MAX_RECOMMENDATIONS {
            break;
        }
    }
    let ids: Vec<String> = books.iter().map(|book| book.work_id.clone()).collect();
    let held = library.held_editions(&ids, None).await?;
    books.retain(|book| !held.contains_key(&book.work_id));
    Ok(books)
}

/// A lower price a patron is told of.
#[derive(Debug, Clone)]
struct News<'a> {
    /// The book.
    book: &'a Book,
    /// Its price.
    price: PriceDrop,
}

impl News<'_> {
    /// The price as `price_alerts` keeps it.
    fn told(&self) -> ToldPrice {
        ToldPrice {
            work_id: self.book.work_id.clone(),
            currency: self.price.currency.clone(),
            plugin_key: self.price.plugin_key.clone(),
            price_cents: self.price.price_cents,
        }
    }
}

/// Whether a price is one the patron was not told of: they were told of
/// none, of a higher one, or of an earlier sale that is over.
fn is_untold(last: Option<&PriceAlert>, price_cents: i64, now: DateTime<Utc>) -> bool {
    last.is_none_or(|last| {
        price_cents < last.price_cents
            || (last.ended_at.is_some() && last.alerted_at + NEXT_SALE <= now)
    })
}

/// What of `prices` a patron is told of, and which sales they were told of
/// are over.
///
/// # Arguments
///
/// * `books` - The patron's books.
/// * `prices` - What the stored prices say about each, in the same order.
/// * `alerts` - What the patron was told before, by work and currency.
/// * `now` - The time.
///
/// # Returns
///
/// The news, one a book at most, and each sale that is over. A sale is over
/// once its own store asks the usual price again: a node without that store
/// can't tell.
fn news<'a>(
    books: &'a [Book],
    prices: Vec<CardPrices>,
    alerts: &HashMap<(String, String), PriceAlert>,
    now: DateTime<Utc>,
) -> (Vec<News<'a>>, Vec<EndedPrice>) {
    // Two wishes may be for two recordings of one work: the lowest price is
    // the news, and a sale is over when neither has one.
    let mut lowest: BTreeMap<(&str, String), (News<'a>, bool)> = BTreeMap::new();
    let mut usual: BTreeSet<EndedPrice> = BTreeSet::new();
    for (book, prices) in books.iter().zip(prices) {
        for found in prices.drops {
            let key = (book.work_id.as_str(), found.drop.currency.clone());
            let better = lowest
                .get(&key)
                .is_none_or(|(kept, _)| found.drop.price_cents < kept.price.price_cents);
            if better {
                let price = found.drop;
                lowest.insert(key, (News { book, price }, found.is_news));
            }
        }
        usual.extend(prices.at_usual.into_iter().map(
            |UsualPrice {
                 plugin_key,
                 currency,
             }| EndedPrice {
                work_id: book.work_id.clone(),
                currency,
                plugin_key,
            },
        ));
    }
    usual.retain(|ended| {
        let key = (ended.work_id.clone(), ended.currency.clone());
        alerts
            .get(&key)
            .is_some_and(|a| a.ended_at.is_none() && a.plugin_key == ended.plugin_key)
            && !lowest.contains_key(&(ended.work_id.as_str(), key.1))
    });
    let mut works = BTreeSet::new();
    let news = lowest
        .into_iter()
        .filter(|((work, currency), (found, is_news))| {
            let last = alerts.get(&((*work).to_owned(), currency.clone()));
            *is_news && is_untold(last, found.price.price_cents, now)
        })
        .filter(|((work, _), _)| works.insert(*work))
        .map(|(_, (found, _))| found)
        .collect();
    (news, usual.into_iter().collect())
}

/// Tells one patron of the lower prices they were not told of yet.
///
/// # Returns
///
/// How many notices were raised.
///
/// # Errors
///
/// Returns the library error; what was not told is told by the next watch.
async fn tell_patron(
    state: &AppState,
    library: &LibraryStore,
    registry: &bookclerk_source::SourceRegistry,
    patron: &Patron,
    now: DateTime<Utc>,
) -> anyhow::Result<usize> {
    let cards: Vec<PricedCard> = patron.books.iter().map(|book| book.card.clone()).collect();
    let prices = bookclerk_discover::price_drops(registry, library, &cards, now).await?;
    let ids: Vec<String> = patron
        .books
        .iter()
        .map(|book| book.work_id.clone())
        .collect();
    let alerts = library.price_alerts(patron.id, &ids).await?;
    let (news, over) = news(&patron.books, prices, &alerts, now);
    library.end_price_alerts(patron.id, &over, now).await?;
    let (wished, recommended): (Vec<_>, Vec<_>) = news
        .into_iter()
        .partition(|found| found.book.from == Watched::Wish);
    let mut notices = wish_notices(&wished, patron.id);
    notices.extend(recommendation_notice(&recommended, patron.id));
    let limits = notify_queue_limits(state).await;
    let mut raised = 0;
    for (notice, told, quiet) in notices {
        match library
            .route_price_alert(&notice, &told, quiet, limits)
            .await
        {
            Ok(routed) => raised += usize::from(routed.is_some()),
            // Another try would be refused the same way.
            Err(err @ (LibraryError::Invalid(_) | LibraryError::NotFound(_))) => {
                warn!(error = %err, "a price notice was refused");
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(raised)
}

/// A notice, the prices it tells, and how long it keeps its group quiet.
type PriceNotice = (NewNotification, Vec<ToldPrice>, chrono::Duration);

/// The notices for wished books that cost less: one each for a few, one
/// that counts them for more, or several when they are too many for one.
fn wish_notices(news: &[News<'_>], patron: i64) -> Vec<PriceNotice> {
    if news.len() <= MAX_SINGLE_NOTICES {
        return news
            .iter()
            .filter_map(|found| {
                let what = match found.price.reason {
                    DropReason::Lower => "On sale",
                    DropReason::Free => "Free now",
                    DropReason::Target => "At your price",
                };
                let notice = notice(
                    WISH_PRICE_DROP_NOTIFICATION_TYPE,
                    format!("{what}: {}", found.book.title),
                    single_text(&found.price),
                    format!("/books/{}", found.book.work_id),
                    format!(
                        "price_drop:{}:{}:{}",
                        found.book.work_id, found.price.currency, found.price.price_cents
                    ),
                    patron,
                )?;
                Some((notice, vec![found.told()], QUIET))
            })
            .collect();
    }
    news.chunks(MAX_TOLD_PRICES)
        .filter_map(|news| {
            let first = news.first()?;
            let title = match news.len() {
                1 => format!("On sale: {}", first.book.title),
                many => format!("{many} books on your wishlist are on sale"),
            };
            let notice = notice(
                WISH_PRICE_DROP_NOTIFICATION_TYPE,
                title,
                listed(news),
                "/wishlist".to_owned(),
                format!("price_drops:{}", first.book.work_id),
                patron,
            )?;
            Some((notice, news.iter().map(News::told).collect(), QUIET))
        })
        .collect()
}

/// The day's notice of recommended books that cost less; `None` without any.
/// More than one notice may tell of wait for the next day's.
fn recommendation_notice(news: &[News<'_>], patron: i64) -> Option<PriceNotice> {
    let news = news.get(..MAX_TOLD_PRICES).unwrap_or(news);
    let first = news.first()?;
    let (title, text, link) = if news.len() == 1 {
        (
            format!("Recommended and on sale: {}", first.book.title),
            single_text(&first.price),
            format!("/books/{}", first.book.work_id),
        )
    } else {
        (
            format!("{} books recommended to you are on sale", news.len()),
            listed(news),
            "/discover".to_owned(),
        )
    };
    let notice = notice(
        RECOMMENDED_PRICE_DROP_NOTIFICATION_TYPE,
        title,
        text,
        link,
        "recommended_price_drops".to_owned(),
        patron,
    )?;
    let told = news.iter().map(News::told).collect();
    Some((notice, told, RECOMMENDATIONS_QUIET))
}

/// A price in words, such as `$4.99 at Audible, usually $14.99`.
fn price_text(price: &PriceDrop) -> String {
    let store = bookclerk_discover::store_display_name(&price.source);
    let label = if price.price_cents == 0 {
        "Free"
    } else {
        &price.price_label
    };
    match &price.usual_label {
        Some(usual) => format!("{label} at {store}, usually {usual}"),
        None => format!("{label} at {store}"),
    }
}

/// The text of a notice about one book: its price, and when its sale ends if
/// the store said so. The time is in UTC, and says so: a sale that ends at
/// midnight in the store's zone ends on another day in UTC.
fn single_text(price: &PriceDrop) -> String {
    let text = price_text(price);
    match price.ends_at {
        Some(end) => format!(
            "{text}. The sale ends on {}.",
            end.format("%B %-d at %H:%M UTC")
        ),
        None => format!("{text}."),
    }
}

/// The text of a notice about several books, one a line.
fn listed(news: &[News<'_>]) -> String {
    let mut lines: Vec<String> = news
        .iter()
        .take(MAX_BOOKS_NAMED)
        .map(|found| format!("{}: {}", found.book.title, price_text(&found.price)))
        .collect();
    if news.len() > MAX_BOOKS_NAMED {
        lines.push(format!("and {} more", news.len() - MAX_BOOKS_NAMED));
    }
    lines.join("\n")
}

/// One notice for `patron`, cut to what a notification may hold.
fn notice(
    notification_type: &str,
    title: String,
    text: String,
    link_path: String,
    group_key: String,
    patron: i64,
) -> Option<NewNotification> {
    let host_type = host_notification_type(notification_type)?;
    Some(NewNotification {
        notification_type: host_type.id.into(),
        audience: host_type.audience,
        severity: host_type.severity,
        title: clipped(title, notification_cap(MAX_NOTIFICATION_TITLE_BYTES)),
        text: clipped(text, notification_cap(MAX_NOTIFICATION_TEXT_BYTES)),
        link_path: Some(link_path),
        fields: Vec::new(),
        group_key: Some(group_key),
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: String::new(),
        patron: Some(patron),
    })
}

#[cfg(test)]
#[path = "price_watch_tests.rs"]
mod tests;
